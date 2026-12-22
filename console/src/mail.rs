use super::*;
use axum::body::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;

fn unavailable() -> Error {
    error(
        StatusCode::BAD_GATEWAY,
        "Cannot reach the local mail service.",
    )
}
fn invalid() -> Error {
    error(
        StatusCode::BAD_REQUEST,
        "Check your local mailbox and message.",
    )
}
async fn request(auth: &str, body: Option<Value>) -> Result<Value, Error> {
    let socket = UnixStream::connect("/run/trine-vm-4/app.sock")
        .await
        .map_err(|_| unavailable())?;
    let (mut tx, conn) = hyper::client::conn::http1::handshake(TokioIo::new(socket))
        .await
        .map_err(|_| unavailable())?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let (method, path) = if body.is_some() {
        ("POST", "/jmap/")
    } else {
        ("GET", "/jmap/session")
    };
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let request = hyper::Request::builder()
        .method(method)
        .uri(path)
        .header("Host", "localhost")
        .header("Authorization", format!("Basic {auth}"))
        .header("Content-Type", "application/json")
        .header("Connection", "close")
        .body(Full::new(Bytes::from(payload)))
        .map_err(|_| invalid())?;
    let response = tx.send_request(request).await.map_err(|_| unavailable())?;
    if response.status() == StatusCode::UNAUTHORIZED || response.status() == StatusCode::FORBIDDEN {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Mailbox sign-in failed. Check the account and password.",
        ));
    }
    if !response.status().is_success() {
        return Err(unavailable());
    }
    let bytes = Limited::new(response.into_body(), 2_097_152)
        .collect()
        .await
        .map_err(|_| unavailable())?
        .to_bytes();
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}
async fn jmap(auth: &str, calls: Value) -> Result<Value, Error> {
    let out=request(auth,Some(json!({"using":["urn:ietf:params:jmap:core","urn:ietf:params:jmap:mail","urn:ietf:params:jmap:submission"],"methodCalls":calls}))).await?;
    let rows = out["methodResponses"].as_array().ok_or_else(unavailable)?;
    for row in rows {
        if row[0] == "error"
            || row[1]["notCreated"]
                .as_object()
                .is_some_and(|r| !r.is_empty())
        {
            return Err(error(
                StatusCode::BAD_GATEWAY,
                "Stalwart could not complete the mailbox request.",
            ));
        }
    }
    Ok(out["methodResponses"].clone())
}
fn mailbox(v: &str) -> bool {
    matches!(v, "owner@trine.home.arpa" | "notes@trine.home.arpa")
}
async fn inbox(input: Value) -> ResultJson {
    let auth = input["auth"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or_else(invalid)?;
    let session = request(auth, None).await?;
    let id = session["primaryAccounts"]["urn:ietf:params:jmap:mail"]
        .as_str()
        .ok_or_else(invalid)?;
    let settings=jmap(auth,json!([["Mailbox/get",{"accountId":id,"properties":["id","role"]},"m"],["Identity/get",{"accountId":id},"i"]])).await?;
    let folders = settings[0][1]["list"].as_array().ok_or_else(invalid)?;
    let folder = |role: &str| {
        folders
            .iter()
            .find(|r| r["role"] == role)
            .and_then(|r| r["id"].as_str())
            .ok_or_else(invalid)
    };
    let identity = &settings[1][1]["list"][0];
    let from = identity["email"]
        .as_str()
        .filter(|a| mailbox(a))
        .ok_or_else(invalid)?;
    if input["action"] == "send" {
        let to = input["to"]
            .as_str()
            .filter(|a| mailbox(a))
            .ok_or_else(invalid)?;
        let subject = input["subject"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains(['\r', '\n']))
            .ok_or_else(invalid)?;
        let text = input["body"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 16384)
            .ok_or_else(invalid)?;
        let sent = folder("sent")?;
        let result=jmap(auth,json!([
      ["Email/set",{"accountId":id,"create":{"draft":{"mailboxIds":{(sent):true},"keywords":{"$seen":true},
        "from":[{"email":from}],"to":[{"email":to}],"subject":subject,"textBody":[{"partId":"1","type":"text/plain"}],"bodyValues":{"1":{"value":text}}}}},"e"],
      ["EmailSubmission/set",{"accountId":id,"create":{"send":{"emailId":"#draft","identityId":identity["id"]}}},"s"]
    ])).await?;
        if !result[1][1]["created"]["send"]["id"].is_string() {
            return Err(unavailable());
        }
        return Ok(Json(json!({"ok":true})));
    }
    let role = match input["action"].as_str() {
        Some("inbox") => "inbox",
        Some("sent") => "sent",
        _ => return Err(invalid()),
    };
    let messages=jmap(auth,json!([
    ["Email/query",{"accountId":id,"filter":{"inMailbox":folder(role)?},"sort":[{"property":"receivedAt","isAscending":false}],"limit":30},"q"],
    ["Email/get",{"accountId":id,"#ids":{"resultOf":"q","name":"Email/query","path":"/ids"},
      "properties":["id","from","to","subject","receivedAt","preview","textBody","bodyValues"],
      "fetchTextBodyValues":true,"maxBodyValueBytes":16384},"g"]
 ])).await?;
    let list = messages[1][1]["list"].as_array().ok_or_else(unavailable)?;
    let entries=list.iter().map(|m|{
   let part=m["textBody"][0]["partId"].as_str().unwrap_or("");
   json!({"id":m["id"],"subject":m["subject"],"from":m["from"][0]["email"],"to":m["to"][0]["email"],"at":m["receivedAt"],"body":m["bodyValues"][part]["value"].as_str().or_else(||m["preview"].as_str()),"truncated":m["bodyValues"][part]["isTruncated"]==true})
 }).collect::<Vec<_>>();
    Ok(Json(json!({"address":from,"messages":entries})))
}
pub async fn handle(Json(v): Json<Value>) -> ResultJson {
    tokio::time::timeout(Duration::from_secs(25), inbox(v))
        .await
        .map_err(|_| unavailable())?
}
#[test]
fn only_local_addresses() {
    assert!(mailbox("owner@trine.home.arpa") && mailbox("notes@trine.home.arpa"));
    assert!(!mailbox("owner@example.com") && !mailbox("notes@trine.home.arpa\n"));
}

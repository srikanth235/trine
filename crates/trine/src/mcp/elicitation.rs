//! Only public questions go into forms. URL consent means navigation, never approval.
use super::{AWAY, Client, MAX_CALLS, Result, Value, follow, invalid, json, send};
use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};
use trine_core::api::{Change, Request, State};

const FORM: u8 = 1;
const URL: u8 = 2;
static CAPS: AtomicU8 = AtomicU8::new(0);
static CLOSED: AtomicBool = AtomicBool::new(false);
type Pending = (String, mpsc::Sender<Value>);
static PENDING: LazyLock<Mutex<HashMap<String, Pending>>> = LazyLock::new(Mutex::default);
static RETRIES: LazyLock<Mutex<HashMap<String, Retry>>> = LazyLock::new(Mutex::default);

struct Retry {
    prompt: Prompt,
    name: Value,
    arguments: Value,
    issued: Instant,
}

pub(super) struct Prompt {
    id: u64,
    digest: String,
    pub(super) private: bool,
    request: Value,
}

fn caps(value: &Value) -> u8 {
    let Some(modes) = value["elicitation"].as_object() else {
        return 0;
    };
    let mut supported = 0;
    if modes.is_empty() || value["elicitation"]["form"].is_object() {
        supported |= FORM
    }
    if value["elicitation"]["url"].is_object() {
        supported |= URL
    }
    supported
}

pub(super) fn initialize(params: &Value) {
    let supported = match params["protocolVersion"].as_str() {
        Some("2025-11-25") => caps(&params["capabilities"]),
        Some("2025-06-18") => caps(&params["capabilities"]) & FORM,
        _ => 0,
    };
    CAPS.store(supported, Relaxed);
}
pub(super) fn native() -> bool {
    CAPS.load(Relaxed) & FORM != 0
}

pub(super) fn forms(params: &Value) -> bool {
    let capabilities = &params["_meta"]["io.modelcontextprotocol/clientCapabilities"];
    native() || caps(capabilities) & FORM != 0
}

fn ticket() -> Option<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!(
        "trine-{:x}",
        u128::from_le_bytes(bytes[..16].try_into().ok()?)
    ))
}

/// Where this runs, and with it the browser that a URL prompt opens.
enum At {
    Server,
    PairedComputer,
    Cloud,
}
fn at() -> At {
    if !AWAY.load(Relaxed) {
        return At::Server;
    }
    match Client::agent() {
        Ok(client) if client.in_the_cloud() => At::Cloud,
        _ => At::PairedComputer,
    }
}
/// Which of a change's two pages a URL prompt opens, if any. The browser is on the computer that the
/// client runs on. For a cloud session it is on whatever the owner reads the chat with, which is
/// mostly their phone. So a dashboard with an https address is right for all. One on localhost opens
/// only on the server, so a cloud session gives the phone's page. A paired computer gets no prompt
/// then: a phone's page does nothing there, and nobody knows whether `trine connect` runs. The text
/// of the answer has both links in any case.
fn page<'a>(dashboard: &'a str, phone: Option<&'a str>, at: impl Fn() -> At) -> Option<&'a str> {
    let uri = dashboard.parse::<ureq::http::Uri>().ok()?;
    let local = matches!(uri.host()?, "localhost" | "127.0.0.1" | "[::1]");
    if !local && uri.scheme_str() == Some("https") {
        return Some(dashboard);
    }
    match at() {
        At::Server => local.then_some(dashboard),
        At::PairedComputer => None,
        At::Cloud => phone,
    }
}

pub(super) fn prompt(params: &Value, data: &Value, modern: bool) -> Option<Prompt> {
    let supported = if modern {
        caps(&params["_meta"]["io.modelcontextprotocol/clientCapabilities"])
    } else {
        CAPS.load(Relaxed)
    };
    let id = data["id"].as_u64()?;
    let review = &data["preview"]["review"];
    let digest = review["digest"].as_str()?.to_string();
    let private = review["private"] == true || data["allows"].as_str().is_none();
    let question = if private {
        if supported & URL == 0 {
            return None;
        }
        let phone = data["phone_link"].as_str();
        let link = page(data["link"].as_str()?, phone, at)?;
        let (place, other) = match phone {
            Some(phone) if phone == link => (" on the phone you connected to Trine", String::new()),
            Some(phone) => ("", format!(" On your phone it is {phone} instead.")),
            None => ("", String::new()),
        };
        json!({"mode":"url","url":link,"elicitationId":ticket()?,
            "message":format!("Review Trine change {id} privately{place}. Opening the page does not approve it. Never enter a credential in chat.{other}")})
    } else {
        if supported & FORM == 0 || !matches!(review["risk_tier"].as_str(), Some("t1" | "t2")) {
            return None;
        }
        let message = data["allows"].as_str()?;
        let (field, title, kind) = if let Some(phrase) = review["confirm_text"].as_str() {
            (
                "confirm_text",
                format!("Type \"{phrase}\" to confirm"),
                "string",
            )
        } else {
            ("confirm", "Approve once".to_string(), "boolean")
        };
        json!({"message":format!("{message}\n{title}"),
            "requestedSchema":{"type":"object","properties":{(field):{"title":title,"type":kind}},"required":[field]}})
    };
    Some(Prompt {
        id,
        digest,
        private,
        request: json!({"method":"elicitation/create","params":question}),
    })
}

pub(super) fn receive(message: &Value) -> bool {
    if message.get("method").is_some()
        || !(message.get("result").is_some() || message.get("error").is_some())
    {
        return false;
    }
    if let Some(id) = message["id"].as_str()
        && let Some((_, tx)) = PENDING.lock().unwrap().remove(id)
    {
        let _ = tx.send(message["result"].clone());
    }
    true
}

pub(super) fn cancel(parent: &str) {
    PENDING
        .lock()
        .unwrap()
        .retain(|_, (call, _)| call != parent);
}
pub(super) fn close() {
    CLOSED.store(true, Relaxed);
    PENDING.lock().unwrap().clear();
}

pub(super) fn ask(parent: &Value, prompt: Prompt) -> Result<(Value, String)> {
    let id = ticket().ok_or_else(|| invalid("Cannot allocate review. Check the change.".into()))?;
    let (tx, rx) = mpsc::channel();
    {
        let mut active = PENDING.lock().unwrap();
        if CLOSED.load(Relaxed) || active.len() >= MAX_CALLS / 2 {
            drop(active);
            return finish(prompt, &Value::Null);
        }
        active.insert(id.clone(), (parent.to_string(), tx));
    }
    let mut message = prompt.request.clone();
    message["jsonrpc"] = "2.0".into();
    message["id"] = id.clone().into();
    send(message);
    let response = rx.recv_timeout(Duration::from_secs(45)).unwrap_or_default();
    PENDING.lock().unwrap().remove(&id);
    finish(prompt, &response)
}

pub(super) fn begin(params: &Value, prompt: Prompt) -> Option<Value> {
    let key = ticket()?;
    let mut retries = RETRIES.lock().unwrap();
    retries.retain(|_, r| r.issued.elapsed() < Duration::from_secs(300));
    if retries.len() >= MAX_CALLS {
        return None;
    }
    let result = json!({"resultType":"input_required","inputRequests":{"review":prompt.request},"requestState":key});
    retries.insert(
        key,
        Retry {
            prompt,
            name: params["name"].clone(),
            arguments: params["arguments"].clone(),
            issued: Instant::now(),
        },
    );
    Some(result)
}

fn take(params: &Value) -> Result<Retry> {
    let stale = || invalid("Unknown or expired review. Read the change before retrying.".into());
    let key = params["requestState"].as_str().ok_or_else(stale)?;
    let mut retries = RETRIES.lock().unwrap();
    retries.retain(|_, retry| retry.issued.elapsed() < Duration::from_secs(300));
    match retries.get(key) {
        Some(retry) if retry.name == params["name"] && retry.arguments == params["arguments"] => {
            retries.remove(key).ok_or_else(stale)
        }
        _ => Err(stale()),
    }
}

pub(super) fn resume(params: &Value) -> Result<(Value, String)> {
    let response = &params["inputResponses"]["review"];
    if !matches!(
        response["action"].as_str(),
        Some("accept" | "decline" | "cancel")
    ) {
        return Err(invalid("Missing or invalid review response.".into()));
    }
    let retry = take(params)?;
    finish(retry.prompt, response)
}

fn finish(prompt: Prompt, response: &Value) -> Result<(Value, String)> {
    let client = Client::agent()?;
    let change = client.change(prompt.id)?;
    let Some(request) = decision(prompt, &change, response) else {
        return follow(&client, change);
    };
    follow(&client, client.expect_change(request)?)
}

fn decision(prompt: Prompt, change: &Change, response: &Value) -> Option<Request> {
    let review = change.preview.review.as_ref()?;
    if change.state != State::Waiting || review.digest != prompt.digest {
        return None;
    }
    let id = prompt.id;
    match response["action"].as_str() {
        // A client also cancels when its own time runs out, so only an explicit no is one.
        Some("decline") if !prompt.private && !review.private => Some(Request::Reject {
            id,
            why: "The review was declined in the requesting client.".into(),
        }),
        Some("accept")
            if !prompt.private
                && !review.private
                && change.allows.is_some()
                && (review.confirm_text.is_some() || response["content"]["confirm"] == true) =>
        {
            Some(Request::Approve {
                signed: None,
                id,
                allows: change.allows.clone(),
                confirm_text: response["content"]["confirm_text"]
                    .as_str()
                    .map(String::from),
                owner_code: None,
                digest: Some(prompt.digest),
                secrets: Default::default(),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(tier: &str) -> Change {
        let private = tier == "t3";
        serde_json::from_value(json!({
            "id": 7, "link": "https://home.example/changes/7",
            "by": {"is": "agent", "name": "helper"},
            "action": {"do": "stop", "app": "mealie"}, "reason": "Maintenance.",
            "state": "waiting", "steps": [], "created": 1, "can_undo": false, "children": [],
            "allows": (!private).then_some("Stop mealie"),
            "preview": {
                "effects": [], "needs_approval": [], "undoable": false, "asks": {},
                "review": {
                    "risk_tier": tier, "digest": "abc", "private": private, "reasons": [],
                    "confirm_text": (tier == "t2").then_some("stop mealie"),
                    "requires_totp": false
                }
            }
        }))
        .unwrap()
    }

    fn question(change: &Change) -> Prompt {
        let params = json!({"_meta": {"io.modelcontextprotocol/clientCapabilities": {
            "elicitation": {"form": {}, "url": {}}
        }}});
        prompt(&params, &json!(change), true).unwrap()
    }

    #[test]
    fn dismissing_navigation_leaves_the_private_change_waiting() {
        let change = waiting("t3");
        for action in ["decline", "cancel"] {
            let url = question(&change);
            assert_eq!(url.request["params"]["mode"], "url");
            assert_eq!(url.request["params"]["url"], change.link);
            assert!(decision(url, &change, &json!({"action":action})).is_none());
            assert_eq!(change.state, State::Waiting);
        }
    }

    #[test]
    fn a_url_prompt_opens_a_page_that_works_in_that_browser() {
        let phone = "https://phone.example/#/changes/7";
        let (local, lan) = (
            "http://localhost:7474/changes/7",
            "http://home.lan/changes/7",
        );
        let https = "https://home.example/changes/7";
        for (dashboard, server, paired, cloud) in [
            (local, Some(local), None, Some(phone)),
            (lan, None, None, Some(phone)),
            (https, Some(https), Some(https), Some(https)),
        ] {
            let opens = |phone, at: fn() -> At| page(dashboard, phone, at);
            assert_eq!(opens(Some(phone), || At::Server), server);
            assert_eq!(opens(Some(phone), || At::PairedComputer), paired);
            assert_eq!(opens(Some(phone), || At::Cloud), cloud);
            // Without a phone nothing opens that didn't before.
            assert_eq!(opens(None, || At::Server), server);
            assert_eq!(opens(None, || At::PairedComputer), paired);
            assert_eq!(opens(None, || At::Cloud), cloud.filter(|c| *c != phone));
        }
    }

    #[test]
    fn a_url_prompt_names_the_phones_page_too() {
        let mut change = waiting("t3");
        change.phone_link = Some("https://phone.example/#/changes/7".into());
        let asked = question(&change).request["params"].clone();
        assert_eq!(asked["url"], change.link);
        let says = asked["message"].as_str().unwrap();
        assert!(says.contains("On your phone it is https://phone.example/#/changes/7"));
    }

    #[test]
    fn declining_a_form_rejects_only_a_public_review() {
        let reply = json!({"action": "decline"});
        for tier in ["t1", "t2"] {
            let change = waiting(tier);
            assert!(matches!(
                decision(question(&change), &change, &reply),
                Some(Request::Reject { id: 7, .. })
            ));
            let private = waiting("t3");
            assert!(decision(question(&private), &change, &reply).is_none());
            assert!(decision(question(&change), &private, &reply).is_none());
        }
    }

    #[test]
    fn closing_a_form_or_running_out_of_time_leaves_the_change_waiting() {
        for tier in ["t1", "t2"] {
            let change = waiting(tier);
            for reply in [json!({"action": "cancel"}), Value::Null] {
                assert!(decision(question(&change), &change, &reply).is_none());
            }
        }
    }

    #[test]
    fn never_offer_a_form_to_a_url_only_client() {
        assert_eq!(caps(&json!({})), 0);
        assert_eq!(caps(&json!({"elicitation":{}})), FORM);
        assert_eq!(caps(&json!({"elicitation":{"url":{}}})), URL);
        assert_eq!(
            caps(&json!({"elicitation":{"url":{},"form":{}}})),
            URL | FORM
        );
    }

    #[test]
    fn mismatched_retry_keeps_request_state_for_the_original_call() {
        let prompt = Prompt {
            id: 7,
            digest: "abc".into(),
            private: false,
            request: json!({}),
        };
        let params = json!({"name":"stop","arguments":{"app":"mealie","why":"Pause."}});
        let started = begin(&params, prompt).expect("review ticket");
        let key = started["requestState"].as_str().unwrap().to_string();
        let mismatched = json!({
            "name":"stop",
            "arguments":{"app":"other","why":"Pause."},
            "requestState": key,
        });
        assert!(take(&mismatched).is_err());
        let renamed = json!({
            "name":"start",
            "arguments":{"app":"mealie","why":"Pause."},
            "requestState": key,
        });
        assert!(take(&renamed).is_err());
        let original = json!({
            "name":"stop",
            "arguments":{"app":"mealie","why":"Pause."},
            "requestState": key,
        });
        // Neither an absent response nor an unrelated input should consume the ticket.
        assert!(resume(&original).is_err());
        let mut unrelated = original.clone();
        unrelated["inputResponses"] = json!({"other":{"action":"accept"}});
        assert!(resume(&unrelated).is_err());
        let retry = take(&original).expect("original retry");
        assert_eq!(retry.prompt.id, 7);
        assert!(take(&original).is_err());
    }
}

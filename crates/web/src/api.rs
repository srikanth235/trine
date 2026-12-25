//! `POST /api`: one request in, one line to the engine, one line back.
use crate::{Body, connect, full, pages};
use http_body_util::{BodyExt, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::Incoming,
    header::{ALLOW, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HeaderMap, HeaderValue, ORIGIN},
};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    time::timeout,
};
use trine_core::api::{Code, Envelope, Failure, Reply, Request as Ask};

/// An app file may be 64 KiB, and JSON can double the size of text.
const ASK_BYTES: usize = 256 * 1024;
const REPLY_BYTES: u64 = 32 * 1024 * 1024;
const SENDING: Duration = Duration::from_secs(20);
const ENGINE: Duration = Duration::from_secs(60);

pub struct Api {
    engine: PathBuf,
}
impl Api {
    pub fn new(engine: PathBuf) -> Self {
        Self { engine }
    }
    pub async fn answer(&self, request: Request<Incoming>, origin: &str) -> Response<Body> {
        if request.method() != Method::POST {
            let mut response = pages::text(StatusCode::METHOD_NOT_ALLOWED, "Use POST.\n");
            response
                .headers_mut()
                .insert(ALLOW, HeaderValue::from_static("POST"));
            return response;
        }
        // Browsers always say where a POST comes from. Programs don't.
        if request
            .headers()
            .get(ORIGIN)
            .is_some_and(|from| from != origin)
        {
            return refuse(
                StatusCode::FORBIDDEN,
                Code::OwnerOnly,
                "Only the dashboard's own pages may do this.",
            );
        }
        let token = bearer(request.headers()).unwrap_or_default();
        let body = Limited::new(request.into_body(), ASK_BYTES).collect();
        let ask = match timeout(SENDING, body).await {
            Ok(Ok(body)) => serde_json::from_slice::<Ask>(&body.to_bytes()),
            Ok(Err(_)) => {
                return refuse(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Code::Invalid,
                    "The request is too large, or it ended early.",
                );
            }
            Err(_) => {
                return refuse(
                    StatusCode::REQUEST_TIMEOUT,
                    Code::Invalid,
                    "The request took too long to arrive. Send it again.",
                );
            }
        };
        let request = match ask {
            Ok(request) => request,
            Err(e) => {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    Code::Invalid,
                    &format!("The request can't be read: {e}."),
                );
            }
        };
        // Never with a name: this process would then be let in as the box's user that it runs as,
        // and with it everyone who reaches it.
        if matches!(request, Ask::RecoverOwner { .. }) {
            return refuse(
                StatusCode::FORBIDDEN,
                Code::OwnerOnly,
                "Use a private terminal on the server.",
            );
        }
        if matches!(request, Ask::WebSample { .. }) {
            return refuse(
                StatusCode::FORBIDDEN,
                Code::OwnerOnly,
                "Only the web process can report traffic.",
            );
        }
        let envelope = Envelope {
            token,
            agent: None,
            request,
        };
        match timeout(ENGINE, self.ask(&envelope)).await {
            Ok(Ok((status, line))) => json(status, line),
            Ok(Err(_)) => refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                Code::Internal,
                "Trine's engine isn't answering. If it doesn't come back by itself, run `trine doctor` on the box.",
            ),
            Err(_) => refuse(
                StatusCode::GATEWAY_TIMEOUT,
                Code::Internal,
                "Trine's engine took too long to answer. Try again in a minute.",
            ),
        }
    }
    pub(crate) async fn ask(&self, envelope: &Envelope) -> std::io::Result<(StatusCode, Vec<u8>)> {
        let mut stream = connect(&self.engine).await?;
        let mut line = serde_json::to_vec(envelope)?;
        line.push(b'\n');
        stream.write_all(&line).await?;
        let mut reply = vec![];
        BufReader::new(stream.take(REPLY_BYTES))
            .read_until(b'\n', &mut reply)
            .await?;
        /// All that matters here of an answer, which can be long.
        #[derive(Deserialize)]
        struct Outcome {
            code: Option<Code>,
        }
        let outcome: Outcome = serde_json::from_slice(&reply)?;
        let status = outcome.code.map_or(StatusCode::OK, status);
        Ok((status, reply))
    }
}
fn bearer(headers: &HeaderMap) -> Option<String> {
    let (scheme, token) = headers.get(AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim().into())
}
fn status(code: Code) -> StatusCode {
    match code {
        Code::SignIn => StatusCode::UNAUTHORIZED,
        Code::OwnerOnly => StatusCode::FORBIDDEN,
        Code::NotFound => StatusCode::NOT_FOUND,
        Code::Invalid => StatusCode::BAD_REQUEST,
        Code::Conflict | Code::Busy => StatusCode::CONFLICT,
        Code::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    }
}
fn refuse(status: StatusCode, code: Code, message: &str) -> Response<Body> {
    let reply = Reply::Error(Failure {
        code,
        message: message.into(),
    });
    json(
        status,
        serde_json::to_vec(&reply).expect("a reply is always JSON"),
    )
}
fn json(status: StatusCode, body: Vec<u8>) -> Response<Body> {
    let mut response = Response::new(full(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    pages::protect(headers);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

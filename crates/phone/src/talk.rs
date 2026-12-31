//! One request of the app in the window, and its answer piece by piece: a page, a film, or a WebSocket.
use crate::failed;
use iroh::endpoint::{RecvStream, SendStream};
use js_sys::Uint8Array;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{Mutex, OwnedSemaphorePermit, watch};
use wasm_bindgen::prelude::*;

const HEAD_BYTES: usize = 64 * 1024;
const PIECE: usize = 256 * 1024;

#[derive(Deserialize)]
struct Asked {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    /// How long its body is, which comes after.
    size: Option<u64>,
    /// It is for the window itself, and not for something in a page.
    page: bool,
    socket: bool,
}
/// Everything that says where this comes from is the server's to say, or Trine's own page's.
fn is_ours(name: &str) -> bool {
    name.starts_with("trine-")
        || name.starts_with("sec-fetch-")
        || [
            "accept-encoding",
            "connection",
            "content-length",
            "cookie",
            "expect",
            "host",
            "origin",
            "te",
            "trailer",
            "transfer-encoding",
            "upgrade",
        ]
        .contains(&name)
}
/// The head of a request, with `to` in it, or nothing if this isn't one. In HTTP/1.0 an answer simply
/// ends, so there are no pieces to put together.
pub fn head(asked: &str, to: &str) -> Option<String> {
    let asked: Asked = serde_json::from_str(asked).ok()?;
    let is_name = |name: &str| {
        let word = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        !name.is_empty() && name.bytes().all(word)
    };
    let path = &asked.path;
    if !is_name(&asked.method)
        || !path.starts_with('/')
        || !path.bytes().all(|b| b.is_ascii_graphic())
    {
        return None;
    }
    let version = if asked.socket { "1.1" } else { "1.0" };
    let mut head = format!("{} {path} HTTP/{version}\r\n{to}", asked.method);
    for (name, value) in &asked.headers {
        if !is_name(name) || value.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        if !is_ours(&name.to_ascii_lowercase()) {
            head += &format!("{name}: {value}\r\n");
        }
    }
    if let Some(size) = asked.size {
        head += &format!("Content-Length: {size}\r\n");
    }
    if asked.page {
        head += "Sec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: document\r\n";
    }
    if asked.socket {
        head += "Connection: Upgrade\r\nUpgrade: websocket\r\n";
    }
    Some(head + "\r\n")
}

#[wasm_bindgen]
pub struct Talk {
    send: Mutex<SendStream>,
    answer: Mutex<Answer>,
    over: watch::Sender<bool>,
}
struct Answer {
    recv: RecvStream,
    /// What came along with the head.
    first: Vec<u8>,
    slot: Option<OwnedSemaphorePermit>,
}
impl Talk {
    pub(crate) fn new(send: SendStream, recv: RecvStream, slot: OwnedSemaphorePermit) -> Self {
        Self {
            send: Mutex::new(send),
            answer: Mutex::new(Answer {
                recv,
                first: vec![],
                slot: Some(slot),
            }),
            over: watch::Sender::new(false),
        }
    }
}
#[wasm_bindgen]
impl Talk {
    /// Status and headers, as JSON.
    pub async fn head(&self) -> Result<String, JsValue> {
        let mut answer = self.answer.lock().await;
        let mut had = vec![];
        let end = loop {
            if let Some(end) = had.windows(4).position(|four| four == b"\r\n\r\n") {
                break end;
            }
            let more = answer.recv.read_chunk(HEAD_BYTES).await.map_err(failed)?;
            match more {
                Some(more) if had.len() < HEAD_BYTES => had.extend_from_slice(&more),
                _ => return Err(failed("The answer was cut off.")),
            }
        };
        answer.first = had.split_off(end + 4);
        let text = String::from_utf8_lossy(&had[..end]).into_owned();
        let mut lines = text.split("\r\n");
        let status = lines.next().and_then(|line| line.split(' ').nth(1));
        let status = status.and_then(|status| status.parse::<u16>().ok());
        let about_this = ["connection", "date", "keep-alive", "transfer-encoding"];
        let headers = lines.filter_map(|line| line.split_once(':'));
        let headers = headers.map(|(name, value)| (name.to_ascii_lowercase(), value.trim()));
        let headers = headers.filter(|(name, _)| !about_this.contains(&name.as_str()));
        let headers = headers.collect::<Vec<_>>();
        Ok(json!({ "status": status, "headers": headers }).to_string())
    }
    /// Nothing once it is over.
    pub async fn next(&self) -> Result<Option<Uint8Array>, JsValue> {
        let mut answer = self.answer.lock().await;
        if !answer.first.is_empty() {
            let first = std::mem::take(&mut answer.first);
            return Ok(Some(Uint8Array::from(&first[..])));
        }
        let mut over = self.over.subscribe();
        tokio::select! {
            _ = over.wait_for(|over| *over) => Ok(None),
            piece = answer.recv.read_chunk(PIECE) => {
                let piece = piece.map_err(failed)?;
                Ok(piece.map(|piece| Uint8Array::from(&piece[..])))
            }
        }
    }
    /// More of the request. This end stays open even after all of it: otherwise the web server takes it
    /// that nobody waits.
    pub async fn say(&self, bytes: Vec<u8>) -> Result<(), JsValue> {
        let mut over = self.over.subscribe();
        let mut send = self.send.lock().await;
        tokio::select! {
            _ = over.wait_for(|over| *over) => Ok(()),
            said = send.write_all(&bytes) => said.map_err(failed),
        }
    }
    /// Lets go of it, whatever is still under way.
    pub async fn end(&self) {
        self.over.send_replace(true);
        let _ = self.send.lock().await.reset(0u32.into());
        let mut answer = self.answer.lock().await;
        let _ = answer.recv.stop(0u32.into());
        // JavaScript lets go of this only when it gets to it.
        drop(answer.slot.take());
    }
}

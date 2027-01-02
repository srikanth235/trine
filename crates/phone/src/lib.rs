//! The owner's phone's end of Trine's door, for the page in `web/src/phone`. The other end is
//! `trine door`: see `crates/door`, which says what goes over a connection. `web/phone.mjs` tries both.
//!
//! A browser lets a page go through relays only. They pass on what they can't read.
#![cfg(target_arch = "wasm32")]

mod talk;

use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr,
    endpoint::{Connection, ConnectionError, presets},
};
use serde_json::{Value, json};
use std::sync::Arc;
use talk::Talk;
use tokio::sync::Semaphore;
use trine_core::code::{self, Meeting};
use url::Url;
use wasm_bindgen::prelude::*;

const ALPN: &[u8] = b"trine/0";
const ID_LETTERS: usize = 64;
const GREETING_BYTES: usize = 64 * 1024;
const PLACE_BYTES: usize = 1024;
const REPLY_BYTES: usize = 32 * 1024 * 1024;
/// Why the door ends a connection to a phone that the owner shut out.
const SHUT_OUT: u32 = 1;
/// What a stream is for: its first byte.
const WEB: &[u8] = b"w";
const PING: &[u8] = b"p";
/// The door carries 64 streams for one device at a time. An app that keeps many open must leave some for
/// Trine itself.
const TALKS: usize = 48;

fn failed(why: impl std::fmt::Display) -> JsValue {
    JsError::new(&format!("{why:#}")).into()
}
/// The door's own no. By its name the page can tell it from a lost connection, and tell whether asking
/// again is any use.
fn refused(failure: &Value) -> JsValue {
    let error = js_sys::Error::new(failure["message"].as_str().unwrap_or_default());
    let stranger = failure["code"] == "sign_in";
    error.set_name(if stranger { "Stranger" } else { "Refused" });
    error.into()
}

/// `<secret><server's public key>[@<relay>]`, as the server makes it. The secret is a code that works
/// once, or this phone's token.
struct Key {
    secret: String,
    id: EndpointId,
    relay: Option<RelayUrl>,
}
impl Key {
    fn read(text: &str) -> Option<Self> {
        let (text, relay) = match text.trim().split_once('@') {
            Some((text, relay)) => (text, Some(relay.parse().ok()?)),
            None => (text.trim(), None),
        };
        let letters = text.bytes().all(|b| b.is_ascii_alphanumeric());
        let secret = text.len().checked_sub(ID_LETTERS).filter(|n| *n > 0);
        let (secret, id) = text.split_at(secret.filter(|_| letters)?);
        Some(Self {
            secret: secret.into(),
            id: id.parse().ok()?,
            relay,
        })
    }
}
/// iroh's public relays, where a server without a relay of its own is. Their names end with a dot, which
/// some networks and the page's own rules don't take for the same name.
fn public() -> Vec<RelayUrl> {
    let plain = |relay: RelayUrl| {
        let mut url: Url = (*relay).clone();
        let host = url.host_str()?.trim_end_matches('.').to_owned();
        url.set_host(Some(&host)).ok()?;
        Some(url.into())
    };
    let relays: Vec<RelayUrl> = RelayMode::Default.relay_map().urls();
    relays.into_iter().filter_map(plain).collect()
}

/// This page's own end. It is made before the owner opens the key, so that its relay is ready by then.
#[wasm_bindgen]
pub struct Phone {
    end: Endpoint,
    relays: Vec<RelayUrl>,
}
#[wasm_bindgen]
impl Phone {
    /// `relay` is the owner's own, if the server has one.
    pub async fn start(relay: Option<String>) -> Result<Phone, JsValue> {
        console_error_panic_hook::set_once();
        let relays = match relay {
            Some(url) => vec![url.parse().map_err(failed)?],
            None => public(),
        };
        // It looks nobody up and tells nobody where it is: `dial` knocks at the relays.
        let end = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::custom(relays.clone()));
        let end = end.bind().await.map_err(failed)?;
        Ok(Self { end, relays })
    }
    /// Once it has its relay.
    pub async fn online(&self) {
        self.end.online().await;
    }
    /// Where a typed code leads, if the server made it in the same ten minutes as `made`: what the
    /// picture there has. Working that out takes a moment in which the page stands still.
    pub async fn find(&self, typed: String, made: f64) -> Result<String, JsValue> {
        let code = code::read(&typed).ok_or_else(|| failed("That isn’t a code from Trine."))?;
        let Meeting { room, secret } = code::meeting(&code, made as i64);
        let at = knock(SecretKey::from_bytes(&room).public(), self.relays.clone());
        let connection = self.end.connect(at, ALPN).await.map_err(failed)?;
        let mut told = connection.accept_uni().await.map_err(failed)?;
        let place = told.read_to_end(PLACE_BYTES).await.map_err(failed)?;
        connection.close(0u32.into(), b"");
        Ok(secret + &String::from_utf8(place).map_err(failed)?)
    }
    /// With a code and the `passkey` that this device made, it pairs, and `Home.key` is what it keeps from
    /// then on. `last` is the relay that the server was at. Without it, it knocks at all of them.
    pub async fn dial(
        &self,
        key: String,
        passkey: Option<String>,
        last: Option<String>,
    ) -> Result<Home, JsValue> {
        let Key { secret, id, relay } =
            Key::read(&key).ok_or_else(|| failed("That isn’t a code from Trine."))?;
        let relays = match (&relay, last) {
            (Some(own), _) => vec![own.clone()],
            (None, Some(url)) => vec![url.parse().map_err(failed)?],
            (None, None) => public(),
        };
        let connection = self
            .end
            .connect(knock(id, relays), ALPN)
            .await
            .map_err(failed)?;
        let hello = match passkey {
            Some(passkey) => json!({ "Person": { "code": secret, "passkey": passkey } }),
            None => json!({ "Token": secret }),
        };
        let hello = hello.to_string();
        let greeting = exchange(&connection, hello.as_bytes(), GREETING_BYTES).await?;
        let greeting: Value = serde_json::from_slice(&greeting).map_err(failed)?;
        let welcome = &greeting["Ok"];
        if welcome.is_null() {
            return Err(refused(&greeting["Err"]));
        }
        Ok(Home {
            token: welcome["token"].as_str().map_or(secret, Into::into),
            port: welcome["port"].as_u64().unwrap_or_default(),
            family: welcome["person"].is_string(),
            id,
            own: relay,
            talks: Arc::new(Semaphore::new(TALKS)),
            connection,
        })
    }
}
fn knock(id: EndpointId, relays: Vec<RelayUrl>) -> EndpointAddr {
    EndpointAddr::new(id).with_addrs(relays.into_iter().map(TransportAddr::Relay))
}
/// One stream: all of what this end says, and all of the answer.
async fn exchange(connection: &Connection, say: &[u8], most: usize) -> Result<Vec<u8>, JsValue> {
    let (mut send, mut recv) = connection.open_bi().await.map_err(failed)?;
    send.write_all(say).await.map_err(failed)?;
    send.finish().map_err(failed)?;
    recv.read_to_end(most).await.map_err(failed)
}

/// An open way to the server.
#[wasm_bindgen]
pub struct Home {
    token: String,
    /// The server's web server answers to `localhost` with this port.
    port: u64,
    family: bool,
    id: EndpointId,
    own: Option<RelayUrl>,
    talks: Arc<Semaphore>,
    connection: Connection,
}
#[wasm_bindgen(getter_with_clone)]
pub struct Answer {
    pub status: u16,
    pub text: String,
}
#[wasm_bindgen]
impl Home {
    /// What opens the door the next time.
    pub fn key(&self) -> String {
        let relay = self.own.iter().map(|r| format!("@{r}")).collect::<String>();
        format!("{}{}{relay}", self.token, self.id)
    }
    /// Whether this phone is someone else's than the owner's.
    pub fn is_family(&self) -> bool {
        self.family
    }
    /// Where the server was found.
    pub fn relay(&self) -> Option<String> {
        let paths = self.connection.paths();
        let path = paths.iter().find(|p| p.is_selected())?;
        match path.remote_addr() {
            TransportAddr::Relay(url) => Some(url.to_string()),
            _ => None,
        }
    }
    pub fn is_over(&self) -> bool {
        self.connection.close_reason().is_some()
    }
    /// The owner shut this phone out while it was here.
    pub fn is_shut_out(&self) -> bool {
        let why = self.connection.close_reason();
        matches!(why, Some(ConnectionError::ApplicationClosed(c)) if c.error_code == SHUT_OUT.into())
    }
    pub async fn ping(&self) -> Result<(), JsValue> {
        exchange(&self.connection, PING, PING.len()).await.map(drop)
    }
    /// How much has come from the server so far. When there is more, it is there, also when its answer
    /// has to wait behind much else on a slow line.
    pub fn heard(&self) -> f64 {
        self.connection.stats().udp_rx.datagrams as f64
    }
    /// One request to Trine, as the owner on this phone. To the web server it is a browser's.
    pub async fn ask(&self, request: String) -> Result<Answer, JsValue> {
        let head = format!(
            "POST /api HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\
             Authorization: Bearer {}\r\n\r\n",
            self.port,
            request.len(),
            self.token,
        );
        // This end of the stream stays open meanwhile. Else the web server takes it that nobody waits.
        let (mut send, mut recv) = self.connection.open_bi().await.map_err(failed)?;
        let say = [WEB, head.as_bytes(), request.as_bytes()].concat();
        send.write_all(&say).await.map_err(failed)?;
        let answer = recv.read_to_end(REPLY_BYTES).await.map_err(failed)?;
        let answer = String::from_utf8(answer).map_err(failed)?;
        let read = || {
            let (head, text) = answer.split_once("\r\n\r\n")?;
            let status = head.split(' ').nth(1)?.parse().ok()?;
            let text = text.to_owned();
            Some(Answer { status, text })
        };
        read().ok_or_else(|| failed("The answer was cut off."))
    }
    /// What the app in the window asks of its server. `asked` comes from the app's own page, so nothing
    /// in it says which app or which phone this is.
    pub async fn talk(&self, app: String, window: String, asked: String) -> Result<Talk, JsValue> {
        let to = format!(
            "Host: {app}.localhost:{}\r\nTrine-Phone: {}\r\nTrine-Window: {window}\r\n",
            self.port, self.token
        );
        let head = talk::head(&asked, &to).ok_or_else(|| failed("That isn’t a request."))?;
        let slot = self.talks.clone().acquire_owned().await.map_err(failed)?;
        let (mut send, recv) = self.connection.open_bi().await.map_err(failed)?;
        let say = [WEB, head.as_bytes()].concat();
        send.write_all(&say).await.map_err(failed)?;
        Ok(Talk::new(send, recv, slot))
    }
    pub fn end(&self) {
        self.connection.close(0u32.into(), b"");
    }
}

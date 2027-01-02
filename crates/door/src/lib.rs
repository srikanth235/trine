//! How devices elsewhere reach the box, without an address, an open port or anyone's account. Both
//! ends call out: each finds the other by its public key, through a relay that sees only ciphertext,
//! and from then on directly where their networks allow it. All of that is iroh's work.
//!
//! - `door`: on the box. It lets paired devices in, and passes on what they ask to the engine and to
//!   the web server. It runs without rights, and decides nothing: what comes from a device has the
//!   device's token on it.
//! - `link`: on the device.
//!
//! A connection begins with a [`Hello`] and its [`Welcome`]. After that each stream is one thing:
//! a request for the engine, or one browser connection to the web server.
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl,
    endpoint::{Builder, QuicTransportConfig, presets},
    tls::CaTlsConfig,
};
use noq_proto::congestion::Bbr3Config;
use rustls_native_certs::load_native_certs;
use serde::{Deserialize, Serialize};
use std::{env, fmt, str::FromStr, sync::Arc};
use trine_core::api::{Code, Failure, Request};

mod door;
mod link;
pub use door::run;
pub use link::{LEFT_OPEN, Link};

const ALPN: &[u8] = b"trine/0";

/// The first line of each connection, on a stream of its own.
#[derive(Serialize, Deserialize)]
enum Hello {
    /// A device's token.
    Token(String),
    /// A new computer for agents, with the code from the owner.
    Code(String),
    /// A person's new device, with the code from the owner and the public half of the passkey it made.
    Person { code: String, passkey: String },
    /// A new chat, with the code from the owner and what its app calls itself.
    Chat { code: String, app: String },
}
/// Why the door ends a connection to a device that the owner shut out.
const SHUT_OUT: u32 = 1;
fn shut_out() -> Failure {
    Failure {
        code: Code::SignIn,
        message: "The server doesn't let this device in any more.".into(),
    }
}
type Greeting = Result<Welcome, Failure>;
#[derive(Serialize, Deserialize, Clone)]
pub struct Welcome {
    /// What the owner calls this device.
    pub name: String,
    /// Where the web server listens. It answers to `localhost` with this port only. `None` for a cloud
    /// key and a chat, which aren't let in there.
    pub port: Option<u16>,
    /// The owner reads what is said here in a chat of an app such as Claude, and answers there.
    #[serde(default)]
    pub chat: bool,
    /// It is the device of someone in the household, and opens their apps. The page needs to know.
    #[serde(default)]
    pub person: Option<String>,
    /// For a new device.
    token: Option<String>,
}
/// What a stream is for: its first byte.
const ASK: u8 = b'a';
const WEB: u8 = b'w';
/// Answered with the same byte.
const PING: u8 = b'p';
#[derive(Serialize, Deserialize)]
struct Ask {
    /// What the program calls itself.
    agent: String,
    request: Request,
}

/// What a device needs to get in: a token or a code, and where the box is. As text that is
/// `<secret><box>`, with `@<relay>` when the owner runs a relay of their own.
#[derive(Clone)]
pub struct Key {
    secret: String,
    at: Place,
}
#[derive(Clone)]
struct Place {
    id: EndpointId,
    relay: Option<RelayUrl>,
}
/// Tokens are longer than codes.
const TOKEN_LETTERS: usize = 40;
impl Key {
    /// It works once, for pairing.
    pub fn is_code(&self) -> bool {
        self.secret.len() < TOKEN_LETTERS
    }
    /// Whether both are for the same box.
    pub fn leads_where(&self, other: &Self) -> bool {
        self.at.id == other.at.id
    }
}
impl FromStr for Key {
    type Err = ();
    fn from_str(text: &str) -> Result<Self, ()> {
        let (text, relay) = match text.trim().split_once('@') {
            Some((text, relay)) => (text, Some(relay.parse().map_err(drop)?)),
            None => (text.trim(), None),
        };
        let letters = text.bytes().all(|b| b.is_ascii_alphanumeric());
        let secret = text.len().checked_sub(ID_LETTERS).filter(|n| *n > 0);
        let (secret, id) = text.split_at(secret.filter(|_| letters).ok_or(())?);
        Ok(Self {
            secret: secret.into(),
            at: Place {
                id: id.parse().map_err(drop)?,
                relay,
            },
        })
    }
}
impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}{}", self.secret, self.at)
    }
}
const ID_LETTERS: usize = 64;
impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.id)?;
        self.relay.iter().try_for_each(|r| write!(f, "@{r}"))
    }
}
impl From<Place> for EndpointAddr {
    fn from(place: Place) -> Self {
        let addr = Self::new(place.id);
        match place.relay {
            Some(relay) => addr.with_relay_url(relay),
            None => addr,
        }
    }
}

/// A proxy on another machine can't reach a relay on this computer's loopback interface.
/// Match explicit loopback entries only. Keep the proxy for other relays.
fn local_exception(relay: &RelayUrl, exceptions: &str) -> bool {
    let Some(host) = relay.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']);
    let local = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    local
        && exceptions.split(',').any(|entry| {
            entry
                .trim()
                .trim_matches(['[', ']'])
                .eq_ignore_ascii_case(host)
        })
}

/// With a relay of the owner's own, nothing of anyone else's is used. Else iroh's makers have the
/// relays, and the list of which one a box is at now. The other end can have so many `streams` open.
fn builder(relay: Option<&RelayUrl>, streams: u32) -> Builder {
    let builder = match relay {
        Some(_) => unlisted(relay),
        None => Endpoint::builder(presets::N0),
    };
    suited(builder, relay, streams)
}
/// For where a typed code leads. Only the relay learns that somebody is there.
fn room(relay: Option<&RelayUrl>) -> Builder {
    suited(unlisted(relay), relay, 0).clear_ip_transports()
}
fn unlisted(relay: Option<&RelayUrl>) -> Builder {
    let relays = relay.map_or(RelayMode::Default, |url| RelayMode::custom([url.clone()]));
    Endpoint::builder(presets::Minimal).relay_mode(relays)
}
/// What the network here asks for.
fn suited(builder: Builder, relay: Option<&RelayUrl>, streams: u32) -> Builder {
    let transport = QuicTransportConfig::builder()
        // It sends no faster than the way takes it. Else a page would fill a slow relay's queue, and
        // an agent's question behind it would wait for the better part of a minute.
        .congestion_controller_factory(Arc::new(Bbr3Config::default()))
        .max_concurrent_bidi_streams(streams.into())
        .max_concurrent_uni_streams(0u32.into());
    let builder = builder.transport_config(transport.build());
    let proxy = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
        .iter()
        .find_map(|name| env::var(name).ok()?.parse().ok());
    match proxy {
        // Nothing else leads out of such a network. The proxy may look inside, with a certificate
        // that the system knows. The system's own list can miss some of the usual ones, as in a
        // container.
        Some(url) => {
            let builder = builder
                .clear_ip_transports()
                .ca_tls_config(CaTlsConfig::embedded().with_extra_roots(load_native_certs().certs));
            if relay.is_some_and(|relay| {
                ["NO_PROXY", "no_proxy"]
                    .iter()
                    .any(|name| env::var(name).is_ok_and(|list| local_exception(relay, &list)))
            }) {
                builder
            } else {
                builder.proxy_url(url)
            }
        }
        None => builder,
    }
}

#[cfg(test)]
mod tests;

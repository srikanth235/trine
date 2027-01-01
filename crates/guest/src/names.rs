//! The app's way out. A name it may reach gets a made-up address on loopback, and connections to
//! that address go over vsock to the proxy on the host, by name.
use crate::{
    output::{self, Meter},
    sys::{self, During},
};
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    relay,
    vm::{DIAL_PORT, Dial, Dialled, Reach},
};

/// The first half of the made-up addresses. Apps often refuse to connect to private or reserved
/// ranges, so this is an ordinary public one that nobody announces. Nothing here ever reaches the
/// real thing.
const RANGE: [u8; 2] = [11, 0];
const SUFFIX: &str = ".trine.internal";

#[derive(Default)]
struct Given {
    by_name: HashMap<String, u16>,
    /// By the second half of the address, less one. When all are used up, the oldest go first.
    names: Vec<String>,
    next: usize,
}
struct Names {
    services: Vec<String>,
    reach: Vec<Reach>,
    given: Mutex<Given>,
}
impl Names {
    fn allowed(&self, name: &str) -> bool {
        if let Some(name) = name.strip_suffix(SUFFIX) {
            return self
                .reach
                .iter()
                .any(|r| matches!(r, Reach::App { service, .. } if service == name));
        }
        self.reach.iter().any(|r| match r {
            Reach::Host { host, .. } if host == "*" => {
                let last = name.rsplit_once('.').map(|(_, last)| last);
                last.is_some_and(|l| !matches!(l, "internal" | "local" | "localhost" | "arpa"))
            }
            Reach::Host { host, .. } => host == name,
            Reach::App {
                alias: Some(alias), ..
            } => alias.host == name,
            Reach::App { .. } | Reach::Home { .. } => false,
        })
    }
    fn address(&self, name: &str) -> Option<Ipv4Addr> {
        if self.services.iter().any(|s| s == name) || name == "localhost" {
            return Some(Ipv4Addr::LOCALHOST);
        }
        if !self.allowed(name) {
            return None;
        }
        let mut given = self.given.lock().unwrap();
        let place = match given.by_name.get(name) {
            Some(place) => *place,
            None => {
                let place = given.next;
                given.next = (place + 1) % (u16::MAX as usize - 1);
                if place < given.names.len() {
                    let old = std::mem::replace(&mut given.names[place], name.into());
                    given.by_name.remove(&old);
                } else {
                    given.names.push(name.into());
                }
                given.by_name.insert(name.into(), place as u16);
                place as u16
            }
        };
        let [c, d] = (place + 1).to_be_bytes();
        Some([RANGE[0], RANGE[1], c, d].into())
    }
    fn name(&self, address: Ipv4Addr) -> Option<String> {
        let [a, b, c, d] = address.octets();
        let place = u16::from_be_bytes([c, d]).checked_sub(1)?;
        ([a, b] == RANGE)
            .then(|| {
                self.given
                    .lock()
                    .unwrap()
                    .names
                    .get(place as usize)
                    .cloned()
            })
            .flatten()
    }
    /// Answers one DNS question. Only IPv4 addresses have an answer.
    fn answer(&self, question: &[u8]) -> Option<Vec<u8>> {
        const A: u16 = 1;
        const NO_SUCH_NAME: u8 = 3;
        let number = |at: usize| {
            Some(u16::from_be_bytes([
                *question.get(at)?,
                *question.get(at + 1)?,
            ]))
        };
        // One question, and not an answer itself.
        if number(4)? != 1 || question[2] & 0x80 != 0 {
            return None;
        }
        let mut name = String::new();
        let mut at = 12;
        loop {
            let len = *question.get(at)? as usize;
            at += 1;
            match len {
                0 => break,
                1..=63 => {
                    if !name.is_empty() {
                        name.push('.');
                    }
                    let label = question.get(at..at + len)?;
                    name.push_str(&String::from_utf8_lossy(label).to_ascii_lowercase());
                    at += len;
                }
                _ => return None,
            }
        }
        let address = self.address(&name);
        let found = address.filter(|_| number(at) == Some(A));
        let mut reply = question.get(..at + 4)?.to_vec();
        reply[2] = 0x80 | (question[2] & 0x01);
        reply[3] = 0x80 | if address.is_none() { NO_SUCH_NAME } else { 0 };
        reply[6..12].copy_from_slice(&[0, found.is_some() as u8, 0, 0, 0, 0]);
        if let Some(address) = found {
            // The name from the question, A, IN, 60 seconds, 4 bytes.
            reply.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
            reply.extend(address.octets());
        }
        Some(reply)
    }
    fn forward(&self, app: TcpStream) -> io::Result<()> {
        let SocketAddr::V4(to) = app.local_addr()? else {
            return Ok(());
        };
        let host = self
            .name(*to.ip())
            .ok_or_else(|| io::Error::other(format!("{to} has no name")))?;
        let asked = format!("{host}:{}", to.port());
        let mut stream = sys::host(DIAL_PORT)?;
        let dial = Dial {
            host,
            port: to.port(),
        };
        writeln!(stream, "{}", serde_json::to_string(&dial)?)?;
        let answer: Dialled = serde_json::from_str(&line(&stream)?)?;
        if !answer.ok {
            let why = answer.error.unwrap_or_default();
            return Err(io::Error::other(format!("{asked}: {why}")));
        }
        app.set_nodelay(true)?;
        // Ends on either side are ordinary from here on.
        let _ = relay::run(app, stream, relay::IDLE);
        Ok(())
    }
}
/// Reads up to the end of a line and not a byte further, since the stream itself comes next.
fn line(stream: impl Read) -> io::Result<String> {
    let mut line = String::new();
    BufReader::with_capacity(1, stream.take(4096)).read_line(&mut line)?;
    Ok(line)
}

pub fn start(services: Vec<String>, reach: Vec<Reach>) -> io::Result<()> {
    let out = !reach.is_empty();
    let names = Arc::new(Names {
        services,
        reach,
        given: Mutex::default(),
    });
    sys::loopback([RANGE[0], RANGE[1], 0, 1], [255, 255, 0, 0])?;
    if out {
        let listener = TcpListener::bind("127.0.0.1:0").during("the way out")?;
        crate::steer::steer(RANGE, &listener)?;
        let names = names.clone();
        // An app that is refused may ask again at once, for ever.
        let meter = Arc::new(Mutex::new(Meter::new("the way out", Instant::now())));
        thread::spawn(move || {
            for app in listener.incoming().flatten() {
                let (names, meter) = (names.clone(), meter.clone());
                let _ = thread::Builder::new().spawn(move || {
                    if let Err(e) = names.forward(app) {
                        let line = format!("trine: could not connect: {e}\n");
                        let mut meter = meter.lock().unwrap();
                        meter.pass(line.as_bytes(), Instant::now(), output::print);
                    }
                });
            }
        });
    }
    let socket = UdpSocket::bind("127.0.0.1:53").during("the name server")?;
    thread::spawn(move || {
        let mut question = [0; 1500];
        loop {
            match socket.recv_from(&mut question) {
                Ok((n, from)) => {
                    if let Some(reply) = names.answer(&question[..n]) {
                        let _ = socket.send_to(&reply, from);
                    }
                }
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(reach: &[Reach]) -> Names {
        Names {
            services: vec!["db".into()],
            reach: reach.to_vec(),
            given: Mutex::default(),
        }
    }
    fn host(host: &str) -> Reach {
        Reach::Host {
            host: host.into(),
            port: 443,
        }
    }
    fn ask(name: &str, kind: u8) -> Vec<u8> {
        let mut question = vec![7, 7, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            question.push(label.len() as u8);
            question.extend(label.bytes());
        }
        question.extend([0, 0, kind, 0, 1]);
        question
    }
    #[test]
    fn only_listed_names_have_an_address() {
        let some = names(&[host("example.com"), Reach::app("smtp", 587, None)]);
        let first = some.address("example.com").unwrap();
        assert_eq!(some.address("example.com"), Some(first));
        assert_eq!(some.name(first).unwrap(), "example.com");
        assert_ne!(some.address("smtp.trine.internal"), Some(first));
        assert_eq!(some.address("db"), Some(Ipv4Addr::LOCALHOST));
        for other in ["www.example.com", "smtp", "imap.trine.internal", "com", ""] {
            assert_eq!(some.address(other), None, "{other}");
        }
        let oidc = names(&[Reach::app(
            "oidc",
            1411,
            Some(trine_core::vm::Alias {
                host: "pocket-id.localhost".into(),
                port: 7474,
                tls: false,
            }),
        )]);
        assert!(oidc.address("pocket-id.localhost").is_some());
        assert!(oidc.address("oidc.trine.internal").is_some());
        assert_eq!(oidc.address("other.localhost"), None);
        let secure = names(&[Reach::app(
            "oidc",
            1411,
            Some(trine_core::vm::Alias {
                host: "pocket-id.home.example.org".into(),
                port: 443,
                tls: true,
            }),
        )]);
        assert!(secure.address("pocket-id.home.example.org").is_some());
        for other in ["home.example.org", "notes.home.example.org"] {
            assert_eq!(secure.address(other), None, "{other}");
        }
        assert_eq!(some.name([11, 0, 0, 0].into()), None);
        assert_eq!(some.name([11, 0, 9, 9].into()), None);
    }
    #[test]
    fn a_star_is_any_public_name() {
        let any = names(&[host("*")]);
        assert!(any.address("example.com").is_some());
        for other in ["router", "nas.local", "smtp.trine.internal", "x.localhost"] {
            assert_eq!(any.address(other), None, "{other}");
        }
    }
    #[test]
    fn addresses_are_used_again_when_they_run_out() {
        let any = names(&[host("*")]);
        let first = any.address("a0.org").unwrap();
        for n in 1..u16::MAX as u32 {
            let address = any.address(&format!("a{n}.org")).unwrap();
            assert_eq!(any.name(address).unwrap(), format!("a{n}.org"));
        }
        assert_eq!(any.name(first).unwrap(), "a65534.org");
        assert_ne!(any.address("a0.org"), Some(first));
    }
    #[test]
    fn dns_answers() {
        let some = names(&[host("example.com")]);
        let reply = some.answer(&ask("Example.COM", 1)).unwrap();
        assert_eq!((reply[3] & 15, reply[7]), (0, 1));
        assert_eq!(reply[reply.len() - 4..], [11, 0, 0, 1]);
        // No IPv6 address, but the name exists.
        let reply = some.answer(&ask("example.com", 28)).unwrap();
        assert_eq!((reply[3] & 15, reply[7]), (0, 0));
        let reply = some.answer(&ask("example.org", 1)).unwrap();
        assert_eq!((reply[3] & 15, reply[7]), (3, 0));
        let whole = ask("example.com", 1);
        for cut in 0..whole.len() {
            assert_eq!(some.answer(&whole[..cut]), None);
        }
        let mut looped = whole.clone();
        looped[12] = 0xc0;
        assert_eq!(some.answer(&looped), None);
    }
}

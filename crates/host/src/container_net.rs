//! The way out of a container app. Names it may reach get an address on loopback, and connections
//! to that address go to the proxy on the host, by name. The same idea as the guest, without a VM.
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    os::unix::fs::PermissionsExt,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use trine_core::{
    host::Result,
    paths::Paths,
    relay,
    vm::{CONTROL_SOCKET, Dial, Dialled, Reach, WEB_SOCKET, shared_socket},
};

const RANGE: [u8; 2] = [11, 0];
const SUFFIX: &str = ".trine.internal";

#[derive(Default)]
struct Given {
    by_name: HashMap<String, u16>,
    names: Vec<String>,
    next: usize,
}
struct Names {
    services: Vec<String>,
    reach: Vec<Reach>,
    given: Mutex<Given>,
    listening: Mutex<HashMap<(Ipv4Addr, u16), ()>>,
    dial: Option<PathBuf>,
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
            Reach::App { .. } => false,
        })
    }
    fn ports_for(&self, name: &str) -> Vec<u16> {
        if let Some(service) = name.strip_suffix(SUFFIX) {
            return self
                .reach
                .iter()
                .filter_map(|r| match r {
                    Reach::App { service: s, port } if s == service => Some(*port),
                    _ => None,
                })
                .collect();
        }
        self.reach
            .iter()
            .filter_map(|r| match r {
                Reach::Host { host, port } if host == "*" || host == name => Some(*port),
                _ => None,
            })
            .collect()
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
    fn answer(&self, question: &[u8]) -> Option<Vec<u8>> {
        const A: u16 = 1;
        const NO_SUCH_NAME: u8 = 3;
        let number = |at: usize| {
            Some(u16::from_be_bytes([
                *question.get(at)?,
                *question.get(at + 1)?,
            ]))
        };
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
            reply.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
            reply.extend(address.octets());
        }
        Some(reply)
    }
    fn listen_out(&self, address: Ipv4Addr, port: u16) -> io::Result<()> {
        let mut listening = self.listening.lock().unwrap();
        if listening.contains_key(&(address, port)) {
            return Ok(());
        }
        let listener = TcpListener::bind((address, port))?;
        listening.insert((address, port), ());
        drop(listening);
        let names = NamesHandle {
            dial: self.dial.clone(),
        };
        thread::spawn(move || {
            for app in listener.incoming().flatten() {
                let names = names.clone();
                let _ = thread::Builder::new().spawn(move || {
                    let _ = forward_out(&names, app);
                });
            }
        });
        Ok(())
    }
}
#[derive(Clone)]
struct NamesHandle {
    dial: Option<PathBuf>,
}
fn question_name(question: &[u8]) -> Option<String> {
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
    Some(name)
}
fn line(stream: impl Read) -> io::Result<String> {
    let mut line = String::new();
    BufReader::with_capacity(1, stream.take(4096)).read_line(&mut line)?;
    Ok(line)
}
fn forward_out(names: &NamesHandle, app: TcpStream) -> io::Result<()> {
    let SocketAddr::V4(to) = app.local_addr()? else {
        return Ok(());
    };
    // The name is recovered from the address the app connected to.
    let host = host_of(*to.ip()).ok_or_else(|| io::Error::other(format!("{to} has no name")))?;
    let Some(dial) = &names.dial else {
        return Err(io::Error::other("this app may not reach anything"));
    };
    let mut stream = UnixStream::connect(dial)?;
    let asked = Dial {
        host,
        port: to.port(),
    };
    writeln!(stream, "{}", serde_json::to_string(&asked)?)?;
    let answer: Dialled = serde_json::from_str(&line(&stream)?)?;
    if !answer.ok {
        let why = answer.error.unwrap_or_default();
        return Err(io::Error::other(why));
    }
    app.set_nodelay(true)?;
    let _ = relay::run(app, stream, relay::IDLE);
    Ok(())
}
/// Set by the running helper so that a connection can recover the name. One helper per app.
static GIVEN: Mutex<Option<Arc<Names>>> = Mutex::new(None);
fn host_of(address: Ipv4Addr) -> Option<String> {
    GIVEN.lock().unwrap().as_ref()?.name(address)
}

fn bring_loopback() -> Result {
    let _ = Command::new("ip")
        .args(["link", "set", "lo", "up"])
        .status();
    let added = Command::new("ip")
        .args(["addr", "add", "11.0.0.1/16", "dev", "lo"])
        .status();
    if added.map(|s| s.success()).unwrap_or(false) {
        return Ok(());
    }
    // Already there is fine.
    Ok(())
}

fn sockets(paths: &Paths, app: &str) -> PathBuf {
    paths.run.join("apps").join(app)
}

fn forward_tcp(from: UnixListener, port: u16) {
    thread::spawn(move || {
        for incoming in from.incoming().flatten() {
            thread::spawn(move || {
                if let Ok(tcp) = TcpStream::connect(("127.0.0.1", port)) {
                    let _ = relay::run(incoming, tcp, relay::IDLE);
                }
            });
        }
    });
}

/// `trine container-net APP`: runs in the app's network namespace.
pub fn serve(app: &str) -> Result {
    let paths = Paths::default();
    let plan: crate::containers::Plan = serde_json::from_slice(
        &fs::read(paths.run.join("machines").join(app)).map_err(|e| format!("{app}: {e}"))?,
    )
    .map_err(|e| format!("{app}: {e}"))?;
    bring_loopback()?;
    let names = Arc::new(Names {
        services: plan.services.iter().map(|s| s.name.clone()).collect(),
        reach: plan.reach.clone(),
        given: Mutex::default(),
        listening: Mutex::default(),
        dial: plan.dial.clone().map(PathBuf::from),
    });
    *GIVEN.lock().unwrap() = Some(names.clone());
    let dir = sockets(&paths, app);
    fs::create_dir_all(dir.join("web")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _ = fs::set_permissions(dir.join("web"), fs::Permissions::from_mode(0o755));
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755));
    fs::create_dir_all(dir.join("shared")).ok();
    if let Some(port) = plan.web {
        let path = dir.join(WEB_SOCKET);
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o666));
        forward_tcp(listener, port);
    }
    for port in &plan.publish {
        let path = dir.join(shared_socket(*port));
        let _ = fs::remove_file(&path);
        if let Ok(listener) = UnixListener::bind(&path) {
            forward_tcp(listener, *port);
        }
    }
    let dns = UdpSocket::bind("127.0.0.1:53").map_err(|e| format!("the name server: {e}"))?;
    let answering = names.clone();
    thread::spawn(move || {
        let mut question = [0; 1500];
        loop {
            match dns.recv_from(&mut question) {
                Ok((n, from)) => {
                    if let Some(reply) = answering.answer(&question[..n]) {
                        if let Some(name) = question_name(&question[..n])
                            && let Some(address) = answering.address(&name)
                        {
                            for port in answering.ports_for(&name) {
                                let _ = answering.listen_out(address, port);
                            }
                        }
                        let _ = dns.send_to(&reply, from);
                    }
                }
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    });
    // Stay until the container process ends this helper.
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

/// Answers the engine's questions about a container app, as the guest does for a VM.
pub fn control(
    paths: &Paths,
    app: &str,
    vitals: impl Fn() -> trine_core::vm::Vitals + Send + 'static,
) {
    let app = app.to_string();
    let path = sockets(paths, &app).join(CONTROL_SOCKET);
    let _ = fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else {
        return;
    };
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut asked = String::new();
            if BufReader::new(&stream).read_line(&mut asked).is_err() {
                continue;
            }
            let reply = match serde_json::from_str::<trine_core::vm::Ask>(&asked) {
                Ok(trine_core::vm::Ask::Status { .. }) => {
                    serde_json::to_string(&vitals()).unwrap_or_else(|_| "{}".into())
                }
                Ok(trine_core::vm::Ask::Stop) => {
                    let stop = trine_core::paths::Paths::default()
                        .run
                        .join("apps")
                        .join(&app)
                        .join("stop");
                    let _ = std::os::unix::net::UnixStream::connect(stop);
                    "{\"ok\":true}".into()
                }
                Err(_) => continue,
            };
            let _ = writeln!(stream, "{reply}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(reach: &[Reach]) -> Names {
        Names {
            services: vec!["db".into()],
            reach: reach.to_vec(),
            given: Mutex::default(),
            listening: Mutex::default(),
            dial: None,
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
        let some = names(&[
            host("example.com"),
            Reach::App {
                service: "smtp".into(),
                port: 587,
            },
        ]);
        let first = some.address("example.com").unwrap();
        assert_eq!(some.address("example.com"), Some(first));
        assert_eq!(some.name(first).unwrap(), "example.com");
        assert_eq!(some.address("db"), Some(Ipv4Addr::LOCALHOST));
        for other in ["www.example.com", "smtp", "imap.trine.internal", "com", ""] {
            assert_eq!(some.address(other), None, "{other}");
        }
        assert_eq!(some.ports_for("example.com"), [443]);
        assert_eq!(some.ports_for("smtp.trine.internal"), [587]);
    }
    #[test]
    fn dns_answers() {
        let some = names(&[host("example.com")]);
        let reply = some.answer(&ask("Example.COM", 1)).unwrap();
        assert_eq!((reply[3] & 15, reply[7]), (0, 1));
        assert_eq!(reply[reply.len() - 4..], [11, 0, 0, 1]);
        let reply = some.answer(&ask("example.org", 1)).unwrap();
        assert_eq!((reply[3] & 15, reply[7]), (3, 0));
    }
}

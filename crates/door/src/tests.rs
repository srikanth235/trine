//! The engine, the door, a relay and a device, all on this computer.
use super::{ALPN, Key, Link, Welcome, builder};
use iroh_relay::server::{ClientRateLimit, RelayConfig, Server, ServerConfig};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, OnceLock},
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::Runtime,
};
use trine_core::{
    api::{Action, Actor, Code, Envelope, Failure, Reply, Request},
    config::Config,
    paths::Paths,
};
use trine_engine::simulated::Simulated;

#[test]
fn only_an_explicitly_excluded_loopback_relay_skips_the_proxy() {
    let excluded = |url: &str, list| super::local_exception(&url.parse().unwrap(), list);
    assert!(excluded("http://127.0.0.1:7477", "localhost, 127.0.0.1"));
    assert!(excluded("http://localhost:7477", "LOCALHOST"));
    assert!(excluded("http://[::1]:7477", "::1"));
    assert!(excluded("http://[::1]:7477", "[::1]"));
    assert!(!excluded("http://127.0.0.1:7477", "127.0.0.10"));
    assert!(!excluded("https://example.org", "example.org"));
    assert!(!excluded("https://localhost.example.org", "localhost"));
}

/// Nothing of this leaves the computer.
fn relay() -> &'static str {
    static RELAY: OnceLock<(Runtime, Server, String)> = OnceLock::new();
    let (_, _, url) = RELAY.get_or_init(|| {
        for name in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
            // SAFETY: every test gets here before it does anything else, and only one at a time.
            unsafe { std::env::remove_var(name) };
        }
        let runtime = Runtime::new().unwrap();
        let (server, url) = runtime.block_on(start_relay(None));
        (runtime, server, url)
    });
    url
}
async fn start_relay(bytes_a_second: Option<u32>) -> (Server, String) {
    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    let limit = bytes_a_second.map(|n| ClientRateLimit::new(n.try_into().unwrap()));
    relay.limits.client_rx = limit;
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    let server = Server::spawn(config).await.unwrap();
    let url = format!("http://{}", server.http_addr().unwrap());
    (server, url)
}
struct Home {
    paths: Paths,
    owner: String,
    web: SocketAddr,
}
impl Home {
    fn new(name: &str) -> Self {
        let relay = relay().to_owned();
        let dir = std::env::temp_dir().join(format!("trine-door-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::inside(&dir);
        let access = trine_engine::prepare_dev(&paths).unwrap();
        // It gives back what it gets, in capitals.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let web = listener.local_addr().unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                thread::spawn(move || {
                    let mut buffer = [0; 1024];
                    while let Ok(n @ 1..) = stream.read(&mut buffer) {
                        let _ = stream.write_all(&buffer[..n].to_ascii_uppercase());
                    }
                });
            }
        });
        let config = Config {
            listen: web,
            relay: Some(relay),
            phone_page: "https://phone.example/".into(),
            ..Config::default()
        };
        let host = Box::new(Simulated::with_pace(&paths, 0.0));
        let (p, c) = (paths.clone(), config.clone());
        thread::spawn(move || trine_engine::run(&p, &c, host, true).unwrap());
        let (p, c) = (paths.clone(), config);
        thread::spawn(move || super::run(&p, &c).unwrap());
        let mut home = Self {
            paths,
            owner: String::new(),
            web,
        };
        let password = access.password;
        until(|| home.paths.engine().exists());
        let Reply::Token { token } = home.ask(Request::SignIn { password }) else {
            panic!("not signed in");
        };
        home.owner = token;
        home
    }
    fn ask(&self, request: Request) -> Reply {
        let envelope = Envelope {
            token: self.owner.clone(),
            agent: None,
            request,
        };
        let mut stream = UnixStream::connect(self.paths.engine()).unwrap();
        writeln!(stream, "{}", serde_json::to_string(&envelope).unwrap()).unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn does(&self, action: Action) -> Option<String> {
        let request = Request::Propose {
            action,
            reason: "A test".into(),
            secrets: BTreeMap::new(),
        };
        match self.ask(request) {
            Reply::Change(change) => change.told.map(|told| told.text),
            // Until the door has said where it is.
            _ => None,
        }
    }
    fn pair(&self, name: &str, cloud: bool) -> Key {
        let mut told = None;
        until(|| {
            told = self.does(Action::Pair {
                name: Some(name.into()),
                cloud,
                phone: false,
                person: None,
            });
            told.is_some()
        });
        let key: Key = told.as_ref().unwrap().parse().ok().unwrap();
        assert_eq!((key.is_code(), key.to_string()), (!cloud, told.unwrap()));
        key
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let dir = self.paths.state.parent().map(PathBuf::from);
        let _ = std::fs::remove_dir_all(dir.unwrap());
    }
}
fn until(mut done: impl FnMut() -> bool) {
    let began = Instant::now();
    while !done() {
        assert!(began.elapsed() < Duration::from_secs(20), "not in time");
        thread::sleep(Duration::from_millis(20));
    }
}
fn ask(link: &Link, request: Request) -> Reply {
    let line = link.ask("claude".into(), request).unwrap();
    serde_json::from_str(&line).unwrap()
}
fn who(link: &Link) -> Actor {
    match ask(link, Request::Status) {
        Reply::Status(status) => status.you,
        other => panic!("{other:?}"),
    }
}
fn agent(name: &str) -> Actor {
    Actor::Agent { name: name.into() }
}
/// What a browser on this computer gets through that port.
fn browse(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    stream.write_all(b"hello").ok()?;
    let mut answer = [0; 5];
    stream.read_exact(&mut answer).ok()?;
    Some(String::from_utf8_lossy(&answer).into())
}
/// Lets browsers through at a port that nobody else has.
fn let_browsers_in(link: Link) -> (u16, std::sync::mpsc::Receiver<Failure>) {
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let (end, ended) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _ = end.send(link.serve_web(port, |_| {}).unwrap_err());
    });
    until(|| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok());
    (port, ended)
}

#[test]
fn a_device_comes_with_a_code_and_stays_until_it_is_shut_out() {
    let home = Home::new("device");
    let code = home.pair("laptop", false);
    let (key, welcome) = Link::join(&code, None).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((key.is_code(), welcome.name.as_str()), (false, "laptop"));
    assert!(!welcome.chat);
    let used = Link::join(&code, None).err().unwrap();
    assert_eq!(used.code, Code::SignIn, "{}", used.message);

    let link = Link::new(key.clone()).unwrap();
    assert_eq!(link.welcome().unwrap().port, Some(home.web.port()));
    assert_eq!(who(&link), agent("claude@laptop"));
    // Several programs with one key, at the same time.
    let other = Link::new(key.to_string().parse().ok().unwrap()).unwrap();
    assert_eq!(who(&other), who(&link));
    // The door has rights that a device hasn't.
    let id = String::from("elsewhere");
    let door = Request::Door { id, since: 0 };
    assert!(matches!(ask(&link, door), Reply::Error(e) if e.code == Code::Invalid));

    let (port, ended) = let_browsers_in(other);
    assert_eq!(browse(port).unwrap(), "HELLO");
    let mut held = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    held.write_all(b"a").unwrap();
    held.read_exact(&mut [0]).unwrap();
    // With nobody left to let in, the door would close, and tell nothing.
    home.pair("phone", true);
    // It asks all the time meanwhile, so one of its requests is still unanswered in that moment.
    let link = Arc::new(link);
    let asks = link.clone();
    let asks = thread::spawn(move || {
        let mut since = 0;
        loop {
            let line = asks.ask("claude".into(), Request::News { since })?;
            match serde_json::from_str(&line).unwrap() {
                Reply::News { since: now } => since = now,
                Reply::Error(failure) => return Err::<(), _>(failure),
                other => panic!("{other:?}"),
            }
        }
    });
    thread::sleep(Duration::from_millis(300));
    let name = String::from("laptop");
    home.does(Action::ShutOut { name });
    let refused = asks.join().unwrap().unwrap_err();
    assert_eq!(refused.code, Code::SignIn, "{}", refused.message);
    // What is open ends too.
    held.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let end = held.read(&mut [0]);
    let ended_well = |e: &std::io::Error| e.kind() == std::io::ErrorKind::ConnectionReset;
    assert!(end.as_ref().map_or_else(ended_well, |n| *n == 0), "{end:?}");
    let refused = link.ask("claude".into(), Request::Status).unwrap_err();
    assert_eq!(refused.code, Code::SignIn);
    assert_eq!(browse(port), None);
    let why = ended.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(why.code, Code::SignIn);
}
#[test]
fn the_last_device_shut_out_is_told_so_at_once() {
    let home = Home::new("last");
    let link = Link::new(home.pair("phone", true)).unwrap();
    assert_eq!(who(&link), agent("claude@phone"));
    let name = String::from("phone");
    home.does(Action::ShutOut { name });
    until(|| link.is_closed());
    let began = Instant::now();
    let refused = link.ask("claude".into(), Request::Status).unwrap_err();
    assert_eq!(refused.code, Code::SignIn, "{}", refused.message);
    assert!(began.elapsed() < Duration::from_secs(5));
}
#[test]
fn a_cloud_key_is_for_requests_only() {
    let home = Home::new("cloud");
    let link = Link::new(home.pair("phone", true)).unwrap();
    assert_eq!(who(&link), agent("claude@phone"));
    assert_eq!(link.welcome().unwrap().port, None);
    let (port, _ended) = let_browsers_in(link);
    assert_eq!(browse(port), None);
    assert!(browse(home.web.port()).is_some());
}
#[test]
fn a_chat_goes_by_its_apps_name_and_opens_no_pages() {
    let home = Home::new("chat");
    let mut told = None;
    until(|| {
        told = home.does(Action::Pair {
            name: None,
            cloud: false,
            phone: false,
            person: None,
        });
        told.is_some()
    });
    let message = told.unwrap();
    let code = message.split(" join ").nth(1).unwrap();
    let code: Key = code.split(' ').next().unwrap().parse().ok().unwrap();
    let (key, welcome) = Link::join(&code, Some("claude")).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((welcome.name.as_str(), welcome.chat), ("claude", true));
    assert!(key.leads_where(&code) && !key.is_code());
    let link = Link::new(key).unwrap();
    assert_eq!(who(&link), agent("chat@claude"));
    let welcome = link.welcome().unwrap();
    assert_eq!((welcome.port, welcome.chat), (None, true));
    let (port, _ended) = let_browsers_in(link);
    assert_eq!(browse(port), None);
}
fn joins_as_person(code: &Key) -> (Key, Welcome) {
    // Any point will do, as nothing is signed here.
    let passkey = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE".to_owned() + &"A".repeat(86);
    Link::join_as_person(code, passkey).unwrap_or_else(|e| panic!("{e:?}"))
}
#[test]
fn an_owners_phone_browses_and_lets_no_agent_ask() {
    let home = Home::new("phone");
    let mut code = None;
    until(|| {
        code = home.does(Action::Pair {
            name: Some("pixel".into()),
            cloud: false,
            phone: true,
            person: None,
        });
        code.is_some()
    });
    let code = code.unwrap().parse().ok().unwrap();
    let refused = Link::join(&code, None).map(drop).unwrap_err();
    assert_eq!(refused.code, Code::Invalid, "{}", refused.message);
    let (key, _) = joins_as_person(&code);
    let link = Link::new(key).unwrap();
    assert_eq!(link.welcome().unwrap().port, Some(home.web.port()));
    assert!(matches!(ask(&link, Request::Status), Reply::Error(e) if e.code == Code::SignIn));
    let (port, _ended) = let_browsers_in(link);
    assert_eq!(browse(port).unwrap(), "HELLO");
}
/// What the page for phones does with a code that someone typed.
async fn look(relay: &str, code: &str, made: i64) -> Option<String> {
    let relay = relay.parse().unwrap();
    let meeting = trine_core::code::meeting(code, made);
    let end = super::unlisted(Some(&relay)).bind().await.unwrap();
    let room = iroh::SecretKey::from_bytes(&meeting.room).public();
    let at = iroh::EndpointAddr::new(room).with_relay_url(relay);
    let found = async {
        let connection = end.connect(at, ALPN).await.ok()?;
        let mut told = connection.accept_uni().await.ok()?;
        let place = told.read_to_end(1024).await.ok()?;
        Some(meeting.secret + &String::from_utf8(place).unwrap())
    };
    found.await
}
#[test]
fn a_typed_code_leads_to_the_box_until_it_is_used() {
    let home = Home::new("typed");
    let mut told = None;
    until(|| {
        let request = Request::Propose {
            action: Action::Pair {
                name: Some("pixel".into()),
                cloud: false,
                phone: true,
                person: None,
            },
            reason: "A test".into(),
            secrets: BTreeMap::new(),
        };
        if let Reply::Change(change) = home.ask(request) {
            told = change.told;
        }
        told.is_some()
    });
    let made = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let told = told.unwrap();
    let code = trine_core::code::read(&told.steps[0].copy).unwrap();
    let runtime = Runtime::new().unwrap();
    let find = |code: &str| {
        // The ten minutes may have turned in between.
        let [now, before] =
            [0, -trine_core::code::SECONDS].map(|off| look(relay(), code, made + off));
        runtime.block_on(async {
            tokio::select! {
                Some(found) = now => Some(found),
                Some(found) = before => Some(found),
                () = tokio::time::sleep(Duration::from_secs(3)) => None,
            }
        })
    };
    // It comes to the same as the picture.
    assert_eq!(find(&code), Some(told.text.clone()));
    let other = if code.starts_with('B') { "C" } else { "B" };
    assert_eq!(find(&(other.to_owned() + &code[1..])), None);

    joins_as_person(&told.text.parse().ok().unwrap());
    assert_eq!(find(&code), None, "A used code still leads somewhere");
}
#[test]
fn a_connection_that_broke_is_made_again() {
    let home = Home::new("again");
    let link = Link::new(home.pair("phone", true)).unwrap();
    assert_eq!(who(&link), agent("claude@phone"));
    link.breaks();
    assert_eq!(who(&link), agent("claude@phone"));
    link.sleeps();
    assert_eq!(who(&link), agent("claude@phone"));
}
#[test]
fn a_key_is_read_only_whole() {
    let id = "ab".repeat(32);
    let _ = relay();
    for wrong in [
        "",
        "abc",
        &id,
        &format!("se cret{id}"),
        &format!("{id}@http://x"),
    ] {
        assert!(wrong.parse::<Key>().is_err(), "{wrong}");
    }
}
/// The public relays pass on about 50 KB a second.
#[test]
fn a_question_gets_through_a_slow_relay_that_a_page_loads_over() {
    relay();
    Runtime::new().unwrap().block_on(async {
        let (_server, url) = start_relay(Some(50_000)).await;
        let url = url.parse().unwrap();
        let end = async |alpns| {
            let builder = builder(Some(&url), 8).clear_ip_transports().alpns(alpns);
            let end = builder.bind().await.unwrap();
            end.online().await;
            end
        };
        let door = end(vec![ALPN.to_vec()]).await;
        let (browser, agent) = (end(vec![]).await, end(vec![]).await);
        let at = door.addr();
        // It sends as many KB as it is asked for.
        tokio::spawn(async move {
            while let Some(incoming) = door.accept().await {
                let device = incoming.await.unwrap();
                tokio::spawn(async move {
                    while let Ok((mut send, mut recv)) = device.accept_bi().await {
                        let size = recv.read_u16().await.unwrap();
                        let _ = send.write_all(&vec![0; usize::from(size) * 1000]).await;
                    }
                });
            }
        });
        let get = async |device: &iroh::endpoint::Connection, size| {
            let (mut send, recv) = device.open_bi().await.unwrap();
            send.write_u16(size).await.unwrap();
            recv
        };
        let page = browser.connect(at.clone(), ALPN).await.unwrap();
        let mut page = get(&page, 5000).await;
        tokio::spawn(async move { tokio::io::copy(&mut page, &mut tokio::io::sink()).await });
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let asked = Instant::now();
            let device = agent.connect(at.clone(), ALPN).await.unwrap();
            let answer = get(&device, 1).await.read_to_end(1000).await;
            assert_eq!(answer.unwrap().len(), 1000);
            let waited = asked.elapsed();
            assert!(waited < Duration::from_secs(4), "{waited:?}");
        }
    });
}

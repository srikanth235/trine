//! The real web server, with a stand-in engine, app and Pocket ID.
use super::*;
use crate::gate::tests::{header, read};
use serde_json::Value;
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UnixListener},
    task::JoinSet,
    time::timeout,
};
use trine_core::{config::Config, paths::Paths};

const AT: &str = "https://window.example";
type Rules = Arc<Mutex<Value>>;

struct Home {
    port: u16,
    rules: Rules,
    _dir: tempfile::TempDir,
    _tasks: JoinSet<()>,
}
/// Vouches for whoever has the phone, once for each token.
async fn engine(listener: UnixListener, rules: Rules) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        let ask: Envelope = serde_json::from_str(&line).unwrap();
        let reply = match ask.request {
            Ask::Vouch => Reply::Token {
                token: format!("for {}", ask.token),
            },
            _ => Reply::Report {
                data: rules.lock().unwrap().clone(),
            },
        };
        let line = serde_json::to_string(&reply).unwrap() + "\n";
        stream.get_mut().write_all(line.as_bytes()).await.unwrap();
    }
}
async fn app(listener: UnixListener, port: u16) {
    let mut open = JoinSet::new();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        open.spawn(async move {
            let mut stream = BufReader::new(stream);
            let (head, body) = read(&mut stream).await;
            let path = head.split(' ').nth(1).unwrap();
            let own = format!("http://notes.localhost:{port}");
            let people = format!("http://pocket-id.localhost:{port}");
            let say = match path {
                "/" => format!(
                    "200 OK\r\nContent-Type: text/html\r\nX-Frame-Options: DENY\r\n\
                     Set-Cookie: id=7; HttpOnly\r\nSet-Cookie: theme=dark\r\n\
                     Content-Security-Policy: script-src 'nonce-abc'; frame-ancestors 'none'; connect-src {own}\r\n\r\n\
                     <!doctype html><head><title>Notes</title><a href=\"{own}/a\">"
                ),
                "/login" => format!(
                    "302 Found\r\nLocation: {people}/authorize?client_id=notes&redirect_uri={own}/back\r\n\r\n"
                ),
                "/moved" => format!("302 Found\r\nLocation: {own}/here\r\n\r\n"),
                "/socket" => {
                    "101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\nhello".into()
                }
                _ => format!("200 OK\r\n\r\nthe app got {head}{body}"),
            };
            let say = format!("HTTP/1.1 {say}");
            stream.get_mut().write_all(say.as_bytes()).await.unwrap();
            if path == "/socket" || path == "/events" {
                let _ = stream.read(&mut [0]).await;
            }
        });
    }
}
/// Knows who comes by the token, and lets nobody but Alex into the notes.
async fn pocket_id(listener: UnixListener) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let (head, body) = read(&mut stream).await;
        let say = if head.starts_with("POST /api/one-time-access-token ") {
            let who = if body.contains("for alex") {
                "alex"
            } else {
                "sam"
            };
            format!("204 No Content\r\nSet-Cookie: session={who}; Path=/; HttpOnly\r\n\r\n")
        } else if head.contains("session=alex") {
            let back = head.split("redirect_uri=").nth(1).unwrap();
            let back = back.split(' ').next().unwrap();
            let back = back.replace("%3A", ":").replace("%2F", "/");
            format!("302 Found\r\nLocation: {back}?code=1\r\n\r\n")
        } else {
            "200 OK\r\n\r\nYou can't open this, or you aren't signed in.".into()
        };
        let say = format!("HTTP/1.1 {say}");
        stream.get_mut().write_all(say.as_bytes()).await.unwrap();
    }
}
fn hash(token: &str) -> String {
    let digest = Sha256::digest(token);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
async fn home() -> Home {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let paths = Paths::inside(dir.path());
    std::fs::create_dir_all(paths.web()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let url = format!("http://localhost:{}", at.port());
    let running = json!({"running": true, "born": 1});
    let gate = json!({"issuer": "", "back": "", "people": []});
    let may = |person: &str| json!({"person": person, "apps": ["notes", "stopped"]});
    let mut rules = json!({
        "url": url, "rules": {}, "https": {}, "hosts": [],
        "gateways": {
            "notes": running, "other": running, "stopped": running, "pocket-id": running
        },
        "phones": {
            hash("alex"): may("1"), hash("sam"): may("2"),
            hash("new"): {"person": null, "apps": ["other"]},
        },
    });
    rules["gateways"]["notes"]["gate"] = gate;
    let rules = Arc::new(Mutex::new(rules));
    let mut tasks = JoinSet::new();
    let bind = |path| UnixListener::bind(path).unwrap();
    tasks.spawn(engine(bind(paths.engine()), rules.clone()));
    tasks.spawn(app(bind(paths.web().join("notes.sock")), at.port()));
    tasks.spawn(pocket_id(bind(paths.web().join("pocket-id.sock"))));
    let config = Config {
        listen: at,
        url,
        ..Config::default()
    };
    let server = crate::server(&paths, &config, dir.path());
    tasks.spawn(async move { crate::serve(listener, server).await.unwrap() });
    Home {
        port: at.port(),
        rules,
        _dir: dir,
        _tasks: tasks,
    }
}
impl Home {
    async fn open(&self, phone: &str, app: &str, ask: &str, body: &str) -> BufReader<TcpStream> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        let (line, more) = ask.split_once('\n').unwrap_or((ask, ""));
        let more = more.replace('\n', "\r\n");
        let ask = format!(
            "{line}\r\nHost: {app}.localhost:{}\r\nTrine-Phone: {phone}\r\nTrine-Window: {AT}\r\n\
             Content-Length: {}\r\n{more}\r\n{body}",
            self.port,
            body.len()
        );
        stream.write_all(ask.as_bytes()).await.unwrap();
        BufReader::new(stream)
    }
    async fn ask(&self, phone: &str, app: &str, ask: &str, body: &str) -> String {
        let mut stream = self.open(phone, app, ask, body).await;
        let mut answer = String::new();
        let read = stream.read_to_string(&mut answer);
        let read = timeout(Duration::from_secs(5), read).await;
        read.unwrap().unwrap();
        answer
    }
    async fn get(&self, phone: &str, app: &str, path: &str) -> String {
        self.ask(phone, app, &format!("GET {path} HTTP/1.0\n"), "")
            .await
    }
    async fn page(&self, phone: &str, path: &str) -> String {
        let ask = format!("GET {path} HTTP/1.0\nSec-Fetch-Mode: navigate\n");
        self.ask(phone, "notes", &ask, "").await
    }
}

#[tokio::test]
async fn an_app_sees_its_own_address_and_the_window_sees_its_own() {
    let home = home().await;
    let page = home.page("alex", "/").await;
    // Nothing is in pieces, so the phone needn't put it together.
    assert!(!page.contains("transfer-encoding"), "{page}");
    assert!(
        page.contains("<a href=\"https://window.example/a\">"),
        "{page}"
    );
    assert!(
        page.contains("<head><script src=\"/_trine/page.js\""),
        "{page}"
    );
    assert!(
        page.contains("connect-src https://window.example"),
        "{page}"
    );
    // It lets itself be shown there, with the window's script.
    let low = page.to_ascii_lowercase();
    assert!(!low.contains("x-frame-options") && !low.contains("frame-ancestors"));
    assert!(page.contains(" nonce=\"abc\"></script>"), "{page}");
    let moved = home.page("alex", "/moved").await;
    assert_eq!(header(&moved, "location"), "https://window.example/here");

    let own = format!("http://notes.localhost:{}", home.port);
    let ask = "POST /save?to=https%3A%2F%2Fwindow.example%2Fa HTTP/1.0\n\
               Content-Type: application/json\nReferer: https://window.example/a\n";
    let body = r#"{"at":"https://window.example/a","by":"https://window.example/_trine/sign-in"}"#;
    let got = home.ask("alex", "notes", ask, body).await;
    let people = format!("http://pocket-id.localhost:{}", home.port);
    let at = own.replace(':', "%3A").replace('/', "%2F");
    for said in [
        format!("POST /save?to={at}%2Fa HTTP/1.1"),
        format!("{{\"at\":\"{own}/a\",\"by\":\"{people}\"}}"),
    ] {
        assert!(got.contains(&said), "{said} isn't in {got}");
    }
    assert_eq!(header(&got, "origin"), own);
    assert_eq!(header(&got, "referer"), format!("{own}/a"));
    assert_eq!(format!("http://{}", header(&got, "host")), own);
    assert!(!got.to_ascii_lowercase().contains("trine-"), "{got}");
}
#[tokio::test]
async fn cookies_stay_here_for_each_phone_and_app() {
    let home = home().await;
    let page = home.page("alex", "/").await;
    let low = page.to_ascii_lowercase();
    assert!(
        !low.contains("set-cookie") && !page.contains("id=7"),
        "{page}"
    );
    // Its script reads the one that isn't hidden.
    let shown = utf8_percent_encode(r#"{"theme":"dark"}"#, NON_ALPHANUMERIC).to_string();
    assert_eq!(header(&page, "trine-cookies"), shown);
    let set = "POST /_trine/cookie HTTP/1.0\n";
    home.ask("alex", "notes", set, "seen=yes; path=/").await;
    home.ask("alex", "notes", set, "id=8").await;

    let got = home.get("alex", "notes", "/a").await;
    assert_eq!(header(&got, "cookie"), "id=7; seen=yes; theme=dark");
    let got = home
        .ask("alex", "notes", "GET /a HTTP/1.0\nCookie: id=9\n", "")
        .await;
    assert!(!got.contains("id=9"), "{got}");
    let other = home.get("sam", "notes", "/a").await;
    assert!(!other.contains("id=7"), "{other}");
    let addresses = [&got, &other].map(|got| header(got, "x-forwarded-for"));
    assert_ne!(addresses[0], addresses[1]);
    let theirs = |address: &String| {
        let address: Ipv4Addr = address.parse().unwrap();
        address.octets()[0] == 100 && address.octets()[1] & 0xc0 == 64
    };
    assert!(addresses.iter().all(theirs), "{addresses:?}");
}
#[tokio::test]
async fn whoever_has_the_phone_gets_into_the_app_without_signing_in() {
    let home = home().await;
    for _ in 0..2 {
        let back = home.page("alex", "/login").await;
        assert!(back.starts_with("HTTP/1.0 303"), "{back}");
        assert_eq!(header(&back, "location"), "/back?code=1");
    }
    // A page can go there by itself.
    let asked = format!(
        "/_trine/sign-in/authorize?client_id=notes&redirect_uri={}",
        "https%3A%2F%2Fwindow.example%2Fback"
    );
    let back = home.page("alex", &asked).await;
    assert_eq!(header(&back, "location"), "/back?code=1");
    let out = home.page("alex", "/_trine/sign-in/logout").await;
    assert_eq!(header(&out, "location"), "/");
    // Pocket ID has the last word.
    let no = home.page("sam", "/login").await;
    assert_eq!(header(&no, "trine-instead"), "refused");
}
#[tokio::test]
async fn a_phone_opens_what_its_person_may_open_and_nothing_else() {
    let home = home().await;
    for (phone, app, what) in [
        ("alex", "stopped", "stopped"),
        ("alex", "gone", "stopped"),
        ("alex", "other", "refused"),
        ("alex", "pocket-id", "refused"),
        ("someone", "notes", "refused"),
        // It is somebody's whom Pocket ID doesn't have yet.
        ("new", "notes", "nobody"),
    ] {
        let got = home.get(phone, app, "/a").await;
        assert_eq!(header(&got, "trine-instead"), what, "{phone} at {app}");
        assert!(!got.contains("the app got"), "{got}");
    }
    // Who comes with a browser still has to say who they are.
    let mut stream = TcpStream::connect(("127.0.0.1", home.port)).await.unwrap();
    let ask = format!(
        "GET / HTTP/1.0\r\nHost: notes.localhost:{}\r\n\r\n",
        home.port
    );
    stream.write_all(ask.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.0 401"), "{answer}");
}
#[tokio::test]
async fn all_that_a_phone_has_open_ends_when_it_may_not_be_there_any_more() {
    let home = home().await;
    home.page("alex", "/").await;
    let ask = "GET /socket HTTP/1.1\nConnection: Upgrade\nUpgrade: websocket\n";
    let mut socket = home.open("alex", "notes", ask, "").await;
    let mut events = home
        .open("alex", "notes", "GET /events HTTP/1.0\n", "")
        .await;
    let mut said = String::new();
    while !said.ends_with("\r\n\r\n") {
        socket.read_line(&mut said).await.unwrap();
    }
    assert!(said.starts_with("HTTP/1.1 101"), "{said}");
    let mut hello = [0; 5];
    socket.read_exact(&mut hello).await.unwrap();
    assert_eq!(&hello, b"hello");

    let phones = std::mem::replace(&mut home.rules.lock().unwrap()["phones"], json!({}));
    let rest = async {
        let _ = socket.read_to_end(&mut vec![]).await;
        let _ = events.read_to_end(&mut vec![]).await;
    };
    timeout(Duration::from_secs(5), rest).await.unwrap();
    let got = home.get("alex", "notes", "/a").await;
    assert_eq!(header(&got, "trine-instead"), "refused");
    // Whoever has it next finds nothing of theirs.
    home.rules.lock().unwrap()["phones"] = phones;
    let got = home.get("alex", "notes", "/a").await;
    assert!(
        got.contains("the app got") && !got.contains("id=7"),
        "{got}"
    );
}

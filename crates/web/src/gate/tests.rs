//! The real web server, with a stand-in engine, app and Pocket ID.
use super::*;
use serde_json::json;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UnixListener, UnixStream},
    task::JoinSet,
};
use trine_core::{api::Reply, config::Config, paths::Paths};

type Rules = Arc<Mutex<Value>>;

struct Home {
    at: SocketAddr,
    rules: Rules,
    dir: tempfile::TempDir,
    _tasks: JoinSet<()>,
}
async fn engine(listener: UnixListener, rules: Rules) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        stream.read_line(&mut String::new()).await.unwrap();
        let data =
            json!({"rules":{},"https":{},"hosts":[],"gateways":rules.lock().unwrap().clone()});
        let reply = serde_json::to_string(&Reply::Report { data }).unwrap() + "\n";
        stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
    }
}
/// The head of a request, and its body.
pub(crate) async fn read(stream: &mut BufReader<UnixStream>) -> (String, String) {
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if stream.read_line(&mut head).await.unwrap() == 0 {
            break;
        }
    }
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.parse().unwrap())
    });
    let mut body = vec![0; length.unwrap_or(0)];
    stream.read_exact(&mut body).await.unwrap();
    (head, String::from_utf8(body).unwrap())
}
/// Shows the cookies that it gets, and keeps `/socket` and `/events` open.
async fn app(listener: UnixListener) {
    let mut open = JoinSet::new();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        open.spawn(async move {
            let mut stream = BufReader::new(stream);
            let (head, _) = read(&mut stream).await;
            let mut say = String::from("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            if head.starts_with("GET /socket") {
                say = "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\nhello".into();
            } else {
                say += &format!("the app got {head}");
            }
            stream.get_mut().write_all(say.as_bytes()).await.unwrap();
            if head.starts_with("GET /socket") || head.starts_with("GET /events") {
                let _ = stream.read(&mut [0]).await;
            }
        });
    }
}
/// Takes any code. What it says about it is in the code itself: `sub~aud~nonce`.
async fn pocket_id(listener: UnixListener) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let (head, body) = read(&mut stream).await;
        assert!(head.starts_with("POST /api/oidc/token "), "{head}");
        let say = |name| given(&body, name).unwrap_or_default();
        assert_eq!(say("code_verifier").len(), 43, "{body}");
        let code = say("code");
        let parts: Vec<_> = code.split('~').collect();
        let answer = match parts.as_slice() {
            [sub, aud, nonce] => {
                let claims = json!({"sub": sub, "aud": [aud], "nonce": nonce});
                let part = BASE64URL_NOPAD.encode(claims.to_string().as_bytes());
                let token = json!({ "id_token": format!("e30.{part}.sig") }).to_string();
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{token}",
                    token.len()
                )
            }
            _ => "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n".into(),
        };
        stream.get_mut().write_all(answer.as_bytes()).await.unwrap();
    }
}
fn gate(port: u16, app: &str, people: Option<&[&str]>) -> Value {
    json!({"running": true, "born": 1, "gate": {
        "issuer": format!("http://pocket-id.localhost:{port}"),
        "back": format!("http://{app}.localhost:{port}/_trine/in"),
        "people": people}})
}
async fn home() -> Home {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let paths = Paths::inside(dir.path());
    std::fs::create_dir_all(paths.web()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let port = at.port();
    let rules = Arc::new(Mutex::new(json!({
        "watch": gate(port, "watch", None), "code": gate(port, "code", None), "open": {"running": true}
    })));
    let mut tasks = JoinSet::new();
    let bind = |path| UnixListener::bind(path).unwrap();
    tasks.spawn(engine(bind(paths.engine()), rules.clone()));
    for name in ["watch", "code", "open"] {
        tasks.spawn(app(bind(paths.web().join(format!("{name}.sock")))));
    }
    tasks.spawn(pocket_id(bind(paths.web().join("pocket-id.sock"))));
    let config = Config {
        listen: at,
        url: format!("http://localhost:{port}"),
        ..Config::default()
    };
    let server = crate::server(&paths, &config, dir.path());
    tasks.spawn(async move { crate::serve(listener, server).await.unwrap() });
    Home {
        at,
        rules,
        dir,
        _tasks: tasks,
    }
}
const PAGE: &str = "Accept: text/html\r\nSec-Fetch-Mode: navigate\r\n";

impl Home {
    async fn open(&self, host: &str, path: &str, more: &str) -> BufReader<TcpStream> {
        let mut stream = TcpStream::connect(self.at).await.unwrap();
        let ask = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}:{}\r\n{more}\r\n",
            self.at.port()
        );
        stream.write_all(ask.as_bytes()).await.unwrap();
        BufReader::new(stream)
    }
    async fn get(&self, app: &str, path: &str, more: &str) -> String {
        let more = format!("Connection: close\r\n{more}");
        let mut stream = self.open(&format!("{app}.localhost"), path, &more).await;
        let mut answer = String::new();
        let read = stream.read_to_string(&mut answer);
        timeout(Duration::from_secs(5), read)
            .await
            .unwrap()
            .unwrap();
        answer
    }
    /// Asks for a page, and gives where the browser is sent and the cookie that it gets.
    async fn sent(&self, app: &str, path: &str) -> (String, String) {
        let answer = self.get(app, path, PAGE).await;
        (header(&answer, "location"), cookie(&answer))
    }
    /// Pocket ID sends someone back.
    async fn back(&self, app: &str, code: &str, state: &str, entry: &str) -> String {
        let path = format!("/_trine/in?code={}&state={state}", encoded(code));
        self.get(app, &path, &format!("{PAGE}Cookie: {entry}\r\n"))
            .await
    }
    async fn sign_in(&self, app: &str, user: &str) -> String {
        let (to, entry) = self.sent(app, "/").await;
        let nonce = asked(&to, "nonce");
        let state = asked(&to, "state");
        let answer = self
            .back(app, &format!("{user}~{app}~{nonce}"), &state, &entry)
            .await;
        assert!(answer.starts_with("HTTP/1.1 303"), "{answer}");
        cookie(&answer)
    }
}
fn asked(to: &str, name: &str) -> String {
    given(to.split_once('?').unwrap().1, name).unwrap()
}
pub(crate) fn header(answer: &str, name: &str) -> String {
    let found = answer.lines().find_map(|line| {
        let (found, value) = line.split_once(": ")?;
        found.eq_ignore_ascii_case(name).then(|| value.to_owned())
    });
    found.unwrap_or_else(|| panic!("no {name} in {answer}"))
}
fn cookie(answer: &str) -> String {
    let line = header(answer, "set-cookie");
    assert!(line.contains("; Path=/; HttpOnly; SameSite=Lax;"), "{line}");
    line.split(';').next().unwrap().to_owned()
}

#[tokio::test]
async fn someone_signs_in_and_gets_to_the_page_they_wanted() {
    let home = home().await;
    let port = home.at.port();
    let (to, entry) = home.sent("watch", "/status?of=all").await;
    assert!(
        to.starts_with(&format!("http://pocket-id.localhost:{port}/authorize?")),
        "{to}"
    );
    assert_eq!(asked(&to, "client_id"), "watch");
    let back = format!("http://watch.localhost:{port}/_trine/in");
    assert_eq!(asked(&to, "redirect_uri"), back);

    let code = format!("u1~watch~{}", asked(&to, "nonce"));
    let state = asked(&to, "state");
    let answer = home.back("watch", &code, &state, &entry).await;
    let page = format!("http://watch.localhost:{port}/status?of=all");
    assert_eq!(header(&answer, "location"), page);
    let inside = cookie(&answer);

    let more = format!("Cookie: mine=1; {inside}; {entry}\r\n");
    let got = home.get("watch", "/status", &more).await;
    assert!(got.contains("the app got GET /status"), "{got}");
    // What lets them in is nothing for the app.
    assert!(got.contains("mine=1") && !got.contains("trine-"), "{got}");
    // It holds for this app alone.
    let other = home.get("code", "/", &format!("{PAGE}{more}")).await;
    assert!(other.starts_with("HTTP/1.1 303"), "{other}");
}
#[tokio::test]
async fn a_stranger_gets_nothing_from_the_app() {
    let home = home().await;
    for (more, status) in [
        (PAGE, 303),
        ("", 401),
        ("Sec-Fetch-Mode: cors\r\n", 401),
        ("Connection: Upgrade\r\nUpgrade: websocket\r\n", 401),
        ("Cookie: trine-inside=guessed\r\n", 401),
    ] {
        let answer = home.get("watch", "/socket", more).await;
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status}")),
            "{more}: {answer}"
        );
        assert!(!answer.contains("the app got"), "{answer}");
    }
    let open = home.get("open", "/", "").await;
    assert!(open.contains("the app got"), "{open}");
}
#[tokio::test]
async fn a_way_in_belongs_to_the_browser_that_began_it() {
    let home = home().await;
    let (to, entry) = home.sent("watch", "/").await;
    let (_, other) = home.sent("watch", "/").await;
    let state = asked(&to, "state");
    let nonce = asked(&to, "nonce");
    let good = format!("u1~watch~{nonce}");
    let altered = format!("A{state}");
    for (code, state, entry) in [
        (good.as_str(), state.as_str(), other.as_str()),
        (&good, &state, "a=b"),
        (&good, "", &entry),
        (&good, &altered, &entry),
        ("refused", &state, &entry),
        // What Pocket ID says about another app, or about another way in.
        (&format!("u1~code~{nonce}"), &state, &entry),
        ("u1~watch~other", &state, &entry),
        (&format!("~watch~{nonce}"), &state, &entry),
    ] {
        let answer = home.back("watch", code, state, entry).await;
        assert!(
            answer.starts_with("HTTP/1.1 400"),
            "{code} {state} {entry}: {answer}"
        );
        assert!(!answer.contains("trine-inside"), "{answer}");
    }
    // Two tabs of one browser go the same way.
    let tab = home
        .get("watch", "/b", &format!("{PAGE}Cookie: {entry}\r\n"))
        .await;
    assert_eq!(cookie(&tab), entry);
    let answer = home.back("watch", &good, &state, &entry).await;
    assert!(answer.starts_with("HTTP/1.1 303"), "{answer}");
}
#[tokio::test]
async fn whoever_loses_access_is_out_at_once_with_what_they_had_open() {
    let home = home().await;
    let port = home.at.port();
    let inside = home.sign_in("watch", "u1").await;
    let other = home.sign_in("watch", "u2").await;
    let more = format!("Cookie: {inside}\r\n");
    let socket = format!("{more}Connection: Upgrade\r\nUpgrade: websocket\r\n");
    let mut socket = home.open("watch.localhost", "/socket", &socket).await;
    let mut events = home.open("watch.localhost", "/events", &more).await;
    let mut line = String::new();
    socket.read_line(&mut line).await.unwrap();
    assert!(line.starts_with("HTTP/1.1 101"), "{line}");
    events.read_line(&mut line).await.unwrap();

    home.rules.lock().unwrap()["watch"] = gate(port, "watch", Some(&["u2", "u3"]));
    for stream in [&mut socket, &mut events] {
        let mut rest = vec![];
        let end = stream.read_to_end(&mut rest);
        // Its end may come as an error, because the app hadn't finished.
        let _ = timeout(Duration::from_secs(5), end).await.expect("it ends");
    }
    let answer = home.get("watch", "/", &more).await;
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
    let there = home
        .get("watch", "/", &format!("Cookie: {other}\r\n"))
        .await;
    assert!(there.contains("the app got"), "{there}");
}
#[tokio::test]
async fn signing_out_of_one_app_signs_out_of_the_others_like_it() {
    let home = home().await;
    let watch = home.sign_in("watch", "u1").await;
    let code = home.sign_in("code", "u1").await;
    let theirs = home.sign_in("code", "u2").await;
    let with = |cookie: &str| format!("Cookie: {cookie}\r\n");
    let answer = home.get("watch", "/_trine/out", &with(&watch)).await;
    assert!(header(&answer, "location").ends_with("/logout"), "{answer}");
    let gone = home.get("code", "/", &with(&code)).await;
    assert!(gone.starts_with("HTTP/1.1 401"), "{gone}");
    let there = home.get("code", "/", &with(&theirs)).await;
    assert!(there.contains("the app got"), "{there}");
}
#[tokio::test]
async fn when_nobody_can_sign_in_the_page_says_so() {
    let home = home().await;
    std::fs::remove_file(Paths::inside(home.dir.path()).web().join("pocket-id.sock")).unwrap();
    let answer = home.get("watch", "/", PAGE).await;
    assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    assert!(answer.contains("Nobody can sign in right now"), "{answer}");
}
#[test]
fn a_wanted_page_stays_in_the_app() {
    let entry = Entry("secret".into());
    let state = entry.state("//evil.example/a");
    // It is only ever put behind the app's own address.
    assert_eq!(entry.page(&state).unwrap(), "//evil.example/a");
    assert_eq!(entry.page(&entry.state(&"/".repeat(2000))).unwrap(), "/");
    assert_eq!(Entry("other".into()).page(&state), None);
}

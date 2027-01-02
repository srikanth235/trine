//! A real server on a real port, with a stand-in engine and a stand-in app.
use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream as Tcp,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
    thread,
};
use trine_core::api::{Code, Envelope, Failure, Reply, Request as Ask};

struct TestBox {
    port: u16,
    dir: PathBuf,
}
impl Drop for TestBox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
fn start() -> TestBox {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("trine-web-{}-{n}", std::process::id()));
    let paths = Paths::inside(&dir);
    fs::create_dir_all(paths.web()).unwrap();
    fs::create_dir_all(dir.join("pages/assets")).unwrap();
    fs::write(dir.join("pages/index.html"), "the dashboard").unwrap();
    fs::write(dir.join("pages/assets/app-1a2b.js"), "script").unwrap();
    fs::write(dir.join("secret.txt"), "outside the pages").unwrap();

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = Config {
        listen: ([127, 0, 0, 1], port).into(),
        ..Config::default()
    };
    each(UnixListener::bind(paths.engine()).unwrap(), engine);
    for name in ["notes", "pocket-id"] {
        let socket = paths.web().join(format!("{name}.sock"));
        each(UnixListener::bind(socket).unwrap(), app);
    }
    let pages = dir.join("pages");
    thread::spawn(move || run(&paths, &config, &pages).unwrap());
    while Tcp::connect(("127.0.0.1", port)).is_err() {
        thread::sleep(Duration::from_millis(5));
    }
    TestBox { port, dir }
}
fn each(listener: UnixListener, serve: fn(UnixStream)) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || serve(stream));
        }
    });
}
/// Shows what it got as a token, except for the few requests with an error to give.
fn engine(stream: UnixStream) {
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).unwrap();
    let got: Envelope = serde_json::from_str(&line).unwrap();
    let error = |code| {
        Reply::Error(Failure {
            code,
            message: "No.".into(),
        })
    };
    let reply = match (&got.request, got.token.as_str()) {
        (Ask::WebSample { .. }, _) => Reply::Report {
            data: serde_json::json!({"rules":{},"gateways":{"notes":{},"pocket-id":{},"busy":{}}}),
        },
        (Ask::Status, "") => error(Code::SignIn),
        (Ask::Agents, _) => error(Code::OwnerOnly),
        (Ask::Change { .. }, _) => error(Code::NotFound),
        (Ask::Propose { .. }, _) => error(Code::Busy),
        _ => Reply::Token { token: line },
    };
    let mut reply = serde_json::to_string(&reply).unwrap();
    reply.push('\n');
    (&stream).write_all(reply.as_bytes()).unwrap();
}
fn head(stream: &mut impl BufRead) -> String {
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if stream.read_line(&mut head).unwrap() == 0 {
            break;
        }
    }
    head
}
fn app(stream: UnixStream) {
    let mut from = BufReader::new(stream.try_clone().unwrap());
    let mut to = stream;
    let asked = head(&mut from);
    let path = asked.split(' ').nth(1).unwrap_or_default().to_owned();
    let answer = |body: &str| {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };
    match path.as_str() {
        "/echo-headers" | "/api/oidc/token" | "/api/oidc/clients" => {
            to.write_all(answer(&asked).as_bytes()).unwrap()
        }
        "/head" => to
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1234\r\n\r\n")
            .unwrap(),
        "/private" => to
            .write_all(
                b"HTTP/1.1 200 OK\r\nReferrer-Policy: no-referrer\r\nContent-Length: 0\r\n\r\n",
            )
            .unwrap(),
        "/upload" => {
            let length: u64 = asked
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .unwrap()
                .parse()
                .unwrap();
            let got = std::io::copy(&mut from.take(length), &mut std::io::sink()).unwrap();
            to.write_all(answer(&got.to_string()).as_bytes()).unwrap();
        }
        "/events" => {
            to.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: first\n\n",
            )
            .unwrap();
            // Holds on until the reader has gone.
            let _ = from.read(&mut [0]);
        }
        "/socket" => {
            assert!(asked.to_ascii_lowercase().contains("upgrade: websocket"));
            to.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\nhello")
                .unwrap();
            let mut said = [0; 4];
            from.read_exact(&mut said).unwrap();
            to.write_all(&said).unwrap();
        }
        _ => {
            let _ = from.read(&mut [0]);
        }
    }
}
impl TestBox {
    fn send(&self, text: &str) -> BufReader<Tcp> {
        let mut stream = Tcp::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream
            .write_all(text.replace("PORT", &self.port.to_string()).as_bytes())
            .unwrap();
        BufReader::new(stream)
    }
    /// Sends a request and reads until the server closes.
    fn ask(&self, text: &str) -> String {
        let mut answer = vec![];
        // Refusing a request halfway can end in a reset. What arrived before it counts.
        let _ = self.send(text).read_to_end(&mut answer);
        String::from_utf8(answer).unwrap()
    }
    fn get(&self, host: &str, path: &str, more: &str) -> String {
        self.ask(&format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{more}\r\n"
        ))
    }
    fn api(&self, more: &str, body: &str) -> String {
        self.ask(&format!(
            "POST /api HTTP/1.1\r\nHost: localhost:PORT\r\nConnection: close\r\nContent-Length: {}\r\n{more}\r\n{body}",
            body.len()
        ))
    }
}

#[test]
fn the_api_passes_the_token_on_and_answers_with_a_fitting_status() {
    let b = start();
    let answer = b.api(
        "Authorization: Bearer abc\r\n",
        r#"{"op":"app",
        "app":"notes"}"#,
    );
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains(r#"\"token\":\"abc\""#), "{answer}");
    for (ask, status) in [
        (r#"{"op":"status"}"#, "401"),
        (r#"{"op":"agents"}"#, "403"),
        (r#"{"op":"change","id":1}"#, "404"),
        (
            r#"{"op":"propose","action":{"do":"backup"},"reason":""}"#,
            "409",
        ),
        (r#"{"op":"nonsense"}"#, "400"),
    ] {
        let answer = b.api("", ask);
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status}")),
            "{answer}"
        );
        assert!(answer.contains(r#""reply":"error""#), "{answer}");
    }
}
#[test]
fn only_the_dashboards_own_pages_may_use_the_api() {
    let b = start();
    let ask = |origin: &str| b.api(&format!("Origin: {origin}\r\n"), r#"{"op":"catalog"}"#);
    assert!(ask("http://localhost:PORT").starts_with("HTTP/1.1 200"));
    for origin in [
        "http://notes.localhost:PORT",
        "http://localhost",
        "https://localhost:PORT",
        "http://127.0.0.1:PORT",
        "null",
    ] {
        assert!(ask(origin).starts_with("HTTP/1.1 403"), "{origin}");
    }
    // A browser asks first when another origin wants to send a token. It gets no permission.
    let asked = b.ask("OPTIONS /api HTTP/1.1\r\nHost: localhost:PORT\r\nOrigin: http://notes.localhost:PORT\r\nConnection: close\r\n\r\n");
    assert!(asked.starts_with("HTTP/1.1 405"), "{asked}");
    assert!(!asked.to_lowercase().contains("access-control"), "{asked}");
}
#[test]
fn a_stopped_engine_is_reported_in_words() {
    let b = start();
    fs::remove_file(Paths::inside(&b.dir).engine()).unwrap();
    let answer = b.api("", r#"{"op":"status"}"#);
    assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    assert!(answer.contains("isn't answering"), "{answer}");
}
#[test]
fn an_unknown_name_is_refused() {
    let b = start();
    for host in ["evil.example.com", "evil.example.com:PORT", "localhost"] {
        assert!(b.get(host, "/", "").starts_with("HTTP/1.1 421"), "{host}");
    }
    let twice = b.get("localhost:PORT", "/", "Host: evil.example.com\r\n");
    assert!(!twice.contains("the dashboard"), "{twice}");
    let two_ways = b.get("localhost:PORT", "http://evil.example.com/", "");
    assert!(two_ways.starts_with("HTTP/1.1 421"), "{two_ways}");
}
#[test]
fn dashboard_addresses_are_one_page_and_nothing_else_is_served() {
    let b = start();
    for path in ["/", "/apps/notes", "/changes/12"] {
        let answer = b.get("localhost:PORT", path, "");
        assert!(answer.ends_with("the dashboard"), "{path}: {answer}");
        assert!(answer.contains("frame-ancestors 'none'"), "{answer}");
    }
    assert!(
        b.get("localhost:PORT", "/assets/app-1a2b.js", "")
            .contains("immutable")
    );
    for path in [
        "/../secret.txt",
        "/assets/../../secret.txt",
        "/%2e%2e/secret.txt",
        "/.hidden",
        "/missing.js",
    ] {
        assert!(
            b.get("localhost:PORT", path, "")
                .starts_with("HTTP/1.1 404"),
            "{path}"
        );
    }
}
#[test]
fn an_app_is_told_who_asks_by_the_server_and_not_by_the_client() {
    let b = start();
    let got = b.get(
        "notes.localhost:PORT",
        "/echo-headers",
        "X-Forwarded-For: 6.6.6.6\r\nX-Forwarded-User: owner\r\nForwarded: for=6.6.6.6\r\nX-Real-IP: 6.6.6.6\r\nConnection: x-forwarded-proto, host\r\nCookie: a=b\r\n",
    );
    let got = got.to_lowercase();
    assert!(got.contains("x-forwarded-for: 127.0.0.1\r\n"), "{got}");
    assert!(got.contains("x-forwarded-proto: http\r\n"), "{got}");
    let host = format!("host: notes.localhost:{}\r\n", b.port);
    assert!(got.contains(&format!("\r\n{host}")), "{got}");
    assert!(got.contains(&format!("x-forwarded-{host}")), "{got}");
    assert!(got.contains("cookie: a=b"), "{got}");
    assert!(!got.contains("6.6.6.6") && !got.contains("owner"), "{got}");
    // Apps set their own rules for their pages.
    assert!(!got.contains("content-security-policy"), "{got}");
}
#[test]
fn an_app_gets_large_uploads_and_answers_head() {
    let b = start();
    let size = 80 * 1024 * 1024;
    let mut stream = b.send(&format!(
        "POST /upload HTTP/1.1\r\nHost: notes.localhost:PORT\r\nConnection: close\r\nContent-Length: {size}\r\n\r\n"
    ));
    let part = vec![7; 1024 * 1024];
    for _ in 0..80 {
        stream.get_mut().write_all(&part).unwrap();
    }
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.ends_with(&size.to_string()), "{answer}");

    let head =
        b.ask("HEAD /head HTTP/1.1\r\nHost: notes.localhost:PORT\r\nConnection: close\r\n\r\n");
    assert!(
        head.to_lowercase().contains("content-length: 1234"),
        "{head}"
    );
}
#[test]
fn an_apps_events_arrive_as_they_happen() {
    let b = start();
    let mut stream = b.send("GET /events HTTP/1.1\r\nHost: notes.localhost:PORT\r\n\r\n");
    head(&mut stream);
    let mut lines = stream.lines().map(Result::unwrap);
    assert!(lines.any(|line| line == "data: first"));
}
#[test]
fn websockets_reach_an_app() {
    let b = start();
    let mut stream = b.send("GET /socket HTTP/1.1\r\nHost: notes.localhost:PORT\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\n\r\n");
    assert!(head(&mut stream).starts_with("HTTP/1.1 101"));
    let mut said = [0; 5];
    stream.read_exact(&mut said).unwrap();
    assert_eq!(&said, b"hello");
    stream.get_mut().write_all(b"ping").unwrap();
    let mut said = [0; 4];
    stream.read_exact(&mut said).unwrap();
    assert_eq!(&said, b"ping");
}
#[test]
fn an_app_cant_make_a_browser_use_another_app() {
    let b = start();
    let from = |how: &str| {
        b.get(
            "notes.localhost:PORT",
            "/echo-headers",
            &format!("Sec-Fetch-Site: same-site\r\n{how}"),
        )
    };
    assert!(from("Sec-Fetch-Mode: cors\r\nSec-Fetch-Dest: empty\r\n").starts_with("HTTP/1.1 403"));
    assert!(
        from("Sec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: iframe\r\n").starts_with("HTTP/1.1 403")
    );
    assert!(
        from("Sec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: document\r\n")
            .starts_with("HTTP/1.1 200")
    );
}
#[test]
fn a_page_can_sign_someone_in_at_pocket_id_and_not_act_as_them_there() {
    let b = start();
    let ask = |app: &str, method: &str, path: &str| {
        b.ask(&format!(
            "{method} {path} HTTP/1.1\r\nHost: {app}.localhost:PORT\r\nConnection: close\r\nContent-Length: 0\r\n\
             Origin: http://files.localhost:PORT\r\nSec-Fetch-Site: same-site\r\nSec-Fetch-Mode: cors\r\n\
             Sec-Fetch-Dest: empty\r\nCookie: access_token=theirs\r\nAuthorization: Bearer given\r\n\r\n"
        ))
    };
    for method in ["OPTIONS", "POST"] {
        let answer = ask("pocket-id", method, "/api/oidc/token");
        assert!(answer.starts_with("HTTP/1.1 200"), "{method}: {answer}");
        assert!(answer.contains("Bearer given"), "{answer}");
        assert!(!answer.contains("theirs"), "{answer}");
    }
    for (app, path) in [
        ("pocket-id", "/api/oidc/clients"),
        ("pocket-id", "/api/oidc/token/../clients"),
        ("notes", "/api/oidc/token"),
    ] {
        let answer = ask(app, "POST", path);
        assert!(answer.starts_with("HTTP/1.1 403"), "{app} {path}: {answer}");
    }
}
#[test]
fn an_app_cant_write_to_another_when_the_browser_says_only_where_it_comes_from() {
    let b = start();
    let post = |headers: &str| {
        b.ask(&format!(
            "POST /echo-headers HTTP/1.1\r\nHost: notes.localhost:PORT\r\nConnection: close\r\nContent-Length: 0\r\n{headers}\r\n"
        ))
    };
    for from in ["http://eve.localhost:PORT", "null"] {
        let answer = post(&format!("Origin: {from}\r\n"));
        assert!(answer.starts_with("HTTP/1.1 403"), "{from}: {answer}");
        let answer = b.get(
            "notes.localhost:PORT",
            "/socket",
            &format!("Connection: Upgrade\r\nUpgrade: websocket\r\nOrigin: {from}\r\n"),
        );
        assert!(answer.starts_with("HTTP/1.1 403"), "{from}: {answer}");
    }
    for fine in [
        "",
        "Origin: http://notes.localhost:PORT\r\n",
        // Signing in elsewhere ends with a form from there. No cookies come with it.
        "Origin: https://id.example.org\r\n",
        "Origin: null\r\nSec-Fetch-Site: same-origin\r\n",
    ] {
        let answer = post(fine);
        assert!(answer.starts_with("HTTP/1.1 200"), "{fine}: {answer}");
    }
    // Then an app's own forms say where they come from.
    let page = b.get("notes.localhost:PORT", "/private", "");
    assert!(
        page.contains("same-origin") && !page.contains("no-referrer"),
        "{page}"
    );
}
#[test]
fn a_missing_app_gets_a_page_that_says_so() {
    let b = start();
    let answer = b.get("gone.localhost:PORT", "/anything", "");
    assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
    assert!(answer.contains("gone isn’t running"), "{answer}");
    let link = format!("http://localhost:{}/apps/gone", b.port);
    assert!(answer.contains(&link), "{answer}");
}
#[test]
fn visitors_who_come_at_once_all_get_in() {
    let b = start();
    let door = UnixListener::bind(Paths::inside(&b.dir).web().join("busy.sock")).unwrap();
    // As many as the VMs let wait there.
    socket2::SockRef::from(&door).listen(5).unwrap();
    let visitors: Vec<_> = (0..50)
        .map(|_| b.send("GET /echo-headers HTTP/1.1\r\nHost: busy.localhost:PORT\r\nConnection: close\r\n\r\n"))
        .collect();
    thread::sleep(Duration::from_millis(300));
    each(door, app);
    for mut visitor in visitors {
        let answer = head(&mut visitor);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }
}
#[test]
fn a_greedy_app_and_huge_headers_leave_the_dashboard_working() {
    let b = start();
    let held: Vec<_> = (0..proxy::PER_APP)
        .map(|_| {
            let mut stream = b.send("GET /events HTTP/1.1\r\nHost: notes.localhost:PORT\r\n\r\n");
            head(&mut stream);
            stream
        })
        .collect();
    assert!(
        b.get("notes.localhost:PORT", "/head", "")
            .starts_with("HTTP/1.1 503")
    );
    let huge = format!("X-Big: {}\r\n", "a".repeat(2 * HEADER_BYTES));
    let answer = b.get("localhost:PORT", "/", &huge);
    assert!(answer.starts_with("HTTP/1.1 431"), "{answer}");
    assert!(b.get("localhost:PORT", "/", "").ends_with("the dashboard"));
    drop(held);
}

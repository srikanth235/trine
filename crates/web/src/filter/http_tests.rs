//! Real web process request routing with a stand-in app and local engine.
use crate::{Body, full};
use http_body_util::BodyExt;
use hyper::{
    Request, Response, StatusCode,
    body::Incoming,
    header::{COOKIE, SET_COOKIE},
};
use hyper_util::rt::TokioIo;
use serde_json::json;
use std::{convert::Infallible, net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UnixListener},
};
use trine_core::{api::Reply, config::Config, paths::Paths};

async fn engine(listener: UnixListener) {
    let report = Reply::Report {
        data: json!({"rules":{},"https":{},"hosts":[],"gateways":{
            "notes":{"running":true,"born":1,"cache":{"paths":["/assets/"],"seconds":60},"filter":{
                "waf":true,"bots":"block",
                "login":{"path":"/login","failures":1,"window_seconds":60,"ban_seconds":60},
                "endpoints":[{"path":"/page","per_second":1}],
                "api":[{"path":"/api","max_bytes":100,"methods":["POST"],
                    "schema":{"type":"object","properties":{"count":{"type":"integer"}},"required":["count"]}}]
            }},
            "photos":{"running":true,"born":2,"filter":{"bots":"challenge"}},
            "files":{"running":true,"born":3,"filter":{"bots":"challenge"}}
        }}),
    };
    let reply = format!("{}\n", serde_json::to_string(&report).unwrap());
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        stream.read_line(&mut String::new()).await.unwrap();
        stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
    }
}

async fn app(request: Request<Incoming>) -> Result<Response<Body>, Infallible> {
    if request.uri().path() == "/assets/app.css" {
        return Ok(Response::builder()
            .header("cache-control", "public, max-age=60")
            .header("content-type", "text/css")
            .body(full("body {}"))
            .unwrap());
    }
    let status = if request.uri().path() == "/login" {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::OK
    };
    let cookie = request
        .headers()
        .get(COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let bytes = request.into_body().collect().await.unwrap().to_bytes();
    Ok(Response::builder()
        .status(status)
        .header(SET_COOKIE, "__Host-trine-visit=forged; Secure; Path=/")
        .header(SET_COOKIE, "theme=light; Path=/")
        .body(full(format!(
            "app received {cookie} {}",
            String::from_utf8_lossy(&bytes)
        )))
        .unwrap())
}

async fn upstream(listener: UnixListener) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(stream), hyper::service::service_fn(app))
            .await
            .unwrap();
    }
}

async fn ask(addr: SocketAddr, host: &str, route: &str, headers: &str, body: &str) -> String {
    let request = format!(
        "{route} HTTP/1.1\r\nHost: {host}.localhost:{}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
        addr.port(),
        body.len()
    );
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    response
}

#[tokio::test]
async fn proxy_enforces_the_policy_before_forwarding_and_observes_only_app_replies() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let paths = Paths::inside(dir.path());
    std::fs::create_dir_all(paths.web()).unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(engine(UnixListener::bind(paths.engine()).unwrap()));
    for name in ["notes", "photos", "files"] {
        tasks.spawn(upstream(
            UnixListener::bind(paths.web().join(format!("{name}.sock"))).unwrap(),
        ));
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listen = listener.local_addr().unwrap();
    let config = Config {
        listen,
        url: format!("http://localhost:{}", listen.port()),
        ..Config::default()
    };
    let server = crate::server(&paths, &config, dir.path());
    let web = server.clone();
    tasks.spawn(async move {
        crate::serve(listener, web).await.unwrap();
    });
    let browser = "User-Agent: Browser\r\n";
    let api = "User-Agent: Browser\r\nContent-Type: application/json\r\n";
    let valid = r#"{"count": 12}"#;
    // A refusal by the bot rule on the login route must not count as a bad login.
    for (route, headers, body, status) in [
        ("GET /login", "User-Agent: ExampleBot/1.0\r\n", "", 403),
        ("GET /.env", browser, "", 403),
        ("GET /login", browser, "", 401),
        ("GET /login", browser, "", 429),
        ("GET /page/a", browser, "", 200),
        ("GET /page/b", browser, "", 429),
        ("GET /api", browser, "", 405),
        ("POST /api", api, "{}", 422),
        ("POST /api", api, valid, 200),
    ] {
        let reply = ask(listen, "notes", route, headers, body).await;
        assert!(
            reply.starts_with(&format!("HTTP/1.1 {status} ")),
            "{route} {reply}"
        );
        if [401, 200].contains(&status) {
            assert!(reply.contains("theme=light"));
            assert!(!reply.contains("forged"));
            assert!(reply.ends_with(body));
        } else {
            assert!(!reply.contains("app received"));
        }
    }
    let counts = server.filter.counts("notes:1");
    for key in [
        "login_failures",
        "login_lockouts",
        "login_denied",
        "rate_limited",
        "waf_denied",
        "bot_denied",
    ] {
        assert_eq!(counts[key], 1, "{key}");
    }
    assert_eq!(counts["api_denied"], 2);

    // A public asset can be reused only after the usual gateway checks.
    for headers in [
        browser,
        browser,
        "User-Agent: Browser\r\nCookie: theme=dark\r\n",
    ] {
        let reply = ask(listen, "notes", "GET /assets/app.css", headers, "").await;
        assert!(reply.starts_with("HTTP/1.1 200 "));
        assert!(reply.ends_with("body {}"));
    }
    let denied = ask(
        listen,
        "notes",
        "GET /assets/app.css",
        "User-Agent: ExampleBot/1.0\r\n",
        "",
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 403 "));
    let counts = server.cache.counts("notes:1");
    assert_eq!(counts["hits"], 1, "{counts}");
    assert_eq!(counts["stores"], 1);
    assert_eq!(counts["misses"], 1);

    // Complete the interstitial over the wire. The pass is private to the issuing app.
    let page = ask(listen, "photos", "GET /", browser, "").await;
    assert!(page.starts_with("HTTP/1.1 403 "));
    let code = page
        .split_once("\"x-trine-browser-check\": \"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let request = format!("x-trine-browser-check: {code}\r\n");
    let grant = ask(listen, "photos", "GET /", &request, "").await;
    assert!(grant.starts_with("HTTP/1.1 204 "));
    let cookie = grant
        .split_once("__Host-trine-visit=")
        .unwrap()
        .1
        .split(';')
        .next()
        .unwrap();
    let request = format!("Cookie: __Host-trine-visit={cookie}; theme=dark\r\n");
    let other = ask(listen, "files", "GET /", &request, "").await;
    assert!(other.starts_with("HTTP/1.1 403 "));
    let own = ask(listen, "photos", "GET /", &request, "").await;
    assert!(own.starts_with("HTTP/1.1 200 "));
    assert!(own.contains("app received theme=dark"));
    assert!(!own.contains(cookie));
    assert!(!own.contains("forged"));
    tasks.shutdown().await;
}

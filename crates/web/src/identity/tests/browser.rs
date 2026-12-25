//! Exercise the browser's real cookie, origin, CSP and redirect behavior.
//! NODE_PATH must include Playwright with its matching Chromium build.
use super::*;
use std::{
    fs,
    io::Write,
    os::unix::fs::DirBuilderExt,
    process::{Command, Stdio},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, UnixListener},
};
use trine_core::{
    api::Reply,
    config::Config,
    gateway::{Dispatch, Gateway},
    https::HttpsPolicy,
};

/// A local engine stub approves exactly two TLS hostnames and one user.
async fn engine(socket: UnixListener, port: u16, url: String) {
    let app = Gateway {
        running: true,
        born: 1,
        identity: policy(),
        ..Default::default()
    };
    let dispatch = Dispatch {
        url,
        https: HttpsPolicy {
            mode: "local".into(),
            port,
        },
        hosts: vec!["news".into()],
        rules: [("news".into(), Default::default())].into(),
        gateways: [("news".into(), app)].into(),
    };
    let reply = Reply::Report {
        data: serde_json::json!(dispatch),
    };
    let line = format!("{}\n", serde_json::to_string(&reply).unwrap());
    while let Ok((mut stream, _)) = socket.accept().await {
        BufReader::new(&mut stream)
            .read_line(&mut String::new())
            .await
            .unwrap();
        stream.write_all(line.as_bytes()).await.unwrap();
    }
}

/// A protected app that tries to replace the gateway's session cookie.
async fn upstream(socket: UnixListener) {
    while let Ok((mut stream, _)) = socket.accept().await {
        let mut reader = BufReader::new(&mut stream);
        let mut header = String::new();
        while !header.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut header).await.unwrap(), 0);
        }
        assert!(!reserved(&header));
        assert!(!header.contains(ROOT));
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nSet-Cookie: mine=works; Path=/; Secure\r\nSet-Cookie: __Host-Trine-ID-Session=forged; Secure; Path=/\r\n\r\nHello").await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires Node, Playwright and Chromium"]
async fn chromium_login() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::inside(dir.path());
    credentials::fixture(&paths, USER, PASS, SEED);
    let folder = paths.state.with_file_name("trine-web").join("https");
    fs::DirBuilder::new().mode(0o700).create(&folder).unwrap();
    let pair =
        rcgen::generate_simple_self_signed(vec!["home.test".into(), "news.home.test".into()])
            .unwrap();
    for (name, data) in [
        ("privkey.pem", pair.signing_key.serialize_pem()),
        ("fullchain.pem", pair.cert.pem()),
    ] {
        let file = folder.join(name);
        fs::write(&file, data).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::create_dir_all(paths.web()).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = Config {
        listen: listener.local_addr().unwrap(),
        url: format!("https://home.test:{port}"),
        ..Config::default()
    };
    tokio::spawn(engine(
        UnixListener::bind(paths.engine()).unwrap(),
        port,
        config.url.clone(),
    ));
    tokio::spawn(upstream(
        UnixListener::bind(paths.web().join("news.sock")).unwrap(),
    ));
    let server = crate::server(&paths, &config, &dir.path().join("pages"));
    tokio::spawn(crate::serve(listener, server.clone()));
    timeout(Duration::from_secs(10), async {
        while server.https.status()["listening"] != true {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "local HTTPS did not start, status {:?}",
            server.https.status()
        )
    });
    let status = tokio::task::spawn_blocking(move || {
        let mut child = Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/identity/tests/browser.cjs"
            ))
            .arg(port.to_string())
            .arg(folder.join("fullchain.pem"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        // Use generated codes for the adjacent clock windows so a slow browser
        // launch doesn't make the test depend on the current second.
        let step = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            / 30;
        let codes: Vec<_> = (step..step + 3).map(|t| code(t * 30)).collect();
        let fixture = serde_json::json!({"user":USER,"password":PASS,"step":step,"codes":codes});
        writeln!(child.stdin.take().unwrap(), "{fixture}").unwrap();
        child.wait().unwrap()
    })
    .await
    .unwrap();
    assert!(status.success());
    assert_eq!(
        server.identity.status("news", &policy()).await["unexpired_sessions"],
        0
    );
}

use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore},
};
use tokio_rustls_acme::CertCache;

const HOST: &str = "home.test";
const APP: &str = "notes.home.test";
const OTHER: &str = "other.home.test";

fn config() -> Config {
    Config {
        url: format!("https://{HOST}:8443"),
        ..Config::default()
    }
}
fn local() -> HttpsPolicy {
    HttpsPolicy {
        mode: "local".into(),
        port: 8443,
    }
}
fn certificate() -> rcgen::CertifiedKey<rcgen::KeyPair> {
    rcgen::generate_simple_self_signed(vec![HOST.into(), APP.into(), OTHER.into()]).unwrap()
}
fn provision(folder: &Path) -> CertificateDer<'static> {
    directory(folder).unwrap();
    let pair = certificate();
    for (name, pem) in [
        ("fullchain.pem", pair.cert.pem()),
        ("privkey.pem", pair.signing_key.serialize_pem()),
    ] {
        let file = folder.join(name);
        fs::write(&file, pem).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    pair.cert.der().clone()
}
fn client(root: CertificateDer<'static>) -> TlsConnector {
    let mut store = RootCertStore::empty();
    store.add(root).unwrap();
    let config = ClientConfig::builder_with_provider(local_provider())
        .with_protocol_versions(DEFAULT_VERSIONS)
        .unwrap()
        .with_root_certificates(store)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

async fn handshake(tls: &Tls, root: CertificateDer<'static>, host: &'static str) -> bool {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accept = async {
        let stream = listener.accept().await.unwrap().0;
        let Some((mut secure, name)) = tls.accept(stream).await else {
            return false;
        };
        assert_eq!(name, host);
        secure.write_all(b"trine").await.unwrap();
        secure.shutdown().await.unwrap();
        true
    };
    let connect = async {
        let stream = TcpStream::connect(addr).await.unwrap();
        let Ok(mut secure) = client(root).connect(host.try_into().unwrap(), stream).await else {
            return false;
        };
        let mut msg = [0; 5];
        secure.read_exact(&mut msg).await.unwrap();
        assert_eq!(&msg, b"trine");
        true
    };
    let (server, client) = timeout(HANDSHAKE, async { tokio::join!(accept, connect) })
        .await
        .unwrap();
    assert_eq!(client, server);
    server
}

#[tokio::test]
async fn https_listener_checks_http_host_against_sni_and_closes_on_disable() {
    let directory = tempfile::tempdir().unwrap();
    let paths = Paths::inside(directory.path());
    let pages = directory.path().join("pages");
    fs::create_dir(&pages).unwrap();
    fs::write(pages.join("index.html"), "dashboard").unwrap();
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = socket.local_addr().unwrap();
    let config = Config {
        url: format!("https://{HOST}:{}", address.port()),
        ..Config::default()
    };
    let server = crate::server(&paths, &config, &pages);
    let connector = client(provision(&server.https.folder));
    let policy = HttpsPolicy {
        port: address.port(),
        ..local()
    };
    let mut status = server.https.report.subscribe();
    drop(socket);
    server.https.run(server.clone(), server.slots.clone());
    server.https.update(policy.clone(), vec!["notes".into()]);
    timeout(HANDSHAKE, status.wait_for(|s| s["listening"] == true))
        .await
        .unwrap()
        .unwrap();

    let request = async |host: &str| {
        let stream = TcpStream::connect(address).await.unwrap();
        let mut tls = connector
            .connect(HOST.try_into().unwrap(), stream)
            .await
            .unwrap();
        let get = format!(
            "GET / HTTP/1.1\r\nHost: {host}:{}\r\nConnection: close\r\n\r\n",
            address.port()
        );
        tls.write_all(get.as_bytes()).await.unwrap();
        let mut reply = String::new();
        tls.read_to_string(&mut reply).await.unwrap();
        reply
    };
    let dashboard = timeout(HANDSHAKE, request(HOST)).await.unwrap();
    assert!(dashboard.starts_with("HTTP/1.1 200") && dashboard.ends_with("dashboard"));
    // APP is approved, but a dashboard TLS connection must not serve it.
    for name in [APP, OTHER] {
        let response = timeout(HANDSHAKE, request(name)).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 421"));
    }
    let stream = TcpStream::connect(address).await.unwrap();
    let handshake = connector.connect(OTHER.try_into().unwrap(), stream);
    assert!(timeout(HANDSHAKE, handshake).await.unwrap().is_err());
    // Loss of engine contact must close the listener even with the same policy.
    server
        .https
        .updates
        .send_modify(|(at, _)| *at = Instant::now() - FRESH);
    assert!(!server.https.allows(HOST));
    timeout(
        HANDSHAKE,
        status.wait_for(|s| s["error"].is_string() && s["listening"] == false),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(TcpStream::connect(address).await.is_err());
    server.https.update(policy, vec!["notes".into()]);
    timeout(HANDSHAKE, status.wait_for(|s| s["listening"] == true))
        .await
        .unwrap()
        .unwrap();
    server.https.update(HttpsPolicy::default(), vec![]);
    timeout(HANDSHAKE, status.wait_for(|s| s["mode"] == "disabled"))
        .await
        .unwrap()
        .unwrap();
    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn local_https_only_serves_approved_names_even_with_a_broader_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let controller = Https::new(&Paths::inside(dir.path()), &config());
    let cert = provision(&controller.folder);
    let plan = Plan::new(&config(), local(), &["notes".into()]);
    let (tls, events) = Tls::prepare(&controller.folder, &plan).unwrap();
    assert!(events.is_none());
    assert!(handshake(&tls, cert.clone(), HOST).await);
    assert!(handshake(&tls, cert.clone(), APP).await);
    assert!(!handshake(&tls, cert, OTHER).await);
    assert!(!controller.allows(APP));
    controller.update(local(), vec!["notes".into()]);
    assert!(controller.allows(APP));
    controller.update(local(), vec![]);
    assert!(!controller.allows(APP));
    controller.update(HttpsPolicy::default(), vec!["notes".into()]);
    assert!(!controller.allows(HOST));
}

#[tokio::test]
async fn cached_acme_certificate_is_deployed_without_network_access() {
    // Supply a complete cache entry and consume exactly the first event.
    // The fake directory can't contact a public certificate authority.
    let dir = tempfile::tempdir().unwrap();
    let pair = certificate();
    let pem = pair.signing_key.serialize_pem() + &pair.cert.pem();
    let domains = Arc::new(vec![HOST.into(), APP.into()]);
    let url = "https://127.0.0.1:0/directory";
    let cache = DirCache::new(dir.path().to_owned());
    cache
        .store_cert(&domains, url, pem.as_bytes())
        .await
        .unwrap();
    let mut state = AcmeConfig::new(domains.iter())
        .directory(url)
        .cache(cache)
        .state();
    let tls = Tls::automatic(domains, &state).unwrap();
    assert!(matches!(
        state.next().await,
        Some(Ok(EventOk::DeployedCachedCert))
    ));
    assert!(handshake(&tls, pair.cert.der().clone(), APP).await);
}

#[test]
fn no_unapproved_name_in_a_local_key_pair_and_no_readable_or_linked_keys() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Https::new(&Paths::inside(dir.path()), &config()).folder;
    let _ = provision(&folder);
    let plan = Plan::new(&config(), local(), &["missing".into()]);
    assert!(Tls::prepare(&folder, &plan).is_err());
    let plan = Plan::new(&config(), local(), &["notes".into()]);
    let key = folder.join("privkey.pem");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Tls::prepare(&folder, &plan).is_err());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let path = folder.join("different.pem");
    fs::rename(&key, &path).unwrap();
    symlink(path, key).unwrap();
    assert!(Tls::prepare(&folder, &plan).is_err());
}

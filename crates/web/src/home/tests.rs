//! The whole way to an address, with stand-ins for DuckDNS and Let's Encrypt on this machine.
use super::*;
use data_encoding::BASE64URL_NOPAD as BASE64;
use http_body_util::{BodyExt, Full};
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, CertifiedIssuer, IsCa,
    KeyPair,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore},
};
use trine_core::config::Config;

const NAME: &str = "ana.duckdns.org";
const TOKEN: &str = "a7c4d0ad-114e-40ef";

/// DuckDNS and Let's Encrypt in one. It knows one name, with room for one text.
struct World {
    at: String,
    authority: CertifiedIssuer<'static, KeyPair>,
    /// Where the name leads, and the text.
    ip: Mutex<Option<String>>,
    text: Mutex<String>,
    /// Of the account.
    thumbprint: Mutex<String>,
    accounts: AtomicU32,
    orders: AtomicU32,
    seen: Mutex<[bool; 2]>,
    /// How long a certificate lasts.
    lasts: Mutex<Duration>,
    chain: Mutex<String>,
    found: AtomicBool,
}
impl World {
    async fn new() -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut params = CertificateParams::new(vec![]).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let world = Arc::new(Self {
            at: format!("http://{}", listener.local_addr().unwrap()),
            authority: CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap(),
            ip: Mutex::default(),
            text: Mutex::default(),
            thumbprint: Mutex::default(),
            accounts: AtomicU32::new(0),
            orders: AtomicU32::new(0),
            seen: Mutex::default(),
            lasts: Mutex::new(90 * DAY),
            chain: Mutex::default(),
            found: AtomicBool::new(true),
        });
        let served = world.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let world = served.clone();
                let answer = service_fn(move |request| {
                    let world = world.clone();
                    async move { Ok::<_, Infallible>(world.answer(request).await) }
                });
                let serve = http1::Builder::new().serve_connection(TokioIo::new(stream), answer);
                tokio::spawn(serve);
            }
        });
        world
    }
    fn outside(self: &Arc<Self>) -> Outside {
        let quick = Duration::from_millis;
        let mut outside = Outside::trusting(RootCertStore::empty());
        outside.duck.clone_from(&self.at);
        outside.acme = format!("{}/directory", self.at);
        outside.here = Arc::new(|| Some(Ipv4Addr::new(192, 168, 1, 20)));
        let world = self.clone();
        outside.find = Arc::new(move |name, _| name == NAME && world.found.load(Ordering::SeqCst));
        outside.waits = outside::Waits {
            first: quick(5),
            next: quick(5),
            answer: quick(900),
            look: quick(20),
            settled: quick(20),
            later: quick(20),
            patience: quick(60),
        };
        outside
    }
    async fn answer(&self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        let path = request.uri().path().to_owned();
        let query = request.uri().query().unwrap_or_default().to_owned();
        if path == "/update" {
            return Response::new(Full::from(self.duck(&query)));
        }
        let body = request.into_body().collect().await.unwrap().to_bytes();
        let sent: Value = serde_json::from_slice(&body).unwrap_or_default();
        let part = |name: &str| -> Value {
            let text = sent[name].as_str().unwrap_or_default();
            serde_json::from_slice(&BASE64.decode(text.as_bytes()).unwrap()).unwrap_or_default()
        };
        let at = |path: &str| json!(format!("{}{path}", self.at));
        let reply = Response::builder().header("replay-nonce", "n");
        let (status, body) = match path.as_str() {
            "/directory" => {
                let all = json!({
                    "newNonce": at("/nonce"), "newAccount": at("/account"), "newOrder": at("/order"),
                });
                (200, all.to_string())
            }
            "/nonce" => (200, String::new()),
            "/account" => {
                let key = &part("protected")["jwk"];
                let plain = format!(
                    r#"{{"crv":{},"kty":{},"x":{},"y":{}}}"#,
                    key["crv"], key["kty"], key["x"], key["y"]
                );
                *hold(&self.thumbprint) = BASE64.encode(&Sha256::digest(plain));
                self.accounts.fetch_add(1, Ordering::SeqCst);
                (201, "{}".into())
            }
            "/order" => {
                if self.orders.fetch_add(1, Ordering::SeqCst) == 0 {
                    assert_eq!(
                        part("payload")["identifiers"],
                        json!([
                            {"type": "dns", "value": NAME}, {"type": "dns", "value": format!("*.{NAME}")}
                        ])
                    );
                }
                *hold(&self.seen) = [false; 2];
                hold(&self.chain).clear();
                (201, self.order("pending"))
            }
            "/order/1" => {
                let seen = *hold(&self.seen) == [true; 2];
                let signed = !hold(&self.chain).is_empty();
                let status = match (seen, signed) {
                    (false, _) => "pending",
                    (true, false) => "ready",
                    (true, true) => "valid",
                };
                (200, self.order(status))
            }
            "/check/0" | "/check/1" => {
                let seen = hold(&self.seen)[usize::from(path.ends_with('1'))];
                let number = &path[7..];
                let all = json!({
                    "identifier": {"type": "dns", "value": NAME}, "wildcard": number == "1",
                    "status": if seen { "valid" } else { "pending" },
                    "challenges": [{
                        "type": "dns-01", "url": at(&format!("/show/{number}")),
                        "token": format!("t{number}"), "status": "pending",
                    }],
                });
                (200, all.to_string())
            }
            "/show/0" | "/show/1" => {
                let number = &path[6..];
                let wanted = format!("t{number}.{}", hold(&self.thumbprint));
                let right = *hold(&self.text) == BASE64.encode(&Sha256::digest(wanted));
                hold(&self.seen)[usize::from(path.ends_with('1'))] = right;
                let all = json!({
                    "type": "dns-01", "url": at(&path), "token": "t", "status": "processing",
                });
                (200, all.to_string())
            }
            "/finalize" => {
                let asked = part("payload")["csr"].as_str().unwrap().to_owned();
                self.sign(&BASE64.decode(asked.as_bytes()).unwrap());
                (200, self.order("valid"))
            }
            "/certificate" => (200, hold(&self.chain).clone()),
            other => panic!("nobody asks for {other}"),
        };
        let where_to = match path.as_str() {
            "/account" => at("/account/1"),
            _ => at("/order/1"),
        };
        let reply = reply.header("location", where_to.as_str().unwrap());
        reply.status(status).body(Full::from(body)).unwrap()
    }
    fn duck(&self, query: &str) -> &'static str {
        let mut said: BTreeMap<_, _> = query.split('&').filter_map(|p| p.split_once('=')).collect();
        if said.remove("domains") != Some("ana") || said.remove("token") != Some(TOKEN) {
            return "KO";
        }
        if let Some(ip) = said.remove("ip") {
            *hold(&self.ip) = Some(ip.into());
        }
        if let Some(text) = said.remove("txt") {
            *hold(&self.text) = text.into();
        }
        "OK"
    }
    fn order(&self, status: &str) -> String {
        let at = |path: &str| format!("{}{path}", self.at);
        json!({
            "status": status, "authorizations": [at("/check/0"), at("/check/1")],
            "finalize": at("/finalize"), "certificate": at("/certificate"),
        })
        .to_string()
    }
    fn sign(&self, asked: &[u8]) {
        let mut asked = CertificateSigningRequestParams::from_der(&asked.into()).unwrap();
        let now = SystemTime::now();
        asked.params.not_before = (now - Duration::from_secs(1)).into();
        asked.params.not_after = (now + *hold(&self.lasts)).into();
        *hold(&self.chain) = asked.signed_by(&self.authority).unwrap().pem();
    }
    fn orders(&self) -> u32 {
        self.orders.load(Ordering::SeqCst)
    }
}

/// A web server with its own state, whose home address the test moves.
struct Box_ {
    dir: tempfile::TempDir,
    server: Arc<Server>,
    home: Home,
}
impl Box_ {
    fn new(world: &Arc<World>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let pages = dir.path().join("pages");
        fs::create_dir(&pages).unwrap();
        fs::write(pages.join("index.html"), "dashboard").unwrap();
        let paths = Paths::inside(dir.path());
        let server = crate::server(&paths, &Config::default(), &pages);
        let home = Home::with(&paths, Arc::downgrade(&server), world.outside());
        fs::create_dir_all(paths.web_state().parent().unwrap()).unwrap();
        Self { dir, server, home }
    }
    /// The same after a restart.
    fn again(&mut self, world: &Arc<World>) {
        let paths = Paths::inside(self.dir.path());
        self.home = Home::with(&paths, Arc::downgrade(&self.server), world.outside());
    }
    fn serve(&self, all: &[Address]) {
        let url = all.first().map(Address::url).unwrap_or_default();
        self.server.site.update(&url, all);
        self.home.update(all.to_vec());
    }
    fn file(&self, name: &str) -> PathBuf {
        self.home.folder.join(name)
    }
    async fn until(&self, what: &str, good: impl Fn(&Served) -> bool) -> Served {
        let wait = async {
            loop {
                let now = self.home.served();
                if let [only] = &now[..]
                    && good(only)
                {
                    return only.clone();
                }
                sleep(Duration::from_millis(3)).await;
            }
        };
        let waited = timeout(Duration::from_secs(8), wait).await;
        waited.unwrap_or_else(|_| panic!("{what}: {:?}", self.home.served()))
    }
}
fn free_port() -> u16 {
    let socket = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    socket.local_addr().unwrap().port()
}
fn address(port: u16) -> Address {
    Address {
        name: NAME.into(),
        port,
        proxy: false,
        token: TOKEN.into(),
    }
}
/// What a browser at home gets that connects for `name` and asks for `host`.
async fn ask(world: &World, port: u16, name: &str, host: &str) -> io::Result<String> {
    let mut roots = RootCertStore::empty();
    roots.add(world.authority.der().clone()).unwrap();
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(DEFAULT_VERSIONS)
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    let name = name.to_owned().try_into().unwrap();
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await?;
    let get = format!("GET / HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    tls.write_all(get.as_bytes()).await?;
    let mut reply = String::new();
    tls.read_to_string(&mut reply).await?;
    Ok(reply)
}

#[tokio::test]
async fn an_address_gets_a_certificate_by_itself_and_answers_to_its_own_names_only() {
    let world = World::new().await;
    let mut at_home = Box_::new(&world);
    let port = free_port();
    at_home.serve(&[address(port)]);
    assert!(!at_home.home.served()[0].ready, "it has to ask first");
    let served = at_home
        .until("ready", |s| s.ready && s.found.is_some())
        .await;
    assert_eq!(served.leads_to, Some([192, 168, 1, 20].into()));
    assert_eq!(hold(&world.ip).as_deref(), Some("192.168.1.20"));
    assert_eq!((served.problem, served.found), (None, Some(true)));
    let days = (served.until.unwrap() - now()) / 86400;
    assert!((89..=90).contains(&days), "{days}");

    let app = format!("notes.{NAME}");
    let dashboard = ask(&world, port, NAME, NAME).await.unwrap();
    assert!(dashboard.starts_with("HTTP/1.1 200") && dashboard.ends_with("dashboard"));
    let upper = ask(&world, port, NAME, "ANA.duckdns.org").await.unwrap();
    assert!(upper.starts_with("HTTP/1.1 200"), "{upper}");
    let below = ask(&world, port, &app, &app).await.unwrap();
    assert!(!below.starts_with("HTTP/1.1 421") && !below.ends_with("dashboard"));
    for (name, host) in [(NAME, app.as_str()), (&app, NAME), (NAME, "localhost")] {
        let reply = ask(&world, port, name, host).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 421"), "{name} {host}: {reply}");
    }
    for name in ["other.duckdns.org", "a.b.ana.duckdns.org", "127.0.0.1"] {
        assert!(ask(&world, port, name, name).await.is_err(), "{name}");
    }

    // After a restart nothing has to be asked for again.
    for file in ["account.json", "ana.duckdns.org.pem"] {
        let mode = fs::metadata(at_home.file(file)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600, "{file}");
    }
    let old = std::mem::take(&mut at_home.home.state);
    drop(old);
    at_home.again(&world);
    at_home.serve(&[address(port)]);
    at_home.until("ready again", |s| s.ready).await;
    assert!(ask(&world, port, NAME, NAME).await.is_ok());
    assert_eq!(world.orders(), 1);

    // And then it goes away.
    at_home.serve(&[]);
    assert_eq!(at_home.home.served(), []);
    sleep(Duration::from_millis(30)).await;
    assert!(ask(&world, port, NAME, NAME).await.is_err());
}

#[tokio::test]
async fn a_certificate_is_renewed_before_it_ends_with_the_same_account() {
    let world = World::new().await;
    // A third of this is left soon.
    *hold(&world.lasts) = Duration::from_secs(4);
    let at_home = Box_::new(&world);
    at_home.serve(&[address(free_port())]);
    let first = at_home.until("ready", |s| s.ready).await;
    *hold(&world.lasts) = 90 * DAY;
    let renewed = at_home
        .until("renewed", |s| s.until > first.until.map(|u| u + 3600))
        .await;
    assert!(renewed.ready);
    assert_eq!(world.orders(), 2);
    assert_eq!(world.accounts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_wrong_token_is_told_at_once_and_asks_nobody_for_a_certificate() {
    let world = World::new().await;
    let at_home = Box_::new(&world);
    let wrong = Address {
        token: "not-this-one".into(),
        ..address(free_port())
    };
    at_home.serve(std::slice::from_ref(&wrong));
    let served = at_home.until("a problem", |s| s.problem.is_some()).await;
    let why = served.problem.as_deref().unwrap();
    assert!(
        why.starts_with("DuckDNS doesn't know `ana` with that token."),
        "{why}"
    );
    assert!(!served.ready && served.since.is_some());
    assert!(!format!("{served:?}").contains("not-this-one"));
    assert_eq!(world.orders(), 0);
    // The right one takes its place, on the same port.
    at_home.serve(&[address(wrong.port)]);
    let served = at_home.until("ready", |s| s.ready).await;
    assert_eq!((served.problem, served.since), (None, None));
}

#[tokio::test]
async fn what_others_at_home_cant_find_is_a_problem_until_they_can() {
    let world = World::new().await;
    world.found.store(false, Ordering::SeqCst);
    let at_home = Box_::new(&world);
    at_home.serve(&[address(free_port())]);
    let fresh = at_home.until("ready", |s| s.ready).await;
    assert_ne!(fresh.found, Some(true));
    let lost = at_home.until("lost", |s| s.found == Some(false)).await;
    assert!(lost.since.is_some() && lost.ready);
    world.found.store(true, Ordering::SeqCst);
    let found = at_home.until("found", |s| s.found == Some(true)).await;
    assert_eq!(found.since, None);
}

#[tokio::test]
async fn a_port_that_something_else_uses_is_told() {
    let world = World::new().await;
    let taken = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let at_home = Box_::new(&world);
    at_home.serve(&[address(port)]);
    let served = at_home.until("a problem", |s| s.problem.is_some()).await;
    let why = served.problem.unwrap();
    assert!(why.contains(&format!("uses port {port}.")), "{why}");
    assert!(!served.ready);
}

#[tokio::test]
async fn without_an_answer_from_outside_it_says_so_after_a_few_tries() {
    let world = World::new().await;
    let at_home = Box_::new(&world);
    let mut outside = world.outside();
    outside.duck = format!("http://127.0.0.1:{}", free_port());
    let home = Home::with(
        &Paths::inside(at_home.dir.path()),
        Arc::downgrade(&at_home.server),
        outside,
    );
    let at_home = Box_ { home, ..at_home };
    at_home.serve(&[address(free_port())]);
    let first = at_home.until("a step", |s| s.step.is_some()).await;
    assert_eq!(first.problem, None);
    let served = at_home.until("a problem", |s| s.problem.is_some()).await;
    assert!(
        served
            .problem
            .unwrap()
            .starts_with("DuckDNS doesn't answer.")
    );
}

#[test]
fn keys_are_only_kept_where_nobody_else_looks() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("web/https");
    write_private(&folder, "key", "one").unwrap();
    write_private(&folder, "key", "two").unwrap();
    assert_eq!(read_private(&folder.join("key")).as_deref(), Some("two"));
    let open = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    open(&folder.join("key"), 0o644);
    assert_eq!(read_private(&folder.join("key")), None);
    open(&folder, 0o755);
    assert_eq!(write_private(&folder, "key", "three"), Err(PRIVATE));
    open(&folder, 0o700);
    std::os::unix::fs::symlink("/etc/hostname", folder.join("link")).unwrap();
    assert_eq!(read_private(&folder.join("link")), None);
}

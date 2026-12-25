//! Optional, separate TLS listener. The engine selects the approved names and
//! the OS restricts the key directory to the unprivileged web service.
use crate::{CONNECTIONS, Server, Slot, notice_lost_clients, serve_connection};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read},
    net::Ipv4Addr,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_rustls::{
    LazyConfigAcceptor,
    rustls::{
        DEFAULT_VERSIONS, ServerConfig,
        crypto::{CryptoProvider, ring},
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
        server::ResolvesServerCertUsingSni,
        sign::CertifiedKey,
    },
    server::TlsStream,
};
use tokio_rustls_acme::{
    AcmeAcceptor, AcmeConfig, AcmeState, EventError, EventOk, caches::DirCache,
};
use trine_core::{config::Config, https::HttpsPolicy, paths::Paths};

#[cfg(test)]
mod tests;

const FRESH: Duration = Duration::from_secs(15);
const HANDSHAKE: Duration = Duration::from_secs(8);
const MAX_PENDING: usize = 32;
const KEEP_LOCAL: usize = 16;
type Events = AcmeState<io::Error, io::Error>;

#[derive(Clone, Default, PartialEq)]
struct Plan {
    policy: HttpsPolicy,
    names: Vec<String>,
    error: Option<String>,
}

impl Plan {
    fn new(config: &Config, policy: HttpsPolicy, apps: &[String]) -> Self {
        match policy.domains(config, apps) {
            Ok(names) => Self {
                policy,
                names,
                error: None,
            },
            Err(error) => Self {
                error: Some(error),
                ..Self::default()
            },
        }
    }
    fn status(&self, error: Option<&str>) -> Value {
        json!({"mode":self.policy.mode,"port":self.policy.port,"domains":self.names,
            "listening":false,"certificate":"off","error":error})
    }
}

pub(crate) struct Https {
    folder: PathBuf,
    config: Config,
    updates: watch::Sender<(Instant, Plan)>,
    report: watch::Sender<Value>,
}

impl Https {
    pub(crate) fn new(paths: &Paths, config: &Config) -> Self {
        let plan = Plan::default();
        Self {
            folder: paths.state.with_file_name("trine-web").join("https"),
            config: config.clone(),
            report: watch::channel(plan.status(None)).0,
            updates: watch::channel((Instant::now(), plan)).0,
        }
    }
    pub(crate) fn update(&self, policy: HttpsPolicy, apps: Vec<String>) {
        let plan = Plan::new(&self.config, policy, &apps);
        self.updates.send_replace((Instant::now(), plan));
    }
    /// Check every request, including those on existing connections.
    pub(crate) fn allows(&self, hostname: &str) -> bool {
        let state = self.updates.borrow();
        state.0.elapsed() < FRESH
            && state
                .1
                .names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(hostname))
    }
    pub(crate) fn status(&self) -> Value {
        self.report.borrow().clone()
    }
    pub(crate) fn run(&self, server: Arc<Server>, slots: Arc<Semaphore>) {
        let server = Arc::downgrade(&server);
        let report = self.report.clone();
        let folder = self.folder.clone();
        let mut rx = self.updates.subscribe();
        tokio::spawn(async move {
            loop {
                let (at, plan) = rx.borrow_and_update().clone();
                if plan.names.is_empty() || at.elapsed() >= FRESH {
                    let error = if at.elapsed() >= FRESH && !plan.names.is_empty() {
                        Some("No fresh HTTPS policy from the engine. The listener is suspended.")
                    } else {
                        plan.error.as_deref()
                    };
                    report.send_replace(plan.status(error));
                    if rx.changed().await.is_err() {
                        return;
                    }
                    continue;
                }
                // A change cancels the listener, its ACME orders and pending
                // handshakes. Duplicate heartbeats leave renewal uninterrupted.
                let changed = async {
                    let mut last = at;
                    while let Ok(Ok(())) =
                        timeout(FRESH.saturating_sub(last.elapsed()), rx.changed()).await
                    {
                        let update = rx.borrow_and_update();
                        if update.1 != plan {
                            break;
                        }
                        last = update.0;
                    }
                };
                let maintain = async {
                    loop {
                        report.send_replace(plan.status(None));
                        let message = listen(&plan, &folder, &server, &slots, &report).await;
                        report.send_replace(plan.status(Some(message)));
                        sleep(Duration::from_secs(15)).await;
                    }
                };
                tokio::select! {
                    biased;
                    _=changed=>if rx.has_changed().is_err() { return; },
                    _=maintain=>{},
                }
            }
        });
    }
}

const PRIVATE: &str = "Give the web service a private trine-web/https directory with mode 0700.";
const LOCAL: &str = "Check fullchain.pem and privkey.pem, their ownership, permissions and coverage of every approved name.";

fn private(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid takes no arguments and has no failure mode.
    let uid = unsafe { libc::geteuid() };
    meta.uid() == uid && meta.mode() & 0o077 == 0
}
fn directory(folder: &Path) -> Result<(), &'static str> {
    for dir in [folder.parent().ok_or(PRIVATE)?, folder] {
        if !dir.try_exists().map_err(|_| PRIVATE)?
            && let Err(err) = fs::DirBuilder::new().mode(0o700).create(dir)
            && err.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(PRIVATE);
        }
        let metadata = fs::symlink_metadata(dir).map_err(|_| PRIVATE)?;
        if !metadata.is_dir() || !private(&metadata) {
            return Err(PRIVATE);
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<Vec<u8>, &'static str> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| LOCAL)?;
    let metadata = file.metadata().map_err(|_| LOCAL)?;
    if !metadata.is_file() || !private(&metadata) {
        return Err(LOCAL);
    }
    const MAX: u64 = 1 << 20;
    let mut pem = Vec::new();
    file.take(MAX + 1)
        .read_to_end(&mut pem)
        .map_err(|_| LOCAL)?;
    if pem.len() as u64 > MAX {
        return Err(LOCAL);
    }
    Ok(pem)
}

#[derive(Clone)]
struct Tls {
    config: Arc<ServerConfig>,
    challenge: Option<AcmeAcceptor>,
    names: Arc<Vec<String>>,
}

// The full binary links multiple rustls providers. Select the same one as
// tokio-rustls-acme explicitly to avoid ambiguous process-wide defaults.
#[expect(
    deprecated,
    reason = "rustls 0.23 marks ring as lacking post-quantum support"
)]
fn local_provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

impl Tls {
    fn prepare(folder: &Path, plan: &Plan) -> Result<(Self, Option<Events>), &'static str> {
        directory(folder)?;
        let names = Arc::new(plan.names.clone());
        if plan.policy.mode == "local" {
            let provider = local_provider();
            let key = PrivateKeyDer::from_pem_slice(&read(&folder.join("privkey.pem"))?)
                .map_err(|_| LOCAL)?;
            let certs = CertificateDer::pem_slice_iter(&read(&folder.join("fullchain.pem"))?)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| LOCAL)?;
            let key = CertifiedKey::from_der(certs, key, &provider).map_err(|_| LOCAL)?;
            let mut resolver = ResolvesServerCertUsingSni::new();
            for name in names.iter() {
                resolver.add(name, key.clone()).map_err(|_| LOCAL)?;
            }
            let config = ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(DEFAULT_VERSIONS)
                .map_err(|_| LOCAL)?
                .with_no_client_auth()
                .with_cert_resolver(Arc::new(resolver));
            Ok((
                Self {
                    config: Arc::new(config),
                    challenge: None,
                    names,
                },
                None,
            ))
        } else {
            let state = AcmeConfig::new(names.iter())
                .directory_lets_encrypt(plan.policy.mode == "production")
                .cache(DirCache::new(folder.to_owned()))
                .state();
            Ok((Self::automatic(names, &state)?, Some(state)))
        }
    }
    fn automatic(names: Arc<Vec<String>>, state: &Events) -> Result<Self, &'static str> {
        let config = ServerConfig::builder_with_provider(state.crypto_provider())
            .with_protocol_versions(DEFAULT_VERSIONS)
            .map_err(|_| "No compatible TLS provider.")?
            .with_no_client_auth()
            .with_cert_resolver(state.resolver());
        Ok(Self {
            config: Arc::new(config),
            challenge: Some(state.acceptor()),
            names,
        })
    }
    async fn accept(&self, stream: TcpStream) -> Option<(TlsStream<TcpStream>, String)> {
        // Validation is handled entirely by the ACME library. Only ordinary
        // TLS connections with approved SNI reach the HTTP server.
        let start = match &self.challenge {
            Some(acceptor) => acceptor.accept(stream).await.ok()??,
            None => LazyConfigAcceptor::new(Default::default(), stream)
                .await
                .ok()?,
        };
        let name = start.client_hello().server_name()?.to_ascii_lowercase();
        if !self.names.contains(&name) {
            return None;
        }
        let tls = start.into_stream(self.config.clone()).await.ok()?;
        Some((tls, name))
    }
}

async fn renew(events: Option<Events>, report: &watch::Sender<Value>) {
    let Some(mut events) = events else {
        return std::future::pending().await;
    };
    while let Some(event) = events.next().await {
        report.send_modify(|status| match event {
            Ok(EventOk::DeployedCachedCert | EventOk::DeployedNewCert) => {
                status["certificate"] = json!("deployed");
                status["error"] = Value::Null;
            }
            Err(EventError::Order(_)) => {
                status["error"] = json!(
                    "ACME order failed. Check DNS for every approved name and route TCP 443 directly to Trine. Retrying with backoff."
                );
            }
            Err(_) => {
                status["error"] = json!(
                    "ACME certificate or key cache problem. Check the private HTTPS directory."
                );
            }
            _ => {}
        });
    }
}

async fn listen(
    plan: &Plan,
    folder: &Path,
    server: &Weak<Server>,
    slots: &Arc<Semaphore>,
    report: &watch::Sender<Value>,
) -> &'static str {
    let local = plan.policy.mode == "local";
    let ip = if local {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let prepared = {
        let folder = folder.to_owned();
        let plan = plan.clone();
        tokio::task::spawn_blocking(move || Tls::prepare(&folder, &plan)).await
    };
    let (tls, events) = match prepared {
        Ok(Ok(pair)) => pair,
        Ok(Err(message)) => return message,
        Err(_) => return "Could not prepare the HTTPS listener.",
    };
    let Ok(listener) = TcpListener::bind((ip, plan.policy.port)).await else {
        return "Cannot listen on the approved TLS port. Check for a conflicting listener.";
    };
    report.send_modify(|status| {
        status["listening"] = json!(true);
        status["certificate"] = json!(if local { "local" } else { "waiting" });
    });
    let pending = Arc::new(Semaphore::new(MAX_PENDING));
    let mut clients = JoinSet::new();
    let run = async {
        loop {
            let accepted = tokio::select! {
                socket=listener.accept()=>socket,
                _=clients.join_next(),if !clients.is_empty()=>continue,
            };
            let Ok((stream, peer)) = accepted else {
                sleep(Duration::from_millis(200)).await;
                continue;
            };
            let Some(server) = server.upgrade() else {
                return;
            };
            let Ok(permit) = pending.clone().try_acquire_owned() else {
                continue;
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            // Protect the original listener even when every public slot is busy.
            if slots.available_permits() < KEEP_LOCAL {
                continue;
            }
            server
                .traffic
                .connections((CONNECTIONS - slots.available_permits()) as u32);
            let slot = Slot(Arc::new(slot));
            notice_lost_clients(&stream);
            let tls = tls.clone();
            clients.spawn(async move {
                let handshake = timeout(HANDSHAKE, tls.accept(stream)).await;
                drop(permit);
                if let Ok(Some((stream, name))) = handshake {
                    serve_connection(server, stream, peer, slot, Some(name)).await;
                }
            });
        }
    };
    tokio::select! {
        _=renew(events,report)=>"Certificate management stopped. Retrying.",
        _=run=>"HTTPS listener stopped.",
    }
}

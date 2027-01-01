//! Answers at the server's own address, over HTTPS and only for people at home.
//!
//! The name is a free one at DuckDNS. A token lets Trine say there where the name leads, which is to
//! this server on the home network, and show Let's Encrypt that the name is the owner's. Nothing has
//! to come in from the internet for either. The engine says which addresses there are, a second after
//! it knows. It hears back how each one goes.
mod outside;

use crate::{CONNECTIONS, Server, Slot, notice_lost_clients, serve_connection};
use outside::{Outside, Trouble};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        DEFAULT_VERSIONS, ServerConfig,
        crypto::{CryptoProvider, ring},
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
        server::{ClientHello, ResolvesServerCert},
        sign::CertifiedKey,
    },
    server::TlsStream,
};
use trine_core::{
    address::{Address, FREE, Served, is_at_home},
    paths::Paths,
};

#[cfg(test)]
mod tests;

const HANDSHAKE: Duration = Duration::from_secs(8);
const MAX_PENDING: usize = 32;
/// Connections that stay for the server itself, however many come from the home network.
const KEEP_LOCAL: usize = 16;
/// DuckDNS hears this often at least where the name leads.
const DAY: Duration = Duration::from_secs(24 * 3600);
/// So many failures in a row are worth telling the owner.
const TRIES: u32 = 3;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}
fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A task that ends with whatever it was for.
struct Running(JoinHandle<()>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct Home {
    server: Weak<Server>,
    outside: Arc<Outside>,
    folder: PathBuf,
    certificates: Arc<Certificates>,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    serve: Vec<Address>,
    /// By the name and its token.
    names: BTreeMap<(String, String), (Arc<Progress>, Running)>,
    ports: BTreeMap<u16, (Arc<Progress>, Running)>,
}
/// How it goes with a name, or with a port.
#[derive(Default)]
struct Progress(Mutex<Served>);
impl Progress {
    fn now(&self) -> Served {
        hold(&self.0).clone()
    }
    fn set(&self, change: impl FnOnce(&mut Served)) {
        let mut served = hold(&self.0);
        change(&mut served);
        let bad = served.problem.is_some() || served.found == Some(false);
        served.since = bad.then(|| served.since.unwrap_or_else(now));
    }
    fn step(&self, step: &str) {
        self.set(|served| served.step = Some(step.into()));
    }
}

impl Home {
    pub(crate) fn new(paths: &Paths, server: Weak<Server>) -> Self {
        Self::with(paths, server, Outside::default())
    }
    fn with(paths: &Paths, server: Weak<Server>, outside: Outside) -> Self {
        Self {
            server,
            outside: Arc::new(outside),
            folder: paths.web_state().join("https"),
            certificates: Arc::default(),
            state: Mutex::default(),
        }
    }
    /// From now on it answers at these and nowhere else. What goes on already isn't disturbed.
    pub(crate) fn update(&self, serve: Vec<Address>) {
        let mut state = hold(&self.state);
        if state.serve == serve {
            return;
        }
        let names: BTreeSet<_> = serve
            .iter()
            .map(|a| (a.name.clone(), a.token.clone()))
            .collect();
        let ports: BTreeSet<_> = serve.iter().map(|a| a.port).collect();
        state.names.retain(|name, _| names.contains(name));
        state.ports.retain(|port, _| ports.contains(port));
        self.certificates
            .keep(|name| serve.iter().any(|a| a.name == name));
        for name in names {
            state.names.entry(name).or_insert_with_key(|(name, token)| {
                let progress = Arc::<Progress>::default();
                let keeper = Keeper {
                    name: name.clone(),
                    token: token.clone(),
                    outside: self.outside.clone(),
                    folder: self.folder.clone(),
                    certificates: self.certificates.clone(),
                    progress: progress.clone(),
                    told: None,
                    lost: None,
                };
                (progress, Running(tokio::spawn(keeper.run())))
            });
        }
        for port in ports {
            state.ports.entry(port).or_insert_with(|| {
                let progress = Arc::<Progress>::default();
                let door = open(
                    port,
                    self.server.clone(),
                    self.certificates.clone(),
                    progress.clone(),
                );
                (progress, Running(tokio::spawn(door)))
            });
        }
        state.serve = serve;
    }
    pub(crate) fn served(&self) -> Vec<Served> {
        let state = hold(&self.state);
        let one = |address: &Address| {
            let key = (address.name.clone(), address.token.clone());
            let name = state.names.get(&key)?.0.now();
            let port = state.ports.get(&address.port)?.0.now();
            Some(Served {
                name: address.name.clone(),
                port: address.port,
                ready: name.ready && port.ready && name.until.is_some_and(|until| until > now()),
                problem: port.problem.or(name.problem),
                since: name.since.or(port.since),
                step: name.step,
                ..name
            })
        };
        state.serve.iter().filter_map(one).collect()
    }
}

// The certificates.

// The full binary links several providers, so the default of the process is no one's choice.
#[expect(
    deprecated,
    reason = "rustls 0.23 marks ring as lacking post-quantum support"
)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// By name. Each is for the name and for all that are one below it.
#[derive(Default, Debug)]
struct Certificates(RwLock<BTreeMap<String, Arc<CertifiedKey>>>);
impl Certificates {
    fn of(&self, asked: &str) -> Option<Arc<CertifiedKey>> {
        let asked = asked.to_ascii_lowercase();
        let all = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let above = || all.get(asked.split_once('.')?.1);
        all.get(&asked).or_else(above).cloned()
    }
    fn put(&self, name: &str, certificate: CertifiedKey) {
        let mut all = self.0.write().unwrap_or_else(PoisonError::into_inner);
        all.insert(name.into(), Arc::new(certificate));
    }
    fn keep(&self, wanted: impl Fn(&str) -> bool) {
        let mut all = self.0.write().unwrap_or_else(PoisonError::into_inner);
        all.retain(|name, _| wanted(name));
    }
}
impl ResolvesServerCert for Certificates {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.of(hello.server_name()?)
    }
}

const PRIVATE: &str =
    "Trine's web server can't keep its keys private. Look at the folder trine-web/https.";
fn private(path: &Path) -> Result<fs::Metadata, &'static str> {
    let meta = fs::symlink_metadata(path).map_err(|_| PRIVATE)?;
    // SAFETY: geteuid takes no arguments and has no failure mode.
    let uid = unsafe { libc::geteuid() };
    match meta.uid() == uid && meta.mode() & 0o077 == 0 {
        true => Ok(meta),
        false => Err(PRIVATE),
    }
}
/// Makes the folder when it isn't there. Nobody else may look into it.
fn private_folder(folder: &Path) -> Result<(), &'static str> {
    for dir in [folder.parent().ok_or(PRIVATE)?, folder] {
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(PRIVATE);
        }
        if !private(dir)?.is_dir() {
            return Err(PRIVATE);
        }
    }
    Ok(())
}
/// Whole or not at all, and never readable for others.
fn write_private(folder: &Path, name: &str, text: &str) -> Result<(), &'static str> {
    private_folder(folder)?;
    let part = folder.join(format!(".{name}"));
    let _ = fs::remove_file(&part);
    let write = || -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        let mut file = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&part, folder.join(name))
    };
    write().map_err(|_| PRIVATE)
}
fn read_private(path: &Path) -> Option<String> {
    private(path).ok().filter(fs::Metadata::is_file)?;
    fs::read_to_string(path).ok()
}
/// The key and the chain from one file, and from when until when they count.
fn parse(pem: &str) -> Option<(CertifiedKey, i64, i64)> {
    let key = PrivateKeyDer::from_pem_slice(pem.as_bytes()).ok()?;
    let chain: Vec<_> = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<_, _>>()
        .ok()?;
    let (_, own) = x509_parser::parse_x509_certificate(chain.first()?).ok()?;
    let time = own.validity();
    let (from, until) = (time.not_before.timestamp(), time.not_after.timestamp());
    let certificate = CertifiedKey::from_der(chain, key, &provider()).ok()?;
    Some((certificate, from, until))
}

// A name.

struct Keeper {
    name: String,
    token: String,
    outside: Arc<Outside>,
    folder: PathBuf,
    certificates: Arc<Certificates>,
    progress: Arc<Progress>,
    /// What DuckDNS heard last, and when.
    told: Option<(Ipv4Addr, Instant)>,
    /// Since when this server doesn't find itself at the name.
    lost: Option<Instant>,
}
impl Keeper {
    /// Says something to DuckDNS about the name.
    async fn say(&self, what: &str) -> Result<(), Trouble> {
        let name = self.name.strip_suffix(FREE).unwrap_or(&self.name);
        self.outside.duck(name, &self.token, what).await
    }
    async fn run(mut self) {
        // What it had before counts at once, also without the internet.
        let mut renew_at = self.take_up();
        let mut failed = 0;
        let waits = self.outside.waits;
        loop {
            let round = self.round(&mut renew_at).await;
            self.progress.set(|served| {
                served.step = None;
                served.problem = None;
                if let Err(trouble) = &round {
                    failed += 1;
                    match trouble.sure || failed >= TRIES {
                        true => served.problem = Some(trouble.why.clone()),
                        false => served.step = Some(format!("{} Trying again.", trouble.why)),
                    }
                }
            });
            sleep(match (&round, self.progress.now().found) {
                (Ok(()), Some(true)) => waits.settled,
                (Ok(()), _) => waits.look,
                // Let's Encrypt takes five failures an hour.
                (Err(_), _) if failed >= TRIES => waits.later,
                (Err(_), _) => waits.look,
            })
            .await;
            if round.is_ok() {
                failed = 0;
            }
        }
    }
    async fn round(&mut self, renew_at: &mut i64) -> Result<(), Trouble> {
        self.lead_here().await?;
        if now() >= *renew_at {
            *renew_at = self.certify().await?;
        }
        self.progress.set(|served| served.ready = true);
        self.look().await;
        Ok(())
    }
    /// Has the name lead to this server.
    async fn lead_here(&mut self) -> Result<(), Trouble> {
        let Some(here) = (self.outside.here)() else {
            return Err(Trouble::sure(
                "This server isn't on a home network now, so nothing at home can find it.",
            ));
        };
        if self
            .told
            .is_some_and(|(at, when)| at == here && when.elapsed() < DAY)
        {
            return Ok(());
        }
        self.progress
            .step("Telling DuckDNS where this server is at home.");
        let told = self.say(&format!("ip={here}")).await;
        // That it is asked again each day only keeps the name. Nothing is wrong without it.
        if told.is_err() && self.told.is_some_and(|(at, _)| at == here) {
            return Ok(());
        }
        told?;
        self.told = Some((here, Instant::now()));
        self.lost = None;
        self.progress.set(|served| {
            served.leads_to = Some(here);
            served.found = None;
        });
        Ok(())
    }
    /// Whether the name leads here for others at home. It takes a while until all know.
    async fn look(&mut self) {
        let Some((here, _)) = self.told else { return };
        let (find, name) = (self.outside.find.clone(), self.name.clone());
        let found = tokio::task::spawn_blocking(move || find(&name, here)).await;
        if found.unwrap_or(false) {
            self.lost = None;
            return self.progress.set(|served| served.found = Some(true));
        }
        let since = *self.lost.get_or_insert_with(Instant::now);
        if since.elapsed() >= self.outside.waits.patience {
            self.progress.set(|served| served.found = Some(false));
        }
    }

    fn file(&self) -> String {
        format!("{}.pem", self.name)
    }
    /// When the certificate from before has to be renewed. It was long ago if there is none.
    fn take_up(&self) -> i64 {
        let pem = read_private(&self.folder.join(self.file()));
        pem.and_then(|pem| self.put(&pem)).unwrap_or_default()
    }
    fn put(&self, pem: &str) -> Option<i64> {
        let (certificate, from, until) = parse(pem)?;
        self.certificates.put(&self.name, certificate);
        self.progress.set(|served| served.until = Some(until));
        Some(until - (until - from) / 3)
    }
    async fn certify(&self) -> Result<i64, Trouble> {
        private_folder(&self.folder).map_err(Trouble::sure)?;
        let pem = self.outside.certificate(self).await?;
        write_private(&self.folder, &self.file(), &pem).map_err(Trouble::sure)?;
        self.put(&pem)
            .ok_or_else(|| Trouble::maybe("Let's Encrypt sent a certificate that doesn't work."))
    }
}
/// Whether the name leads to this address, as others on this network would hear it.
fn leads_to(name: &str, here: Ipv4Addr) -> bool {
    let found = (name, 0).to_socket_addrs();
    found.is_ok_and(|mut all| all.any(|one| one.ip() == IpAddr::V4(here)))
}
/// This server's address on the network that leads out. Nothing is sent to ask for it.
fn here() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // RFC 5737 keeps this address for documents.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if ip.is_private() => Some(ip),
        _ => None,
    }
}

// A port.

async fn open(
    port: u16,
    server: Weak<Server>,
    certificates: Arc<Certificates>,
    progress: Arc<Progress>,
) {
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(DEFAULT_VERSIONS)
        .expect("ring has all of them")
        .with_no_client_auth()
        .with_cert_resolver(certificates);
    let tls = TlsAcceptor::from(Arc::new(config));
    let listener = loop {
        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await {
            Ok(listener) => break listener,
            Err(e) => {
                let why = match e.kind() {
                    io::ErrorKind::AddrInUse => "Another program on this server uses",
                    _ => "This server doesn't let Trine use",
                };
                let way = match port {
                    443 => "Give the address again with `port` 8443, or stop that program.",
                    _ => "Give the address again with another `port`.",
                };
                progress.set(|served| served.problem = Some(format!("{why} port {port}. {way}")));
            }
        }
        sleep(Duration::from_secs(15)).await;
    };
    progress.set(|served| {
        served.ready = true;
        served.problem = None;
    });
    let pending = Arc::new(Semaphore::new(MAX_PENDING));
    let mut clients = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            socket = listener.accept() => socket,
            _ = clients.join_next(), if !clients.is_empty() => continue,
        };
        let Ok((stream, peer)) = accepted else {
            sleep(Duration::from_millis(200)).await;
            continue;
        };
        let Some(server) = server.upgrade() else {
            return;
        };
        if !is_at_home(peer.ip()) {
            continue;
        }
        let Ok(permit) = pending.clone().try_acquire_owned() else {
            continue;
        };
        let slots = &server.slots;
        if slots.available_permits() <= KEEP_LOCAL {
            continue;
        }
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let open = CONNECTIONS - slots.available_permits();
        server.traffic.connections(open as u32);
        let slot = Slot(Arc::new(slot));
        notice_lost_clients(&stream);
        let tls = tls.clone();
        clients.spawn(async move {
            let handshake = timeout(HANDSHAKE, accept(&tls, stream)).await;
            drop(permit);
            if let Ok(Some((stream, name))) = handshake {
                serve_connection(server, stream, peer, slot, Some(name)).await;
            }
        });
    }
}
async fn accept(tls: &TlsAcceptor, stream: TcpStream) -> Option<(TlsStream<TcpStream>, String)> {
    let stream = tls.accept(stream).await.ok()?;
    let name = stream.get_ref().1.server_name()?.to_ascii_lowercase();
    Some((stream, name))
}

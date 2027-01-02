//! The only way out for apps, and in for devices at home: the proxy that decides what each may reach.
//!
//! Each app has a folder with a socket that only its own VM can see, so which socket a connection
//! arrives on says which app is asking. The app's list is next to it, written by the engine.
use crate::{
    disks::failed,
    home::{self, Answering, Find},
    system::Changes,
};
use rustls::server::Acceptor;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream, ToSocketAddrs, UdpSocket},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, chown},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    address::here,
    host::Result,
    manifest::is_name,
    packets,
    paths::Paths,
    relay,
    vm::{Answer, Dial, Dialled, Reach, shared_socket},
};

// One fixed-size record per listener. No guest-supplied names, URLs, payloads
// or error text leave the proxy. An old handler only holds its own inode.
const ACTIVITY: &str = "activity";
const COUNTERS: usize = 7;
pub(crate) struct Activity {
    file: fs::File,
    totals: Mutex<[u64; COUNTERS]>,
}
fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Activity {
    pub(crate) fn open(paths: &Paths, app: &str) -> io::Result<Self> {
        let path = folder(paths).join(app).join(ACTIVITY);
        let _ = fs::remove_file(&path);
        let file = fs::OpenOptions::new()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(path)?;
        let activity = Self {
            file,
            totals: Mutex::new([epoch(), 0, 0, 0, 0, 0, 0]),
        };
        activity.record(None)?;
        Ok(activity)
    }
    pub(crate) fn record(&self, event: Option<usize>) -> io::Result<()> {
        let mut values = self.totals.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = event {
            values[index] = values[index].saturating_add(1);
            values[1] = epoch();
        }
        self.file
            .write_all_at(&values.map(u64::to_le_bytes).concat(), 0)
    }
}
/// Counters reset when the app or proxy restarts. A missing record is distinct from zero.
pub fn network_activity(paths: &Paths, app: &str) -> Option<serde_json::Value> {
    if !is_name(app) {
        return None;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(folder(paths).join(app).join(ACTIVITY))
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() != 8 * COUNTERS as u64 {
        return None;
    }
    let mut bytes = [0; 8 * COUNTERS];
    file.read_exact_at(&mut bytes, 0).ok()?;
    let mut counts = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .copied()
        .map(u64::from_le_bytes);
    Some(
        serde_json::json!({"since":counts.next(),"last_attempt":counts.next().filter(|n|*n!=0),
        "internet_connected":counts.next(),"app_connected":counts.next(),"denied_or_failed":counts.next(),
        "at_capacity":counts.next(),"home_connected":counts.next(),"connection_limit":MOST}),
    )
}

const SOCKET: &str = "dial.sock";
const LIST: &str = "reach.json";
/// Next to the apps' folders. No app can have a name with a dot.
const LISTENER: &str = "https.json";
const SUFFIX: &str = ".trine.internal";
/// Connections one app may have open, and as many that devices at home have to it.
pub(crate) const MOST: usize = 256;
const PATIENCE: Duration = Duration::from_secs(10);

/// What one app may reach.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct List {
    pub reach: Vec<Reach>,
    /// Where the shared ports in `reach` are.
    pub uses: BTreeMap<String, Place>,
    /// Where devices at home find it.
    #[serde(default)]
    pub answers: Vec<Answer>,
}
impl List {
    pub fn is_empty(&self) -> bool {
        self.reach.is_empty() && self.answers.is_empty()
    }
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Place {
    pub app: String,
    pub port: u16,
}
/// Trine's own HTTPS listener on this box, and the names it has a certificate for. It only shows the
/// way: whether an app may go there is in its own list.
#[derive(Serialize, Deserialize)]
struct Listener {
    port: u16,
    names: Vec<String>,
}
/// Who provides `<service>.trine.internal` or this web alias, and whether the alias needs TLS.
fn shared<'a>(list: &'a List, host: &str, port: u16) -> Option<(&'a Place, bool)> {
    let (place, tls) = if let Some(service) = host.strip_suffix(SUFFIX) {
        let allowed = list.reach.iter().any(|reach| {
            matches!(
                reach,
                Reach::App {
                    service: name,
                    port: offered,
                    ..
                } if name == service && *offered == port
            )
        });
        (allowed.then(|| list.uses.get(service)).flatten()?, false)
    } else {
        list.reach.iter().find_map(|reach| match reach {
            Reach::App {
                service,
                alias: Some(alias),
                ..
            } if alias.host == host && alias.port == port => {
                Some((list.uses.get(service)?, alias.tls))
            }
            _ => None,
        })?
    };
    (is_name(&place.app) && place.port != 0).then_some((place, tls))
}
fn aliased(list: &List, host: &str) -> bool {
    list.reach.iter().any(|reach| {
        matches!(
            reach,
            Reach::App {
                alias: Some(alias),
                ..
            } if alias.host == host
        )
    })
}
fn folder(paths: &Paths) -> PathBuf {
    paths.run.join("proxy")
}
pub fn socket(paths: &Paths, app: &str) -> PathBuf {
    folder(paths).join(app).join(SOCKET)
}

/// Lets an app out, and devices at home in. Returns when the proxy is listening.
pub fn open(paths: &Paths, app: &str, list: &List, proxy: (u32, u32)) -> Result {
    close(paths, app)?;
    let dir = folder(paths);
    fs::create_dir_all(&dir).map_err(failed(&dir))?;
    // The proxy only looks at names of apps, so it sees the folder when it is finished.
    let part = dir.join(format!(".{app}"));
    let make = || -> io::Result<()> {
        if part.exists() {
            fs::remove_dir_all(&part)?;
        }
        // The unit gives its group to the app's user when it starts.
        fs::DirBuilder::new().mode(0o710).create(&part)?;
        fs::write(part.join(LIST), serde_json::to_vec(list)?)?;
        fs::set_permissions(part.join(LIST), fs::Permissions::from_mode(0o640))?;
        chown(part.join(LIST), Some(0), Some(proxy.1))?;
        chown(&part, Some(proxy.0), Some(0))?;
        fs::rename(&part, dir.join(app))
    };
    make().map_err(failed(&dir))?;
    let until = Instant::now() + PATIENCE;
    while !socket(paths, app).exists() {
        if Instant::now() > until {
            return Err("The outbound proxy isn't running. `trine doctor` says more.".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
    // It tried each port at home first.
    match home::trouble(&dir.join(app)) {
        Some(why) => close(paths, app).and(Err(why)),
        None => Ok(()),
    }
}
/// What it has found since.
pub fn trouble(paths: &Paths, app: &str) -> Option<String> {
    home::trouble(&folder(paths).join(app))
}
pub fn close(paths: &Paths, app: &str) -> Result {
    let dir = folder(paths).join(app);
    match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(&dir)(e)),
        _ => Ok(()),
    }
}

/// Says where Trine's own HTTPS listener is now. The proxy looks at each connection, so running apps
/// follow a change at once. Without `names` there is no listener.
pub fn https_listener(paths: &Paths, port: u16, names: Vec<String>) -> Result {
    let dir = folder(paths);
    let file = dir.join(LISTENER);
    let write = || -> io::Result<()> {
        if names.is_empty() {
            return match fs::remove_file(&file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let text = serde_json::to_vec(&Listener { port, names })?;
        if fs::read(&file).is_ok_and(|old| old == text) {
            return Ok(());
        }
        fs::create_dir_all(&dir)?;
        let part = dir.join(format!(".{LISTENER}"));
        fs::write(&part, text)?;
        // Any user of the box can see these names in the certificate.
        fs::set_permissions(&part, fs::Permissions::from_mode(0o644))?;
        fs::rename(&part, &file)
    };
    write().map_err(|e| {
        // Without it, names are looked up. An old port could be someone else's by now.
        let _ = fs::remove_file(&file);
        failed(&file)(e)
    })
}

/// Runs the proxy until the process is told to stop.
pub fn proxy(paths: &Paths) -> Result {
    proxy_with(paths, public)
}
/// The same, with another idea of which public addresses apps may reach. For tests.
pub fn proxy_with(paths: &Paths, allowed: fn(IpAddr) -> bool) -> Result {
    proxy_at(paths, allowed, here)
}
fn proxy_at(paths: &Paths, allowed: fn(IpAddr) -> bool, find: Find) -> Result {
    let dir = folder(paths);
    let mut changes = Changes::of(&dir).map_err(failed(&dir))?;
    let mut listening: HashMap<String, (u64, UnixListener, Option<Answering>)> = HashMap::new();
    loop {
        let mut found = HashMap::new();
        for entry in fs::read_dir(&dir).map_err(failed(&dir))?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_name(&name)
                && let Ok(about) = entry.metadata()
            {
                found.insert(name, about.ino());
            }
        }
        listening.retain(|app, (folder, listener, _)| {
            let stays = found.get(app) == Some(folder);
            if !stays {
                // This ends the thread that waits on it.
                unsafe { libc::shutdown(listener.as_raw_fd(), libc::SHUT_RDWR) };
            }
            stays
        });
        found.retain(|app, _| !listening.contains_key(app));
        for (app, folder) in found {
            match listen(paths, &app, allowed, find) {
                Ok((listener, home)) => drop(listening.insert(app, (folder, listener, home))),
                Err(e) => eprintln!("{app}: {e}"),
            }
        }
        changes.wait().map_err(failed(&dir))?;
    }
}
fn listen(
    paths: &Paths,
    app: &str,
    allowed: fn(IpAddr) -> bool,
    find: Find,
) -> io::Result<(UnixListener, Option<Answering>)> {
    let path = socket(paths, app);
    // From before the proxy was restarted.
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let activity = Arc::new(Activity::open(paths, app)?);
    let answers = read_list(paths, app).map_err(io::Error::other)?.answers;
    let home = (!answers.is_empty()).then(|| {
        let run = paths.run.join("apps").join(app);
        let own = (app, folder(paths).join(app), run.as_path());
        Answering::start(own, &answers, activity.clone(), find)
    });
    let home = home.transpose()?;
    let listener = UnixListener::bind(&path)?;
    // The folder decides who gets this far.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
    let ours = listener.try_clone()?;
    let app: Arc<(Paths, String)> = Arc::new((paths.clone(), app.into()));
    thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            // Besides this one and those that are open, nobody has it.
            if Arc::strong_count(&app) > MOST {
                let _ = activity.record(Some(5));
                continue;
            }
            let activity = activity.clone();
            let app = app.clone();
            let _ = thread::Builder::new().spawn(move || {
                // The guest has been told why, and says it in its app's log.
                let _ = answer(stream, &app.0, &app.1, allowed, &activity);
            });
        }
    });
    Ok((ours, home))
}
enum Way {
    Out(TcpStream),
    Home(TcpStream),
    Datagrams(UdpSocket),
    App(UnixStream),
    /// Where the approved name has its certificate.
    Front(TcpStream),
}
fn answer(
    mut stream: UnixStream,
    paths: &Paths,
    app: &str,
    allowed: fn(IpAddr) -> bool,
    activity: &Activity,
) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut line = String::new();
    // Not a byte further than the line, since the stream itself comes next.
    BufReader::with_capacity(1, (&stream).take(1024)).read_line(&mut line)?;
    let dial: Dial = serde_json::from_str(&line)?;
    let way = way(&dial, paths, app, allowed);
    let _ = activity.record(Some(match &way {
        Ok(Way::Out(_)) => 2,
        Ok(Way::App(_) | Way::Front(_)) => 3,
        Ok(Way::Home(_) | Way::Datagrams(_)) => 6,
        Err(_) => 4,
    }));
    let reply = Dialled {
        ok: way.is_ok(),
        error: way.as_ref().err().cloned(),
    };
    writeln!(stream, "{}", serde_json::to_string(&reply)?)?;
    match way {
        Ok(Way::Out(to) | Way::Home(to)) => relay::run(stream, to, relay::IDLE),
        Ok(Way::Datagrams(to)) => home::carry(stream, &to, packets::QUIET),
        Ok(Way::App(to)) => relay::run(stream, to, relay::IDLE),
        Ok(Way::Front(mut to)) => {
            let hello = greeting(&stream, &dial.host).inspect_err(|_| {
                let _ = activity.record(Some(4));
            })?;
            to.set_write_timeout(Some(PATIENCE))?;
            to.write_all(&hello)?;
            relay::run(stream, to, relay::IDLE)
        }
        Err(_) => Ok(()),
    }
}
/// Reads the start of a TLS connection and gives it back when it asks for `name`. The dashboard and
/// other apps are behind the same port, and only this name was approved.
fn greeting(mut stream: &UnixStream, name: &str) -> io::Result<Vec<u8>> {
    const LONGEST: usize = 64 << 10;
    let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
    let mut acceptor = Acceptor::default();
    let (mut all, mut buffer) = (vec![], [0; 4096]);
    while all.len() < LONGEST {
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        all.extend_from_slice(&buffer[..n]);
        let mut new = &buffer[..n];
        while !new.is_empty() {
            // An alert can end it before any greeting.
            if acceptor.read_tls(&mut new)? == 0 {
                return Err(refused());
            }
            if let Some(hello) = acceptor.accept().map_err(|_| refused())? {
                let asked = hello.client_hello().server_name().map(str::to_owned);
                return asked
                    .filter(|asked| asked.eq_ignore_ascii_case(name))
                    .map(|_| all)
                    .ok_or_else(refused);
            }
        }
    }
    Err(refused())
}
fn read_list(paths: &Paths, app: &str) -> Result<List> {
    let list = folder(paths).join(app).join(LIST);
    let list = fs::read(&list).map_err(failed(&list))?;
    serde_json::from_slice(&list).map_err(|e| e.to_string())
}
fn way(dial: &Dial, paths: &Paths, app: &str, allowed: fn(IpAddr) -> bool) -> Result<Way> {
    let list = read_list(paths, app)?;
    let (host, port) = (dial.host.as_str(), dial.port);
    let device = list.reach.iter().find_map(|reach| match *reach {
        Reach::Home { address, port, udp } => {
            ((port, udp) == (dial.port, dial.udp) && address.to_string() == host).then_some(address)
        }
        _ => None,
    });
    match device {
        Some(device) if dial.udp => return home::datagrams(device, port).map(Way::Datagrams),
        Some(device) => return home::connect(device, port).map(Way::Home),
        None if dial.udp => return Err("The app may not reach this.".into()),
        None => (),
    }
    if let Some((place, tls)) = shared(&list, host, port) {
        let socket = paths
            .run
            .join("apps")
            .join(&place.app)
            .join(shared_socket(place.port));
        let gone = || format!("{}, which provides it, isn't running.", place.app);
        if tls {
            // Something may still answer at the name of an app that was removed.
            return match socket.exists() {
                true => front(paths, host, port).map(Way::Front),
                false => Err(gone()),
            };
        }
        return UnixStream::connect(socket)
            .map(Way::App)
            .map_err(|_| gone());
    }
    if host.strip_suffix(SUFFIX).is_some() || aliased(&list, host) {
        return Err("The app may not reach this.".into());
    }
    let listed = list.reach.iter().any(
        |r| matches!(r, Reach::Host { host: h, port: p } if (h == "*" || h == host) && *p == port),
    );
    if !listed {
        return Err("The app may not reach this. Its file has to list it under `outbound`.".into());
    }
    let none = "It has no public address, and apps may not reach private ones.";
    connect(host, port, allowed, none).map(Way::Out)
}
fn connect(host: &str, port: u16, allowed: fn(IpAddr) -> bool, none: &str) -> Result<TcpStream> {
    let found = (host, port)
        .to_socket_addrs()
        .map_err(|_| "There is no such name.")?;
    let found: Vec<_> = found.filter(|a| allowed(a.ip())).collect();
    let mut error = none.to_string();
    // The very address that was checked, so that asking twice can't give another one.
    for address in found.iter().take(4) {
        match TcpStream::connect_timeout(address, PATIENCE) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => error = format!("It doesn't answer: {e}."),
        }
    }
    Err(error)
}
/// Connects to where a browser finds this name. The app behind it speaks plain HTTP, so only there is
/// the certificate that the app who asks will check.
fn front(paths: &Paths, host: &str, port: u16) -> Result<TcpStream> {
    let ours = fs::read(folder(paths).join(LISTENER))
        .ok()
        .and_then(|text| serde_json::from_slice::<Listener>(&text).ok())
        .filter(|listener| listener.names.iter().any(|name| name == host));
    let none = "Its name leads to no server.";
    match ours {
        // It may have another port than the outside, and few home routers lead back in.
        Some(listener) => connect("127.0.0.1", listener.port, |ip| ip.is_loopback(), none),
        None => connect(host, port, may_be_front, none),
    }
}
/// The owner's own proxy can be on this box, at home or on the internet. It is never at an address
/// that only means something on one link, where clouds hand out credentials.
fn may_be_front(address: IpAddr) -> bool {
    let address = address.to_canonical();
    let link_local = match address {
        IpAddr::V4(ip) => ip.is_link_local() || ip.is_broadcast(),
        IpAddr::V6(ip) => ip.is_unicast_link_local(),
    };
    !(link_local || address.is_unspecified() || address.is_multicast())
}
/// Whether an address is on the internet, and not on this box or the network it is in.
pub fn public(address: IpAddr) -> bool {
    let global = match address {
        IpAddr::V4(ip) => global4(ip),
        IpAddr::V6(ip) => global6(ip),
    };
    // Without knowing our own networks, nothing is certainly outside them.
    global && networks().is_ok_and(|all| !all.iter().any(|n| n.contains(address)))
}
fn global4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        // Between a provider and its customers.
        || (a == 100 && (64..128).contains(&b))
        || (a, b, c) == (192, 0, 0)
        || (a, b, c) == (192, 88, 99)
        || (a == 198 && (18..20).contains(&b))
        // Multicast and reserved.
        || a >= 224)
}
fn global6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    // All public addresses are in here. Those left out carry an IPv4 address or are for documents.
    a & 0xe000 == 0x2000
        && !(a == 0x2001 && b < 0x200)
        && !(a == 0x2001 && b == 0xdb8)
        && a != 0x2002
        && !(a == 0x3fff && b < 0x1000)
}
pub(crate) struct Network {
    pub(crate) address: IpAddr,
    mask: IpAddr,
}
impl Network {
    fn contains(&self, other: IpAddr) -> bool {
        match (self.address, self.mask, other) {
            (IpAddr::V4(a), IpAddr::V4(m), IpAddr::V4(o)) => a & m == o & m,
            (IpAddr::V6(a), IpAddr::V6(m), IpAddr::V6(o)) => a & m == o & m,
            _ => false,
        }
    }
}
/// The networks this box is in. A public address can be one of its neighbours at home.
pub(crate) fn networks() -> io::Result<Vec<Network>> {
    let mut all = vec![];
    unsafe {
        let mut first = std::ptr::null_mut();
        if libc::getifaddrs(&mut first) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut next = first;
        while let Some(one) = next.as_ref() {
            next = one.ifa_next;
            let (Some(address), Some(mask)) = (one.ifa_addr.as_ref(), one.ifa_netmask.as_ref())
            else {
                continue;
            };
            // A Mac's mask may not say its own kind.
            let kind = i32::from(address.sa_family);
            if let (Some(address), Some(mask)) = (read(address, kind), read(mask, kind)) {
                all.push(Network { address, mask });
            }
        }
        libc::freeifaddrs(first);
    }
    Ok(all)
}
/// `from` has to be followed by the rest of what it is the start of.
unsafe fn read(from: *const libc::sockaddr, kind: i32) -> Option<IpAddr> {
    use std::mem::offset_of;
    let (start, length) = match kind {
        libc::AF_INET => (offset_of!(libc::sockaddr_in, sin_addr), 4),
        libc::AF_INET6 => (offset_of!(libc::sockaddr_in6, sin6_addr), 16),
        _ => return None,
    };
    #[cfg(target_os = "linux")]
    let there = start + length;
    // A Mac leaves out the zeros at the end of a mask, and says how much is there.
    #[cfg(not(target_os = "linux"))]
    let there = unsafe { usize::from((*from).sa_len) };
    let mut bytes = [0u8; 16];
    let count = there.saturating_sub(start).min(length);
    unsafe {
        std::ptr::copy_nonoverlapping(from.cast::<u8>().add(start), bytes.as_mut_ptr(), count);
    }
    Some(if length == 4 {
        IpAddr::from([bytes[0], bytes[1], bytes[2], bytes[3]])
    } else {
        IpAddr::from(bytes)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rustls::{
        ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection,
        crypto::{CryptoProvider, ring},
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    };
    use std::net::TcpListener;
    use trine_core::vm::Alias;

    #[expect(
        deprecated,
        reason = "rustls 0.23 marks ring as lacking post-quantum support"
    )]
    fn crypto() -> Arc<CryptoProvider> {
        Arc::new(ring::default_provider())
    }
    /// An HTTPS page on loopback that answers `text`, with a certificate for `name`.
    pub(crate) fn secure_page(name: &str, text: &'static str) -> (u16, CertificateDer<'static>) {
        let pair = rcgen::generate_simple_self_signed(vec![name.into()]).unwrap();
        let cert = pair.cert.der().clone();
        let key = PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der());
        let config = ServerConfig::builder_with_provider(crypto())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key.into())
            .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut tls = ServerConnection::new(config.clone()).unwrap();
                let mut page = rustls::Stream::new(&mut tls, &mut stream);
                let _ = page.write_all(text.as_bytes());
                page.conn.send_close_notify();
                let _ = page.flush();
            }
        });
        (port, cert)
    }
    /// What an app reads at `https://<name>` when it trusts only `cert`.
    pub(crate) fn visit(
        mut stream: impl Read + Write,
        name: &str,
        cert: &CertificateDer<'static>,
    ) -> io::Result<String> {
        let mut roots = RootCertStore::empty();
        roots.add(cert.clone()).unwrap();
        let config = ClientConfig::builder_with_provider(crypto())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = name.to_owned().try_into().unwrap();
        let mut tls = ClientConnection::new(Arc::new(config), name).unwrap();
        let mut text = String::new();
        rustls::Stream::new(&mut tls, &mut stream).read_to_string(&mut text)?;
        Ok(text)
    }
    /// The list of an app that may use `pocket-id` as `oidc`.
    pub(crate) fn signs_in_at(alias: Alias) -> List {
        let place = Place {
            app: "pocket-id".into(),
            port: 1411,
        };
        List {
            reach: vec![Reach::app("oidc", 1411, Some(alias))],
            answers: vec![],
            uses: [("oidc".into(), place)].into(),
        }
    }
    /// The provider's own port, which speaks plain HTTP.
    pub(crate) fn pocket_id(paths: &Paths) -> PathBuf {
        let socket = paths.run.join("apps/pocket-id").join(shared_socket(1411));
        fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let provider = UnixListener::bind(&socket).unwrap();
        thread::spawn(move || {
            for mut stream in provider.incoming().flatten() {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        socket
    }
    pub(crate) fn write_list(paths: &Paths, app: &str, list: &List) {
        let dir = folder(paths).join(app);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(LIST), serde_json::to_vec(list).unwrap()).unwrap();
    }
    /// The app's side of a connection, or why there is none.
    fn dial(paths: &Paths, app: &str, host: &str, port: u16) -> Result<UnixStream> {
        ask(
            paths,
            app,
            Dial {
                host: host.into(),
                port,
                udp: false,
            },
        )
    }
    fn ask(paths: &Paths, app: &str, dial: Dial) -> Result<UnixStream> {
        let (mut client, server) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        let (paths, app) = (paths.clone(), app.to_string());
        thread::spawn(move || {
            let activity = Activity::open(&paths, &app).unwrap();
            answer(server, &paths, &app, public, &activity)
        });
        writeln!(client, "{}", serde_json::to_string(&dial).unwrap()).unwrap();
        let mut line = String::new();
        BufReader::with_capacity(1, &client)
            .read_line(&mut line)
            .unwrap();
        let reply: Dialled = serde_json::from_str(&line).unwrap();
        reply.error.map_or(Ok(client), Err)
    }

    const SIGN_IN: &str = "pocket-id.home.example.org";
    fn secure(host: &str, port: u16) -> Alias {
        Alias {
            host: host.into(),
            port,
            tls: true,
        }
    }
    pub(crate) fn place() -> (tempfile::TempDir, Paths) {
        // macOS may provide a TMPDIR too long for a nested Unix socket.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let paths = Paths::inside(dir.path());
        (dir, paths)
    }

    #[test]
    fn an_https_alias_ends_at_the_listener_with_its_certificate() {
        let (_dir, paths) = place();
        let socket = pocket_id(&paths);
        write_list(&paths, "vault", &signs_in_at(secure(SIGN_IN, 443)));
        write_list(&paths, "other", &List::default());
        let (port, cert) = secure_page(SIGN_IN, "sign in");
        https_listener(
            &paths,
            port,
            vec!["home.example.org".into(), SIGN_IN.into()],
        )
        .unwrap();

        let stream = dial(&paths, "vault", SIGN_IN, 443).unwrap();
        assert_eq!(visit(stream, SIGN_IN, &cert).unwrap(), "sign in");
        // The name inside still leads to the app itself.
        let mut stream = dial(&paths, "vault", "oidc.trine.internal", 1411).unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        assert!(text.starts_with("HTTP/1.1 400"));

        // The listener serves the dashboard too, and is on a port of this box.
        for (app, host, port) in [
            ("vault", "home.example.org", 443),
            ("vault", SIGN_IN, port),
            ("vault", SIGN_IN, 80),
            ("vault", "127.0.0.1", port),
            ("vault", "localhost", port),
            ("other", SIGN_IN, 443),
        ] {
            let refused = dial(&paths, app, host, port).unwrap_err();
            assert!(refused.contains("may not"), "{app} {host}:{port} {refused}");
        }
        // An app that was removed gives nothing, even if its name still leads somewhere.
        fs::remove_file(socket).unwrap();
        let gone = dial(&paths, "vault", SIGN_IN, 443).unwrap_err();
        assert!(gone.contains("isn't running"), "{gone}");
    }
    #[test]
    fn an_https_alias_carries_only_tls_for_the_approved_name() {
        let (_dir, paths) = place();
        pocket_id(&paths);
        write_list(&paths, "vault", &signs_in_at(secure(SIGN_IN, 443)));
        // As if it were the dashboard's. It would answer anyone who gets through.
        let (port, cert) = secure_page("home.example.org", "dashboard");
        https_listener(&paths, port, vec![SIGN_IN.into()]).unwrap();
        let stream = dial(&paths, "vault", SIGN_IN, 443).unwrap();
        assert!(visit(stream, "home.example.org", &cert).is_err());
        assert_eq!(
            network_activity(&paths, "vault").unwrap()["denied_or_failed"],
            1
        );
        for plain in [
            &b"GET / HTTP/1.1\r\nHost: home.example.org\r\n\r\n"[..],
            // It says goodbye before it says hello.
            b"\x15\x03\x03\0\x02\x01\0\x16\x03\x01",
            b"",
        ] {
            let mut stream = dial(&paths, "vault", SIGN_IN, 443).unwrap();
            stream.write_all(plain).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            let mut text = vec![];
            let _ = stream.read_to_end(&mut text);
            assert!(text.is_empty(), "{text:?}");
        }
    }
    #[test]
    fn a_greeting_in_pieces_is_passed_on_whole() {
        struct Slow(UnixStream);
        impl Read for Slow {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.0.read(buffer)
            }
        }
        impl Write for Slow {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                for byte in bytes {
                    self.0.write_all(&[*byte])?;
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let (_dir, paths) = place();
        pocket_id(&paths);
        write_list(&paths, "vault", &signs_in_at(secure(SIGN_IN, 443)));
        let (port, cert) = secure_page(SIGN_IN, "sign in");
        https_listener(&paths, port, vec![SIGN_IN.into()]).unwrap();
        let stream = Slow(dial(&paths, "vault", SIGN_IN, 443).unwrap());
        assert_eq!(visit(stream, SIGN_IN, &cert).unwrap(), "sign in");
    }
    #[test]
    fn a_running_app_follows_the_https_setting() {
        let (_dir, paths) = place();
        pocket_id(&paths);
        // Where a browser on this box finds the name: the owner's own proxy.
        let (outside, own) = secure_page("localhost", "own proxy");
        write_list(&paths, "vault", &signs_in_at(secure("localhost", outside)));
        let visit = |cert: &CertificateDer<'static>| {
            let stream = dial(&paths, "vault", "localhost", outside)?;
            visit(stream, "localhost", cert).map_err(|e| e.to_string())
        };
        assert_eq!(visit(&own).unwrap(), "own proxy");
        for text in ["one listener", "on another port"] {
            let (port, cert) = secure_page("localhost", text);
            https_listener(&paths, port, vec!["localhost".into()]).unwrap();
            assert_eq!(visit(&cert).unwrap(), text);
        }
        // The listener stays, but no longer serves this app.
        let (port, _) = secure_page("home.example.org", "dashboard");
        https_listener(&paths, port, vec!["home.example.org".into()]).unwrap();
        assert_eq!(visit(&own).unwrap(), "own proxy");
        // Closed ports aren't replaced by a guess.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        https_listener(&paths, port, vec!["localhost".into()]).unwrap();
        assert!(visit(&own).unwrap_err().contains("doesn't answer"));
        https_listener(&paths, port, vec![]).unwrap();
        assert!(!folder(&paths).join(LISTENER).exists());
        assert_eq!(visit(&own).unwrap(), "own proxy");
    }
    #[test]
    fn a_front_door_is_never_at_a_link_local_address() {
        for ip in [
            "127.0.0.1",
            "192.168.1.5",
            "100.64.9.1",
            "1.1.1.1",
            "fd00::1",
        ] {
            assert!(may_be_front(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "0.0.0.0",
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!may_be_front(ip.parse().unwrap()), "{ip}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_app_reaches_only_the_devices_in_its_list_and_never_this_server() {
        let Some(_others) = crate::home::tests::alone() else {
            return;
        };
        let (_dir, paths) = place();
        let device = |address: &str, port, udp| Reach::Home {
            address: address.parse().unwrap(),
            port,
            udp,
        };
        let list = List {
            reach: vec![
                device("192.168.1.20", 443, false),
                device("192.168.1.20", 6668, true),
                device("192.168.1.20", 444, false),
                device("192.168.1.5", 22, false),
                device("192.168.1.5", 53, true),
                // As if the check of the app's file had let it through.
                device("8.8.8.8", 53, true),
            ],
            ..List::default()
        };
        write_list(&paths, "lamps", &list);
        let star = Reach::Host {
            host: "*".into(),
            port: 443,
        };
        write_list(
            &paths,
            "other",
            &List {
                reach: vec![star],
                ..List::default()
            },
        );
        let lamp = TcpListener::bind("192.168.1.20:443").unwrap();
        let _own = TcpListener::bind("192.168.1.5:22").unwrap();
        let sensor = UdpSocket::bind("192.168.1.20:6668").unwrap();
        let ask = |app: &str, host: &str, port, udp| {
            let host = host.into();
            ask(&paths, app, Dial { host, port, udp })
        };

        let mut stream = ask("lamps", "192.168.1.20", 443, false).unwrap();
        lamp.accept().unwrap().0.write_all(b"on").unwrap();
        let mut text = [0; 2];
        stream.read_exact(&mut text).unwrap();
        assert_eq!(&text, b"on");
        let connected = network_activity(&paths, "lamps").unwrap();
        assert_eq!(connected["home_connected"], 1);

        let mut stream = ask("lamps", "192.168.1.20", 6668, true).unwrap();
        packets::send(&mut stream, None, b"how warm").unwrap();
        let mut text = [0; 32];
        let (length, from) = sensor.recv_from(&mut text).unwrap();
        assert_eq!(&text[..length], b"how warm");
        // Only the one that was asked can answer.
        let other = UdpSocket::bind("192.168.1.20:6669").unwrap();
        other.send_to(b"very", from).unwrap();
        sensor.send_to(b"21", from).unwrap();
        assert_eq!(packets::receive(&mut stream).unwrap(), b"21");

        for (app, host, port, udp, why) in [
            ("lamps", "192.168.1.20", 443, true, "may not reach this"),
            ("lamps", "192.168.1.20", 6668, false, "may not reach this"),
            ("lamps", "192.168.1.21", 443, false, "may not reach this"),
            ("lamps", "192.168.1.5", 22, false, "own address"),
            ("lamps", "192.168.1.5", 53, true, "own address"),
            ("lamps", "8.8.8.8", 53, true, "isn't a device"),
            ("lamps", "192.168.1.20", 444, false, "doesn't answer"),
            ("other", "192.168.1.20", 443, false, "private"),
            ("other", "192.168.1.20", 443, true, "may not reach this"),
        ] {
            let refused = ask(app, host, port, udp).unwrap_err();
            assert!(refused.contains(why), "{host}:{port} {udp}: {refused}");
        }
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn an_app_doesnt_start_without_its_port_at_home() {
        let Some(_others) = crate::home::tests::alone() else {
            return;
        };
        let (_dir, paths) = place();
        fs::create_dir_all(folder(&paths)).unwrap();
        let find: Find = || Some(Ipv4Addr::new(192, 168, 1, 5));
        let proxy = paths.clone();
        thread::spawn(move || proxy_at(&proxy, public, find));
        let list = List {
            answers: vec![Answer {
                port: 53,
                inside: 5300,
                udp: false,
            }],
            ..List::default()
        };
        // What listens on loopback, as some systems do on this port, is no trouble.
        let _stub = TcpListener::bind("127.0.0.53:53").unwrap();
        let taken = TcpListener::bind("192.168.1.5:53").unwrap();
        assert_eq!(
            open(&paths, "dns", &list, (0, 0)).unwrap_err(),
            "Port 53 at home is taken by another program on this server."
        );
        assert!(!folder(&paths).join("dns").exists());
        drop(taken);
        // One after the other, as when it is started again.
        for _ in 0..3 {
            open(&paths, "dns", &list, (0, 0)).unwrap();
            assert!(TcpStream::connect("192.168.1.5:53").is_ok());
        }
        close(&paths, "dns").unwrap();
        let until = Instant::now() + PATIENCE;
        while TcpStream::connect("192.168.1.5:53").is_ok() {
            assert!(Instant::now() < until, "it still listens");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn only_the_internet_is_public() {
        for ip in [
            "0.0.0.0",
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.2.4",
            "192.168.1.1",
            "100.64.9.1",
            "224.10.0.1",
            "198.19.0.1",
            "192.0.2.1",
            "192.0.0.8",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:10.0.0.1",
            "::ffff:8.8.8.8",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "2001::1",
            "2001:db8::1",
            "::7f00:1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "100.63.0.1",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }
    #[test]
    fn neighbours_are_not_public() {
        let home = Network {
            address: "2a02:8108:1:2::5".parse().unwrap(),
            mask: "ffff:ffff:ffff:ffff::".parse().unwrap(),
        };
        assert!(home.contains("2a02:8108:1:2:aaaa::9".parse().unwrap()));
        assert!(!home.contains("2a02:8108:1:3::9".parse().unwrap()));
        assert!(
            networks()
                .unwrap()
                .iter()
                .any(|n| n.contains([127, 0, 0, 1].into()))
        );
    }
    #[test]
    fn each_app_reaches_only_its_own_list() {
        // macOS may provide a TMPDIR too long for a nested Unix socket.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let paths = Paths::inside(dir.path());
        fs::create_dir_all(folder(&paths)).unwrap();
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = web.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut stream in web.incoming().flatten() {
                let mut text = String::new();
                stream.read_to_string(&mut text).unwrap();
                write!(stream, "got {text}").unwrap();
            }
        });
        let host = |host: &str, port| Reach::Host {
            host: host.into(),
            port,
        };
        let smtp = Reach::app("smtp", 25, None);
        for (app, reach) in [
            ("one", vec![host("localhost", port), smtp]),
            ("two", vec![host("*", 1)]),
        ] {
            let place = Place {
                app: "mail".into(),
                port: 25,
            };
            let list = List {
                reach,
                answers: vec![],
                uses: [("smtp".into(), place)].into(),
            };
            fs::create_dir(folder(&paths).join(app)).unwrap();
            let text = serde_json::to_vec(&list).unwrap();
            fs::write(folder(&paths).join(app).join(LIST), text).unwrap();
        }
        let shared = paths.run.join("apps/mail/shared");
        fs::create_dir_all(&shared).unwrap();
        let mail = UnixListener::bind(shared.join("port-25.sock")).unwrap();
        thread::spawn(move || mail.accept().unwrap().0.write_all(b"220").unwrap());

        let activity: HashMap<_, _> = ["one", "two"]
            .into_iter()
            .map(|name| (name, Arc::new(Activity::open(&paths, name).unwrap())))
            .collect();
        let ask = |app: &str, host: &str, port: u16, allowed: fn(IpAddr) -> bool| {
            let (mut client, server) = UnixStream::pair().unwrap();
            let (paths, app) = (paths.clone(), app.to_string());
            let counters = activity[app.as_str()].clone();
            thread::spawn(move || answer(server, &paths, &app, allowed, &counters));
            let dial = Dial {
                host: host.into(),
                port,
                udp: false,
            };
            writeln!(client, "{}", serde_json::to_string(&dial).unwrap()).unwrap();
            let mut from = BufReader::new(&client);
            let mut text = String::new();
            from.read_line(&mut text).unwrap();
            if text.contains("true") {
                (&client).write_all(b"hello").unwrap();
                client.shutdown(std::net::Shutdown::Write).unwrap();
                from.read_to_string(&mut text).unwrap();
            }
            text
        };
        let any = |_: IpAddr| true;
        assert_eq!(
            ask("one", "localhost", port, any),
            "{\"ok\":true}\ngot hello"
        );
        assert!(ask("one", "localhost", port, public).contains("private"));
        assert!(ask("one", "localhost", port + 1, any).contains("may not"));
        assert!(ask("one", "example.com", port, any).contains("may not"));
        assert!(ask("two", "localhost", port, any).contains("may not"));
        assert!(ask("two", "smtp.trine.internal", 25, any).contains("may not"));
        let one = network_activity(&paths, "one").unwrap();
        assert_eq!(one["internet_connected"], 1);
        assert_eq!(one["denied_or_failed"], 3);
        assert_eq!(
            network_activity(&paths, "two").unwrap()["denied_or_failed"],
            2
        );
        assert!(!one.to_string().contains("example.com"));
        assert_eq!(
            ask("one", "smtp.trine.internal", 25, any),
            "{\"ok\":true}\n220"
        );
        assert!(ask("one", "imap.trine.internal", 25, any).contains("may not"));
        dir.close().unwrap();
    }
    #[test]
    fn approved_web_aliases_reach_the_shared_socket() {
        // macOS may provide a TMPDIR too long for a nested Unix socket.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let paths = Paths::inside(dir.path());
        fs::create_dir_all(folder(&paths)).unwrap();
        let alias = Alias {
            host: "pocket-id.localhost".into(),
            port: 7474,
            tls: false,
        };
        let oidc = Reach::app("oidc", 1411, Some(alias.clone()));
        for (app, reach, uses) in [
            (
                "vault",
                vec![oidc.clone()],
                [(
                    "oidc".into(),
                    Place {
                        app: "pocket-id".into(),
                        port: 1411,
                    },
                )]
                .into(),
            ),
            ("other", vec![], BTreeMap::new()),
            (
                "listed",
                vec![Reach::Host {
                    host: "pocket-id.localhost".into(),
                    port: 7474,
                }],
                BTreeMap::new(),
            ),
        ] {
            let list = List {
                reach,
                uses,
                answers: vec![],
            };
            fs::create_dir(folder(&paths).join(app)).unwrap();
            fs::write(
                folder(&paths).join(app).join(LIST),
                serde_json::to_vec(&list).unwrap(),
            )
            .unwrap();
        }
        let shared = paths.run.join("apps/pocket-id/shared");
        fs::create_dir_all(&shared).unwrap();
        let provider = UnixListener::bind(shared.join("port-1411.sock")).unwrap();
        thread::spawn(move || {
            for mut stream in provider.incoming().flatten() {
                stream.write_all(b"oidc").unwrap();
            }
        });
        let activity: HashMap<_, _> = ["vault", "other", "listed"]
            .into_iter()
            .map(|name| (name, Arc::new(Activity::open(&paths, name).unwrap())))
            .collect();
        let ask = |app: &str, host: &str, port: u16, allowed: fn(IpAddr) -> bool| {
            let (mut client, server) = UnixStream::pair().unwrap();
            let (paths, app) = (paths.clone(), app.to_string());
            let counters = activity[app.as_str()].clone();
            thread::spawn(move || answer(server, &paths, &app, allowed, &counters));
            let dial = Dial {
                host: host.into(),
                port,
                udp: false,
            };
            writeln!(client, "{}", serde_json::to_string(&dial).unwrap()).unwrap();
            let mut from = BufReader::new(&client);
            let mut text = String::new();
            from.read_line(&mut text).unwrap();
            if text.contains("true") {
                from.read_to_string(&mut text).unwrap();
            }
            text
        };
        let any = |_: IpAddr| true;
        assert_eq!(
            ask("vault", "pocket-id.localhost", 7474, public),
            "{\"ok\":true}\noidc"
        );
        assert_eq!(
            ask("vault", "oidc.trine.internal", 1411, public),
            "{\"ok\":true}\noidc"
        );
        assert!(ask("vault", "pocket-id.localhost", 7475, any).contains("may not"));
        assert!(ask("vault", "other.localhost", 7474, any).contains("may not"));
        assert!(ask("other", "pocket-id.localhost", 7474, any).contains("may not"));
        let listed = ask("listed", "pocket-id.localhost", 7474, public);
        assert!(!listed.contains("\"ok\":true"), "{listed}");
        assert!(
            listed.contains("private") || listed.contains("no such name"),
            "{listed}"
        );
        dir.close().unwrap();
    }
}

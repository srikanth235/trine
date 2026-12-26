//! The only way out for apps: the proxy that decides what each may reach.
//!
//! Each app has a folder with a socket that only its own VM can see, so which socket a connection
//! arrives on says which app is asking. The app's list is next to it, written by the engine.
use crate::{disks::failed, system::Changes};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream, ToSocketAddrs},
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
    host::Result,
    manifest::is_name,
    paths::Paths,
    relay,
    vm::{Dial, Dialled, Reach, shared_socket},
};

// One fixed-size record per listener. No guest-supplied names, URLs, payloads
// or error text leave the proxy. An old handler only holds its own inode.
const ACTIVITY: &str = "activity";
const COUNTERS: usize = 6;
struct Activity {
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
    fn open(paths: &Paths, app: &str) -> io::Result<Self> {
        let path = folder(paths).join(app).join(ACTIVITY);
        let _ = fs::remove_file(&path);
        let file = fs::OpenOptions::new()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(path)?;
        let activity = Self {
            file,
            totals: Mutex::new([epoch(), 0, 0, 0, 0, 0]),
        };
        activity.record(None)?;
        Ok(activity)
    }
    fn record(&self, event: Option<usize>) -> io::Result<()> {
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
        "at_capacity":counts.next(),"connection_limit":MOST}),
    )
}

const SOCKET: &str = "dial.sock";
const LIST: &str = "reach.json";
const SUFFIX: &str = ".trine.internal";
/// Connections one app may have open.
const MOST: usize = 256;
const PATIENCE: Duration = Duration::from_secs(10);

/// What one app may reach.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct List {
    pub reach: Vec<Reach>,
    /// Where the shared ports in `reach` are.
    pub uses: BTreeMap<String, Place>,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Place {
    pub app: String,
    pub port: u16,
}
/// The approved shared socket for `<service>.trine.internal` or a provider's web alias.
fn shared<'a>(list: &'a List, host: &str, port: u16) -> Option<&'a Place> {
    let place = if let Some(service) = host.strip_suffix(SUFFIX) {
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
        allowed.then(|| list.uses.get(service)).flatten()
    } else {
        list.reach.iter().find_map(|reach| match reach {
            Reach::App {
                service,
                alias: Some(alias),
                ..
            } if alias.host == host && alias.port == port => list.uses.get(service),
            _ => None,
        })
    };
    place.filter(|place| is_name(&place.app) && place.port != 0)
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

/// Lets an app out. Returns when the proxy is listening.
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
    Ok(())
}
pub fn close(paths: &Paths, app: &str) -> Result {
    let dir = folder(paths).join(app);
    match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(&dir)(e)),
        _ => Ok(()),
    }
}

/// Runs the proxy until the process is told to stop.
pub fn proxy(paths: &Paths) -> Result {
    proxy_with(paths, public)
}
/// The same, with another idea of which addresses apps may reach. For tests.
pub fn proxy_with(paths: &Paths, allowed: fn(IpAddr) -> bool) -> Result {
    let dir = folder(paths);
    let mut changes = Changes::of(&dir).map_err(failed(&dir))?;
    let mut listening: HashMap<String, (u64, UnixListener)> = HashMap::new();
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
        listening.retain(|app, (folder, listener)| {
            let stays = found.get(app) == Some(folder);
            if !stays {
                // This ends the thread that waits on it.
                unsafe { libc::shutdown(listener.as_raw_fd(), libc::SHUT_RDWR) };
            }
            stays
        });
        found.retain(|app, _| !listening.contains_key(app));
        for (app, folder) in found {
            match listen(paths, &app, allowed) {
                Ok(listener) => drop(listening.insert(app, (folder, listener))),
                Err(e) => eprintln!("{app}: {e}"),
            }
        }
        changes.wait().map_err(failed(&dir))?;
    }
}
fn listen(paths: &Paths, app: &str, allowed: fn(IpAddr) -> bool) -> io::Result<UnixListener> {
    let path = socket(paths, app);
    // From before the proxy was restarted.
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    // The folder decides who gets this far.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
    let ours = listener.try_clone()?;
    let activity = Arc::new(Activity::open(paths, app)?);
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
    Ok(ours)
}
enum Way {
    Out(TcpStream),
    App(UnixStream),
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
        Ok(Way::App(_)) => 3,
        Err(_) => 4,
    }));
    let reply = Dialled {
        ok: way.is_ok(),
        error: way.as_ref().err().cloned(),
    };
    writeln!(stream, "{}", serde_json::to_string(&reply)?)?;
    match way {
        Ok(Way::Out(to)) => relay::run(stream, to, relay::IDLE),
        Ok(Way::App(to)) => relay::run(stream, to, relay::IDLE),
        Err(_) => Ok(()),
    }
}
fn way(dial: &Dial, paths: &Paths, app: &str, allowed: fn(IpAddr) -> bool) -> Result<Way> {
    let list = folder(paths).join(app).join(LIST);
    let list = fs::read(&list).map_err(failed(&list))?;
    let list: List = serde_json::from_slice(&list).map_err(|e| e.to_string())?;
    let (host, port) = (dial.host.as_str(), dial.port);
    if let Some(place) = shared(&list, host, port) {
        let socket = paths
            .run
            .join("apps")
            .join(&place.app)
            .join(shared_socket(place.port));
        return UnixStream::connect(socket)
            .map(Way::App)
            .map_err(|_| format!("{}, which provides it, isn't running.", place.app));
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
    let found = (host, port)
        .to_socket_addrs()
        .map_err(|_| "There is no such name.")?;
    let found: Vec<_> = found.filter(|a| allowed(a.ip())).collect();
    let mut error = "It has no public address, and apps may not reach private ones.".to_string();
    // The very address that was checked, so that asking twice can't give another one.
    for address in found.iter().take(4) {
        match TcpStream::connect_timeout(address, PATIENCE) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(Way::Out(stream));
            }
            Err(e) => error = format!("It doesn't answer: {e}."),
        }
    }
    Err(error)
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
struct Network {
    address: IpAddr,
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
fn networks() -> io::Result<Vec<Network>> {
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
mod tests {
    use super::*;
    use std::net::TcpListener;
    use trine_core::vm::Alias;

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
            let list = List { reach, uses };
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

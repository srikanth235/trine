//! The only way out for apps: the proxy that decides what each may reach.
//!
//! Each app has a folder with a socket that only its own VM can see, so which socket a connection
//! arrives on says which app is asking. The app's list is next to it, written by the engine.
use crate::disks::failed;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::CString,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream, ToSocketAddrs},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, PermissionsExt, chown},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::Arc,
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
            return Err(
                "The outbound proxy isn't running. See `journalctl -u trine-proxy`.".into(),
            );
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
    let watch = watch(&dir).map_err(failed(&dir))?;
    let mut listening: HashMap<String, (u64, UnixListener)> = HashMap::new();
    let mut events = fs::File::from(watch);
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
        // Waits for the next change. What it was doesn't matter.
        let _ = events.read(&mut [0; 4096]).map_err(failed(&dir))?;
    }
}
fn watch(dir: &Path) -> io::Result<OwnedFd> {
    let path = CString::new(dir.as_os_str().as_bytes())?;
    let mask = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE;
    unsafe {
        let fd = libc::inotify_init1(libc::IN_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd);
        if libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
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
    let app: Arc<(Paths, String)> = Arc::new((paths.clone(), app.into()));
    thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            // Besides this one and those that are open, nobody has it.
            if Arc::strong_count(&app) > MOST {
                continue;
            }
            let app = app.clone();
            let _ = thread::Builder::new().spawn(move || {
                if let Err(e) = answer(stream, &app.0, &app.1, allowed) {
                    println!("{}: {e}", app.1);
                }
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
) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut line = String::new();
    // Not a byte further than the line, since the stream itself comes next.
    BufReader::with_capacity(1, (&stream).take(1024)).read_line(&mut line)?;
    let dial: Dial = serde_json::from_str(&line)?;
    let way = way(&dial, paths, app, allowed);
    let reply = Dialled {
        ok: way.is_ok(),
        error: way.as_ref().err().cloned(),
    };
    writeln!(stream, "{}", serde_json::to_string(&reply)?)?;
    // Ends on either side are ordinary from here on.
    let _ = match way {
        Ok(Way::Out(to)) => relay::run(stream, to, relay::IDLE),
        Ok(Way::App(to)) => relay::run(stream, to, relay::IDLE),
        Err(e) => {
            let (host, port) = (dial.host.escape_debug(), dial.port);
            return Err(io::Error::other(format!("{host}:{port}: {e}")));
        }
    };
    Ok(())
}
fn way(dial: &Dial, paths: &Paths, app: &str, allowed: fn(IpAddr) -> bool) -> Result<Way> {
    let list = folder(paths).join(app).join(LIST);
    let list = fs::read(&list).map_err(failed(&list))?;
    let list: List = serde_json::from_slice(&list).map_err(|e| e.to_string())?;
    let (host, port) = (dial.host.as_str(), dial.port);
    if let Some(service) = host.strip_suffix(SUFFIX) {
        let wanted = Reach::App {
            service: service.into(),
            port,
        };
        let place = list
            .uses
            .get(service)
            .filter(|_| list.reach.contains(&wanted));
        let place = place
            .filter(|p| is_name(&p.app))
            .ok_or("The app may not reach this.")?;
        let socket = paths
            .run
            .join("apps")
            .join(&place.app)
            .join(shared_socket(place.port));
        return UnixStream::connect(socket)
            .map(Way::App)
            .map_err(|_| format!("{}, which provides it, isn't running.", place.app));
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
    unsafe fn read(address: *const libc::sockaddr) -> Option<IpAddr> {
        unsafe {
            match i32::from(address.as_ref()?.sa_family) {
                libc::AF_INET => {
                    let v4 = &*address.cast::<libc::sockaddr_in>();
                    Some(IpAddr::V4(v4.sin_addr.s_addr.to_ne_bytes().into()))
                }
                libc::AF_INET6 => {
                    let v6 = &*address.cast::<libc::sockaddr_in6>();
                    Some(IpAddr::V6(v6.sin6_addr.s6_addr.into()))
                }
                _ => None,
            }
        }
    }
    let mut all = vec![];
    unsafe {
        let mut first = std::ptr::null_mut();
        if libc::getifaddrs(&mut first) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut next = first;
        while let Some(one) = next.as_ref() {
            if let (Some(address), Some(mask)) = (read(one.ifa_addr), read(one.ifa_netmask)) {
                all.push(Network { address, mask });
            }
            next = one.ifa_next;
        }
        libc::freeifaddrs(first);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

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
        let dir = std::env::temp_dir().join(format!("trine-proxy-{}", std::process::id()));
        let paths = Paths::inside(&dir);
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
        let smtp = Reach::App {
            service: "smtp".into(),
            port: 25,
        };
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

        let ask = |app: &str, host: &str, port: u16, allowed: fn(IpAddr) -> bool| {
            let (mut client, server) = UnixStream::pair().unwrap();
            let (paths, app) = (paths.clone(), app.to_string());
            thread::spawn(move || answer(server, &paths, &app, allowed));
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
        assert_eq!(
            ask("one", "smtp.trine.internal", 25, any),
            "{\"ok\":true}\n220"
        );
        assert!(ask("one", "imap.trine.internal", 25, any).contains("may not"));
        fs::remove_dir_all(dir).unwrap();
    }
}

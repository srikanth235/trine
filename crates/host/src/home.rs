//! Devices in the home network, for the proxy: those that an app may reach, and those that call an
//! app at this server's own address.
use crate::outbound::{Activity, MOST, networks};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::{self, File},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use trine_core::{
    address::is_at_home,
    host::Result,
    packets::{self, LONGEST, QUIET, Recent},
    relay,
    vm::{Answer, home_socket},
};

/// Devices, or ports of theirs, that one port can answer.
const CALLERS: usize = 1024;
/// The address can change, and a laptop may have none when it starts.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 10_000 });
/// How long a device may take to answer.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long an app may take for a datagram.
const SOON: Duration = Duration::from_secs(1);

fn watch(what: Option<&impl AsRawFd>) -> libc::pollfd {
    // The kernel passes over those below zero.
    let fd: RawFd = what.map_or(-1, AsRawFd::as_raw_fd);
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}
/// Whether one of them has something within this time.
fn poll(events: &mut [libc::pollfd], wait: Duration) -> io::Result<bool> {
    let wait = wait.as_millis() as i32 + 1;
    // SAFETY: the kernel writes only into these.
    match unsafe { libc::poll(events.as_mut_ptr(), events.len() as libc::nfds_t, wait) } {
        ..0 => Err(io::Error::last_os_error()),
        ready => Ok(ready > 0),
    }
}

// Devices that an app reaches.

/// Checks an address from the app's list once more.
fn may_reach(address: Ipv4Addr) -> Result {
    if !address.is_private() {
        return Err("It isn't a device in the home network.".into());
    }
    // There it would get past what guards Trine and the other apps.
    match networks() {
        Ok(all) if !all.iter().any(|n| n.address == address) => Ok(()),
        _ => Err("Apps may not reach this server's own address.".into()),
    }
}
pub fn connect(address: Ipv4Addr, port: u16) -> Result<TcpStream> {
    may_reach(address)?;
    let stream = TcpStream::connect_timeout(&(address, port).into(), PATIENCE)
        .map_err(|e| format!("It doesn't answer: {e}."))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}
/// Only what this device sends from this port arrives at the socket.
pub fn datagrams(address: Ipv4Addr, port: u16) -> Result<UdpSocket> {
    may_reach(address)?;
    let open = || -> io::Result<UdpSocket> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.connect((address, port))?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    };
    open().map_err(|e| format!("It can't be reached: {e}."))
}
/// Carries datagrams until neither side has sent one for this long.
pub fn carry(mut app: UnixStream, device: &UdpSocket, quiet: Duration) -> io::Result<()> {
    let mut bytes = vec![0; LONGEST];
    loop {
        let mut events = [watch(Some(&app)), watch(Some(device))];
        if !poll(&mut events, quiet)? {
            return Ok(());
        }
        // A device that isn't listening yet, or just left, is no reason to stop.
        if events[0].revents != 0 {
            let _ = device.send(&packets::receive(&mut app)?);
        }
        if events[1].revents != 0
            && let Ok(length) = device.recv(&mut bytes)
        {
            packets::send(&mut app, None, &bytes[..length])?;
        }
    }
}

// Devices that call an app.

/// Why an app lacks a port. The proxy writes it down, and root says it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct Trouble {
    port: u16,
    udp: bool,
    /// The system's number for it.
    code: i32,
}
impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let udp = if self.udp { " (UDP)" } else { "" };
        write!(f, "Port {}{udp} at home ", self.port)?;
        match self.code {
            libc::EADDRINUSE => write!(f, "is taken by another program on this server."),
            libc::EACCES => write!(f, "is one that this server lets no app have."),
            code => {
                let why = io::Error::from_raw_os_error(code);
                write!(f, "can't be opened: {why}.")
            }
        }
    }
}
const TROUBLE: &str = "trouble.json";
/// What the proxy wrote into an app's folder. The folder is the proxy's own, so it isn't trusted.
pub fn trouble(folder: &Path) -> Option<String> {
    let mut text = String::new();
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(folder.join(TROUBLE))
        .and_then(|file| file.take(64 << 10).read_to_string(&mut text))
        .ok()?;
    let all: Vec<Trouble> = serde_json::from_str(&text).ok()?;
    let all: Vec<_> = all.iter().map(Trouble::to_string).collect();
    (!all.is_empty()).then(|| all.join(" "))
}

enum Open {
    Stream(TcpListener),
    Datagrams {
        socket: UdpSocket,
        callers: Recent<SocketAddrV4, ()>,
        /// One for all callers.
        app: Option<UnixStream>,
    },
}
fn bind(here: Ipv4Addr, answer: &Answer) -> io::Result<Open> {
    if answer.udp {
        let socket = UdpSocket::bind((here, answer.port))?;
        socket.set_nonblocking(true)?;
        return Ok(Open::Datagrams {
            socket,
            callers: Recent::new(CALLERS, QUIET),
            app: None,
        });
    }
    let listener = TcpListener::bind((here, answer.port))?;
    listener.set_nonblocking(true)?;
    Ok(Open::Stream(listener))
}
struct Port {
    answer: Answer,
    /// Where the app answers, once it runs.
    inside: PathBuf,
    open: Option<Open>,
}
/// Where this server is at home.
pub type Find = fn() -> Option<Ipv4Addr>;
struct Desk {
    app: String,
    /// The proxy's own one for this app.
    folder: PathBuf,
    find: Find,
    here: Option<Ipv4Addr>,
    ports: Vec<Port>,
    trouble: Vec<Trouble>,
    activity: Arc<Activity>,
    connections: Arc<()>,
}
impl Desk {
    /// Opens what isn't open yet at the address that the server has now.
    fn look(&mut self) {
        let here = (self.find)();
        if here != self.here {
            self.here = here;
            self.ports.iter_mut().for_each(|port| port.open = None);
        }
        let mut trouble = vec![];
        for port in self.ports.iter_mut().filter(|port| port.open.is_none()) {
            let Some(here) = here else { continue };
            match bind(here, &port.answer) {
                Ok(open) => port.open = Some(open),
                // It has just changed.
                Err(e) if e.kind() == io::ErrorKind::AddrNotAvailable => (),
                Err(e) => trouble.push(Trouble {
                    port: port.answer.port,
                    udp: port.answer.udp,
                    code: e.raw_os_error().unwrap_or_default(),
                }),
            }
        }
        if trouble != self.trouble {
            for one in trouble.iter().filter(|one| !self.trouble.contains(one)) {
                eprintln!("{}: {one}", self.app);
            }
            self.trouble = trouble;
            let text = serde_json::to_vec(&self.trouble).expect("plain data is always valid JSON");
            if let Err(e) = fs::write(self.folder.join(TROUBLE), text) {
                eprintln!("{}: {TROUBLE}: {e}", self.app);
            }
        }
    }
    fn run(mut self, stop: &UnixStream) {
        let mut looked = Instant::now();
        let mut bytes = vec![0; LONGEST];
        loop {
            if looked.elapsed() >= AGAIN {
                self.look();
                looked = Instant::now();
            }
            let mut events = vec![watch(Some(stop))];
            events.extend(self.ports.iter().flat_map(|port| match &port.open {
                None => [watch(None::<&File>), watch(None::<&File>)],
                Some(Open::Stream(listener)) => [watch(Some(listener)), watch(None::<&File>)],
                Some(Open::Datagrams { socket, app, .. }) => {
                    [watch(Some(socket)), watch(app.as_ref())]
                }
            }));
            match poll(&mut events, AGAIN.saturating_sub(looked.elapsed())) {
                Ok(true) => (),
                Ok(false) => continue,
                Err(_) => {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            }
            if events[0].revents != 0 {
                return;
            }
            for (port, events) in self.ports.iter_mut().zip(events[1..].chunks(2)) {
                let [from_device, from_app] = [0, 1].map(|n| events[n].revents != 0);
                match &mut port.open {
                    Some(Open::Stream(listener)) if from_device => {
                        take_in(listener, &port.inside, &self.connections, &self.activity);
                    }
                    Some(Open::Datagrams {
                        socket,
                        callers,
                        app,
                    }) => {
                        if from_app {
                            answer(socket, callers, app);
                        }
                        if from_device {
                            pass_on(socket, callers, app, &port.inside, &mut bytes);
                        }
                    }
                    _ => (),
                }
            }
        }
    }
}
fn take_in(listener: &TcpListener, inside: &Path, open: &Arc<()>, activity: &Activity) {
    let (device, from) = match listener.accept() {
        Ok((device, SocketAddr::V4(from))) => (device, from),
        Ok(_) => return,
        Err(e) => {
            // Such as when there are too many files. It would be there again at once.
            if e.kind() != io::ErrorKind::WouldBlock {
                thread::sleep(Duration::from_millis(100));
            }
            return;
        }
    };
    if !is_at_home((*from.ip()).into()) {
        return;
    }
    if Arc::strong_count(open) > MOST {
        let _ = activity.record(Some(5));
        return;
    }
    let (inside, slot) = (inside.to_owned(), open.clone());
    let _ = thread::Builder::new().spawn(move || {
        let _slot = slot;
        // Until the app listens, the connection closes at once.
        let mut app = UnixStream::connect(inside)?;
        device.set_nonblocking(false)?;
        device.set_nodelay(true)?;
        app.write_all(&packets::device(from))?;
        relay::run(device, app, relay::IDLE)
    });
}
fn pass_on(
    socket: &UdpSocket,
    callers: &mut Recent<SocketAddrV4, ()>,
    app: &mut Option<UnixStream>,
    inside: &Path,
    bytes: &mut [u8],
) {
    let Ok((length, SocketAddr::V4(from))) = socket.recv_from(bytes) else {
        return;
    };
    if !is_at_home((*from.ip()).into()) {
        return;
    }
    if callers.heard(from).is_none() {
        callers.add(from, ());
    }
    let connect = || -> io::Result<UnixStream> {
        let app = UnixStream::connect(inside)?;
        app.set_read_timeout(Some(SOON))?;
        app.set_write_timeout(Some(SOON))?;
        Ok(app)
    };
    // The app may have started again since the last one.
    for _ in 0..2 {
        if app.is_none() {
            *app = connect().ok();
        }
        let Some(stream) = app else { return };
        if packets::send(stream, Some(from), &bytes[..length]).is_ok() {
            return;
        }
        *app = None;
    }
}
fn answer(
    socket: &UdpSocket,
    callers: &mut Recent<SocketAddrV4, ()>,
    app: &mut Option<UnixStream>,
) {
    let Some(stream) = app else { return };
    match packets::receive_from(stream) {
        // An app answers. It doesn't write to whom it likes.
        Ok((to, bytes)) if callers.get(to).is_some() => drop(socket.send_to(&bytes, to)),
        Ok(_) => (),
        Err(_) => *app = None,
    }
}

/// An app's ports at home are open until this is dropped.
pub struct Answering {
    stop: UnixStream,
    thread: JoinHandle<()>,
}
impl Answering {
    /// `run` is where the app's own sockets are. Each port has been tried when this returns.
    pub fn start(
        (app, folder, run): (&str, PathBuf, &Path),
        answers: &[Answer],
        activity: Arc<Activity>,
        find: Find,
    ) -> io::Result<Self> {
        let port = |answer: &Answer| Port {
            answer: *answer,
            inside: run.join(home_socket(answer.inside, answer.udp)),
            open: None,
        };
        // From before the proxy was restarted.
        let _ = fs::remove_file(folder.join(TROUBLE));
        let mut desk = Desk {
            app: app.into(),
            folder,
            find,
            here: None,
            ports: answers.iter().map(port).collect(),
            trouble: vec![],
            activity,
            connections: Arc::default(),
        };
        desk.look();
        let (stop, stopped) = UnixStream::pair()?;
        let thread = thread::Builder::new().spawn(move || desk.run(&stopped))?;
        Ok(Self { stop, thread })
    }
}
impl Drop for Answering {
    fn drop(&mut self) {
        let _ = self.stop.shutdown(std::net::Shutdown::Both);
        // Its ports have to be free for the next one. An app can't hold up the others for longer.
        let until = Instant::now() + 3 * SOON;
        while !self.thread.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::outbound::tests::place;
    use std::os::unix::net::UnixListener;
    #[cfg(target_os = "linux")]
    use std::sync::atomic::{AtomicU32, Ordering};
    use trine_core::paths::Paths;

    /// A network with this server at 192.168.1.5, a device at 192.168.1.20 and a stranger at 8.8.8.8.
    /// Only root can have one for a test.
    #[cfg(target_os = "linux")]
    pub(crate) fn alone() -> Option<Arc<trine_core::inside::Home>> {
        let inet = |address: [u8; 4]| {
            let mut at: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            at.sin_family = libc::AF_INET as _;
            at.sin_addr.s_addr = u32::from_ne_bytes(address);
            unsafe { std::mem::transmute::<libc::sockaddr_in, libc::sockaddr>(at) }
        };
        // SAFETY: this changes only the thread of this test and those that it starts.
        unsafe {
            if libc::unshare(libc::CLONE_NEWNET) != 0 {
                eprintln!("skipped: {}", io::Error::last_os_error());
                return None;
            }
            let any = UdpSocket::bind("0.0.0.0:0").unwrap();
            let set = |name: &[u8], call: libc::c_ulong, fill: &dyn Fn(&mut libc::ifreq)| {
                let mut ask: libc::ifreq = std::mem::zeroed();
                for (to, from) in ask.ifr_name.iter_mut().zip(name) {
                    *to = *from as _;
                }
                fill(&mut ask);
                assert_eq!(libc::ioctl(any.as_raw_fd(), call as _, &ask), 0);
            };
            let up = libc::IFF_UP as _;
            set(b"lo", libc::SIOCSIFFLAGS as _, &|a| {
                a.ifr_ifru.ifru_flags = up
            });
            set(b"lo:1", libc::SIOCSIFADDR as _, &|a| {
                a.ifr_ifru.ifru_addr = inet([192, 168, 1, 5])
            });
            set(b"lo:1", libc::SIOCSIFNETMASK as _, &|a| {
                a.ifr_ifru.ifru_netmask = inet([255; 4])
            });
        }
        let none = || Err(io::ErrorKind::NotConnected.into());
        let others = trine_core::inside::Home::new(none, |_| {});
        for other in [[192, 168, 1, 20], [8, 8, 8, 8]] {
            others.hold(other.into()).unwrap();
        }
        Some(others)
    }

    fn free(udp: bool) -> u16 {
        let port = if udp {
            UdpSocket::bind("127.0.0.1:0").unwrap().local_addr()
        } else {
            TcpListener::bind("127.0.0.1:0").unwrap().local_addr()
        };
        port.unwrap().port()
    }
    fn answering(paths: &Paths, answers: &[Answer], find: Find) -> Answering {
        let folder = paths.run.join("proxy/dns");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(paths.run.join("apps/dns/shared")).unwrap();
        let activity = Arc::new(Activity::open(paths, "dns").unwrap());
        let run = paths.run.join("apps/dns");
        Answering::start(("dns", folder, &run), answers, activity, find).unwrap()
    }
    fn answer_on(port: u16, udp: bool) -> Answer {
        Answer {
            port,
            inside: 5300,
            udp,
        }
    }
    /// The app's end of what the proxy connects to.
    fn app(paths: &Paths, udp: bool) -> UnixListener {
        let path = paths.run.join("apps/dns").join(home_socket(5300, udp));
        let _ = fs::remove_file(&path);
        UnixListener::bind(path).unwrap()
    }
    fn device() -> UdpSocket {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(PATIENCE)).unwrap();
        socket
    }
    fn address(socket: &UdpSocket) -> SocketAddrV4 {
        match socket.local_addr().unwrap() {
            SocketAddr::V4(at) => at,
            SocketAddr::V6(_) => unreachable!(),
        }
    }
    fn within(what: &str, mut done: impl FnMut() -> bool) {
        let since = Instant::now();
        while !done() {
            assert!(since.elapsed() < PATIENCE, "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    }
    const HERE: Find = || Some(Ipv4Addr::LOCALHOST);

    #[test]
    fn a_connection_from_home_says_which_device_it_is() {
        let (_dir, paths) = place();
        let port = free(false);
        let ours = answering(&paths, &[answer_on(port, false)], HERE);
        // The app isn't running yet.
        let mut early = TcpStream::connect(("127.0.0.1", port)).unwrap();
        assert_eq!(early.read(&mut [0]).unwrap(), 0);
        let app = app(&paths, false);
        let mut device = TcpStream::connect(("127.0.0.1", port)).unwrap();
        device.write_all(b"ask").unwrap();
        let (mut inside, _) = app.accept().unwrap();
        let from = packets::read_device(&mut inside).unwrap();
        assert_eq!(SocketAddr::V4(from), device.local_addr().unwrap());
        let mut text = [0; 3];
        inside.read_exact(&mut text).unwrap();
        assert_eq!(&text, b"ask");
        inside.write_all(b"yes").unwrap();
        device.read_exact(&mut text).unwrap();
        assert_eq!(&text, b"yes");
        drop(ours);
        let gone = TcpStream::connect(("127.0.0.1", port)).unwrap_err();
        assert_eq!(gone.kind(), io::ErrorKind::ConnectionRefused);
    }
    #[test]
    fn an_app_answers_only_devices_that_asked() {
        let (_dir, paths) = place();
        let port = free(true);
        let _ours = answering(&paths, &[answer_on(port, true)], HERE);
        let at = ("127.0.0.1", port);
        let (one, two, silent) = (device(), device(), device());
        one.send_to(b"nobody is there yet", at).unwrap();
        thread::sleep(Duration::from_millis(100));
        // The second round is after the app started again.
        for _ in 0..2 {
            let app = app(&paths, true);
            one.send_to(b"one", at).unwrap();
            let (mut inside, _) = app.accept().unwrap();
            let asked = packets::receive_from(&mut inside).unwrap();
            assert_eq!(asked, (address(&one), b"one".to_vec()));
            two.send_to(b"two", at).unwrap();
            let asked = packets::receive_from(&mut inside).unwrap();
            assert_eq!(asked, (address(&two), b"two".to_vec()));
            for (to, text) in [(&silent, "psst"), (&two, "for two"), (&one, "for one")] {
                packets::send(&mut inside, Some(address(to)), text.as_bytes()).unwrap();
            }
            let mut text = [0; 32];
            for (device, said) in [(&one, "for one"), (&two, "for two")] {
                let (length, from) = device.recv_from(&mut text).unwrap();
                assert_eq!((&text[..length], from.port()), (said.as_bytes(), port));
            }
        }
        silent
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        assert!(silent.recv(&mut [0]).is_err());
    }
    #[test]
    fn a_taken_port_is_named_and_opens_once_it_is_free() {
        let (_dir, paths) = place();
        let [tcp, udp] = [free(false), free(true)];
        let other = TcpListener::bind(("127.0.0.1", tcp)).unwrap();
        let another = UdpSocket::bind(("127.0.0.1", udp)).unwrap();
        let answers = [answer_on(tcp, false), answer_on(udp, true)];
        let folder = paths.run.join("proxy/dns");
        let ours = answering(&paths, &answers, HERE);
        assert_eq!(
            trouble(&folder).unwrap(),
            format!(
                "Port {tcp} at home is taken by another program on this server. \
                 Port {udp} (UDP) at home is taken by another program on this server."
            )
        );
        drop((other, another));
        within("the ports open", || trouble(&folder).is_none());
        assert!(TcpStream::connect(("127.0.0.1", tcp)).is_ok());
        drop(ours);
        assert!(UdpSocket::bind(("127.0.0.1", udp)).is_ok());
        let low = Trouble {
            port: 53,
            udp: false,
            code: libc::EACCES,
        };
        assert_eq!(
            low.to_string(),
            "Port 53 at home is one that this server lets no app have."
        );
    }
    /// A Mac has only the one address on loopback.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_port_follows_the_address_of_the_server() {
        static NOW: AtomicU32 = AtomicU32::new(0);
        let find: Find = || match NOW.load(Ordering::Relaxed) {
            0 => None,
            last => Some(Ipv4Addr::new(127, 0, 0, last as u8)),
        };
        let (_dir, paths) = place();
        let port = free(false);
        let _ours = answering(&paths, &[answer_on(port, false)], find);
        assert_eq!(trouble(&paths.run.join("proxy/dns")), None, "it is offline");
        let open = |last| TcpStream::connect((Ipv4Addr::new(127, 0, 0, last), port)).is_ok();
        assert!(!open(1) && !open(2));
        for (now, before) in [(1, 2), (2, 1)] {
            NOW.store(now, Ordering::Relaxed);
            within("the new address", || open(now as u8));
            assert!(!open(before));
        }
        NOW.store(0, Ordering::Relaxed);
        within("offline again", || !open(2));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn nobody_outside_the_home_network_is_passed_on() {
        let Some(_others) = alone() else { return };
        let (_dir, paths) = place();
        let _ours = answering(&paths, &[answer_on(53, true)], || {
            Some(Ipv4Addr::new(192, 168, 1, 5))
        });
        let app = app(&paths, true);
        for (from, text) in [("8.8.8.8:0", "stranger"), ("192.168.1.20:0", "device")] {
            let socket = UdpSocket::bind(from).unwrap();
            socket.send_to(text.as_bytes(), "192.168.1.5:53").unwrap();
        }
        let (mut inside, _) = app.accept().unwrap();
        let (from, text) = packets::receive_from(&mut inside).unwrap();
        assert_eq!(from.ip().octets(), [192, 168, 1, 20]);
        assert_eq!(text, b"device");
    }
    #[test]
    fn a_quiet_conversation_ends() {
        let (mut app, proxy) = UnixStream::pair().unwrap();
        let (device, socket) = (device(), device());
        socket.connect(address(&device)).unwrap();
        socket.set_nonblocking(true).unwrap();
        let carried = thread::spawn(move || carry(proxy, &socket, Duration::from_secs(2)));
        // Longer than that in all, with time to spare each time on a busy computer.
        for _ in 0..5 {
            thread::sleep(Duration::from_millis(500));
            packets::send(&mut app, None, b"ask").unwrap();
            let (_, from) = device.recv_from(&mut [0; 3]).unwrap();
            device.send_to(b"answer", from).unwrap();
            assert_eq!(packets::receive(&mut app).unwrap(), b"answer");
        }
        carried.join().unwrap().unwrap();
        assert!(packets::receive(&mut app).is_err());
    }
}

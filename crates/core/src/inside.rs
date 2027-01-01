//! The home network as an app finds it. The app is in a network of its own that has only loopback,
//! in a VM or a container, and this runs in there as root.
//!
//! The address of a device that it may reach is one of loopback here. Whoever connects to it there is
//! passed on to the proxy. A device that calls the app gets its address here too, so that the app sees
//! who it is and its answer finds the way back. Any other address leads nowhere, which fails at once.
use crate::{
    packets::{self, LONGEST, QUIET, Recent},
    relay,
    vm::{Dial, Reach},
};
use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

/// Connections to devices at once.
const CONNECTIONS: usize = 256;
/// Programs in the app that send datagrams to one port of a device. Each has a connection to the proxy.
const SENDERS: usize = 64;
/// Devices, or ports of theirs, that send datagrams to one port of the app.
const CALLERS: usize = 1024;
/// Addresses that stay here.
const ADDRESSES: usize = 4096;
const PATIENCE: Duration = Duration::from_secs(10);

type Open = dyn Fn() -> io::Result<UnixStream> + Send + Sync;
type Say = dyn Fn(io::Error) + Send + Sync;

pub struct Home {
    /// A new stream to the proxy.
    open: Box<Open>,
    /// Why something didn't connect, for the app's log.
    say: Box<Say>,
    /// What is held here is in use.
    addresses: Mutex<HashMap<Ipv4Addr, (Instant, Arc<()>)>>,
    connections: Arc<()>,
}
impl Home {
    pub fn new(
        open: impl Fn() -> io::Result<UnixStream> + Send + Sync + 'static,
        say: impl Fn(io::Error) + Send + Sync + 'static,
    ) -> Arc<Self> {
        more_files();
        Arc::new(Self {
            open: Box::new(open),
            say: Box::new(say),
            addresses: Mutex::default(),
            connections: Arc::default(),
        })
    }
    /// Lets the app connect to the devices in this list.
    pub fn reach(self: &Arc<Self>, list: &[Reach]) -> io::Result<()> {
        for reach in list {
            let Reach::Home { address, port, udp } = *reach else {
                continue;
            };
            let dial = Dial {
                host: address.to_string(),
                port,
                udp,
            };
            let why = |e| during(e, format_args!("{address}:{port} inside the app"));
            let held = self.hold(address).map_err(why)?;
            let home = self.clone();
            if udp {
                let socket = UdpSocket::bind((address, port)).map_err(why)?;
                thread::Builder::new().spawn(move || {
                    let _held = held;
                    home.send_on(&Arc::new(socket), &dial);
                })?;
            } else {
                let listener = TcpListener::bind((address, port)).map_err(why)?;
                thread::Builder::new().spawn(move || {
                    let _held = held;
                    home.connect(&listener, &Arc::new(dial));
                })?;
            }
        }
        Ok(())
    }
    fn connect(self: &Arc<Self>, listener: &TcpListener, dial: &Arc<Dial>) {
        loop {
            let Ok((app, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            if Arc::strong_count(&self.connections) > CONNECTIONS {
                continue;
            }
            let (home, dial, slot) = (self.clone(), dial.clone(), self.connections.clone());
            let _ = thread::Builder::new().spawn(move || {
                let _slot = slot;
                match (home.open)().and_then(|proxy| dial.through(proxy)) {
                    Ok(device) => {
                        let _ = app.set_nodelay(true);
                        let _ = relay::run(app, device, relay::IDLE);
                    }
                    Err(e) => (home.say)(e),
                }
            });
        }
    }
    /// Passes datagrams on, with a stream of its own for each sender. The proxy ends a quiet one.
    fn send_on(&self, socket: &Arc<UdpSocket>, dial: &Dial) {
        let mut senders: Recent<SocketAddr, Ends> = Recent::new(SENDERS, QUIET);
        let mut bytes = vec![0; LONGEST];
        loop {
            let Ok((length, sender)) = socket.recv_from(&mut bytes) else {
                thread::sleep(Duration::from_millis(10));
                continue;
            };
            let bytes = &bytes[..length];
            let known = senders.heard(sender);
            if known.is_some_and(|to| packets::send(&mut &to.0, None, bytes).is_ok()) {
                continue;
            }
            match self.sender(socket, sender, dial) {
                Ok(to) => {
                    if packets::send(&mut &to.0, None, bytes).is_ok() {
                        senders.add(sender, to);
                    }
                }
                Err(e) => (self.say)(e),
            }
        }
    }
    fn sender(&self, socket: &Arc<UdpSocket>, sender: SocketAddr, dial: &Dial) -> io::Result<Ends> {
        let to = dial.through((self.open)()?)?;
        to.set_read_timeout(None)?;
        let (socket, mut from) = (socket.clone(), to.try_clone()?);
        thread::Builder::new().spawn(move || {
            while let Ok(bytes) = packets::receive(&mut from) {
                let _ = socket.send_to(&bytes, sender);
            }
        })?;
        Ok(Ends(to))
    }

    /// A device at home connected to this port of the app.
    pub fn called(&self, mut stream: UnixStream, port: u16) -> io::Result<()> {
        stream.set_read_timeout(Some(PATIENCE))?;
        let device = *packets::read_device(&mut stream)?.ip();
        let _held = self.hold(device)?;
        let app = connect_as(device, port)?;
        app.set_nodelay(true)?;
        relay::run(stream, app, relay::IDLE)
    }
    /// Devices at home send datagrams to this port of the app, all on this one stream.
    pub fn told(&self, stream: UnixStream, port: u16) -> io::Result<()> {
        struct Caller {
            socket: UdpSocket,
            _held: Arc<()>,
        }
        const END: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0);
        stream.set_write_timeout(Some(PATIENCE))?;
        let answers = Waiting::new()?;
        answers.add(&stream, libc::EPOLLRDHUP, END)?;
        let callers: Mutex<Recent<SocketAddrV4, Caller>> = Mutex::new(Recent::new(CALLERS, QUIET));
        let pass_on = || -> io::Result<()> {
            let mut bytes = vec![0; LONGEST];
            loop {
                let device = answers.wait()?;
                if device == END {
                    return Ok(());
                }
                // Not held while it is written, or both ends could wait for each other.
                let read = lock(&callers)
                    .get(device)
                    .map(|caller| caller.socket.recv(&mut bytes));
                if let Some(Ok(length)) = read {
                    packets::send(&mut &stream, Some(device), &bytes[..length])?;
                }
            }
        };
        let take_in = || -> io::Result<()> {
            loop {
                let (device, bytes) = packets::receive_from(&mut &stream)?;
                if let Some(caller) = lock(&callers).heard(device) {
                    let _ = caller.socket.send(&bytes);
                    continue;
                }
                let caller = || -> io::Result<Caller> {
                    let _held = self.hold(*device.ip())?;
                    let socket = UdpSocket::bind((*device.ip(), 0))?;
                    socket.connect((Ipv4Addr::LOCALHOST, port))?;
                    socket.set_nonblocking(true)?;
                    answers.add(&socket, libc::EPOLLIN, device)?;
                    socket.send(&bytes)?;
                    Ok(Caller { socket, _held })
                };
                match caller() {
                    Ok(caller) => lock(&callers).add(device, caller),
                    Err(e) => (self.say)(e),
                }
            }
        };
        thread::scope(|s| {
            thread::Builder::new().spawn_scoped(s, || {
                let _ = pass_on();
                let _ = stream.shutdown(std::net::Shutdown::Both);
            })?;
            let ended = take_in();
            let _ = stream.shutdown(std::net::Shutdown::Both);
            ended
        })
    }

    /// Makes this address one of ours, and keeps it while what it gives back is held.
    pub fn hold(&self, address: Ipv4Addr) -> io::Result<Arc<()>> {
        if address.is_loopback() {
            return Ok(Arc::default());
        }
        let mut all = lock(&self.addresses);
        if let Some((last, held)) = all.get_mut(&address) {
            *last = Instant::now();
            return Ok(held.clone());
        }
        // It stays when its last connection ends, since the app may still have to say goodbye.
        if all.len() >= ADDRESSES {
            let free = all.iter().filter(|(_, (_, h))| Arc::strong_count(h) == 1);
            let oldest = free.min_by_key(|(_, (last, _))| *last).map(|(a, _)| *a);
            let oldest = oldest.ok_or_else(|| io::Error::other("too many devices at once"))?;
            route(oldest, false)?;
            all.remove(&oldest);
        }
        route(address, true)?;
        let held = Arc::new(());
        all.insert(address, (Instant::now(), held.clone()));
        Ok(held)
    }
}
/// Ends the other thread that reads from it, and tells the proxy.
struct Ends(UnixStream);
impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
fn during(e: io::Error, what: impl std::fmt::Display) -> io::Error {
    io::Error::new(e.kind(), format!("{what}: {e}"))
}
fn check(result: impl TryInto<i64>) -> io::Result<i64> {
    match result.try_into() {
        Ok(result) if result >= 0 => Ok(result),
        _ => Err(io::Error::last_os_error()),
    }
}
fn socket(family: i32, kind: i32) -> io::Result<OwnedFd> {
    // SAFETY: a new descriptor that nothing else has.
    unsafe {
        let fd = check(libc::socket(family, kind | libc::SOCK_CLOEXEC, 0))?;
        Ok(OwnedFd::from_raw_fd(fd as i32))
    }
}
/// Each caller takes a file, and whatever started this may have allowed fewer than it could.
fn more_files() {
    let mut files = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the limits live through both calls.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut files) == 0 {
            files.rlim_cur = files.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &files);
        }
    }
}
/// Connects to the app's own port from this address. The standard library can't say from where.
fn connect_as(from: Ipv4Addr, port: u16) -> io::Result<TcpStream> {
    let socket = socket(libc::AF_INET, libc::SOCK_STREAM)?;
    let stream = TcpStream::from(socket);
    // This is also how long connecting may take.
    stream.set_write_timeout(Some(PATIENCE))?;
    let at = |address: Ipv4Addr, port: u16| libc::sockaddr_in {
        sin_family: libc::AF_INET as _,
        sin_port: port.to_be(),
        sin_addr: libc::in_addr {
            s_addr: u32::from(address).to_be(),
        },
        sin_zero: [0; 8],
    };
    let (from, to) = (at(from, 0), at(Ipv4Addr::LOCALHOST, port));
    let (fd, size) = (stream.as_raw_fd(), size_of_val(&from) as libc::socklen_t);
    // SAFETY: both addresses live through the calls, and have this size.
    unsafe {
        check(libc::bind(fd, (&raw const from).cast(), size))?;
        check(libc::connect(fd, (&raw const to).cast(), size))?;
    }
    Ok(stream)
}
/// Brings up loopback in a network that has nothing else. Programs that look around with multicast find
/// no network to do that in, and some then give up. So here they ask each other.
pub fn loopback() -> io::Result<()> {
    let socket = socket(libc::AF_INET, libc::SOCK_DGRAM)?;
    // SAFETY: these are plain numbers, for which zero is a value. They live through the calls, and an
    // address of the internet has the size of any other.
    unsafe {
        let mut up: libc::ifreq = std::mem::zeroed();
        up.ifr_name[..2].copy_from_slice(&[b'l' as _, b'o' as _]);
        up.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_MULTICAST) as _;
        check(libc::ioctl(
            socket.as_raw_fd(),
            libc::SIOCSIFFLAGS as _,
            &up,
        ))?;
        let to = |bytes: [u8; 4]| {
            let mut address: libc::sockaddr_in = std::mem::zeroed();
            address.sin_family = libc::AF_INET as _;
            address.sin_addr.s_addr = u32::from_ne_bytes(bytes);
            std::mem::transmute::<libc::sockaddr_in, libc::sockaddr>(address)
        };
        let mut all: libc::rtentry = std::mem::zeroed();
        all.rt_dst = to([224, 0, 0, 0]);
        all.rt_genmask = to([240, 0, 0, 0]);
        all.rt_flags = libc::RTF_UP as _;
        all.rt_dev = c"lo".as_ptr().cast_mut();
        match check(libc::ioctl(socket.as_raw_fd(), libc::SIOCADDRT as _, &all)) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
            _ => Ok(()),
        }
    }
}
/// Has the kernel treat this address as one of its own, or no longer. Unlike an address on an
/// interface, the app doesn't see it when it asks which ones it has. What the app sends there comes
/// from 127.0.0.1, where its callers expect the answer from, and not from the address itself.
fn route(address: Ipv4Addr, ours: bool) -> io::Result<()> {
    const LOOPBACK: u32 = 1;
    let (kind, flags, gone) = if ours {
        let new = libc::NLM_F_CREATE | libc::NLM_F_EXCL;
        (libc::RTM_NEWROUTE, new, libc::EEXIST)
    } else {
        (libc::RTM_DELROUTE, 0, libc::ESRCH)
    };
    let mut ask: Vec<u8> = vec![];
    // A netlink header, with the length of everything first.
    ask.extend(52u32.to_ne_bytes());
    ask.extend(kind.to_ne_bytes());
    ask.extend(((libc::NLM_F_REQUEST | libc::NLM_F_ACK | flags) as u16).to_ne_bytes());
    ask.extend([0; 8]);
    // A route to the one address, for this host, set by hand.
    ask.extend([libc::AF_INET as u8, 32, 0, 0, libc::RT_TABLE_LOCAL]);
    ask.extend([libc::RTPROT_BOOT, libc::RT_SCOPE_HOST, libc::RTN_LOCAL]);
    ask.extend([0; 4]);
    for (name, value) in [
        (libc::RTA_DST, address.octets()),
        (libc::RTA_OIF, LOOPBACK.to_ne_bytes()),
        (libc::RTA_PREFSRC, Ipv4Addr::LOCALHOST.octets()),
    ] {
        ask.extend(8u16.to_ne_bytes());
        ask.extend(name.to_ne_bytes());
        ask.extend(value);
    }
    let kernel = socket(libc::AF_NETLINK, libc::SOCK_RAW)?;
    let mut answer = [0u8; 256];
    let (fd, size) = (kernel.as_raw_fd(), answer.len());
    // SAFETY: both buffers live through the calls, and have these sizes.
    let length = unsafe {
        check(libc::send(fd, ask.as_ptr().cast(), ask.len(), 0))?;
        check(libc::recv(fd, answer.as_mut_ptr().cast(), size, 0))?
    };
    // After the header comes zero, or what went wrong as a negative number.
    let code = answer[..length as usize].get(16..20);
    let code = code.ok_or(io::ErrorKind::InvalidData)?;
    match -i32::from_ne_bytes(code.try_into().expect("four bytes")) {
        0 => Ok(()),
        code if code == gone => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

/// Waits for many sockets at once, each with the device that it is for.
struct Waiting(OwnedFd);
impl Waiting {
    fn new() -> io::Result<Self> {
        // SAFETY: a new descriptor that nothing else has.
        unsafe {
            let fd = check(libc::epoll_create1(libc::EPOLL_CLOEXEC))?;
            Ok(Self(OwnedFd::from_raw_fd(fd as i32)))
        }
    }
    /// A socket that is closed is no longer waited for.
    fn add(&self, socket: &impl AsRawFd, events: i32, device: SocketAddrV4) -> io::Result<()> {
        let [a, b, c, d, e, f] = packets::device(device);
        let mut event = libc::epoll_event {
            events: events as u32,
            u64: u64::from_be_bytes([0, 0, a, b, c, d, e, f]),
        };
        let (all, fd) = (self.0.as_raw_fd(), socket.as_raw_fd());
        // SAFETY: the event lives through the call.
        check(unsafe { libc::epoll_ctl(all, libc::EPOLL_CTL_ADD, fd, &mut event) }).map(drop)
    }
    fn wait(&self) -> io::Result<SocketAddrV4> {
        let mut event = libc::epoll_event { events: 0, u64: 0 };
        loop {
            // SAFETY: there is room for the one event that it may write.
            match check(unsafe { libc::epoll_wait(self.0.as_raw_fd(), &mut event, 1, -1) }) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return Err(e),
                Ok(_) => {
                    let device = event.u64.to_be_bytes();
                    return packets::read_device(&mut &device[2..]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, ErrorKind, Read, Write},
        sync::mpsc::{Receiver, channel},
    };

    /// Gives this test a network of its own, like an app's. Only root can.
    fn alone() -> bool {
        // SAFETY: this changes only the thread of this test and those that it starts.
        unsafe {
            if libc::unshare(libc::CLONE_NEWNET) != 0 {
                eprintln!("skipped: {}", io::Error::last_os_error());
                return false;
            }
        }
        loopback().unwrap();
        true
    }
    #[test]
    fn programs_in_an_app_find_each_other_with_multicast() {
        if !alone() {
            return;
        }
        // Once more changes nothing.
        loopback().unwrap();
        let group = Ipv4Addr::new(224, 0, 0, 251);
        let listens = UdpSocket::bind((group, 5353)).unwrap();
        listens.set_read_timeout(Some(PATIENCE)).unwrap();
        listens
            .join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED)
            .unwrap();
        let asks = UdpSocket::bind("0.0.0.0:0").unwrap();
        asks.send_to(b"who is there?", (group, 5353)).unwrap();
        let mut heard = [0; 32];
        let (length, _) = listens.recv_from(&mut heard).unwrap();
        assert_eq!(&heard[..length], b"who is there?");
    }
    /// A proxy that lets the app through to devices that say everything twice, apart from port 1.
    fn home() -> (Arc<Home>, Receiver<Dial>, Receiver<String>) {
        let ((asked, dials), (say, said)) = (channel(), channel());
        let open = move || {
            let (app, mut proxy) = UnixStream::pair()?;
            let asked = asked.clone();
            thread::spawn(move || {
                let mut line = String::new();
                let mut from = BufReader::with_capacity(1, proxy.try_clone().unwrap());
                from.read_line(&mut line).unwrap();
                let dial: Dial = serde_json::from_str(&line).unwrap();
                asked.send(dial.clone()).unwrap();
                if dial.port == 1 {
                    let no = b"{\"ok\":false,\"error\":\"It may not.\"}\n";
                    return proxy.write_all(no).unwrap();
                }
                proxy.write_all(b"{\"ok\":true}\n").unwrap();
                if dial.udp {
                    while let Ok(bytes) = packets::receive(&mut proxy) {
                        packets::send(&mut proxy, None, &bytes.repeat(2)).unwrap();
                    }
                } else {
                    let mut text = String::new();
                    proxy.read_to_string(&mut text).unwrap();
                    proxy.write_all(text.repeat(2).as_bytes()).unwrap();
                }
            });
            Ok(app)
        };
        let home = Home::new(open, move |e| say.send(e.to_string()).unwrap());
        (home, dials, said)
    }
    fn device(address: &str, port: u16, udp: bool) -> Reach {
        Reach::Home {
            address: address.parse().unwrap(),
            port,
            udp,
        }
    }
    fn program() -> UdpSocket {
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        socket.set_read_timeout(Some(PATIENCE)).unwrap();
        socket
    }
    fn hear(socket: &UdpSocket) -> (String, SocketAddr) {
        let mut bytes = [0; 64];
        let (length, from) = socket.recv_from(&mut bytes).unwrap();
        (String::from_utf8(bytes[..length].into()).unwrap(), from)
    }

    #[test]
    fn an_app_reaches_its_devices_and_any_other_address_fails_at_once() {
        if !alone() {
            return;
        }
        let (home, dials, said) = home();
        let lamp = "192.168.1.21:6668".parse().unwrap();
        home.reach(&[
            device("192.168.1.20", 443, false),
            device("192.168.1.20", 1, false),
            device("192.168.1.21", 6668, true),
        ])
        .unwrap();
        let mut app = TcpStream::connect("192.168.1.20:443").unwrap();
        app.write_all(b"ask").unwrap();
        app.shutdown(std::net::Shutdown::Write).unwrap();
        let mut text = String::new();
        app.read_to_string(&mut text).unwrap();
        assert_eq!(text, "askask");
        let dial = dials.recv().unwrap();
        assert_eq!((dial.host.as_str(), dial.udp), ("192.168.1.20", false));

        // Two programs at once, and each gets its own answer.
        let programs = [program(), program()];
        for (program, text) in programs.iter().zip(["on", "off"]) {
            program.send_to(text.as_bytes(), lamp).unwrap();
        }
        for (program, text) in programs.iter().zip(["onon", "offoff"]) {
            assert_eq!(hear(program), (text.into(), lamp));
            assert!(dials.recv().unwrap().udp);
        }
        programs[0].send_to(b"on", lamp).unwrap();
        assert_eq!(hear(&programs[0]).0, "onon");
        assert!(dials.try_recv().is_err(), "it has its stream already");

        let mut refused = TcpStream::connect("192.168.1.20:1").unwrap();
        assert_eq!(refused.read(&mut [0]).unwrap(), 0);
        assert_eq!(said.recv().unwrap(), "192.168.1.20:1: It may not.");
        for (other, kind) in [
            ("192.168.1.99:443", ErrorKind::NetworkUnreachable),
            ("192.168.1.20:444", ErrorKind::ConnectionRefused),
            ("192.168.1.21:6668", ErrorKind::ConnectionRefused),
        ] {
            let since = Instant::now();
            assert_eq!(TcpStream::connect(other).unwrap_err().kind(), kind);
            assert!(since.elapsed() < Duration::from_secs(1), "{other}");
        }
    }
    #[test]
    fn many_programs_share_a_few_connections_to_a_device() {
        if !alone() {
            return;
        }
        let (home, dials, _said) = home();
        home.reach(&[device("10.0.0.7", 53, true)]).unwrap();
        let first = program();
        for program in std::iter::once(&first).chain(&[(); 2 * SENDERS].map(|_| program())) {
            program.send_to(b"ask", "10.0.0.7:53").unwrap();
            assert_eq!(hear(program).0, "askask");
        }
        assert_eq!(dials.try_iter().count(), 2 * SENDERS + 1);
        // Its stream made room for another, and it gets a new one.
        first.send_to(b"again", "10.0.0.7:53").unwrap();
        assert_eq!(hear(&first).0, "againagain");
        assert_eq!(dials.try_iter().count(), 1);
    }
    #[test]
    fn the_app_sees_the_address_of_the_device_that_connects() {
        if !alone() {
            return;
        }
        let (home, _dials, _said) = home();
        // One of them is also a device that the app reaches.
        home.reach(&[device("192.168.1.20", 443, false)]).unwrap();
        let app = TcpListener::bind("0.0.0.0:0").unwrap();
        let port = app.local_addr().unwrap().port();
        for address in ["192.168.1.20", "192.168.1.50", "10.9.8.7", "127.0.0.1"] {
            let (mut proxy, stream) = UnixStream::pair().unwrap();
            let home = home.clone();
            thread::spawn(move || home.called(stream, port));
            let at = SocketAddrV4::new(address.parse().unwrap(), 50_000);
            proxy.write_all(&packets::device(at)).unwrap();
            proxy.write_all(b"ask").unwrap();
            proxy.shutdown(std::net::Shutdown::Write).unwrap();
            let (mut stream, from) = app.accept().unwrap();
            assert_eq!(from.ip().to_string(), address);
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            assert_eq!(text, "ask");
            stream.write_all(b"answer").unwrap();
            drop(stream);
            text.clear();
            proxy.read_to_string(&mut text).unwrap();
            assert_eq!(text, "answer");
        }
    }
    #[test]
    fn the_app_answers_each_device_that_sends_datagrams() {
        if !alone() {
            return;
        }
        let (home, _dials, said) = home();
        let app = program();
        let port = app.local_addr().unwrap().port();
        let (mut proxy, stream) = UnixStream::pair().unwrap();
        proxy.set_read_timeout(Some(PATIENCE)).unwrap();
        let told = thread::spawn({
            let home = home.clone();
            move || home.told(stream, port)
        });
        let devices = ["192.168.1.50:40000", "192.168.1.51:40000"].map(|d| d.parse().unwrap());
        for device in devices {
            packets::send(&mut proxy, Some(device), b"ask").unwrap();
        }
        let asked = devices.map(|_| hear(&app));
        for (device, (text, from)) in devices.iter().zip(&asked) {
            assert_eq!((text.as_str(), from.ip()), ("ask", (*device.ip()).into()));
        }
        // In the other order, so that nothing but the address tells them apart.
        for (_, from) in asked.iter().rev() {
            app.send_to(from.ip().to_string().as_bytes(), from).unwrap();
        }
        for device in devices.iter().rev() {
            let answer = packets::receive_from(&mut proxy).unwrap();
            assert_eq!(answer, (*device, device.ip().to_string().into_bytes()));
        }
        // More than it remembers. Each of them is heard, and the newest gets its answer.
        for n in 0..CALLERS as u16 + 100 {
            let [a, b] = n.to_be_bytes();
            let device = SocketAddrV4::new(Ipv4Addr::new(10, 1, a, b), 5000);
            packets::send(&mut proxy, Some(device), b"ask").unwrap();
            let (_, from) = hear(&app);
            assert_eq!(from.ip(), *device.ip());
            app.send_to(b"answer", from).unwrap();
            let answer = packets::receive_from(&mut proxy).unwrap();
            assert_eq!(answer, (device, b"answer".to_vec()));
        }
        let files = std::fs::read_dir("/proc/self/fd").unwrap().count();
        assert!(files < CALLERS + 600, "{files} files");
        assert!(said.try_recv().is_err());
        drop(proxy);
        assert!(told.join().unwrap().is_err(), "the proxy went away");
    }
    #[test]
    fn an_address_in_use_stays_however_many_come() {
        if !alone() {
            return;
        }
        let (home, ..) = home();
        let (first, second) = (
            Ipv4Addr::new(192, 168, 1, 50),
            Ipv4Addr::new(192, 168, 1, 51),
        );
        let bind = |address| UdpSocket::bind((address, 0)).map(drop);
        let _held = home.hold(first).unwrap();
        home.hold(second).unwrap();
        for n in 0..ADDRESSES as u16 {
            let [a, b] = n.to_be_bytes();
            home.hold(Ipv4Addr::new(10, 2, a, b)).unwrap();
        }
        assert!(bind(first).is_ok());
        let gone = bind(second).unwrap_err();
        assert_eq!(gone.kind(), ErrorKind::AddrNotAvailable);
        assert_eq!(lock(&home.addresses).len(), ADDRESSES);
    }
}

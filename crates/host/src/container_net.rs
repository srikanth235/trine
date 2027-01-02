//! DNS and port forwarding inside an app's loopback-only network namespace.
//! The host proxy checks each destination again before it connects.
use crate::{containers::Plan, disks::failed};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt, chown},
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
    vm::{Ask, CONTROL_SOCKET, Dial, Reach, Vitals, WEB_SOCKET, shared_socket},
};

const SUFFIX: &str = ".trine.internal";
const TTL: u8 = 60;
const MAX_LISTENERS: usize = 256;
const MAX_CONNECTIONS: usize = 256;

struct Outgoing {
    listener: TcpListener,
    target: Dial,
    last_used: Instant,
}

#[derive(Default)]
struct Names {
    services: Vec<String>,
    reach: Vec<Reach>,
    dial: Option<PathBuf>,
    assigned: HashMap<String, Ipv4Addr>,
    outgoing: Vec<Outgoing>,
}

impl Names {
    fn ports_for(&self, name: &str) -> Vec<u16> {
        let internal = name.strip_suffix(SUFFIX);
        let public = name.rsplit_once('.').is_some_and(|(_, last)| {
            !matches!(last, "internal" | "local" | "localhost" | "arpa")
                && !last.bytes().all(|b| b.is_ascii_digit())
        });
        let mut ports: Vec<_> = self
            .reach
            .iter()
            .filter_map(|reach| match (internal, reach) {
                (Some(name), Reach::App { service, port, .. }) if service == name => Some(*port),
                (
                    _,
                    Reach::App {
                        alias: Some(alias), ..
                    },
                ) if alias.host == name => Some(alias.port),
                (None, Reach::Host { host, port }) if host == name => Some(*port),
                (None, Reach::Host { host, port: 443 }) if host == "*" && public => Some(443),
                _ => None,
            })
            .collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// Publish an address only when every advertised port can actually forward.
    /// Linux already routes all of 127/8 through lo, including these aliases.
    fn listen(&mut self, name: &str, mut ports: Vec<u16>) -> io::Result<Ipv4Addr> {
        if self.dial.is_none() || ports.is_empty() || ports.contains(&0) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let address = match self.assigned.get(name) {
            Some(address) => *address,
            None => {
                // Never retarget an address an app might still have cached.
                let slot = u16::try_from(self.assigned.len() + 1)
                    .map_err(|_| io::Error::other("No free addresses."))?;
                let [a, b] = slot.to_be_bytes();
                Ipv4Addr::new(127, 85, a, b)
            }
        };
        for old in self.outgoing.iter_mut().filter(|s| s.target.host == name) {
            old.last_used = Instant::now();
            ports.retain(|port| *port != old.target.port);
        }
        // A wildcard must not cost a permanent descriptor or thread per name.
        if self.outgoing.len() + ports.len() > MAX_LISTENERS {
            self.outgoing
                .retain(|s| s.last_used.elapsed() < Duration::from_secs(TTL.into()));
            if self.outgoing.len() + ports.len() > MAX_LISTENERS {
                return Err(io::Error::other("No free listeners."));
            }
        }
        let mut new = Vec::new();
        for port in ports {
            let listener = TcpListener::bind((address, port))?;
            listener.set_nonblocking(true)?;
            new.push(Outgoing {
                listener,
                target: Dial {
                    host: name.into(),
                    port,
                    udp: false,
                },
                last_used: Instant::now(),
            });
        }
        self.outgoing.extend(new);
        self.assigned.insert(name.into(), address);
        Ok(address)
    }

    fn answer(&mut self, question: &[u8]) -> Option<Vec<u8>> {
        let number = |at: usize| {
            Some(u16::from_be_bytes([
                *question.get(at)?,
                *question.get(at + 1)?,
            ]))
        };
        if number(4)? != 1 || question[2] & 0xf8 != 0 {
            return None;
        }
        let mut name = String::new();
        let mut at = 12;
        loop {
            let len = *question.get(at)? as usize;
            at += 1;
            if len == 0 {
                break;
            }
            if len > 63 || at + len > 12 + 254 {
                return None;
            }
            let label = question.get(at..at + len)?;
            if !label
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
                || label.starts_with(b"-")
                || label.ends_with(b"-")
            {
                return None;
            }
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(std::str::from_utf8(label).ok()?);
            at += len;
        }
        name.make_ascii_lowercase();
        let ipv4 = number(at)? == 1;
        if number(at + 2)? != 1 {
            return None;
        }
        let mut reply = question.get(..at + 4)?.to_vec();
        let local = name == "localhost" || self.services.contains(&name);
        let ports = self.ports_for(&name);
        let (code, found) = if !local && ports.is_empty() {
            (3, None) // NXDOMAIN
        } else if !ipv4 {
            (0, None) // In particular, an AAAA lookup allocates nothing.
        } else if local {
            (0, Some(Ipv4Addr::LOCALHOST))
        } else {
            match self.listen(&name, ports) {
                Ok(address) => (0, Some(address)),
                Err(_) => (2, None), // SERVFAIL, retry later.
            }
        };
        reply[2] = 0x80 | (question[2] & 0x01);
        reply[3] = 0x80 | code;
        reply[6..12].copy_from_slice(&[0, found.is_some() as u8, 0, 0, 0, 0]);
        if let Some(address) = found {
            reply.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, TTL, 0, 4]);
            reply.extend(address.octets());
        }
        Some(reply)
    }
}

fn line(stream: &UnixStream) -> io::Result<String> {
    let mut line = String::new();
    // The proxy's first byte of payload may follow the newline immediately.
    BufReader::with_capacity(1, stream.take(4096)).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(line)
}

fn forward_out(dial: &Path, target: &Dial, app: TcpStream) -> io::Result<()> {
    let stream = target.through(UnixStream::connect(dial)?)?;
    app.set_nodelay(true)?;
    relay::run(app, stream, relay::IDLE)
}

// One poller accepts both directions. Reserve separate budgets so outbound
// connections cannot keep the host from checking an app's web port.
fn relay_one(active: &Arc<()>, work: impl FnOnce() + Send + 'static) {
    if Arc::strong_count(active) > MAX_CONNECTIONS {
        return;
    }
    let slot = active.clone();
    let _ = thread::Builder::new().spawn(move || {
        work();
        drop(slot);
    });
}

fn watch(socket: &impl AsRawFd) -> libc::pollfd {
    libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }
}

fn accepted<S, A>(connection: io::Result<(S, A)>) -> io::Result<Option<S>> {
    match connection {
        Ok((stream, _)) => Ok(Some(stream)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock
                    | io::ErrorKind::Interrupted
                    | io::ErrorKind::ConnectionAborted
            ) =>
        {
            Ok(None)
        }
        Err(e) if matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE)) => {
            thread::sleep(Duration::from_millis(100));
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

#[derive(Default)]
struct Forwards {
    incoming: Vec<(UnixListener, u16)>,
    names: Names,
    into_app: Arc<()>,
    out_of_app: Arc<()>,
    events: Vec<libc::pollfd>,
}

impl Forwards {
    fn poll(&mut self, dns: &UdpSocket, wait_ms: i32) -> io::Result<()> {
        let Self {
            incoming,
            names,
            events,
            into_app,
            out_of_app,
        } = self;
        events.clear();
        events.extend(incoming.iter().map(|(listener, _)| watch(listener)));
        events.extend(names.outgoing.iter().map(|s| watch(&s.listener)));
        events.push(watch(dns));
        // SAFETY: the vector contains exactly len initialized pollfd values.
        // Its storage and all sockets stay live for the duration of poll.
        if unsafe { libc::poll(events.as_mut_ptr(), events.len() as libc::nfds_t, wait_ms) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(());
            }
            return Err(error);
        }
        let (published, rest) = events.split_at(incoming.len());
        let (outgoing, dns_ready) = rest.split_at(names.outgoing.len());
        for ((listener, port), event) in incoming.iter().zip(published) {
            if event.revents != 0
                && let Some(stream) = accepted(listener.accept())?
            {
                let address = (Ipv4Addr::LOCALHOST, *port).into();
                relay_one(into_app, move || {
                    if let Ok(tcp) = TcpStream::connect_timeout(&address, crate::PATIENCE) {
                        let _ = relay::run(stream, tcp, relay::IDLE);
                    }
                });
            }
        }
        for (socket, event) in names.outgoing.iter_mut().zip(outgoing) {
            if event.revents != 0
                && let Some(app) = accepted(socket.listener.accept())?
                && let Some(dial) = names.dial.clone()
            {
                socket.last_used = Instant::now();
                let target = socket.target.clone();
                relay_one(out_of_app, move || {
                    let _ = forward_out(&dial, &target, app);
                });
            }
        }
        // Answer last, since this can change the listeners we polled.
        if dns_ready[0].revents != 0 {
            let mut question = [0; 1500];
            let (n, from) = dns.recv_from(&mut question)?;
            if let Some(reply) = names.answer(&question[..n]) {
                let _ = dns.send_to(&reply, from);
            }
        }
        Ok(())
    }
}

#[cfg(any(target_os = "linux", test))]
fn loopback_only(devices: &str) -> bool {
    let mut interfaces = devices
        .lines()
        .skip(2)
        .filter(|line| !line.trim().is_empty());
    interfaces
        .next()
        .and_then(|line| line.split_once(':'))
        .is_some_and(|(name, _)| name.trim() == "lo")
        && interfaces.next().is_none()
}

/// The network that this program is in, for its helper to see that it is in another.
pub(crate) fn network() -> Result<String> {
    let net = Path::new("/proc/self/ns/net");
    let link = fs::read_link(net).map_err(failed(net))?;
    Ok(link.to_string_lossy().into_owned())
}
/// `outside` is the network of whoever started this. Process 1 can't be asked everywhere, as in a cloud session.
#[cfg(target_os = "linux")]
fn bring_loopback(outside: &str) -> Result {
    let devices = Path::new("/proc/self/net/dev");
    if outside.is_empty()
        || network()? == outside
        || !loopback_only(&fs::read_to_string(devices).map_err(failed(devices))?)
    {
        return Err("The app needs a separate network with only loopback.".into());
    }
    // A runtime may already have brought it up, but without multicast.
    trine_core::inside::loopback().map_err(|e| format!("The app's loopback is unavailable: {e}"))
}

// The web user and the outbound proxy have different socket directories.
// Remove old sockets even if this launch no longer publishes their ports.
fn socket_folder(dir: &Path, group: Option<u32>) -> Result {
    let prepare = || -> io::Result<()> {
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    && fs::symlink_metadata(dir)?.is_dir() => {}
            other => other?,
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_socket() {
                fs::remove_file(entry.path())?;
            }
        }
        if let Some(gid) = group {
            chown(dir, None, Some(gid))?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o710))?;
        }
        Ok(())
    };
    prepare().map_err(failed(dir))
}

pub(crate) fn bind_private(path: &Path) -> Result<UnixListener> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(path).map_err(failed(path))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Ok(_) => return Err(format!("{} isn't a socket.", path.display())),
        Err(e) => return Err(failed(path)(e)),
    }
    let listener = UnixListener::bind(path).map_err(failed(path))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(failed(path))?;
    Ok(listener)
}

fn publish(path: &Path, group: Option<u32>) -> Result<UnixListener> {
    let listener = bind_private(path)?;
    if let Some(gid) = group {
        chown(path, None, Some(gid))
            .and_then(|_| fs::set_permissions(path, fs::Permissions::from_mode(0o660)))
            .map_err(failed(path))?;
    }
    listener.set_nonblocking(true).map_err(failed(path))?;
    Ok(listener)
}

pub(crate) fn read_plan(paths: &Paths, app: &str) -> Result<Plan> {
    crate::named(app)?;
    let file = paths.run.join("machines").join(app);
    let bytes = fs::read(&file).map_err(failed(&file))?;
    // A serde error can quote a value from a file that includes app secrets.
    let plan: Plan =
        serde_json::from_slice(&bytes).map_err(|_| format!("{app}: unreadable container plan."))?;
    let out = !plan.reach.is_empty() || !plan.answers.is_empty();
    let expected = out.then(|| crate::outbound::socket(paths, app));
    if plan.app != app
        || plan.dial.as_deref().map(Path::new) != expected.as_deref()
        || plan.services.is_empty()
        || plan.services.iter().any(|s| !is_name(&s.name))
        || plan.web == Some(0)
        || plan.publish.contains(&0)
        || plan.answers.iter().any(|a| a.port == 0 || a.inside == 0)
        || plan.reach.iter().any(|r| match r {
            Reach::Host { host, port } => *port == 0 || (host == "*" && *port != 443),
            Reach::Home { address, port, .. } => *port == 0 || !address.is_private(),
            Reach::App {
                service,
                port,
                alias,
            } => {
                *port == 0
                    || !is_name(service)
                    || alias.as_ref().is_some_and(|alias| {
                        alias.port == 0 || alias.host.is_empty() || alias.host.contains('/')
                    })
            }
        })
    {
        return Err(format!("{app}: inconsistent container network plan."));
    }
    Ok(plan)
}

fn ports(
    dir: &Path,
    plan: &Plan,
    web: Option<u32>,
    proxy: Option<u32>,
) -> Result<Vec<(UnixListener, u16)>> {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o711)).map_err(failed(dir))?;
    socket_folder(&dir.join("web"), web)?;
    socket_folder(&dir.join("shared"), proxy)?;
    let mut incoming = Vec::new();
    if let Some(port) = plan.web {
        incoming.push((publish(&dir.join(WEB_SOCKET), web)?, port));
    }
    for &port in &plan.publish {
        incoming.push((publish(&dir.join(shared_socket(port)), proxy)?, port));
    }
    Ok(incoming)
}

/// Devices at home that the app reaches, and those that call it. The proxy counts both.
#[cfg(target_os = "linux")]
fn home(dir: &Path, plan: &Plan, proxy: Option<u32>) -> Result {
    use trine_core::{
        inside::Home,
        vm::{Answer, home_socket},
    };
    let dial = plan.dial.clone().unwrap_or_default();
    let complain = |e| eprintln!("trine: could not connect: {e}");
    let home = Home::new(move || UnixStream::connect(&dial), complain);
    let why = |e| format!("The home network: {e}");
    home.reach(&plan.reach).map_err(why)?;
    for (port, udp) in Answer::insides(&plan.answers) {
        let listener = publish(&dir.join(home_socket(port, udp)), proxy)?;
        listener.set_nonblocking(false).map_err(why)?;
        let home = home.clone();
        let each = move || {
            loop {
                let Ok((stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let home = home.clone();
                let _ = thread::Builder::new().spawn(move || match udp {
                    true => home.told(stream, port),
                    false => home.called(stream, port),
                });
            }
        };
        thread::Builder::new().spawn(each).map_err(why)?;
    }
    Ok(())
}

/// Runs in the app's network namespace, with the host's filesystem. `outside` is the one it was started from.
pub fn serve(app: &str, outside: &str) -> Result {
    let paths = Paths::default();
    let plan = read_plan(&paths, app)?;
    #[cfg(target_os = "linux")]
    bring_loopback(outside)?;
    #[cfg(not(target_os = "linux"))]
    let _ = outside;
    let dns =
        UdpSocket::bind((Ipv4Addr::LOCALHOST, 53)).map_err(|e| format!("The name server: {e}"))?;
    let dir = paths.run.join("apps").join(app);
    let web = plan
        .web
        .map(|_| crate::user(crate::system::WEB).map(|(_, gid)| gid))
        .transpose()?;
    let proxy = (!plan.publish.is_empty() || !plan.answers.is_empty())
        .then(|| crate::user(crate::system::PROXY).map(|(_, gid)| gid))
        .transpose()?;
    let incoming = ports(&dir, &plan, web, proxy)?;
    #[cfg(target_os = "linux")]
    home(&dir, &plan, proxy)?;
    let names = Names {
        services: plan.services.iter().map(|s| s.name.clone()).collect(),
        reach: plan.reach.clone(),
        dial: plan.dial.clone().map(PathBuf::from),
        ..Names::default()
    };
    drop(plan);
    let mut forwards = Forwards {
        incoming,
        names,
        ..Forwards::default()
    };
    let ready = dir.join("net-ready");
    fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&ready)
        .map_err(failed(&ready))?;
    loop {
        forwards
            .poll(&dns, -1)
            .map_err(|e| format!("{app}: network forwarding stopped: {e}"))?;
    }
}

fn respond(mut stream: UnixStream, stop: &Path, vitals: &impl Fn() -> Vitals) -> io::Result<()> {
    stream.set_read_timeout(Some(crate::PATIENCE))?;
    stream.set_write_timeout(Some(crate::PATIENCE))?;
    match serde_json::from_str::<Ask>(&line(&stream)?)? {
        Ask::Status { .. } => writeln!(stream, "{}", serde_json::to_string(&vitals())?),
        Ask::Stop => {
            UnixStream::connect(stop)?;
            writeln!(stream, "{{\"ok\":true}}")
        }
    }
}

/// Answers the engine's questions about a container app, as the guest does for a VM.
pub fn control(paths: &Paths, app: &str, vitals: impl Fn() -> Vitals + Send + 'static) -> Result {
    crate::named(app)?;
    let dir = paths.run.join("apps").join(app);
    let listener = bind_private(&dir.join(CONTROL_SOCKET))?;
    let stop = dir.join("stop");
    thread::Builder::new()
        .spawn(move || {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = respond(stream, &stop, &vitals);
                    }
                    Err(_) => thread::sleep(Duration::from_millis(100)),
                }
            }
        })
        .map(drop)
        .map_err(|e| format!("{app}: the control listener: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use trine_core::vm::{Alias, Answer};

    struct Place(Paths);
    impl Place {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("tn-{name}-{}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            let paths = Paths::inside(&dir);
            fs::create_dir_all(paths.run.join("apps/mail")).unwrap();
            Self(paths)
        }

        fn app(&self) -> PathBuf {
            self.0.run.join("apps/mail")
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.run.parent().unwrap());
        }
    }

    fn plan() -> Plan {
        serde_json::from_value(serde_json::json!({
            "app": "mail", "memory_mib": 512, "cpus": 1, "web": 8080,
            "runtime": "docker", "publish": [], "reach": [], "files": [],
            "services": [{"name": "db", "image":"example", "argv":[], "env":{},
                "cwd":"", "user":"", "data":[], "stop_signal":15}]
        }))
        .unwrap()
    }

    fn host(name: &str, port: u16) -> Reach {
        Reach::Host {
            host: name.into(),
            port,
        }
    }

    fn ask(name: &str, kind: u8) -> Vec<u8> {
        let mut question = vec![7, 7, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            question.push(label.len() as u8);
            question.extend(label.bytes());
        }
        question.extend([0, 0, kind, 0, 1]);
        question
    }

    #[test]
    fn helper_accepts_only_a_loopback_network() {
        let head = "Inter-\n face\n";
        assert!(!loopback_only(head));
        assert!(loopback_only(&format!("{head}    lo: 0 0\n")));
        assert!(!loopback_only(&format!("{head} lo: 0 0\neth0: 0 0\n")));
        assert!(!loopback_only(&format!("{head}eth0: 0 0\n")));
    }

    #[test]
    fn plan_and_proxy_must_belong_to_this_app() {
        let Place(ref paths) = Place::new("plan");
        let mut plan = plan();
        let file = paths.run.join("machines/mail");
        crate::containers::save(paths, &plan).unwrap();
        assert!(read_plan(paths, "mail").is_ok());
        assert!(read_plan(paths, "../mail").is_err());
        plan.dial = Some(crate::outbound::socket(paths, "mail").display().to_string());
        crate::containers::save(paths, &plan).unwrap();
        assert!(
            read_plan(paths, "mail").is_err(),
            "isolated apps have no proxy"
        );
        plan.reach.push(host("example.com", 443));
        crate::containers::save(paths, &plan).unwrap();
        assert!(read_plan(paths, "mail").is_ok());
        let reach = std::mem::take(&mut plan.reach);
        plan.answers.push(Answer {
            port: 8883,
            inside: 8883,
            udp: false,
        });
        crate::containers::save(paths, &plan).unwrap();
        assert!(read_plan(paths, "mail").is_ok(), "devices at home call it");
        plan.reach = reach;
        plan.dial = Some(
            crate::outbound::socket(paths, "other")
                .display()
                .to_string(),
        );
        crate::containers::save(paths, &plan).unwrap();
        assert!(read_plan(paths, "mail").is_err());
        plan.app = "other".into();
        fs::write(&file, serde_json::to_vec(&plan).unwrap()).unwrap();
        assert!(read_plan(paths, "mail").is_err());
        fs::write(&file, br#"{"cpus":"private-value"}"#).unwrap();
        assert!(
            !read_plan(paths, "mail")
                .unwrap_err()
                .contains("private-value")
        );
    }

    #[test]
    fn isolated_apps_resolve_only_their_own_services() {
        let mut names = Names {
            services: vec!["db".into()],
            ..Names::default()
        };
        for service in ["localhost", "DB"] {
            let reply = names.answer(&ask(service, 1)).unwrap();
            assert_eq!(reply[reply.len() - 4..], [127, 0, 0, 1]);
        }
        for peer in [
            "www.example.com",
            "smtp.trine.internal",
            "smtp",
            "127.0.0.1",
        ] {
            let reply = names.answer(&ask(peer, 1)).unwrap();
            assert_eq!((reply[3] & 15, reply[7]), (3, 0));
        }
        assert!(names.outgoing.is_empty());
    }

    #[test]
    fn https_never_grants_extra_ports_on_local_or_shared_names() {
        let mut names = Names {
            reach: vec![
                host("*", 443),
                host("files.local", 8443),
                host("site.test", 443),
                Reach::app("smtp", 587, None),
            ],
            ..Names::default()
        };
        for name in [
            "db",
            "127.0.0.1",
            "server.internal",
            "other.local",
            "other.localhost",
            "mail.trine.internal",
            "home.arpa",
        ] {
            assert!(names.ports_for(name).is_empty(), "{name}");
        }
        assert_eq!(names.ports_for("files.local"), [8443]);
        assert_eq!(names.ports_for("smtp.trine.internal"), [587]);
        assert_eq!(names.ports_for("site.test"), [443]);
        assert_eq!(names.ports_for("example.com"), [443]);
        let aaaa = names.answer(&ask("example.com", 28)).unwrap();
        assert_eq!((aaaa[3] & 15, aaaa[7]), (0, 0));
        let mut broken = ask("example.com", 1);
        broken[13] = b'.';
        assert!(names.answer(&broken).is_none());
        broken = ask("example.com", 1);
        broken.pop();
        assert!(names.answer(&broken).is_none());
        assert!(names.assigned.is_empty());
        let no_proxy = names.answer(&ask("example.com", 1)).unwrap();
        assert_eq!((no_proxy[3] & 15, no_proxy[7]), (2, 0));
    }

    #[test]
    fn approved_web_aliases_are_the_only_localhost_names_with_ports() {
        let names = Names {
            reach: vec![Reach::app(
                "oidc",
                1411,
                Some(Alias {
                    host: "pocket-id.localhost".into(),
                    port: 7474,
                    tls: false,
                }),
            )],
            ..Names::default()
        };
        assert_eq!(names.ports_for("oidc.trine.internal"), [1411]);
        assert_eq!(names.ports_for("pocket-id.localhost"), [7474]);
        for name in [
            "other.localhost",
            "pocket-id.localhost.example",
            "oidc",
            "localhost",
        ] {
            assert!(names.ports_for(name).is_empty(), "{name}");
        }
        let mut isolated = Names {
            reach: vec![Reach::app("oidc", 1411, None)],
            ..Names::default()
        };
        assert!(isolated.ports_for("pocket-id.localhost").is_empty());
        let reply = isolated.answer(&ask("pocket-id.localhost", 1)).unwrap();
        assert_eq!((reply[3] & 15, reply[7]), (3, 0));
    }

    #[test]
    fn private_control_refuses_bad_binds_and_requires_a_live_stop_listener() {
        let place = Place::new("control");
        let control_path = place.app().join(CONTROL_SOCKET);
        fs::write(&control_path, b"keep").unwrap();
        assert!(control(&place.0, "mail", Vitals::default).is_err());
        assert_eq!(fs::read(&control_path).unwrap(), b"keep");
        fs::remove_file(&control_path).unwrap();
        let listener = bind_private(&control_path).unwrap();
        assert_eq!(fs::metadata(&control_path).unwrap().mode() & 0o777, 0o600);
        let stop = place.app().join("stop");
        let send = |ask: Ask| {
            let mut client = UnixStream::connect(&control_path).unwrap();
            writeln!(client, "{}", serde_json::to_string(&ask).unwrap()).unwrap();
            let (server, _) = listener.accept().unwrap();
            respond(server, &stop, &Vitals::default)?;
            line(&client)
        };
        assert_eq!(
            serde_json::from_str::<Vitals>(&send(Ask::Status { now: 0 }).unwrap()).unwrap(),
            Vitals::default()
        );
        assert!(send(Ask::Stop).is_err());
        let _stop = bind_private(&stop).unwrap();
        assert_eq!(send(Ask::Stop).unwrap().trim(), r#"{"ok":true}"#);
    }

    #[test]
    fn isolated_restart_removes_previous_shared_ports() {
        let place = Place::new("ports");
        let dir = place.app();
        let gid = fs::metadata(&dir).unwrap().gid();
        let mut plan = plan();
        plan.publish.push(587);
        let sockets = ports(&dir, &plan, Some(gid), Some(gid)).unwrap();
        assert_eq!(sockets.len(), 2);
        let web = dir.join(WEB_SOCKET);
        let shared = dir.join(shared_socket(587));
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!(mode(&dir), 0o711);
        for socket in [&web, &shared] {
            assert_eq!(mode(socket), 0o660);
            assert_eq!(mode(socket.parent().unwrap()), 0o710);
        }
        drop(sockets);
        plan.publish.clear();
        let isolated = ports(&dir, &plan, Some(gid), None).unwrap();
        assert_eq!(isolated.len(), 1);
        assert!(web.exists());
        assert!(!shared.exists());
    }

    fn wait_for<S, A>(accept: impl Fn() -> io::Result<(S, A)>) -> S {
        let start = Instant::now();
        loop {
            if let Some(stream) = accepted(accept()).unwrap() {
                return stream;
            }
            assert!(start.elapsed() < crate::PATIENCE);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_isolated_apps_web_health_check_still_reaches_its_declared_port() {
        let place = Place::new("health");
        let dir = place.app();
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        backend.set_nonblocking(true).unwrap();
        let mut plan = plan();
        plan.web = Some(backend.local_addr().unwrap().port());
        let gid = fs::metadata(&dir).unwrap().gid();
        let mut forwards = Forwards {
            incoming: ports(&dir, &plan, Some(gid), None).unwrap(),
            ..Forwards::default()
        };
        let dns = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut web = UnixStream::connect(dir.join(WEB_SOCKET)).unwrap();
        web.set_read_timeout(Some(crate::PATIENCE)).unwrap();
        web.write_all(b"ping").unwrap();
        forwards.poll(&dns, 1000).unwrap();
        let mut app = wait_for(|| backend.accept());
        app.set_read_timeout(Some(crate::PATIENCE)).unwrap();
        let mut data = [0; 4];
        app.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"ping");
        app.write_all(b"pong").unwrap();
        web.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"pong");
        assert!(forwards.names.outgoing.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_busy_port_is_not_advertised_as_a_working_address() {
        let bound = TcpListener::bind(("127.85.0.1", 0)).unwrap();
        let port = bound.local_addr().unwrap().port();
        let mut names = Names {
            reach: vec![host("example.com", port)],
            dial: Some("unused".into()),
            ..Names::default()
        };
        let query = ask("example.com", 1);
        let busy = names.answer(&query).unwrap();
        assert_eq!((busy[3] & 15, busy[7]), (2, 0));
        assert!(names.assigned.is_empty() && names.outgoing.is_empty());
        drop(bound);
        let ok = names.answer(&query).unwrap();
        assert_eq!((ok[3] & 15, ok[7]), (0, 1));
        assert_eq!(names.answer(&query).unwrap(), ok);
        assert_eq!(names.outgoing.len(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dns_to_proxy_keeps_the_exact_host_port_and_first_byte_of_payload() {
        let place = Place::new("relay");
        let path = place.app().join("dial.sock");
        let proxy = bind_private(&path).unwrap();
        proxy.set_nonblocking(true).unwrap();
        let port = TcpListener::bind(("127.85.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dns = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client.set_read_timeout(Some(crate::PATIENCE)).unwrap();
        let mut forwards = Forwards::default();
        forwards.names.dial = Some(path);
        forwards.names.reach = vec![host("example.com", port), host("second.example", port)];
        for (slot, name) in [(1, "example.com"), (2, "second.example")] {
            client
                .send_to(&ask(name, 1), dns.local_addr().unwrap())
                .unwrap();
            forwards.poll(&dns, 1000).unwrap();
            let mut buffer = [0; 512];
            let n = client.recv(&mut buffer).unwrap();
            assert_eq!(buffer[n - 4..n], [127, 85, 0, slot]);
        }
        let mut app = TcpStream::connect(("127.85.0.2", port)).unwrap();
        app.set_read_timeout(Some(crate::PATIENCE)).unwrap();
        forwards.poll(&dns, 1000).unwrap();
        let mut stream = wait_for(|| proxy.accept());
        stream.set_read_timeout(Some(crate::PATIENCE)).unwrap();
        let target = serde_json::from_str::<Dial>(&line(&stream).unwrap()).unwrap();
        assert_eq!(
            target,
            Dial {
                host: "second.example".into(),
                port,
                udp: false
            }
        );
        stream.write_all(b"{\"ok\":true}\nhello").unwrap();
        let mut payload = [0; 5];
        app.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"hello");
        app.write_all(b"reply").unwrap();
        stream.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"reply");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn alias_dns_binds_the_public_web_port() {
        let mut names = Names {
            reach: vec![Reach::app(
                "oidc",
                1411,
                Some(Alias {
                    host: "pocket-id.localhost".into(),
                    port: 7474,
                    tls: false,
                }),
            )],
            dial: Some("unused".into()),
            ..Names::default()
        };
        let query = ask("pocket-id.localhost", 1);
        let reply = names.answer(&query).unwrap();
        assert_eq!((reply[3] & 15, reply[7]), (0, 1));
        assert_eq!(reply[reply.len() - 4..], [127, 85, 0, 1]);
        assert_eq!(names.outgoing.len(), 1);
        assert_eq!(
            names.outgoing[0].target,
            Dial {
                host: "pocket-id.localhost".into(),
                port: 7474,
                udp: false
            }
        );
        assert_eq!(
            names.outgoing[0].listener.local_addr().unwrap().port(),
            7474
        );
        assert_eq!(names.answer(&query).unwrap(), reply);
        let internal = names.answer(&ask("oidc.trine.internal", 1)).unwrap();
        assert_eq!((internal[3] & 15, internal[7]), (0, 1));
        assert_eq!(internal[internal.len() - 4..], [127, 85, 0, 2]);
        assert_eq!(names.outgoing.len(), 2);
        assert_eq!(names.outgoing[1].target.port, 1411);
        let other = names.answer(&ask("other.localhost", 1)).unwrap();
        assert_eq!((other[3] & 15, other[7]), (3, 0));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_container_reaches_an_https_alias_where_its_certificate_is() {
        use crate::outbound::{self, tests as front};
        const NAME: &str = "pocket-id.home.test";
        let place = Place::new("front");
        let paths = place.0.clone();
        front::pocket_id(&paths);
        let (port, cert) = front::secure_page(NAME, "sign in");
        outbound::https_listener(&paths, port, vec![NAME.into()]).unwrap();
        // In local mode the port in the address is the listener's own.
        let list = front::signs_in_at(Alias {
            host: NAME.into(),
            port,
            tls: true,
        });
        front::write_list(&paths, "mail", &list);
        let proxy = paths.clone();
        thread::spawn(move || outbound::proxy(&proxy));
        let dial = outbound::socket(&paths, "mail");
        let start = Instant::now();
        while !dial.exists() {
            assert!(start.elapsed() < crate::PATIENCE);
            thread::sleep(Duration::from_millis(5));
        }

        let mut forwards = Forwards::default();
        forwards.names.dial = Some(dial);
        forwards.names.reach = list.reach;
        for other in ["home.test", "notes.home.test"] {
            let reply = forwards.names.answer(&ask(other, 1)).unwrap();
            assert_eq!((reply[3] & 15, reply[7]), (3, 0), "{other}");
        }
        let reply = forwards.names.answer(&ask(NAME, 1)).unwrap();
        let address: [u8; 4] = reply[reply.len() - 4..].try_into().unwrap();
        let app = TcpStream::connect((Ipv4Addr::from(address), port)).unwrap();
        app.set_read_timeout(Some(crate::PATIENCE)).unwrap();
        let dns = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        forwards.poll(&dns, 1000).unwrap();
        assert_eq!(front::visit(app, NAME, &cert).unwrap(), "sign in");
    }
}

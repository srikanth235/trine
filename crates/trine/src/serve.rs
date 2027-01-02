//! Standalone Linux supervisor. The proxy, web service and door each have
//! their own user. App keepers outlive this process.
use crate::client::peer_uid;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, ErrorKind, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown},
        net::{UnixListener, UnixStream},
    },
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use trine_core::{config::Config, paths::Paths};
use trine_host::{
    Runtime,
    logging::{Capture, Log},
};

const USAGE: &str =
    "Usage: sudo trine serve [--data-dir FOLDER] [--run-dir FOLDER] [--stop] [--apps]
  --data-dir  absolute path to the database, apps and copies
  --run-dir   sockets and pid file (defaults to DATA/run with --data-dir)
  --stop      stop the supervisor for the same folders. Apps keep running
  --apps      with --stop, end the apps too, and release their disks";

#[derive(Default)]
struct Options {
    data: Option<PathBuf>,
    run: Option<PathBuf>,
    stop: bool,
    apps: bool,
}
fn options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" | "--run-dir" => {
                let slot = if arg == "--data-dir" {
                    &mut options.data
                } else {
                    &mut options.run
                };
                let folder = args
                    .next()
                    .ok_or_else(|| format!("{arg} needs a folder."))?;
                if slot.is_some() || !Path::new(folder).is_absolute() {
                    return Err(format!("{arg} needs one absolute path."));
                }
                *slot = Some(folder.into());
            }
            "--stop" => options.stop = true,
            "--apps" => options.apps = true,
            other => return Err(format!("Unknown option {other}.\n{USAGE}")),
        }
    }
    Ok(options)
}

fn validate(paths: &Paths) -> Result<(), String> {
    for path in [&paths.state, &paths.run, &paths.config] {
        if !path.is_absolute()
            || path.file_name().is_none()
            || path.components().any(|c| c == Component::ParentDir)
        {
            return Err(format!(
                "Use an absolute path without '..': {}",
                path.display()
            ));
        }
    }
    if paths.state.starts_with(&paths.run)
        || [
            "apps",
            "backup",
            "copies",
            "disks",
            "images",
            "image-store",
            "image-store.ext4",
            "image-store.ext4.new",
            "image-request-mib",
            "image-limit-mib",
        ]
        .iter()
        .any(|name| {
            paths.run.starts_with(paths.state.join(name))
                || paths.config.starts_with(paths.state.join(name))
        })
        || [paths.logs(), paths.door(), paths.web_state()]
            .iter()
            .any(|p| {
                paths.run.starts_with(p) || p.starts_with(&paths.run) || paths.config.starts_with(p)
            })
        || paths.config.starts_with(&paths.run)
    {
        return Err(
            "Use separate data, config and socket locations, or keep sockets in DATA/run.".into(),
        );
    }
    Ok(())
}

type Account = (u32, u32);

fn service_user(name: &str) -> Result<Account, String> {
    let login = std::ffi::CString::new(name).expect("fixed service name");
    // SAFETY: this supervisor has one thread. Copy both values before the next lookup.
    let lookup = || unsafe {
        libc::getpwnam(login.as_ptr())
            .as_ref()
            .map(|u| (u.pw_uid, u.pw_gid))
    };
    if let Some(user) = lookup() {
        return Ok(user);
    }
    let status = Command::new("/usr/sbin/useradd")
        .args([
            "--system",
            "--user-group",
            "--no-create-home",
            "--shell",
            "/usr/sbin/nologin",
            name,
        ])
        .status()
        .map_err(|e| format!("Couldn't create {name}: {e}"))?;
    lookup().ok_or_else(|| format!("Couldn't create {name} ({status})."))
}

fn check_users(users: &[Account]) -> Result<(), String> {
    for (index, &(uid, gid)) in users.iter().enumerate() {
        if uid == 0 || gid == 0 || users[..index].iter().any(|&(u, g)| uid == u || gid == g) {
            return Err(
                "Trine needs a separate unprivileged user and group for each service.".into(),
            );
        }
    }
    Ok(())
}

// No untrusted parent may replace a file or directory while root prepares it.
// A sticky system temporary directory is safe for a root-owned child.
fn parents(path: &Path, create: bool) -> io::Result<()> {
    let mut ancestors: Vec<_> = path.ancestors().skip(1).collect();
    while let Some(dir) = ancestors.pop() {
        if create {
            match fs::DirBuilder::new().mode(0o755).create(dir) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
                Ok(()) => fs::set_permissions(dir, Permissions::from_mode(0o755))?,
            }
        }
        let meta = fs::symlink_metadata(dir)?;
        if !meta.is_dir()
            || meta.uid() != 0
            || meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0
            || meta.mode() & 0o001 == 0
        {
            return Err(io::Error::other(format!(
                "{} must be a root-owned, traversable directory without untrusted writers or links.",
                dir.display()
            )));
        }
    }
    Ok(())
}

fn directory(path: &Path, owner: Account, mode: u32) -> io::Result<()> {
    let made = match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => true,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e),
    };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !made && (meta.uid() != owner.0 || meta.mode() & 0o022 != 0) {
        return Err(io::Error::other(format!(
            "Unexpected owner or writers: {}",
            path.display()
        )));
    }
    if meta.uid() != owner.0 || meta.gid() != owner.1 {
        fchown(&file, Some(owner.0), Some(owner.1))?;
    }
    file.set_permissions(Permissions::from_mode(mode))
}

fn private_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other(format!(
            "Expected an owned, private file: {}",
            path.display()
        )));
    }
    file.set_permissions(Permissions::from_mode(0o600))?;
    Ok(file)
}

fn config(path: &Path) -> io::Result<()> {
    parents(path, true)?;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
    {
        Ok(mut file) => {
            file.write_all(b"listen = \"127.0.0.1:7474\"\n")?;
            file.set_permissions(Permissions::from_mode(0o644))
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(path)?;
            if !meta.is_file()
                || meta.uid() != 0
                || meta.mode() & 0o022 != 0
                || meta.mode() & 0o004 == 0
            {
                return Err(io::Error::other(
                    "Use a readable root-owned config without other writers or links.",
                ));
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}

// A pid file is diagnostic only. Lock both locations, and exchange the stop
// request on a private socket. Stale or forged PIDs can never signal a process.
struct Control {
    _data: Held,
    _pid: Held,
    listener: UnixListener,
    socket: PathBuf,
    pid: PathBuf,
    engine: PathBuf,
}
impl Drop for Control {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_file(&self.pid);
        stale_socket(&self.engine);
    }
}
fn stale_socket(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        let _ = fs::remove_file(path);
    }
}
// A concurrent fork can keep a descriptor alive until exec. Release the
// lock explicitly, including on incomplete startup.
struct Held(File);
impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
fn lock(path: &Path) -> io::Result<Held> {
    let file = private_file(path)?;
    file.try_lock()
        .map_err(|_| io::Error::other(format!("Trine already runs here: {}", path.display())))?;
    Ok(Held(file))
}
fn unused(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
        Ok(m) if m.file_type().is_socket() && m.uid() == unsafe { libc::geteuid() } => {}
        Ok(_) => {
            return Err(io::Error::other(format!(
                "Unexpected socket: {}",
                path.display()
            )));
        }
    }
    match UnixStream::connect(path) {
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => Ok(true),
        Err(e) => Err(e),
        Ok(_) => Err(io::Error::other(format!(
            "Already listening on {}",
            path.display()
        ))),
    }
}
impl Control {
    fn start(paths: &Paths) -> io::Result<Self> {
        let data = lock(&paths.state.join(".serve.lock"))?;
        let pid = paths.pid();
        let mut file = lock(&pid)?;
        if unused(&paths.engine())? {
            fs::remove_file(paths.engine())?;
        }
        let socket = paths.run.join("serve.sock");
        if unused(&socket)? {
            fs::remove_file(&socket)?;
        }
        file.0.set_len(0)?;
        writeln!(file.0, "{}", std::process::id())?;
        let control = Self {
            _data: data,
            _pid: file,
            listener: UnixListener::bind(&socket)?,
            socket,
            pid,
            engine: paths.engine(),
        };
        fs::set_permissions(&control.socket, Permissions::from_mode(0o600))?;
        control.listener.set_nonblocking(true)?;
        Ok(control)
    }

    fn requested(&self) -> io::Result<Option<UnixStream>> {
        let mut stream = match self.listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        if peer_uid(&stream).ok() != Some(unsafe { libc::geteuid() }) {
            return Ok(None);
        }
        stream.set_read_timeout(Some(Duration::from_millis(250)))?;
        let mut request = [0; 5];
        Ok((stream.read_exact(&mut request).is_ok() && &request == b"stop\n").then_some(stream))
    }
}

fn stop(paths: &Paths) -> io::Result<()> {
    let socket = paths.run.join("serve.sock");
    let meta = fs::symlink_metadata(&socket)?;
    if !meta.file_type().is_socket()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::other("Expected a private supervisor socket."));
    }
    let mut stream = match UnixStream::connect(&socket) {
        // It was killed, or the power went, and only its socket is left.
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => return Ok(()),
        stream => stream?,
    };
    if peer_uid(&stream)? != unsafe { libc::geteuid() } {
        return Err(io::Error::other(
            "The supervisor is running as an unexpected user.",
        ));
    }
    stream.set_read_timeout(Some(Duration::from_secs(35)))?;
    stream.write_all(b"stop\n")?;
    let mut answer = [0; 5];
    stream.read_exact(&mut answer)?;
    if &answer != b"done\n" {
        return Err(io::Error::other("Trine didn't confirm stopping."));
    }
    Ok(())
}

/// Once the supervisor is gone. Removing a server needs it: what still runs has its files open.
#[cfg(target_os = "linux")]
fn end_apps(paths: &Paths) -> Result<(), String> {
    use trine_host::image_runtime as images;
    if images::is_idle(paths)? {
        return trine_host::close_disks(&paths.state);
    }
    let _alone = lock(&paths.state.join(".serve.lock")).map_err(|e| e.to_string())?;
    let runtime = trine_host::standalone_isolation()?;
    let mut private = images::start(paths, runtime)?;
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let mut command = Command::new(program);
    images::configure(paths, runtime, &mut command)?;
    let ended = command
        .arg("end-apps")
        .stdin(Stdio::null())
        .env("TRINE_DATA_DIR", &paths.state)
        .env("TRINE_RUN_DIR", &paths.run)
        .env("TRINE_STANDALONE", "1")
        .env("TRINE_ISOLATION", runtime.program())
        .status()
        .map_err(|e| format!("Couldn't end the apps: {e}"))?;
    if !ended.success() {
        return Err("Some apps are still running.".into());
    }
    private.shutdown()?;
    trine_host::close_disks(&paths.state)
}
#[cfg(not(target_os = "linux"))]
fn end_apps(_: &Paths) -> Result<(), String> {
    Ok(())
}

struct Service {
    part: &'static str,
    account: Option<Account>,
    child: Child,
    log: Log,
    capture: Option<Capture>,
    started: Instant,
    failures: u32,
}

fn spawn(
    paths: &Paths,
    runtime: Runtime,
    part: &'static str,
    account: Option<Account>,
    log: &Log,
) -> Result<(Child, Capture), String> {
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let mut command = Command::new(program);
    if account.is_some() {
        command
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin");
        if part == "door" {
            command.envs(trine_core::address::way_out());
        }
    } else if part == "engine" {
        // restic is bundled alongside Trine's helpers. Never put a caller's
        // custom program directory on the privileged search path.
        command.env("PATH", "/usr/local/lib/trine:/usr/lib/trine:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin");
        #[cfg(target_os = "linux")]
        trine_host::image_runtime::configure(paths, runtime, &mut command)?;
    } else {
        return Err(format!("No service account for {part}."));
    }
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: the single supervisor thread owns each direct child.
        // No allocation or locking between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if let Some(account) = account {
                    become_user(account, matches!(part, "web" | "proxy"))?;
                }
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    command
        .arg(part)
        .stdin(Stdio::null())
        .env_remove("TRINE_KEY")
        .env_remove("TRINE_TOKEN")
        .env_remove("TRINE_TOKEN_FILE")
        .env_remove("TRINE_SOCKET")
        .env("TRINE_DATA_DIR", &paths.state)
        .env("TRINE_RUN_DIR", &paths.run)
        .env("TRINE_CONFIG", &paths.config)
        .env("TRINE_PAGES", &paths.pages)
        .env("TRINE_PROGRAMS", &paths.programs)
        .env("TRINE_APPS", &paths.apps)
        .env("TRINE_STANDALONE", "1")
        .env("TRINE_ISOLATION", runtime.program());
    log.spawn(command)
        .map_err(|e| format!("Couldn't start the {part}: {e}"))
}

/// Drops all of root's rights but the one to answer at low ports. The web server keeps it for 443, and
/// the proxy for what devices at home find there, such as 53. Without it they say that they can't, and
/// the owner chooses another port.
///
/// # Safety
/// Only between fork and exec.
#[cfg(target_os = "linux")]
unsafe fn become_user((uid, gid): Account, low_ports: bool) -> io::Result<()> {
    const NET_BIND_SERVICE: u32 = 10;
    #[repr(C)]
    struct Head {
        version: u32,
        pid: i32,
    }
    /// Effective, permitted, inheritable.
    #[repr(C)]
    struct Rights([u32; 3]);
    let ok = |answer: libc::c_int| match answer {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    };
    // SAFETY: plain system calls, with values that live through them.
    unsafe {
        ok(libc::setgroups(0, std::ptr::null()))?;
        ok(libc::setgid(gid))?;
        if low_ports {
            ok(libc::prctl(libc::PR_SET_KEEPCAPS, 1, 0, 0, 0))?;
        }
        ok(libc::setuid(uid))?;
        if low_ports {
            let head = Head {
                version: 0x2008_0522,
                pid: 0,
            };
            let all = [Rights([1 << NET_BIND_SERVICE; 3]), Rights([0; 3])];
            if libc::syscall(libc::SYS_capset, &head, all.as_ptr()) == 0 {
                libc::prctl(
                    libc::PR_CAP_AMBIENT,
                    libc::PR_CAP_AMBIENT_RAISE,
                    NET_BIND_SERVICE,
                    0,
                    0,
                );
            } else {
                // Nothing of root's may be left.
                let none = [Rights([0; 3]), Rights([0; 3])];
                let gone = libc::syscall(libc::SYS_capset, &head, none.as_ptr());
                ok(gone as libc::c_int)?;
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Children(Vec<Service>);
impl Drop for Children {
    fn drop(&mut self) {
        for service in &mut self.0 {
            if let Ok(None) = service.child.try_wait() {
                // This process still owns an unreaped child. Its PID cannot be reused.
                unsafe { libc::kill(service.child.id() as i32, libc::SIGTERM) };
            }
        }
        let until = Instant::now() + Duration::from_secs(10);
        for service in &mut self.0 {
            while Instant::now() < until && matches!(service.child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(50));
            }
            if matches!(service.child.try_wait(), Ok(None)) {
                let _ = service.child.kill();
            }
            let _ = service.child.wait();
        }
    }
}

static STOPPING: AtomicBool = AtomicBool::new(false);
extern "C" fn stop_signal(_: libc::c_int) {
    STOPPING.store(true, Ordering::Relaxed);
}

fn supervise(
    paths: &Paths,
    control: &Control,
    runtime: Runtime,
) -> Result<Option<UnixStream>, String> {
    let web = service_user("trine-web")?;
    let proxy = service_user("trine-proxy")?;
    let door = service_user("trine-door")?;
    check_users(&[web, proxy, door])?;
    directory(&paths.web_state(), web, 0o700)
        .and_then(|()| directory(&paths.door(), door, 0o700))
        .and_then(|()| directory(&paths.web(), (0, web.1), 0o750))
        .and_then(|()| directory(&paths.run.join("proxy"), (0, 0), 0o755))
        .and_then(|()| directory(&paths.run.join("apps"), (0, 0), 0o755))
        .and_then(|()| directory(&paths.logs(), (0, 0), 0o700))
        .map_err(|e| format!("Couldn't prepare service folders: {e}"))?;
    config(&paths.config).map_err(|e| format!("{}: {e}", paths.config.display()))?;
    let here = Config::load(&paths.config)?.url();
    #[cfg(target_os = "linux")]
    let mut private = trine_host::image_runtime::start(paths, runtime)?;
    #[cfg(target_os = "linux")]
    let mut poll = Instant::now();
    #[cfg(target_os = "linux")]
    let mut prior_error = None;
    let mut children = Children::default();
    for (part, account) in [
        ("proxy", Some(proxy)),
        ("engine", None),
        ("web", Some(web)),
        ("door", Some(door)),
    ] {
        let log = Log::open(&paths.logs().join(format!("{part}.log")))
            .map_err(|e| format!("The {part} log: {e}"))?;
        let (child, capture) = spawn(paths, runtime, part, account, &log)?;
        children.0.push(Service {
            part,
            account,
            child,
            log,
            capture: Some(capture),
            started: Instant::now(),
            failures: 0,
        });
    }

    let mut ready = false;
    let mut pending = None;
    while !STOPPING.load(Ordering::Relaxed) {
        if let Some(stream) = control.requested().map_err(|e| e.to_string())? {
            pending = Some(stream);
            break;
        }
        #[cfg(target_os = "linux")]
        {
            private.check()?;
            if poll.elapsed() >= Duration::from_secs(2) {
                poll = Instant::now();
                let error = if paths.state.join("image-request-mib").exists() {
                    private.grow().err()
                } else {
                    None
                };
                if prior_error != error {
                    if let Some(e) = &error {
                        eprintln!("Image store growth failed: {e}");
                    }
                    prior_error = error;
                }
            }
        }
        let mut running = true;
        for service in &mut children.0 {
            if let Some(status) = service.child.try_wait().map_err(|e| e.to_string())? {
                running = false;
                // Drain this run before a new one can write to the same log.
                service.capture = None;
                let lifetime = service.started.elapsed();
                if lifetime < Duration::from_secs(1) {
                    continue;
                }
                service.failures = if lifetime < Duration::from_secs(10) {
                    service.failures + 1
                } else {
                    0
                };
                if service.failures >= 5 {
                    return Err(format!(
                        "The {} kept stopping ({status}). See {}/{}.log.",
                        service.part,
                        paths.logs().display(),
                        service.part
                    ));
                }
                let (child, capture) =
                    spawn(paths, runtime, service.part, service.account, &service.log)?;
                service.child = child;
                service.capture = Some(capture);
                service.started = Instant::now();
            }
        }
        if !ready && running && UnixStream::connect(paths.engine()).is_ok() {
            ready = true;
            let _ = writeln!(
                io::stdout(),
                "Trine is running. Dashboard on this server: {here}\nData: {}\nSockets: {}\nStop with sudo trine serve --stop and the same folder options.",
                paths.state.display(),
                paths.run.display()
            );
        }
        thread::sleep(Duration::from_millis(100));
    }
    drop(children);
    stale_socket(&paths.engine());
    #[cfg(target_os = "linux")]
    private.shutdown()?;
    Ok(pending)
}

pub fn run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let options = options(args)?;
    if !cfg!(target_os = "linux") || unsafe { libc::geteuid() } != 0 {
        return Err("Run `trine serve` as root on Linux.".into());
    }
    let paths = Paths::standalone(options.data.as_deref(), options.run.as_deref());
    validate(&paths)?;
    if options.apps && !options.stop {
        return Err(USAGE.into());
    }
    if options.stop {
        match parents(&paths.run.join("serve.sock"), false).and_then(|()| stop(&paths)) {
            // The supervisor may have ended before, and left the apps running.
            Err(e) if options.apps && e.kind() == ErrorKind::NotFound => {}
            stopped => stopped
                .map_err(|e| format!("Couldn't stop Trine in {}: {e}", paths.run.display()))?,
        }
        if options.apps {
            end_apps(&paths)?;
        }
        println!("Trine has stopped.");
        return Ok(());
    }
    // Check before making directories or creating service users. Pin this
    // choice across restarts even if host capabilities change later.
    let runtime = trine_host::standalone_isolation()?;
    // A caught signal reverts to its default disposition on exec. This also
    // lets replacement services receive SIGTERM after their first restart.
    for signal in [libc::SIGINT, libc::SIGTERM] {
        if unsafe { libc::signal(signal, stop_signal as *const () as libc::sighandler_t) }
            == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error().to_string());
        }
    }
    // An invoking shell can also have blocked signals. Don't pass that
    // mask on to any child, including children started much later.
    unsafe {
        let mut mask = std::mem::zeroed();
        libc::sigemptyset(&mut mask);
        libc::sigaddset(&mut mask, libc::SIGINT);
        libc::sigaddset(&mut mask, libc::SIGTERM);
        if libc::sigprocmask(libc::SIG_UNBLOCK, &mask, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error().to_string());
        }
    }
    let mode = if paths.walkable() { 0o755 } else { 0o700 };
    for (dir, mode) in [(&paths.state, mode), (&paths.run, 0o755)] {
        parents(dir, true)
            .and_then(|()| directory(dir, (0, 0), mode))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let control = Control::start(&paths).map_err(|e| format!("Couldn't start Trine: {e}"))?;
    let stopped = supervise(&paths, &control, runtime)?;
    drop(control);
    if let Some(mut stream) = stopped {
        stream.write_all(b"done\n").map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn serve_reads_its_folders() {
        let parsed = options(&[
            "--data-dir".into(),
            "/workspace/trine".into(),
            "--run-dir".into(),
            "/workspace/trine/run".into(),
            "--stop".into(),
            "--apps".into(),
        ])
        .unwrap();
        assert_eq!(parsed.data.unwrap(), PathBuf::from("/workspace/trine"));
        assert!(parsed.stop && parsed.apps);
        assert!(options(&["--wat".into()]).is_err());
        assert!(options(&["--run-dir".into(), "--stop".into()]).is_err());
        assert!(
            options(&[
                "--data-dir".into(),
                "/a".into(),
                "--data-dir".into(),
                "/b".into()
            ])
            .is_err()
        );
        let mut paths = Paths::inside(Path::new("/srv/example"));
        validate(&paths).unwrap();
        paths.run = paths.state.clone();
        assert!(validate(&paths).is_err());
        paths.run = paths.door();
        assert!(validate(&paths).is_err());
        paths.run = paths.state.join("apps");
        assert!(validate(&paths).is_err());
        paths.run = paths.state.join("image-store/runtime");
        assert!(validate(&paths).is_err());
        paths.run = paths.state.join("image-limit-mib");
        assert!(validate(&paths).is_err());
        paths.run = paths.state.join("sockets");
        validate(&paths).unwrap();
        paths.run = paths.state.join("run");
        validate(&paths).unwrap();
        paths.state = "/srv/../etc".into();
        assert!(validate(&paths).is_err());
    }

    #[test]
    fn service_accounts_are_separate_and_unprivileged() {
        check_users(&[(1, 2), (2, 3), (3, 4)]).unwrap();
        for invalid in [(0, 10), (10, 0), (1, 10), (10, 2)] {
            assert!(check_users(&[(1, 2), invalid]).is_err());
        }
    }

    #[test]
    fn private_files_reject_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        let path = dir.path().join("log");
        fs::write(&target, "untouched").unwrap();
        symlink(&target, &path).unwrap();
        assert!(private_file(&path).is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&target, &path).unwrap();
        assert!(private_file(&path).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "untouched");
    }

    fn folders() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::inside(dir.path());
        fs::create_dir(&paths.state).unwrap();
        fs::create_dir(&paths.run).unwrap();
        (dir, paths)
    }

    #[test]
    fn stop_requires_the_socket_and_acknowledgement() {
        let (_dir, paths) = folders();
        fs::write(paths.pid(), "invalid").unwrap();
        assert!(stop(&paths).is_err());
        let control = Control::start(&paths).unwrap();
        assert!(Control::start(&paths).is_err());
        assert_eq!(fs::metadata(&control.socket).unwrap().mode() & 0o777, 0o600);
        let mut other = paths.clone();
        other.run = paths.state.join("run");
        fs::create_dir(&other.run).unwrap();
        assert!(Control::start(&other).is_err());
        let other = paths.clone();
        let client = thread::spawn(move || stop(&other));
        let until = Instant::now() + Duration::from_secs(3);
        let mut reply = loop {
            if let Some(stream) = control.requested().unwrap() {
                break stream;
            }
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        };
        let inherited = control._data.0.try_clone().unwrap();
        let engine = UnixListener::bind(paths.engine()).unwrap();
        drop(engine);
        drop(control);
        reply.write_all(b"done\n").unwrap();
        client.join().unwrap().unwrap();
        assert!(!paths.pid().exists());
        assert!(!paths.run.join("serve.sock").exists());
        assert!(!paths.engine().exists());
        Control::start(&paths).unwrap();
        drop(inherited);
    }

    #[test]
    fn no_second_engine_or_clobbering_foreign_socket_files() {
        let (_dir, paths) = folders();
        fn stale(listener: UnixListener) {
            // macOS rejects shutdown on an unconnected listener. Wait for
            // temporary descriptors inherited by concurrent forks to close.
            let addr = listener.local_addr().unwrap();
            drop(listener);
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                match UnixStream::connect(addr.as_pathname().unwrap()) {
                    Err(e) if e.kind() == ErrorKind::ConnectionRefused => break,
                    Err(e) => panic!("Cannot check stale socket: {e}"),
                    Ok(_) => assert!(Instant::now() < until),
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        let engine = UnixListener::bind(paths.engine()).unwrap();
        assert!(Control::start(&paths).is_err());
        stale(engine);
        let path = paths.run.join("serve.sock");
        fs::write(&path, "keep").unwrap();
        assert!(Control::start(&paths).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep");
        fs::remove_file(&path).unwrap();
        stale(UnixListener::bind(&path).unwrap());
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        // As after a power cut. So there is nothing left to stop, and the installer can go on.
        stop(&paths).unwrap();
        Control::start(&paths).unwrap();
    }
}

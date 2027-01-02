//! Standalone containers have their own graph, runtime configuration and
//! (for Docker) two private daemons. None of the administrator's endpoints
//! or image stores are a fallback if this instance is unavailable.
use crate::{Runtime, disks::failed, image_store};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        io::{AsRawFd, FromRawFd},
        net::UnixStream,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use trine_core::{host::Result, paths::Paths};

const PROGRAMS: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const WAIT: Duration = Duration::from_secs(30);

fn private(path: &Path) -> Result {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(failed(path)(e)),
        _ => (),
    }
    let meta = path.symlink_metadata().map_err(failed(path))?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o077 != 0 {
        return Err(format!(
            "Expected a private root-owned directory: {}",
            path.display()
        ));
    }
    Ok(())
}
fn save(path: &Path, bytes: &[u8]) -> Result {
    // A full store can still be reopened to grow it. Never follow aliases
    // or overwrite non-files while refreshing generated configuration.
    if stored(path)?.as_deref() == Some(bytes) {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(failed(path))?;
    file.write_all(bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(failed(path))?;
    file.persist(path).map_err(|e| failed(path)(e.error))?;
    File::open(path.parent().unwrap())
        .and_then(|d| d.sync_all())
        .map_err(failed(path))
}

fn stored(path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other.map_err(failed(path))?,
    };
    let meta = file.metadata().map_err(failed(path))?;
    if !meta.is_file()
        || meta.uid() != 0
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || meta.len() > 65536
    {
        return Err(format!(
            "Expected a private runtime file at {}.",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(failed(path))?;
    Ok(Some(bytes))
}

struct Layout {
    store: PathBuf,
    run: PathBuf,
}
impl Layout {
    fn new(paths: &Paths) -> Result<Self> {
        let store = paths.state.join("image-store");
        let run = paths.run.join("private-runtime");
        if [&store, &run].iter().any(|path| {
            !path.is_absolute() || path.to_str().is_none_or(|s| s.contains(['\r', '\n']))
        }) {
            return Err("Image storage requires absolute UTF-8 paths.".into());
        }
        if run.join("containerd.sock.ttrpc").as_os_str().len() >= 108 {
            return Err("Choose a shorter --run-dir for the private runtime sockets.".into());
        }
        Ok(Self { store, run })
    }
    fn endpoint(&self) -> String {
        format!("unix://{}", self.run.join("docker.sock").display())
    }
    fn identity(&self, runtime: Runtime) -> String {
        format!("{}\n{}", runtime.program(), self.run.display())
    }
    fn boot(&self) -> Result<String> {
        let file = Path::new("/proc/sys/kernel/random/boot_id");
        let id = fs::read_to_string(file).map_err(failed(file))?;
        let id = id.trim();
        if !valid_id(id) {
            return Err("Could not identify this Linux boot.".into());
        }
        Ok(format!("{}\n{id}", self.store.display()))
    }

    // With --data-dir, run/ can persist across a host reboot. Podman would
    // reject its old runroot; stale shim PIDs could now belong to anyone.
    // Only refresh known scratch directories owned by this installation.
    fn refresh_boot(&self) -> Result {
        let marker = self.run.join("boot");
        let boot = self.boot()?;
        if let Some(previous) = stored(&marker)? {
            if previous == boot.as_bytes() {
                return Ok(());
            }
            let owner = std::str::from_utf8(&previous)
                .ok()
                .and_then(|s| s.split_once('\n'));
            if !owner.is_some_and(|(store, id)| Some(store) == self.store.to_str() && valid_id(id))
            {
                return Err("The runtime folder belongs to another installation. Choose a separate --run-dir.".into());
            }
            let file = Path::new("/proc/self/mountinfo");
            let mounts = fs::read_to_string(file).map_err(failed(file))?;
            check_transient_mounts(&self.run, &mounts)?;
            for name in [
                "pod-run",
                "pod-tmp",
                "docker-exec",
                "ctr-state",
                "dockerd.pid",
            ] {
                let path = self.run.join(name);
                let meta = match path.symlink_metadata() {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    other => other.map_err(failed(&path))?,
                };
                let expected = if name == "dockerd.pid" {
                    meta.is_file()
                } else {
                    meta.is_dir()
                };
                if meta.uid() != 0 || !expected {
                    return Err(format!("Unexpected runtime state at {}.", path.display()));
                }
                if meta.is_dir() {
                    fs::remove_dir_all(&path)
                } else {
                    fs::remove_file(&path)
                }
                .map_err(failed(&path))?;
            }
        }
        save(&marker, boot.as_bytes())
    }
    fn graph(&self, runtime: Runtime) -> PathBuf {
        self.store.join(runtime.program())
    }
    fn graph_dirs(&self, runtime: Runtime, create: bool) -> Result {
        let dev = self
            .store
            .symlink_metadata()
            .map_err(failed(&self.store))?
            .dev();
        let graph = self.graph(runtime);
        let ctr = (runtime == Runtime::Docker).then(|| graph.join("containerd"));
        for path in std::iter::once(graph).chain(ctr) {
            if create
                && let Err(e) = fs::DirBuilder::new().mode(0o700).create(&path)
                && e.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(failed(&path)(e));
            }
            // Daemons can adjust the traversal bits of their root. It
            // still has to be a real directory on the capped filesystem.
            let meta = path.symlink_metadata().map_err(failed(&path))?;
            if !meta.is_dir() || meta.uid() != 0 || meta.dev() != dev || meta.mode() & 0o022 != 0 {
                return Err(format!(
                    "Unsafe private runtime directory at {}.",
                    path.display()
                ));
            }
        }
        Ok(())
    }
    fn apply(&self, cmd: &mut Command) {
        // Set both clients explicitly. Even an attempt to recover a stale
        // app of the wrong kind cannot target a host-wide socket or graph.
        for name in [
            "DOCKER_CONTEXT",
            "DOCKER_CERT_PATH",
            "DOCKER_TLS_VERIFY",
            "DOCKER_TLS",
            "DOCKER_API_VERSION",
            "DOCKER_CONTENT_TRUST",
            "DOCKER_DRIVER",
            "DOCKER_AUTH_CONFIG",
            "CONTAINER_HOST",
            "CONTAINER_CONNECTION",
            "CONTAINER_SSHKEY",
            "CONTAINERS_CONF_OVERRIDE",
            "PODMAN_CONNECTIONS_CONF",
            "STORAGE_DRIVER",
            "STORAGE_OPTS",
            "CONTAINERD_ADDRESS",
            "CONTAINERD_NAMESPACE",
            "CONTAINERS_REGISTRIES_CONF",
            "CONTAINERS_REGISTRIES_CONF_DIR",
            "CONTAINERS_STORAGE_OPT",
            "_CONTAINERS_USERNS_CONFIGURED",
        ] {
            cmd.env_remove(name);
        }
        cmd.env("DOCKER_HOST", self.endpoint())
            .env("DOCKER_CONFIG", self.store.join("docker-config"))
            .env("CONTAINERS_STORAGE_CONF", self.store.join("storage.conf"))
            .env("CONTAINERS_CONF", self.store.join("containers.conf"))
            .env("REGISTRY_AUTH_FILE", self.store.join("auth.json"))
            .env("DOCKER_TMPDIR", self.store.join("tmp"))
            .env("TMPDIR", self.store.join("tmp"))
            .env("HOME", self.store.join("home"))
            .env("XDG_CONFIG_HOME", self.store.join("home/.config"))
            .env("XDG_DATA_HOME", self.store.join("home/.local/share"))
            .env("XDG_RUNTIME_DIR", &self.run);
    }
    fn settings(&self, runtime: Runtime) -> Vec<(&'static str, String)> {
        let quote = |p: PathBuf| serde_json::to_string(&p).expect("validated UTF-8 paths");
        let podman = self.graph(Runtime::Podman);
        let storage = format!(
            "[storage]\ndriver = \"overlay\"\ngraphroot = {}\nrunroot = {}\n",
            quote(podman.clone()),
            quote(self.run.join("pod-run"))
        );
        let cfg = format!(
            "[engine]\ncgroup_manager = \"cgroupfs\"\ntmp_dir = {}\nimage_copy_tmp_dir = {}\nevents_logger = \"none\"\nlock_type = \"file\"\n",
            quote(self.run.join("pod-tmp")),
            quote(self.store.join("tmp"))
        );
        let mut settings = vec![
            ("auth.json", r#"{"auths":{}}"#.to_string()),
            ("docker-config/config.json", "{}".to_string()),
            ("storage.conf", storage),
            ("containers.conf", cfg),
        ];
        if runtime == Runtime::Docker {
            let docker = self.graph(Runtime::Docker);
            let ctr = self.run.join("containerd.sock");
            // Use our own containerd explicitly. A system containerd may
            // already be running and may keep snapshots on a different disk.
            let conf = format!(
                "version = 2\nroot = {}\nstate = {}\ndisabled_plugins = [\"io.containerd.grpc.v1.cri\", \"io.containerd.cri.v1.images\", \"io.containerd.cri.v1.runtime\"]\n[grpc]\naddress = {}\n",
                quote(docker.join("containerd")),
                quote(self.run.join("ctr-state")),
                quote(ctr.clone())
            );
            settings.push(("containerd.toml", conf));
            let config = serde_json::json!({
                "data-root": docker, "exec-root": self.run.join("docker-exec"),
                "hosts": [self.endpoint()], "group": "root",
                "pidfile": self.run.join("dockerd.pid"), "containerd": ctr,
                "storage-driver":"overlay2", "features":{"containerd-snapshotter":false},
                "bridge":"none", "iptables":false, "ip6tables":false, "ip-forward":false,
                "ip-masq":false, "userland-proxy":false, "live-restore":true, "log-level":"error",
                "log-driver":"json-file", "log-opts":{"max-file":"1","max-size":"4m"}
            });
            settings.push(("dockerd.json", config.to_string()));
        }
        settings
    }
    fn write_config(&self, runtime: Runtime) -> Result {
        self.graph_dirs(runtime, true)?;
        for dir in ["tmp", "home", "docker-config"] {
            private(&self.store.join(dir))?;
        }
        for (name, text) in self.settings(runtime) {
            save(&self.store.join(name), text.as_bytes())?;
        }
        Ok(())
    }
    fn verify_config(&self, runtime: Runtime) -> Result {
        self.graph_dirs(runtime, false)?;
        if stored(&self.run.join("boot"))?.as_deref() != Some(self.boot()?.as_bytes())
            || stored(&self.store.join("session"))?.as_deref()
                != Some(self.identity(runtime).as_bytes())
            || stored(&self.run.join("owner"))?.as_deref()
                != Some(self.store.as_os_str().as_encoded_bytes())
        {
            return Err(
                "No matching private runtime session. Start this instance with trine serve.".into(),
            );
        }
        for (name, text) in self.settings(runtime) {
            if stored(&self.store.join(name))?.as_deref() != Some(text.as_bytes()) {
                return Err(format!(
                    "Private runtime file {name} changed. Restart trine serve."
                ));
            }
        }
        Ok(())
    }
    fn probe(&self, runtime: Runtime) -> Result {
        self.verify_config(runtime)?;
        let field = match runtime {
            Runtime::Docker => "{{.DockerRootDir}}",
            Runtime::Podman => "{{.Store.GraphRoot}}",
        };
        let mut cmd = Command::new("timeout");
        cmd.env_clear()
            .env("PATH", PROGRAMS)
            .args(["-k", "2s", "30s", runtime.program()]);
        self.apply(&mut cmd);
        let output = cmd
            .args(["info", "--format", field])
            .output()
            .map_err(|e| {
                format!(
                    "Cannot query the private {} runtime: {e}",
                    runtime.program()
                )
            })?;
        if !output.status.success() {
            if output.status.code() == Some(124) {
                return Err("Timed out waiting for the private runtime.".into());
            }
            return Err(format!(
                "Cannot start private {}: {}",
                runtime.program(),
                String::from_utf8_lossy(&output.stderr)
                    .trim()
                    .chars()
                    .take(600)
                    .collect::<String>()
            ));
        }
        let path = String::from_utf8(output.stdout).map_err(|_| "Invalid runtime directory.")?;
        if Path::new(path.trim()) != self.graph(runtime) {
            return Err("Refusing a runtime outside Trine's private image store.".into());
        }
        Ok(())
    }
}

fn valid_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn check_transient_mounts(run: &Path, mounts: &str) -> Result {
    let encoded = run
        .to_string_lossy()
        .replace('\\', "\\134")
        .replace(' ', "\\040")
        .replace('\t', "\\011");
    for row in mounts.lines() {
        let target = row
            .split_ascii_whitespace()
            .nth(4)
            .ok_or("Unable to check runtime mounts.")?;
        if Path::new(target).starts_with(&encoded) {
            return Err(
                "Unexpected mount in the runtime folder. Stop the runtime and check --run-dir."
                    .into(),
            );
        }
    }
    Ok(())
}

/// Apply only to trusted engine or app-keeper descendants.
pub fn configure(paths: &Paths, _runtime: Runtime, command: &mut Command) -> Result {
    Layout::new(paths)?.apply(command);
    Ok(())
}

/// A read-only local check for doctor. Never initialise a Podman database
/// or query any default client endpoint while diagnosing an installation.
pub fn status(paths: &Paths, runtime: Runtime) -> Result<u64> {
    let layout = Layout::new(paths)?;
    let limit = image_store::limit(&paths.state)?;
    image_store::verify(&paths.state, limit)?;
    layout.verify_config(runtime)?;
    if runtime == Runtime::Docker {
        for (daemon, flag, config, socket) in DAEMONS {
            let stream = peer(&layout.run.join(socket))?
                .ok_or_else(|| format!("Private {daemon} is unavailable."))?;
            attach(&stream, daemon, flag, &layout.store.join(config))?;
        }
    }
    Ok(limit)
}

// A direct invocation must not fall back to the administrator's daemon
// just because the expected environment is missing.
fn selected(paths: &Paths, runtime: Runtime) -> Result<Layout> {
    let layout = Layout::new(paths)?;
    let mut expected = Command::new(runtime.program());
    layout.apply(&mut expected);
    if expected
        .get_envs()
        .any(|(k, v)| env::var_os(k).as_deref() != v)
    {
        return Err(
            "Private image runtime selection is missing. Start this instance with trine serve."
                .into(),
        );
    }
    Ok(layout)
}

pub fn verify(paths: &Paths, runtime: Runtime) -> Result {
    let layout = selected(paths, runtime)?;
    image_store::verify(&paths.state, image_store::limit(&paths.state)?)?;
    layout.probe(runtime)
}

/// The report has already verified the current image mount. Keep the live
/// runtime query as well: a socket alone cannot attest the active graph.
pub(crate) fn readiness_root(paths: &Paths, runtime: Runtime) -> Result<PathBuf> {
    let layout = selected(paths, runtime)?;
    layout.verify_config(runtime)?;
    crate::images::readiness_root(runtime)
}

/// Check the keeper and each individual retry before it can issue even
/// a cleanup command. Avoid starting a CLI before the app lock is held.
pub fn verify_keeper(app: &str) -> Result {
    let paths = Paths::default();
    let runtime = crate::keep_linux::runtime()?;
    selected(&paths, runtime)?;
    status(&paths, runtime)?;
    if crate::container_net::read_plan(&paths, app)?.runtime != runtime.program() {
        return Err("The app plan uses a different container runtime.".into());
    }
    Ok(())
}

fn in_use(paths: &Paths) -> Result<bool> {
    Ok(!running(paths)?.is_empty())
}
/// The apps that have a keeper, or something left of one that was killed.
fn running(paths: &Paths) -> Result<Vec<String>> {
    let apps = paths.state.join("apps");
    let mut running = vec![];
    let entries = match fs::read_dir(&apps) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(running),
        other => other.map_err(failed(&apps))?,
    };
    for item in entries {
        let entry = item.map_err(failed(&apps))?;
        let name = entry.file_name();
        let Some(app) = name
            .to_str()
            .filter(|app| trine_core::manifest::is_name(app))
        else {
            continue;
        };
        if !entry.file_type().map_err(failed(&entry.path()))?.is_dir() {
            return Err("Expected a private app directory.".into());
        }
        if crate::containers::pending(paths, app)? || crate::keeper::state(paths, app)?.active {
            running.push(app.into());
        }
    }
    Ok(running)
}

/// Whether no app runs from the image store.
pub(crate) fn is_unused(paths: &Paths) -> Result<bool> {
    Ok(!in_use(paths)?)
}
/// Whether nothing of a standalone server is left to end: no app, and no image store that is still mounted.
pub fn is_idle(paths: &Paths) -> Result<bool> {
    Ok(is_unused(paths)? && !image_store::is_mounted(&paths.state)?)
}
/// Ends all apps at once, each in its own order. Only when no engine is there to start them again, and
/// with the environment that [`configure`] gives.
pub fn end_apps() -> Result {
    let paths = Paths::default();
    selected(&paths, crate::keep_linux::runtime()?)?;
    let apps = running(&paths)?;
    thread::scope(|scope| {
        let ends: Vec<_> = apps
            .iter()
            .map(|app| scope.spawn(|| crate::unit::stop(app)))
            .collect();
        // The scope waits for the others, also after one has failed.
        ends.into_iter().try_for_each(|end| {
            end.join()
                .unwrap_or_else(|_| Err("Ending an app failed.".into()))
        })
    })
}

struct Daemon {
    name: &'static str,
    process: Process,
}

const DAEMONS: [(&str, &str, &str, &str); 2] = [
    (
        "containerd",
        "--config",
        "containerd.toml",
        "containerd.sock",
    ),
    ("dockerd", "--config-file", "dockerd.json", "docker.sock"),
];

enum Process {
    Child(Child),
    // A keeper may still be using the daemon after a supervisor restart.
    // Pin its identity before inspecting its command line or sending a signal.
    Attached(File),
}

fn peer(socket: &Path) -> Result<Option<UnixStream>> {
    let stat = match socket.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other.map_err(failed(socket))?,
    };
    if !stat.file_type().is_socket() || stat.uid() != 0 {
        return Err(format!(
            "Expected a private runtime socket at {}.",
            socket.display()
        ));
    }
    match UnixStream::connect(socket) {
        Ok(stream) => Ok(Some(stream)),
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Ok(None),
        Err(e) => Err(failed(socket)(e)),
    }
}

fn attach(stream: &UnixStream, name: &str, flag: &str, config: &Path) -> Result<File> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
    // SAFETY: the stream is live, cred and len are valid writable buffers.
    let r = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if r != 0 || cred.uid != 0 || cred.pid <= 1 {
        return Err("Cannot identify the private runtime socket owner.".into());
    }
    // SAFETY: pidfd_open creates a new descriptor, owned by File on success.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, cred.pid, 0u32) } as i32;
    if fd < 0 {
        return Err(format!(
            "Cannot track {name}: {}",
            io::Error::last_os_error()
        ));
    }
    // SAFETY: successful pidfd_open, ownership is transferred exactly once.
    let fd = unsafe { File::from_raw_fd(fd) };
    let path = PathBuf::from(format!("/proc/{}/cmdline", cred.pid));
    let args = fs::read(&path).map_err(failed(&path))?;
    let mut argv = args.split(|c| *c == 0);
    if argv.next().and_then(|s| s.rsplit(|&c| c == b'/').next()) != Some(name.as_bytes())
        || argv.next() != Some(flag.as_bytes())
        || argv.next() != Some(config.as_os_str().as_encoded_bytes())
    {
        return Err(format!("Refusing to share a different {name} daemon."));
    }
    Ok(fd)
}

impl Daemon {
    fn launch(
        layout: &Layout,
        name: &'static str,
        flag: &str,
        config: &str,
        endpoint: &str,
    ) -> Result<Self> {
        let socket = layout.run.join(endpoint);
        let config = layout.store.join(config);
        if let Some(stream) = peer(&socket)? {
            return Ok(Self {
                name,
                process: Process::Attached(attach(&stream, name, flag, &config)?),
            });
        }
        if socket.exists() {
            fs::remove_file(&socket).map_err(failed(&socket))?;
        }
        let log = layout.store.join(format!("{name}.log"));
        let output = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&log)
            .map_err(failed(&log))?;
        let meta = output.metadata().map_err(failed(&log))?;
        if !meta.is_file() || meta.uid() != 0 || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err(format!("Expected a private log at {}.", log.display()));
        }
        if meta.len() > 4 * 1024 * 1024 {
            output.set_len(0).map_err(failed(&log))?;
        }
        let mut command = Command::new(name);
        command
            .env_clear()
            .env("PATH", PROGRAMS)
            .env("HOME", layout.store.join("home"))
            .env("TMPDIR", layout.store.join("tmp"))
            .env("DOCKER_TMPDIR", layout.store.join("tmp"))
            // It fetches the images itself.
            .envs(trine_core::address::way_out())
            .arg(flag)
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(output);
        if name == "containerd" {
            command.args(["--log-level", "error"]);
        }
        // SAFETY: setsid is async-signal-safe. A detached daemon must keep
        // serving running apps after the supervisor exits.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Cannot start private {name}: {e}"))?;
        let deadline = Instant::now() + WAIT;
        let ready = loop {
            match child.try_wait() {
                Ok(None) if Instant::now() < deadline => (),
                Ok(Some(status)) => {
                    return Err(format!(
                        "Private {name} exited ({status}). {}",
                        last_error(&log)
                    ));
                }
                _ => {
                    break Err(format!(
                        "Private {name} did not start. See {}.",
                        log.display()
                    ));
                }
            }
            match peer(&socket) {
                Ok(Some(_)) => break Ok(()),
                Ok(None) => thread::sleep(Duration::from_millis(100)),
                Err(e) => break Err(e),
            }
        };
        if let Err(e) = ready {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(Self {
            name,
            process: Process::Child(child),
        })
    }
    fn exited(&mut self) -> Result<bool> {
        match &mut self.process {
            Process::Child(child) => child
                .try_wait()
                .map(|s| s.is_some())
                .map_err(|e| e.to_string()),
            Process::Attached(fd) => {
                let mut poll = libc::pollfd {
                    fd: fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd for the duration of this call.
                let r = unsafe { libc::poll(&mut poll, 1, 0) };
                if r < 0 {
                    return Err(io::Error::last_os_error().to_string());
                }
                Ok(r != 0)
            }
        }
    }
    fn stop(&mut self) -> Result {
        if self.exited()? {
            return Ok(());
        }
        // SAFETY: a child PID cannot be recycled before wait; the other
        // case uses the verified pidfd and never addresses a numeric PID.
        let r = unsafe {
            match &self.process {
                Process::Child(child) => {
                    libc::kill(child.id() as i32, libc::SIGTERM) as libc::c_long
                }
                Process::Attached(fd) => libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    libc::SIGTERM,
                    std::ptr::null::<libc::siginfo_t>(),
                    0u32,
                ),
            }
        };
        if r < 0 && !self.exited()? {
            return Err(format!("Cannot stop private {}.", self.name));
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        while !self.exited()? {
            if Instant::now() >= deadline {
                return Err(format!("Private {} is still stopping.", self.name));
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}

// The idle filesystem will be unmounted on failure. Show the last
// diagnostic here, only to the local operator starting the supervisor.
fn last_error(path: &Path) -> String {
    let tail = || -> io::Result<String> {
        let mut f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        let start = f.metadata()?.len().saturating_sub(1024);
        f.seek(SeekFrom::Start(start))?;
        let mut last = Vec::new();
        f.take(1024).read_to_end(&mut last)?;
        Ok(String::from_utf8_lossy(&last)
            .chars()
            .filter(|c| !c.is_control())
            .collect())
    };
    tail().unwrap_or_default()
}

/// Owned by the standalone supervisor, outside its child-service guard.
pub struct Private {
    paths: Paths,
    runtime: Runtime,
    daemons: Vec<Daemon>,
    closed: bool,
}

/// More room that wasn't finished is no reason not to start.
fn mount_store(paths: &Paths, busy: bool) -> Result {
    let state = &paths.state;
    let prepare = || image_store::prepare(state, image_store::limit(state)?);
    let mut ready = prepare();
    // Without its mount it can grow anywhere.
    if ready.is_err() && !busy && image_store::release(state).is_ok() {
        ready = prepare();
    }
    ready.or_else(|e| {
        image_store::usable(state).map_err(|_| e.clone())?;
        eprintln!(
            "{e}\nThe space for app images stays as it is until Trine starts while no app runs."
        );
        Ok(())
    })
}

pub fn start(paths: &Paths, runtime: Runtime) -> Result<Private> {
    let layout = Layout::new(paths)?;
    let busy = in_use(paths)?;
    let disk = paths.state.join("image-store.ext4");
    if busy && !disk.try_exists().map_err(failed(&disk))? {
        return Err(
            "Stop apps using the previous installation before switching to a private image store."
                .into(),
        );
    }
    mount_store(paths, busy)?;
    let marker = layout.store.join("session");
    let identity = layout.identity(runtime);
    let session = stored(&marker)?;
    if session.is_none() && busy {
        return Err(
            "Stop apps using the previous installation before switching to a private image store."
                .into(),
        );
    }
    if session.as_deref().is_some_and(|s| s != identity.as_bytes()) {
        return Err("Resume this image store with its original runtime and --run-dir. Stop all apps and the supervisor before switching.".into());
    }
    private(&layout.run)?;
    let owner = layout.run.join("owner");
    let location = layout.store.as_os_str().as_encoded_bytes();
    if stored(&owner)?
        .as_deref()
        .is_some_and(|other| other != location)
    {
        return Err("Another private runtime owns --run-dir. Choose a separate folder.".into());
    }
    layout.refresh_boot()?;
    let mut service = Private {
        paths: paths.clone(),
        runtime,
        daemons: Vec::new(),
        closed: false,
    };
    layout.write_config(runtime)?;
    save(&owner, location)?;
    save(&marker, identity.as_bytes())?;
    if runtime == Runtime::Docker {
        for (daemon, flag, config, socket) in DAEMONS {
            service
                .daemons
                .push(Daemon::launch(&layout, daemon, flag, config, socket)?);
        }
    }
    layout.probe(runtime)?;
    Ok(service)
}

impl Private {
    /// Makes the room for images that the engine asked for.
    pub fn grow(&mut self) -> Result {
        let paths = self.paths.clone();
        crate::storage::grow_pending(&paths.state, |next| {
            crate::storage::may_grow_images(&paths)?;
            image_store::set_limit(&paths.state, next)?;
            if crate::quota::grows_mounted()? {
                return image_store::prepare(&paths.state, next);
            }
            self.shutdown()?;
            *self = start(&paths, self.runtime)?;
            Ok(())
        })
    }
    pub fn check(&mut self) -> Result {
        if self.closed {
            return Err("The private container runtime ended. Restart trine serve.".into());
        }
        for daemon in &mut self.daemons {
            if daemon.exited()? {
                return Err(format!(
                    "Private {} exited. Restart trine serve.",
                    daemon.name
                ));
            }
        }
        Ok(())
    }
    pub fn shutdown(&mut self) -> Result {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        if in_use(&self.paths)? {
            return Ok(());
        }
        for daemon in self.daemons.iter_mut().rev() {
            daemon.stop()?;
        }
        let marker = self.paths.state.join("image-store/session");
        for file in [marker, self.paths.run.join("private-runtime/owner")] {
            match fs::remove_file(&file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(&file)(e)),
                _ => (),
            }
        }
        image_store::release(&self.paths.state)
    }
}
impl Drop for Private {
    fn drop(&mut self) {
        if let Err(e) = self.shutdown() {
            eprintln!("Private runtime shutdown: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsStr, os::unix::net::UnixListener};

    #[test]
    fn clients_cannot_inherit_an_administrator_endpoint() {
        let mut paths = Paths::inside(Path::new("/srv/trine"));
        paths.run = "/run/test-instance".into();
        for runtime in [Runtime::Docker, Runtime::Podman] {
            let mut cmd = Command::new("engine");
            cmd.env("DOCKER_HOST", "unix:///run/docker.sock")
                .env("DOCKER_CONTEXT", "system")
                .env("CONTAINERS_CONF_OVERRIDE", "/etc/containers/override.conf")
                .env("CONTAINER_HOST", "unix:///run/podman.sock")
                .env("CONTAINER_CONNECTION", "default");
            configure(&paths, runtime, &mut cmd).unwrap();
            let vars = cmd.get_envs().collect::<std::collections::BTreeMap<_, _>>();
            for key in [
                "DOCKER_CONTEXT",
                "CONTAINER_HOST",
                "CONTAINER_CONNECTION",
                "CONTAINERS_CONF_OVERRIDE",
            ] {
                assert_eq!(vars[OsStr::new(key)], None);
            }
            for (key, value) in [
                (
                    "DOCKER_HOST",
                    "unix:///run/test-instance/private-runtime/docker.sock",
                ),
                (
                    "DOCKER_CONFIG",
                    "/srv/trine/state/image-store/docker-config",
                ),
                (
                    "CONTAINERS_STORAGE_CONF",
                    "/srv/trine/state/image-store/storage.conf",
                ),
                (
                    "CONTAINERS_CONF",
                    "/srv/trine/state/image-store/containers.conf",
                ),
                ("DOCKER_TMPDIR", "/srv/trine/state/image-store/tmp"),
                ("TMPDIR", "/srv/trine/state/image-store/tmp"),
                (
                    "REGISTRY_AUTH_FILE",
                    "/srv/trine/state/image-store/auth.json",
                ),
            ] {
                assert_eq!(vars[OsStr::new(key)], Some(OsStr::new(value)));
            }
        }
    }

    #[test]
    fn both_graphs_staging_and_containerd_are_private() {
        let paths = Paths::inside(Path::new("/srv/trine"));
        let layout = Layout::new(&paths).unwrap();
        let settings = layout
            .settings(Runtime::Docker)
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        let config: serde_json::Value = serde_json::from_str(&settings["dockerd.json"]).unwrap();
        assert_eq!(config["data-root"], "/srv/trine/state/image-store/docker");
        assert_eq!(
            config["containerd"],
            layout.run.join("containerd.sock").to_str().unwrap()
        );
        assert_eq!(config["hosts"], serde_json::json!([layout.endpoint()]));
        assert_eq!(config["bridge"], "none");
        assert_eq!(config["iptables"], false);
        assert!(
            settings["containerd.toml"]
                .contains(r#"root = "/srv/trine/state/image-store/docker/containerd""#)
        );
        assert!(
            settings["storage.conf"]
                .contains(r#"graphroot = "/srv/trine/state/image-store/podman""#)
        );
        assert!(
            settings["containers.conf"]
                .contains(r#"image_copy_tmp_dir = "/srv/trine/state/image-store/tmp""#)
        );
        assert!(
            layout
                .settings(Runtime::Podman)
                .iter()
                .all(|(key, _)| !matches!(*key, "containerd.toml" | "dockerd.json"))
        );
        let mut bad = paths;
        bad.run = Path::new("/run").join("x".repeat(108));
        assert!(Layout::new(&bad).is_err());
        bad.run = PathBuf::from("/run/trine\nbad");
        assert!(Layout::new(&bad).is_err());
    }

    #[test]
    fn cannot_take_over_another_listener_or_clobber_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("socket");
        fs::write(&path, "keep").unwrap();
        assert!(peer(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep");
        fs::remove_file(&path).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let stream = UnixStream::connect(&path).unwrap();
        assert!(
            attach(
                &stream,
                "dockerd",
                "--config-file",
                &temp.path().join("dockerd.json")
            )
            .is_err()
        );
        assert!(listener.accept().is_ok());
    }

    #[test]
    fn a_graph_cannot_redirect_image_writes() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::inside(temp.path());
        let layout = Layout::new(&paths).unwrap();
        fs::create_dir_all(&layout.store).unwrap();
        for rt in [Runtime::Docker, Runtime::Podman] {
            std::os::unix::fs::symlink(temp.path(), layout.graph(rt)).unwrap();
            assert!(layout.graph_dirs(rt, true).is_err());
            assert!(layout.graph_dirs(rt, false).is_err());
        }
        assert!(!temp.path().join("containerd").exists());
    }

    #[test]
    fn pending_cleanup_keeps_runtime_alive_and_blocks_legacy_adoption() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::inside(temp.path());
        assert!(!in_use(&paths).unwrap());
        let app = paths.state.join("apps/notes");
        fs::create_dir_all(&app).unwrap();
        assert!(!in_use(&paths).unwrap());
        fs::write(app.join("container-runtime"), "docker").unwrap();
        assert!(in_use(&paths).unwrap());
        assert!(
            start(&paths, Runtime::Docker)
                .err()
                .unwrap()
                .contains("previous installation")
        );
        assert!(!paths.state.join("image-store.ext4").exists());
        let mut service = Private {
            runtime: Runtime::Docker,
            paths,
            daemons: Vec::new(),
            closed: false,
        };
        service.shutdown().unwrap();
        assert!(app.join("container-runtime").is_file());
    }

    #[test]
    fn runtime_boot_refresh_rejects_unknown_ids_and_overmounts() {
        assert!(valid_id("2c6be010-d676-4579-96e6-08413e7dcb24"));
        assert!(!valid_id("invalid"));
        assert!(!valid_id("2c6be010-d676-4579-96e6-08413e7dcb2!"));
        let run = Path::new("/srv/user box/run/private-runtime");
        let mounts = r"24 1 8:3 / /srv/user\040box/run/private-runtime-old rw";
        assert!(check_transient_mounts(run, mounts).is_ok());
        let mounts = r"24 1 8:3 / /srv/user\040box/run/private-runtime/pod-run/data rw";
        assert!(check_transient_mounts(run, mounts).is_err());
        assert!(check_transient_mounts(run, "malformed").is_err());
    }

    #[test]
    fn standalone_helpers_need_the_supervisors_private_settings() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::inside(temp.path());
        for runtime in [Runtime::Docker, Runtime::Podman] {
            let reason = verify(&paths, runtime).unwrap_err();
            assert!(reason.contains("Private image runtime selection is missing"));
        }
    }

    #[test]
    fn daemon_shutdown_reaps_an_owned_child_once() {
        let child = Command::new("sleep").arg("10").spawn().unwrap();
        let mut daemon = Daemon {
            name: "test",
            process: Process::Child(child),
        };
        daemon.stop().unwrap();
        assert!(daemon.exited().unwrap());
        daemon.stop().unwrap();
    }
}

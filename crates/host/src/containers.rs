//! Runs one app as containers: Podman when it is there, otherwise Docker. Each app has no network
//! of its own. A helper in its network namespace is the only way out, through Trine's proxy.
use crate::{
    container_net,
    disks::{failed, private},
    isolation::Runtime,
    run::{run, run_any},
    volumes::Volumes,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    os::unix::net::UnixListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    host::{Launch, Result},
    manifest::fill,
    paths::Paths,
    vm::{Answer, Reach, Shared, Vital, Vitals},
};

const PATIENCE: Duration = Duration::from_secs(60);
/// Per service. Temporary file limits are shared by its scratch mounts.
pub const SCRATCH_MIB: u64 = 96;
pub const SHM_MIB: u64 = 64;
pub const RUNTIME_LOG_MIB: u64 = 4;
const NETWORK_FILES: [&str; 3] = ["/etc/hosts", "/etc/hostname", "/etc/resolv.conf"];

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Plan {
    pub app: String,
    pub memory_mib: u32,
    #[serde(default)]
    pub disk_mib: u32,
    pub cpus: u8,
    pub web: Option<u16>,
    pub publish: Vec<u16>,
    pub services: Vec<Service>,
    pub reach: Vec<Reach>,
    /// Where devices at home find it.
    #[serde(default)]
    pub answers: Vec<Answer>,
    pub files: Vec<Written>,
    pub dial: Option<String>,
    pub runtime: String,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Service {
    pub name: String,
    pub image: String,
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    pub user: String,
    pub data: Vec<String>,
    #[serde(default)]
    pub scratch: Vec<String>,
    /// Shared folders, by the path where it finds them.
    #[serde(default)]
    pub folders: BTreeMap<String, Shared>,
    /// Empty and unknown are different. An old plan without the image
    /// metadata must be refreshed before the runtime can create containers.
    #[serde(default)]
    pub image_volumes: Option<Vec<String>>,
    pub ready: Option<u16>,
    pub stop_signal: i32,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Written {
    pub service: String,
    pub path: String,
    pub text: String,
}

fn bin(runtime: Runtime) -> &'static str {
    runtime.program()
}

// Both app and service names may contain dashes but never dots. The label
// and the exact runtime IDs delimit one installation's resources.
#[derive(Clone)]
struct Scope {
    runtime: Runtime,
    name: String,
    label: String,
}
impl Scope {
    fn new(paths: &Paths, app: &str, runtime: Runtime) -> Self {
        let digest = Sha256::digest(paths.state.as_os_str().as_encoded_bytes());
        let fingerprint = u64::from_be_bytes(digest[..8].try_into().expect("SHA-256 length"));
        let name = format!("trine-{fingerprint:016x}.{app}");
        Self {
            runtime,
            label: format!("io.trine.owner={name}"),
            name,
        }
    }
    fn container(&self, service: &str) -> String {
        format!("{}.{service}", self.name)
    }
    fn owned(&self) -> Result<Vec<String>> {
        let filter = format!("label={}", self.label);
        let args: &[&str] = match self.runtime {
            Runtime::Docker => &["ps", "-aq", "--no-trunc", "--filter", &filter],
            Runtime::Podman => &["pod", "ps", "-q", "--no-trunc", "--filter", &filter],
        };
        let out = run(bin(self.runtime), args)?;
        out.split_whitespace()
            .map(|id| {
                if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                    Ok(id.to_owned())
                } else {
                    Err("The runtime returned an invalid resource ID.".into())
                }
            })
            .collect()
    }
    fn stop(&self) -> Result {
        let program = bin(self.runtime);
        let ids = self.owned()?;
        if ids.is_empty() {
            return Ok(());
        }
        let (mut stop, mut remove) = match self.runtime {
            Runtime::Docker => (vec!["stop", "-t", "10"], vec!["rm", "-f", "-v"]),
            Runtime::Podman => (vec!["pod", "stop", "-t", "10"], vec!["pod", "rm", "-f"]),
        };
        for id in &ids {
            stop.push(id);
            remove.push(id);
        }
        // A container may already have exited. Only confirmed removal makes
        // the data safe to copy or restore.
        let _ = run_any(program, &stop);
        let result = run(program, &remove);
        if !self.owned()?.is_empty() {
            result?;
            return Err("The runtime still has resources for this app.".into());
        }
        Ok(())
    }
    fn ensure_pod(&self, plan: &Plan) -> Result {
        if self.runtime == Runtime::Docker {
            return Ok(());
        }
        let memory = format!("{}m", plan.memory_mib);
        let cpus = plan.cpus.to_string();
        let args = [
            "pod",
            "create",
            "--name",
            &self.name,
            "--label",
            &self.label,
            "--network",
            "none",
            "--memory",
            &memory,
            "--cpus",
            &cpus,
            "--share",
            "net",
        ];
        run("podman", &args).map(drop)
    }
}

fn runtime(s: &str) -> Result<Runtime> {
    match s {
        "docker" => Ok(Runtime::Docker),
        "podman" => Ok(Runtime::Podman),
        _ => Err("Unknown container runtime in the app record.".into()),
    }
}
fn marker(paths: &Paths, app: &str) -> PathBuf {
    paths.state.join("apps").join(app).join("container-runtime")
}
#[cfg(target_os = "linux")]
pub(crate) fn pending(paths: &Paths, app: &str) -> Result<bool> {
    crate::named(app)?;
    let record = marker(paths, app);
    record.try_exists().map_err(failed(&record))
}
fn settings(paths: &Paths, app: &str) -> PathBuf {
    paths.run.join("machines").join(format!("{app}.files"))
}
pub(crate) fn cleanup(paths: &Paths, app: &str) -> Result {
    crate::named(app)?;
    let record = marker(paths, app);
    let kind = match fs::read_to_string(&record) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other.map_err(failed(&record))?,
    };
    let stopped = Scope::new(paths, app, runtime(&kind)?).stop();
    let dir = settings(paths, app);
    match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(&dir)(e)),
        _ => {}
    }
    stopped?;
    fs::remove_file(&record).map_err(failed(&record))
}

/// Pulls the image by digest, so a later start doesn't depend on the tag.
pub fn pull(runtime: Runtime, image: &str, digest: &str, progress: &dyn Fn(&str)) -> Result {
    let reference = format!("{image}@{digest}");
    progress(&format!("Pulling {reference}"));
    run(bin(runtime), &["pull", "--quiet", &reference]).map(drop)
}

/// `folders` says where each shared folder is.
pub fn plan(
    launch: &Launch,
    folders: &BTreeMap<String, Shared>,
    volumes: &Volumes,
    runtime: Runtime,
) -> Result<Plan> {
    let app = &launch.manifest;
    let value = |word: &str| launch.value(word);
    let mut services = vec![];
    let mut files = vec![];
    for name in app.order()? {
        let service = &app.services[name];
        let image = launch
            .images
            .get(name)
            .ok_or(format!("The image of {name} is missing."))?;
        let command = if service.command.is_empty() {
            &image.command
        } else {
            &service.command
        };
        // Image defaults are already supplied by the runtime. Only pass overrides.
        let env = service
            .env
            .iter()
            .map(|(k, v)| (k.clone(), fill(v, value)))
            .collect();
        prepare_data(volumes, &app.name, name, &service.data, &image.user)?;
        services.push(Service {
            name: name.into(),
            image: format!("{}@{}", image_source(&service.image), image.digest),
            argv: image.entrypoint.iter().chain(command).cloned().collect(),
            env,
            cwd: image.cwd.clone(),
            user: image.user.clone(),
            data: service.data.clone(),
            scratch: service.scratch.clone(),
            folders: service
                .folders
                .iter()
                .filter_map(|(path, name)| Some((path.clone(), folders.get(name)?.clone())))
                .collect(),
            image_volumes: Some(image.volumes.clone()),
            ready: service.ready,
            stop_signal: 15,
        });
        files.extend(service.files.iter().map(|(path, text)| Written {
            service: name.into(),
            path: path.clone(),
            text: fill(text, value),
        }));
    }
    let mut reach = app.network.hosts()?;
    reach.extend(app.home.devices()?);
    for (service, provided) in &launch.uses {
        reach.push(Reach::app(
            service.clone(),
            provided.port,
            provided.alias.clone(),
        ));
    }
    let mut publish: Vec<u16> = app.network.provides.values().copied().collect();
    publish.sort();
    publish.dedup();
    let plan = Plan {
        app: app.name.clone(),
        memory_mib: app.memory.mib,
        disk_mib: app.disk.mib,
        cpus: app.cpus,
        web: app.web.as_ref().map(|w| w.port),
        publish,
        services,
        reach,
        answers: app.home.answers()?,
        files,
        dial: None,
        runtime: runtime.program().into(),
    };
    validate_mounts(&plan)?;
    Ok(plan)
}

fn overlaps(a: &str, b: &str) -> bool {
    Path::new(a).starts_with(b) || Path::new(b).starts_with(a)
}

// File mounts use colon-delimited -v and kept folders use comma-delimited
// --mount. Check saved plans before forming any host-side file path.
fn validate_mounts(plan: &Plan) -> Result {
    let valid = |name: &str| {
        name.strip_prefix('/').is_some_and(|relative| {
            !name.contains(':')
                && !name.chars().any(char::is_control)
                && relative
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | ".."))
                && !NETWORK_FILES.iter().any(|other| overlaps(name, other))
        })
    };
    for service in &plan.services {
        crate::named(&service.name)?;
        scratch(plan, service)?;
        let sources = service.folders.values().map(|folder| &folder.path);
        if !service
            .data
            .iter()
            .chain(service.folders.keys())
            .all(|path| valid(path) && !path.contains(','))
            || sources
                .into_iter()
                .any(|path| path.contains(',') || path.chars().any(char::is_control))
        {
            return Err(format!(
                "Invalid container data or folder mount for {}.",
                service.name
            ));
        }
    }
    for file in &plan.files {
        if !valid(&file.path)
            || !plan
                .services
                .iter()
                .any(|s| s.name == file.service && !s.data.contains(&file.path))
        {
            return Err("A container file needs a known service and a distinct absolute path without colons. Trine supplies /etc/hosts, /etc/hostname and /etc/resolv.conf.".into());
        }
    }
    Ok(())
}
// A bind mount hides the ownership supplied by the image. Only set the
// owner on new mount points. Existing data may belong to a different UID.
fn prepare_data(
    volumes: &Volumes,
    app: &str,
    service: &str,
    data: &[String],
    user: &str,
) -> Result {
    let (uid, gid) = user.split_once(':').unwrap_or((user, ""));
    let numeric = |s: &str| s.parse::<u32>().ok().filter(|&v| v != u32::MAX);
    let owner = numeric(uid).filter(|&uid| uid != 0);
    let previous = data
        .iter()
        .map(|path| {
            let host = volumes.mount(app, service, path);
            host.try_exists().map_err(failed(&host))
        })
        .collect::<Result<Vec<_>>>()?;
    for ((host, _), existed) in volumes
        .prepare(app, service, data)?
        .into_iter()
        .zip(previous)
    {
        if !existed {
            if let Some(uid) = owner {
                std::os::unix::fs::chown(&host, Some(uid), numeric(gid)).map_err(failed(&host))?;
            } else {
                // Root entrypoints such as PostgreSQL 18 create a data
                // subdirectory, then switch users. They must still be able
                // to traverse this mount. Its host parents remain private.
                fs::set_permissions(&host, fs::Permissions::from_mode(0o755))
                    .map_err(failed(&host))?;
            }
        }
    }
    Ok(())
}
fn image_source(image: &str) -> String {
    trine_core::manifest::Image::parse(image)
        .map(|i| i.source())
        .unwrap_or_else(|| image.split('@').next().unwrap_or(image).into())
}

fn write_plan(paths: &Paths, plan: &Plan) -> Result {
    private(&paths.run.join("machines"))?;
    let file = paths.run.join("machines").join(&plan.app);
    let text = serde_json::to_vec(plan).expect("plain data is always valid JSON");
    let _ = fs::remove_file(&file);
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .and_then(|mut f| f.write_all(&text))
        .map_err(failed(&file))
}
pub fn save(paths: &Paths, plan: &Plan) -> Result {
    write_plan(paths, plan)
}
/// The shared folders in a saved plan.
pub fn folders(plan: &[u8]) -> serde_json::Result<Vec<Shared>> {
    let plan: Plan = serde_json::from_slice(plan)?;
    let all = plan.services.into_iter().flat_map(|s| s.folders);
    Ok(all.map(|(_, folder)| folder).collect())
}

fn inspect_pid(runtime: Runtime, name: &str) -> Result<u32> {
    let said = run(bin(runtime), &["inspect", "-f", "{{.State.Pid}}", name])?;
    said.trim()
        .parse::<u32>()
        .ok()
        .filter(|pid| *pid > 1)
        .ok_or_else(|| format!("{name} has no process."))
}
fn running(runtime: Runtime, name: &str) -> bool {
    run_any(bin(runtime), &["inspect", "-f", "{{.State.Running}}", name])
        .ok()
        .is_some_and(|(code, out, _)| code == Some(0) && out.trim() == "true")
}

// The network helper makes run/apps/APP traversable for the web server.
// Keep generated files, including credentials, in the private machines tree.
fn write_files(paths: &Paths, plan: &Plan) -> Result<PathBuf> {
    validate_mounts(plan)?;
    if [&paths.state, &paths.run]
        .iter()
        .any(|p| p.as_os_str().as_encoded_bytes().contains(&b':'))
    {
        return Err("Container data and run directories cannot contain colons.".into());
    }
    let dir = settings(paths, &plan.app);
    private(&paths.run.join("machines"))?;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(failed(&dir))?;
    // Runtime-created files are separate host binds and can remain writable
    // even on a read-only root. Every service uses the same loopback names.
    let mut hosts = format!(
        "127.0.0.1 localhost {}\n::1 localhost ip6-localhost ip6-loopback\n",
        plan.app
    );
    for service in &plan.services {
        hosts.push_str(&format!("127.0.0.1 {}\n", service.name));
    }
    for (destination, contents) in NETWORK_FILES.into_iter().zip([
        hosts,
        format!("{}\n", plan.app),
        "nameserver 127.0.0.1\noptions ndots:0\n".into(),
    ]) {
        let source = network_source(&dir, destination);
        fs::write(&source, contents).map_err(failed(&source))?;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).map_err(failed(&source))?;
    }
    for service in &plan.services {
        if service.env.is_empty() {
            continue;
        }
        let path = dir.join(format!("{}.env", service.name));
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(failed(&path))?;
        for (key, value) in &service.env {
            if key.is_empty()
                || !key.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
                || value.contains(['\r', '\n', '\0'])
            {
                return Err(format!(
                    "{} requires a single-line environment value. Use a mounted file for multiline settings.",
                    service.name
                ));
            }
            writeln!(file, "{key}={value}").map_err(failed(&path))?;
        }
    }
    for file in &plan.files {
        let path = dir
            .join(&file.service)
            .join(file.path.trim_start_matches('/'));
        if let Some(parent) = path.parent() {
            private(parent)?;
        }
        let mut out = File::options()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&path)
            .map_err(failed(&path))?;
        out.write_all(file.text.as_bytes())
            .and_then(|()| out.set_permissions(fs::Permissions::from_mode(0o644)))
            .map_err(failed(&path))?;
    }
    Ok(dir)
}

fn network_source(dir: &Path, destination: &str) -> PathBuf {
    dir.join(format!(
        "network.{}",
        destination.trim_start_matches("/etc/")
    ))
}

// Docker creates writable, anonymous host volumes even under a read-only
// root. Cover each image declaration explicitly, including those the user
// chose not to keep. Never shadow a kept tree or a supplied file.
fn scratch<'a>(plan: &Plan, service: &'a Service) -> Result<BTreeSet<&'a str>> {
    let image_volumes = service.image_volumes.as_deref().ok_or(
        "The container plan predates disk limits. Restart the app to refresh its image metadata.",
    )?;
    let reserved = |path: &str| {
        let own = service.data.iter().chain(service.folders.keys());
        own.into_iter().any(|d| overlaps(path, d))
            || plan
                .files
                .iter()
                .any(|f| f.service == service.name && overlaps(path, &f.path))
    };
    let mut paths = BTreeSet::new();
    for path in ["/run", "/tmp", "/var/tmp"] {
        if !reserved(path) {
            paths.insert(path);
        }
    }
    for volume in image_volumes.iter().chain(&service.scratch) {
        let path = volume.trim_end_matches('/');
        if !path
            .strip_prefix('/')
            .is_some_and(|s| s.split('/').all(|part| !matches!(part, "" | "." | "..")))
            || path.contains([':', ','])
            || path.chars().any(char::is_control)
            || ["/proc", "/sys", "/dev"]
                .into_iter()
                .chain(NETWORK_FILES)
                .any(|other| overlaps(path, other))
        {
            return Err(format!(
                "{} has an invalid or reserved folder in its image's volumes or its scratch list.",
                service.name
            ));
        }
        if service.data.iter().any(|d| d == path) || service.folders.contains_key(path) {
            continue;
        }
        if reserved(path) {
            return Err(format!(
                "A volume or scratch folder of {} overlaps a kept folder or a supplied file. Match its full path in data.",
                service.name
            ));
        }
        paths.insert(path);
    }
    if paths.len() as u64 > SCRATCH_MIB {
        return Err(format!("Too many temporary volumes for {}.", service.name));
    }
    Ok(paths)
}

fn service_args(
    scope: &Scope,
    volumes: &Volumes,
    plan: &Plan,
    service: &Service,
    dir: &Path,
) -> Result<Vec<String>> {
    let mut args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        scope.container(&service.name),
        "--label".into(),
        scope.label.clone(),
        "--memory".into(),
        format!("{}m", plan.memory_mib),
        "--cpus".into(),
        plan.cpus.to_string(),
        "--restart".into(),
        "no".into(),
        "--read-only".into(),
        "--pull".into(),
        "never".into(),
        "--log-opt".into(),
        format!("max-size={}", RUNTIME_LOG_MIB << 20),
        "--cap-drop".into(),
        "NET_ADMIN".into(),
        "--cap-drop".into(),
        "NET_RAW".into(),
    ];
    match scope.runtime {
        Runtime::Podman => {
            // Podman 4.9 makes its default /dev/shm read-only when
            // --read-only-tmpfs is disabled. PostgreSQL needs writable IPC.
            args.extend([
                "--pod".into(),
                scope.name.clone(),
                "--read-only-tmpfs=false".into(),
                "--tmpfs".into(),
                format!("/dev/shm:rw,nosuid,nodev,noexec,size={SHM_MIB}m,mode=1777"),
                "--image-volume=ignore".into(),
                "--log-driver".into(),
                "k8s-file".into(),
            ]);
        }
        Runtime::Docker => {
            args.extend([
                "--shm-size".into(),
                format!("{SHM_MIB}m"),
                "--log-driver".into(),
                "json-file".into(),
                "--log-opt".into(),
                "max-file=1".into(),
            ]);
            let first = plan.services.first().ok_or("No container service.")?;
            if service.name == first.name {
                args.extend([
                    "--network".into(),
                    "none".into(),
                    "--hostname".into(),
                    plan.app.clone(),
                ]);
            } else {
                // Docker forbids hostname and host mapping options for a
                // container joining an existing network namespace.
                args.extend([
                    "--network".into(),
                    format!("container:{}", scope.container(&first.name)),
                ]);
            }
        }
    }
    let temporary = scratch(plan, service)?;
    let mib = SCRATCH_MIB / (temporary.len() as u64).max(1);
    for path in temporary {
        let mode = if path == "/run" { "0755" } else { "1777" };
        // Docker adds `noexec` unless told not to, and Podman doesn't. Images with s6 start
        // from programs that they put in /run.
        args.extend([
            "--tmpfs".into(),
            format!("{path}:rw,exec,nosuid,nodev,size={mib}m,mode={mode}"),
        ]);
    }
    for destination in NETWORK_FILES {
        let source = network_source(dir, destination);
        args.extend([
            "-v".into(),
            format!("{}:{destination}:ro", source.display()),
        ]);
    }
    if !service.user.is_empty() {
        args.extend(["--user".into(), service.user.clone()]);
    }
    if !service.cwd.is_empty() {
        args.extend(["--workdir".into(), service.cwd.clone()]);
    }
    if !service.env.is_empty() {
        args.extend([
            "--env-file".into(),
            dir.join(format!("{}.env", service.name))
                .display()
                .to_string(),
        ]);
    }
    for path in &service.data {
        let host = volumes.mount(&plan.app, &service.name, path);
        // A missing source in the daemon's mount namespace must fail, never
        // create a new unbounded directory on the daemon's root filesystem.
        if host.as_os_str().as_encoded_bytes().contains(&b',') {
            return Err("A container storage path cannot contain a comma.".into());
        }
        args.extend([
            "--mount".into(),
            format!("type=bind,source={},target={path}", host.display()),
        ]);
    }
    for (path, folder) in &service.folders {
        let only = if folder.write { "" } else { ",readonly" };
        args.extend([
            "--mount".into(),
            format!("type=bind,source={},target={path}{only}", folder.path),
        ]);
    }
    for written in plan
        .files
        .iter()
        .filter(|file| file.service == service.name)
    {
        let host = dir
            .join(&service.name)
            .join(written.path.trim_start_matches('/'));
        args.extend([
            "-v".into(),
            format!("{}:{}:ro", host.display(), written.path),
        ]);
    }
    if let Some(first) = service.argv.first() {
        args.extend(["--entrypoint".into(), first.clone()]);
    }
    args.push(service.image.clone());
    args.extend(service.argv.iter().skip(1).cloned());
    Ok(args)
}
fn run_service(
    scope: &Scope,
    volumes: &Volumes,
    plan: &Plan,
    service: &Service,
    dir: &Path,
) -> Result {
    volumes.prepare(&plan.app, &service.name, &service.data)?;
    let args = service_args(scope, volumes, plan, service, dir)?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let started = run(bin(scope.runtime), &args).map(drop);
    if !service.env.is_empty() {
        let path = dir.join(format!("{}.env", service.name));
        fs::remove_file(&path).map_err(failed(&path))?;
    }
    started
}

fn forward_log(mut from: impl io::BufRead, service: &str) {
    use io::{BufRead, Read};
    let mut line = Vec::new();
    // Lossy UTF-8 conversion can triple the output length. Leave space
    // for the service label within the keeper's 16 KiB record limit.
    while let Ok(1..) = from.by_ref().take(4096).read_until(b'\n', &mut line) {
        println!(
            "[{service}] {}",
            String::from_utf8_lossy(line.trim_ascii_end())
        );
        line.clear();
    }
}

// A killed runner cannot reap its own children. Don't let a helper or a
// logs follower keep its output pipe or network namespace open forever.
fn tied(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: only system calls in the post-fork child.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}
fn start_helper(paths: &Paths, plan: &Plan, pid: u32) -> Result<std::process::Child> {
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let mut cmd = Command::new("nsenter");
    tied(&mut cmd);
    cmd.args([
        "--no-fork",
        "-t",
        &pid.to_string(),
        "-n",
        "--",
        &program.to_string_lossy(),
        "container-net",
        &plan.app,
        &container_net::network()?,
    ])
    .env("TRINE_DATA_DIR", paths.state.as_os_str())
    .env("TRINE_RUN_DIR", paths.run.as_os_str())
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::inherit())
    .spawn()
    .map_err(|e| format!("The network helper: {e}"))
}

/// Passes on what a service writes, from its beginning on.
struct Follower {
    service: String,
    child: Child,
    printer: Option<thread::JoinHandle<()>>,
}
impl Follower {
    fn start(scope: &Scope, service: &str) -> Result<Self> {
        let failed = |e| format!("Cannot follow {service} logs: {e}");
        // One pipe for both kinds of output keeps the lines in order.
        let (reader, writer) = io::pipe().map_err(failed)?;
        let mut command = Command::new(bin(scope.runtime));
        tied(&mut command);
        let child = command
            .args(["logs", "-f", &scope.container(service)])
            .stdin(Stdio::null())
            .stdout(writer.try_clone().map_err(failed)?)
            .stderr(writer)
            .spawn()
            .map_err(failed)?;
        let service = service.to_owned();
        let name = service.clone();
        let printer = thread::spawn(move || forward_log(io::BufReader::new(reader), &name));
        Ok(Self {
            service,
            child,
            printer: Some(printer),
        })
    }
    /// It ends by itself after the service did. Its last lines say why that was.
    fn finish(&mut self) {
        let until = Instant::now() + Duration::from_secs(3);
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() >= until {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        if let Some(printer) = self.printer.take() {
            let _ = printer.join();
        }
    }
}

fn parse_bytes(text: &str) -> Option<u64> {
    let text = text.trim();
    let split = text
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let value: f64 = number.trim().parse().ok()?;
    let mul = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((value * mul) as u64)
}
fn memory_used_kib(runtime: Runtime, names: &[String]) -> Option<u64> {
    let mut command = Command::new(bin(runtime));
    tied(&mut command);
    let stats = command
        .args(["stats", "--no-stream", "--format", "{{.MemUsage}}"])
        .args(names)
        .output()
        .ok()?;
    if !stats.status.success() {
        return None;
    }
    String::from_utf8_lossy(&stats.stdout)
        .lines()
        .filter_map(|line| parse_bytes(line.split('/').next()?))
        .map(|bytes| bytes / 1024)
        .reduce(u64::saturating_add)
}
// Ask the kernel about the actual volume, including filesystem overhead and
// space still held by open files after an unlink. Never walk an app's data.
fn report(paths: &Paths, plan: &Plan) -> Result<Arc<Mutex<Vitals>>> {
    let memory_total_kib = u64::from(plan.memory_mib) * 1024;
    let disk_total_mib = u64::from(plan.disk_mib);
    let status = Arc::new(Mutex::new(Vitals {
        services: plan
            .services
            .iter()
            .map(|service| Vital {
                name: service.name.clone(),
                running: false,
                ready: false,
                restarts: 0,
                exit: None,
            })
            .collect(),
        memory_total_kib,
        memory_available_kib: memory_total_kib,
        disk_total_mib,
        disk_free_mib: disk_total_mib,
    }));
    let data = Volumes::new(&paths.state)?.data(&plan.app);
    let observer = Arc::downgrade(&status);
    container_net::control(paths, &plan.app, move || {
        let mut vitals = observer
            .upgrade()
            .and_then(|s| s.lock().ok().map(|v| v.clone()))
            .unwrap_or_default();
        if let Ok(usage) = crate::room(&data) {
            vitals.disk_total_mib = usage.total_mib;
            vitals.disk_free_mib = usage.total_mib.saturating_sub(usage.used_mib);
        } else {
            vitals.disk_free_mib = 0;
        }
        vitals
    })?;
    Ok(status)
}
fn sample_usage(scope: &Scope, plan: &Plan, status: &Arc<Mutex<Vitals>>) -> Result {
    let runtime = scope.runtime;
    let names = plan
        .services
        .iter()
        .map(|s| scope.container(&s.name))
        .collect::<Vec<_>>();
    let observer = Arc::downgrade(status);
    thread::Builder::new()
        .name("app usage".into())
        .spawn(move || {
            while observer.strong_count() > 0 {
                let memory = memory_used_kib(runtime, &names);
                if let Some(status) = observer.upgrade()
                    && let Ok(mut current) = status.lock()
                    && let Some(used) = memory
                {
                    current.memory_available_kib = current.memory_total_kib.saturating_sub(used);
                }
                thread::sleep(Duration::from_secs(15));
            }
        })
        .map(drop)
        .map_err(|e| format!("The app usage monitor: {e}"))
}

struct Children {
    helper: Child,
    logs: Vec<Follower>,
}
impl Children {
    fn alive(&mut self) -> Result {
        if let Some(exit) = self
            .helper
            .try_wait()
            .map_err(|e| format!("Network helper: {e}"))?
        {
            return Err(format!("The app's network helper ended ({exit})."));
        }
        for follower in &mut self.logs {
            let _ = follower.child.try_wait();
        }
        Ok(())
    }
    fn check(&mut self, scope: &Scope, service: &Service) -> Result {
        if !running(scope.runtime, &scope.container(&service.name)) {
            let mut logs = self.logs.iter_mut();
            let follower = logs.find(|follower| follower.service == service.name);
            return Err(stopped(scope, service, follower));
        }
        Ok(())
    }
}
impl Drop for Children {
    fn drop(&mut self) {
        let logs = self.logs.iter_mut().map(|follower| &mut follower.child);
        for child in logs.chain([&mut self.helper]) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn requested(listener: &UnixListener) -> Result<bool> {
    match listener.accept() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(e) => Err(format!("The stop socket: {e}")),
    }
}
fn stopped(scope: &Scope, service: &Service, follower: Option<&mut Follower>) -> String {
    let program = bin(scope.runtime);
    let name = scope.container(&service.name);
    match follower {
        Some(follower) => follower.finish(),
        // It ended before anything could follow it.
        None => {
            if let Ok(mut follower) = Follower::start(scope, &service.name) {
                follower.finish();
            }
        }
    }
    let status = run(
        program,
        &[
            "inspect",
            "-f",
            "{{.State.Status}}, exit {{.State.ExitCode}}, OOM killed {{.State.OOMKilled}}",
            &name,
        ],
    )
    .unwrap_or_else(|_| "runtime state unavailable".into());
    format!("Service {} stopped ({}).", service.name, status.trim())
}
fn port_open(pid: u32, port: u16) -> bool {
    // Ubuntu's /bin/sh lacks /dev/tcp. Only open the connection, without
    // sending a probe line into a database or other binary protocol.
    Command::new("nsenter")
        .args([
            "-t",
            &pid.to_string(),
            "-n",
            "--",
            "bash",
            "-c",
            "exec 3<>/dev/tcp/127.0.0.1/$1",
            "trine",
            &port.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn serve(paths: &Paths, scope: &Scope, plan: Plan) -> Result {
    let app = &plan.app;
    let dir = paths.run.join("apps").join(app);
    private(&dir)?;
    let stop = container_net::bind_private(&dir.join("stop"))?;
    stop.set_nonblocking(true)
        .map_err(|e| format!("The stop socket: {e}"))?;
    let net = dir.join("net-ready");
    match fs::remove_file(&net) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(&net)(e)),
        _ => {}
    }
    let status = report(paths, &plan)?;
    let volumes = Volumes::new(&paths.state)?;
    let files = write_files(paths, &plan)?;
    scope.ensure_pod(&plan)?;
    let mut children = None;
    for (index, service) in plan.services.iter().enumerate() {
        if requested(&stop)? {
            return Ok(());
        }
        println!("trine: starting {}", service.name);
        run_service(scope, &volumes, &plan, service, &files)?;
        let pid = inspect_pid(scope.runtime, &scope.container(&service.name))
            .map_err(|_| stopped(scope, service, None))?;
        status
            .lock()
            .map_err(|_| "Cannot report app status.")?
            .services[index]
            .running = true;
        if children.is_none() {
            let mut started = Children {
                helper: start_helper(paths, &plan, pid)?,
                logs: vec![],
            };
            let until = Instant::now() + Duration::from_secs(5);
            while !net.try_exists().map_err(failed(&net))? {
                if requested(&stop)? {
                    return Ok(());
                }
                started.alive()?;
                if Instant::now() >= until {
                    return Err("The app's network helper did not start.".into());
                }
                thread::sleep(Duration::from_millis(25));
            }
            children = Some(started);
        }
        let children = children.as_mut().expect("helper started");
        children.logs.push(Follower::start(scope, &service.name)?);
        if let Some(port) = service.ready {
            let until = Instant::now() + PATIENCE;
            loop {
                if requested(&stop)? {
                    return Ok(());
                }
                children.alive()?;
                children.check(scope, service)?;
                if port_open(pid, port) {
                    break;
                }
                if Instant::now() >= until {
                    return Err(format!("{} didn't open port {port} in time.", service.name));
                }
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
    let mut children = children.ok_or("No container services.")?;
    let mut started = false;
    loop {
        if requested(&stop)? {
            return Ok(());
        }
        children.alive()?;
        for service in &plan.services {
            children.check(scope, service)?;
        }
        if !started {
            sample_usage(scope, &plan, &status)?;
            for service in &mut status
                .lock()
                .map_err(|_| "Cannot report app status.")?
                .services
            {
                service.ready = true;
            }
            started = true;
            println!("trine: started");
        }
        // Service or helper exit must reach the keeper so its bounded
        // restart policy applies even to an app without a web endpoint.
        for _ in 0..20 {
            if requested(&stop)? {
                return Ok(());
            }
            children.alive()?;
            thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Run one attempt. A durable marker makes cleanup retryable if either
/// supervisor is killed between creating the first service and teardown.
pub fn keep(app: &str) -> Result {
    let paths = Paths::default();
    let plan = container_net::read_plan(&paths, app)?;
    let runtime = runtime(&plan.runtime)?;
    let scope = Scope::new(&paths, app, runtime);
    cleanup(&paths, app)?;
    let record = marker(&paths, app);
    let tmp = record.with_extension("new");
    fs::write(&tmp, &plan.runtime)
        .and_then(|_| fs::rename(&tmp, &record))
        .map_err(failed(&record))?;
    let result = serve(&paths, &scope, plan);
    cleanup(&paths, app)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    struct Place(Paths);
    impl Place {
        fn new(tag: &str) -> Self {
            let base = std::env::temp_dir().join(format!("trine-ctr-{tag}-{}", std::process::id()));
            fs::create_dir(&base).unwrap();
            let paths = Paths::inside(&base);
            Volumes::new(&paths.state)
                .unwrap()
                .fixture("notes")
                .unwrap();
            Self(paths)
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.run.parent().unwrap());
        }
    }
    fn sample(runtime: Runtime) -> Plan {
        let service = |name: &str| Service {
            name: name.into(),
            image: format!("example.org/{name}@sha256:dummy"),
            argv: vec!["/run".into(), "start".into()],
            env: BTreeMap::from([("PASSWORD".into(), "fake value #".into())]),
            cwd: "/srv".into(),
            user: "1001:1001".into(),
            data: vec![],
            scratch: vec![],
            folders: BTreeMap::new(),
            image_volumes: Some(vec![]),
            ready: None,
            stop_signal: 15,
        };
        Plan {
            app: "notes".into(),
            memory_mib: 512,
            disk_mib: 256,
            cpus: 1,
            web: None,
            publish: vec![],
            reach: vec![],
            answers: vec![],
            dial: None,
            runtime: runtime.program().into(),
            files: vec![Written {
                service: "app".into(),
                path: "/etc/app.ini".into(),
                text: "fake value #".into(),
            }],
            services: vec![service("db"), service("app")],
        }
    }

    #[test]
    fn names_stay_inside_the_app() {
        let names =
            |base: &str, app| Scope::new(&Paths::inside(Path::new(base)), app, Runtime::Docker);
        let web = names("/a", "web");
        assert_ne!(
            web.container("db-app"),
            names("/a", "web-db").container("app")
        );
        assert_ne!(web.label, names("/b", "web").label);
        assert_ne!(web.label, names("/a", "web-db").label);
        assert_eq!(
            image_source("docker.io/library/nginx:1.27"),
            "docker.io/library/nginx"
        );
    }
    #[test]
    fn memory_usage_from_podman_is_read() {
        assert_eq!(
            parse_bytes("12.5MiB"),
            Some((12.5 * 1024.0 * 1024.0) as u64)
        );
        assert_eq!(parse_bytes("256MB"), Some(256 * 1024 * 1024));
        assert_eq!(parse_bytes("1024"), Some(1024));
    }

    #[test]
    fn services_share_one_namespace_without_exposing_credentials_on_the_command_line() {
        let place = Place::new("args");
        let paths = &place.0;
        let volumes = Volumes::new(&paths.state).unwrap();
        let plan = sample(Runtime::Docker);
        let files = write_files(paths, &plan).unwrap();
        assert_eq!(files.metadata().unwrap().mode() & 0o077, 0);
        let hosts = fs::read_to_string(network_source(&files, "/etc/hosts")).unwrap();
        assert!(hosts.lines().any(|line| line == "127.0.0.1 db"));
        assert!(hosts.lines().any(|line| line == "127.0.0.1 app"));
        assert_eq!(
            fs::read_to_string(network_source(&files, "/etc/hostname")).unwrap(),
            "notes\n"
        );
        assert_eq!(files.join("app.env").metadata().unwrap().mode() & 0o077, 0);
        assert_eq!(
            fs::read_to_string(files.join("app.env")).unwrap(),
            "PASSWORD=fake value #\n"
        );
        assert_eq!(
            files.join("app/etc/app.ini").metadata().unwrap().mode() & 0o777,
            0o644
        );
        for runtime in [Runtime::Docker, Runtime::Podman] {
            let scope = Scope::new(paths, "notes", runtime);
            for service in &plan.services {
                let args = service_args(&scope, &volumes, &plan, service, &files).unwrap();
                let flag = |key: &str| args.windows(2).find(|p| p[0] == key).map(|p| p[1].as_str());
                assert_eq!(flag("--label"), Some(scope.label.as_str()));
                assert_eq!(flag("--entrypoint"), Some("/run"));
                assert_eq!(args[args.len() - 2..], [service.image.as_str(), "start"]);
                assert!(flag("--env-file").is_some());
                assert!(!args.join(" ").contains("fake value"));
                for destination in NETWORK_FILES {
                    let source = network_source(&files, destination);
                    assert!(args.contains(&format!("{}:{destination}:ro", source.display())));
                }
                match runtime {
                    Runtime::Docker if service.name == "db" => {
                        assert_eq!(flag("--network"), Some("none"));
                        assert!(flag("--add-host").is_none());
                    }
                    Runtime::Docker => {
                        let namespace = format!("container:{}", scope.container("db"));
                        assert_eq!(flag("--network"), Some(namespace.as_str()));
                        assert!(flag("--hostname").is_none());
                        assert!(flag("--add-host").is_none());
                    }
                    Runtime::Podman => {
                        assert_eq!(flag("--pod"), Some(scope.name.as_str()));
                        assert!(flag("--network").is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn both_runtimes_confine_temporary_writes_and_native_logs() {
        let place = Place::new("temporary");
        let paths = &place.0;
        let volumes = Volumes::new(&paths.state).unwrap();
        let dir = settings(paths, "notes");
        for runtime in [Runtime::Docker, Runtime::Podman] {
            let mut plan = sample(runtime);
            let db = &mut plan.services[0];
            db.data.push("/var/lib/postgresql".into());
            db.image_volumes = Some(vec!["/var/lib/postgresql/".into(), "/tmp".into()]);
            db.scratch.push("/etc/postgresql".into());
            let scope = Scope::new(paths, "notes", runtime);
            let args = service_args(&scope, &volumes, &plan, &plan.services[0], &dir).unwrap();
            let has = |key: &str, value: &str| args.windows(2).any(|pair| pair == [key, value]);
            assert!(args.iter().any(|word| word == "--read-only"));
            assert!(has("--pull", "never"));
            assert!(has("--log-opt", "max-size=4194304"));
            assert_eq!(
                args.iter().filter(|s| *s == "--tmpfs").count(),
                4 + usize::from(runtime == Runtime::Podman)
            );
            for path in ["/tmp", "/var/tmp", "/etc/postgresql"] {
                assert!(has(
                    "--tmpfs",
                    &format!("{path}:rw,exec,nosuid,nodev,size=24m,mode=1777")
                ));
            }
            assert!(has(
                "--tmpfs",
                "/run:rw,exec,nosuid,nodev,size=24m,mode=0755"
            ));
            let host = volumes.mount("notes", "db", "/var/lib/postgresql");
            assert!(has(
                "--mount",
                &format!(
                    "type=bind,source={},target=/var/lib/postgresql",
                    host.display()
                )
            ));
            match runtime {
                Runtime::Docker => {
                    assert!(has("--shm-size", "64m"));
                    assert!(has("--log-driver", "json-file"));
                    assert!(has("--log-opt", "max-file=1"));
                }
                Runtime::Podman => {
                    assert!(has(
                        "--tmpfs",
                        "/dev/shm:rw,nosuid,nodev,noexec,size=64m,mode=1777"
                    ));
                    assert!(has("--log-driver", "k8s-file"));
                    assert!(args.iter().any(|s| s == "--image-volume=ignore"));
                    assert!(args.iter().any(|s| s == "--read-only-tmpfs=false"));
                }
            }
        }
    }

    #[test]
    fn temporary_mounts_never_hide_user_data_or_config() {
        let mut plan = sample(Runtime::Docker);
        plan.files[0].path = "/run/app/password".into();
        plan.services[1].data = vec!["/tmp/keep".into()];
        let mounts = scratch(&plan, &plan.services[1]).unwrap();
        assert_eq!(mounts, BTreeSet::from(["/var/tmp"]));
        for bad in [
            "/tmp",
            "/tmp/keep/child",
            "/run/app",
            "/etc/resolv.conf",
            "/proc",
            "/",
            "/data:rw",
            "/a/../b",
            "relative",
        ] {
            plan.services[1].image_volumes = Some(vec![bad.into()]);
            assert!(validate_mounts(&plan).is_err(), "{bad}");
        }
        plan.services[1].image_volumes =
            Some((0..=SCRATCH_MIB).map(|i| format!("/cache{i}")).collect());
        assert!(validate_mounts(&plan).is_err());
        plan.services[1].image_volumes = None;
        assert!(validate_mounts(&plan).is_err());
    }

    #[test]
    fn kept_directories_require_an_existing_source_in_the_runtime() {
        let place = Place::new("bind");
        let paths = &place.0;
        let volumes = Volumes::new(&paths.state).unwrap();
        for runtime in [Runtime::Docker, Runtime::Podman] {
            let mut plan = sample(runtime);
            plan.services[0].data = vec!["/var/lib/db".into()];
            let scope = Scope::new(paths, "notes", runtime);
            let files = settings(paths, "notes");
            let args = service_args(&scope, &volumes, &plan, &plan.services[0], &files).unwrap();
            let host = volumes.mount("notes", "db", "/var/lib/db");
            let spec = format!("type=bind,source={},target=/var/lib/db", host.display());
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["--mount", spec.as_str()])
            );
            plan.services[0].data[0] = "/var/lib/db,ro".into();
            assert!(validate_mounts(&plan).is_err());
        }
    }

    #[test]
    fn invalid_saved_mounts_fail_before_any_file_is_written() {
        let place = Place::new("paths");
        let mut plan = sample(Runtime::Docker);
        for path in [
            "",
            "/etc/resolv.conf",
            "/etc/hosts",
            "/etc/hostname",
            "/etc",
            "config",
            "/a/../config",
            "/a:ro",
            "/a//b",
        ] {
            plan.files[0].path = path.into();
            assert!(write_files(&place.0, &plan).is_err());
        }
        plan.files[0].path = "/etc/app.ini".into();
        plan.files[0].service = "missing".into();
        assert!(write_files(&place.0, &plan).is_err());
        plan.files[0].service = "app".into();
        plan.services[1].data.push("/etc/app.ini".into());
        assert!(write_files(&place.0, &plan).is_err());
        assert!(!settings(&place.0, "notes").exists());
    }

    #[test]
    fn restored_mount_ownership_and_symlink_boundaries_are_preserved() {
        let place = Place::new("mounts");
        let volumes = Volumes::new(&place.0.state).unwrap();
        let data = ["/var/db".into()];
        let mount = volumes.mount("notes", "db", "/var/db");
        prepare_data(&volumes, "notes", "db", &data, "").unwrap();
        assert_eq!(mount.metadata().unwrap().mode() & 0o777, 0o755);
        assert_eq!(
            mount.parent().unwrap().metadata().unwrap().mode() & 0o077,
            0
        );
        let before = mount.metadata().unwrap().uid();
        fs::write(mount.join("db"), b"abc").unwrap();
        std::os::unix::fs::symlink(&mount, mount.join("cycle")).unwrap();
        prepare_data(&volumes, "notes", "db", &data, "1002:1002").unwrap();
        assert_eq!(mount.metadata().unwrap().uid(), before);
        assert!(mount.join("cycle").is_symlink());
    }
    #[cfg(target_os = "linux")]
    fn stop_during_stats() {
        use std::{
            io::{BufRead, BufReader},
            os::unix::net::UnixStream,
        };
        use trine_core::vm::{Ask, CONTROL_SOCKET};
        let paths = Paths::default();
        let until = Instant::now() + Duration::from_secs(2);
        while !paths.run.join("stats").exists() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        let socket = paths.run.join("apps/notes").join(CONTROL_SOCKET);
        let ask = |command: Ask| {
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            writeln!(stream, "{}", serde_json::to_string(&command).unwrap()).unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).unwrap();
            line
        };
        let status: Vitals = serde_json::from_str(&ask(Ask::Status { now: 0 })).unwrap();
        assert_eq!(status.services.len(), 2);
        assert!(status.services.iter().all(|s| s.running && s.ready));
        for name in ["db.env", "app.env"] {
            assert!(!settings(&paths, "notes").join(name).exists());
        }
        assert!(ask(Ask::Stop).contains("true"));
    }
    /// Run the production runner with a private PATH in a child of the
    /// test process. No ambient runtime is used or modified.
    #[cfg(target_os = "linux")]
    #[test]
    fn teardown_handles_partial_start_helper_death_and_service_exit() {
        const MODE: &str = "TRINE_TEST_RUNNER";
        if let Ok(mode) = std::env::var(MODE) {
            let paths = Paths::default();
            assert_eq!(std::env::var_os("PATH").unwrap(), paths.run);
            if mode == "stop" {
                let stopping = thread::spawn(stop_during_stats);
                keep("notes").unwrap();
                stopping.join().unwrap();
                return;
            }
            if mode == "busy" {
                assert!(keep("notes").is_err());
                assert!(pending(&paths, "notes").unwrap());
                assert!(!settings(&paths, "notes").exists());
                fs::write(paths.run.join("retry"), "").unwrap();
                cleanup(&paths, "notes").unwrap();
                return;
            }
            let error = keep("notes").unwrap_err();
            let expected = match mode.as_str() {
                "partial" => "failed",
                "helper" => "network helper ended",
                "exit" => "Service db stopped",
                "early" => "exit 19",
                _ => unreachable!(),
            };
            assert!(error.contains(expected), "{error}");
            return;
        }
        for (runtime, mode) in [
            (Runtime::Docker, "partial"),
            (Runtime::Podman, "helper"),
            (Runtime::Docker, "exit"),
            (Runtime::Podman, "early"),
            (Runtime::Docker, "busy"),
            (Runtime::Podman, "stop"),
        ] {
            let place = Place::new(mode);
            let paths = &place.0;
            let plan = sample(runtime);
            save(paths, &plan).unwrap();
            let script = |name: &str, text: &str| {
                let path = paths.run.join(name);
                fs::write(&path, text).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            };
            script(
                runtime.program(),
                r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$TRINE_RUN_DIR/calls"
if [ "$1" = pod ]; then shift; fi
owned="$TRINE_RUN_DIR/owned"
case "$1" in
    run)
        case "$TRINE_TEST_RUNNER $*" in "partial "*".notes.app "*) exit 9 ;; esac
        echo yes > "$owned" ;;
    inspect)
        case "$*" in
            *Pid*) if [ "$TRINE_TEST_RUNNER" = early ]; then echo 0; else echo 123; fi ;;
            *ExitCode*) echo "exited, exit 19, OOM killed false" ;;
            *) case "$TRINE_TEST_RUNNER" in exit|busy) echo false ;; *) echo true ;; esac ;;
        esac ;;
    ps)
        if [ -s "$owned" ]; then echo 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef; fi ;;
    rm)
        if [ "$TRINE_TEST_RUNNER" = busy ] && [ ! -e "$TRINE_RUN_DIR/retry" ]; then exit 4; fi
        : > "$owned" ;;
    stats) : > "$TRINE_RUN_DIR/stats"; exec /bin/sleep 3 ;;
    logs) echo "why $3 ended" >&2; echo "the last line" ;;
    create|stop) ;;
    *) exit 1 ;;
esac
"#,
            );
            script(
                "nsenter",
                r#"#!/bin/sh
set -eu
: > "$TRINE_RUN_DIR/apps/notes/net-ready"
if [ "$TRINE_TEST_RUNNER" = helper ]; then exit 1; fi
exec /bin/sleep 3
"#,
            );
            // Another cargo invocation can replace the test binary while
            // this suite is running. Re-exec the same open image.
            let output = Command::new("/proc/self/exe")
                .args(["--exact", "containers::tests::teardown_handles_partial_start_helper_death_and_service_exit", "--nocapture"])
                .env_clear()
                .env("PATH", &paths.run)
                .env("TRINE_DATA_DIR", &paths.state)
                .env("TRINE_RUN_DIR", &paths.run)
                .env(MODE, mode)
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}: {} {}",
                mode,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let scope = Scope::new(paths, "notes", runtime);
            let calls = fs::read_to_string(paths.run.join("calls")).unwrap();
            assert!(
                calls.contains(&format!("--filter label={}", scope.label)),
                "{calls}"
            );
            assert!(calls.contains("stop -t 10 0123456789abcdef"), "{calls}");
            assert!(calls.contains("rm -f "), "{calls}");
            if matches!(mode, "early" | "exit") {
                let said = String::from_utf8_lossy(&output.stdout);
                let why = format!(
                    "[db] why {} ended\n[db] the last line\n",
                    scope.container("db")
                );
                assert_eq!(said.matches(&why).count(), 1, "{said}");
            }
            assert!(!calls.contains("fake value"), "{calls}");
            assert!(!pending(paths, "notes").unwrap());
            assert!(!settings(paths, "notes").exists());
            assert_eq!(paths.run.join("owned").metadata().unwrap().len(), 0);
        }
    }
}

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
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    host::{Launch, Result},
    manifest::fill,
    paths::Paths,
    vm::{Reach, Vital, Vitals},
};

const PATIENCE: Duration = Duration::from_secs(60);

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
    pub ready: Option<u16>,
    pub stop_signal: i32,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Written {
    pub service: String,
    pub path: String,
    pub text: String,
}

pub fn runtime_of(plan: &Plan) -> Runtime {
    if plan.runtime == "docker" {
        Runtime::Docker
    } else {
        Runtime::Podman
    }
}
fn bin(runtime: Runtime) -> &'static str {
    runtime.program()
}
fn pod(app: &str) -> String {
    format!("trine-{app}")
}
fn container(app: &str, service: &str) -> String {
    format!("trine-{app}-{service}")
}
fn infra(app: &str) -> String {
    format!("trine-{app}-net")
}

/// Pulls the image by digest, so a later start doesn't depend on the tag.
pub fn pull(runtime: Runtime, image: &str, digest: &str, progress: &dyn Fn(&str)) -> Result {
    let reference = format!("{image}@{digest}");
    progress(&format!("Pulling {reference}"));
    run(bin(runtime), &["pull", "--quiet", &reference]).map(drop)
}

pub fn plan(launch: &Launch, volumes: &Volumes, runtime: Runtime) -> Result<Plan> {
    let app = &launch.manifest;
    let value = |word: &str| match word.strip_prefix("secret.") {
        Some(name) => launch.secrets.get(name).cloned(),
        None => (word == "url").then(|| launch.url.clone()),
    };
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
        let mut env = image.env.clone();
        env.extend(service.env.iter().map(|(k, v)| (k.clone(), fill(v, value))));
        volumes.prepare(&app.name, name, &service.data)?;
        services.push(Service {
            name: name.into(),
            image: format!("{}@{}", image_source(&service.image), image.digest),
            argv: image.entrypoint.iter().chain(command).cloned().collect(),
            env,
            cwd: image.cwd.clone(),
            user: image.user.clone(),
            data: service.data.clone(),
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
    for (service, provided) in &launch.uses {
        reach.push(Reach::App {
            service: service.clone(),
            port: provided.port,
        });
    }
    let mut publish: Vec<u16> = app.network.provides.values().copied().collect();
    publish.sort();
    publish.dedup();
    Ok(Plan {
        app: app.name.clone(),
        memory_mib: app.memory.mib,
        disk_mib: app.disk.mib,
        cpus: app.cpus,
        web: app.web.as_ref().map(|w| w.port),
        publish,
        services,
        reach,
        files,
        dial: None,
        runtime: runtime.program().into(),
    })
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

fn inspect_pid(runtime: Runtime, name: &str) -> Result<u32> {
    let said = run(bin(runtime), &["inspect", "-f", "{{.State.Pid}}", name])?;
    said.trim()
        .parse()
        .map_err(|_| format!("{name} has no process."))
}
fn running(runtime: Runtime, name: &str) -> bool {
    run_any(bin(runtime), &["inspect", "-f", "{{.State.Running}}", name])
        .ok()
        .is_some_and(|(code, out, _)| code == Some(0) && out.trim() == "true")
}

fn ensure_pod(runtime: Runtime, plan: &Plan) -> Result {
    match runtime {
        Runtime::Podman => {
            let name = pod(&plan.app);
            let _ = run_any("podman", &["pod", "rm", "-f", &name]);
            let memory = format!("{}m", plan.memory_mib);
            let cpus = plan.cpus.to_string();
            let mut args = vec![
                "pod".into(),
                "create".into(),
                "--name".into(),
                name,
                "--network".into(),
                "none".into(),
                "--memory".into(),
                memory,
                "--cpus".into(),
                cpus,
                "--share".into(),
                "net".into(),
            ];
            for service in &plan.services {
                args.extend(["--add-host".into(), format!("{}:127.0.0.1", service.name)]);
            }
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            run("podman", &args).map(drop)
        }
        Runtime::Docker => {
            // Docker has no pods. The first container holds the network namespace.
            Ok(())
        }
    }
}

fn write_resolv(paths: &Paths, app: &str) -> Result<PathBuf> {
    let dir = paths.run.join("apps").join(app);
    private(&dir)?;
    let path = dir.join("resolv.conf");
    fs::write(&path, "nameserver 127.0.0.1\noptions ndots:0\n").map_err(failed(&path))?;
    Ok(path)
}
fn write_files(paths: &Paths, plan: &Plan) -> Result<BTreeMap<String, PathBuf>> {
    let mut mounts = BTreeMap::new();
    for file in &plan.files {
        let host = paths
            .run
            .join("apps")
            .join(&plan.app)
            .join("files")
            .join(&file.service)
            .join(file.path.trim_start_matches('/'));
        if let Some(parent) = host.parent() {
            fs::create_dir_all(parent).map_err(failed(parent))?;
        }
        fs::write(&host, &file.text).map_err(failed(&host))?;
        mounts.insert(format!("{}:{}", file.service, file.path), host);
    }
    Ok(mounts)
}

fn run_service(
    runtime: Runtime,
    volumes: &Volumes,
    plan: &Plan,
    service: &Service,
    resolv: &Path,
    files: &BTreeMap<String, PathBuf>,
    network: &str,
) -> Result {
    let name = container(&plan.app, &service.name);
    let _ = run_any(bin(runtime), &["rm", "-f", &name]);
    let mut args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        name.clone(),
        "--network".into(),
        network.into(),
        "--memory".into(),
        format!("{}m", plan.memory_mib),
        "--cpus".into(),
        plan.cpus.to_string(),
        "--restart".into(),
        "no".into(),
        "-v".into(),
        format!("{}:/etc/resolv.conf:ro", resolv.display()),
        "--hostname".into(),
        plan.app.clone(),
    ];
    if runtime == Runtime::Podman {
        args.extend(["--pod".into(), pod(&plan.app)]);
        // The pod already has no network. `--network none` on a pod member is refused.
        if let Some(at) = args.iter().position(|a| a == "--network") {
            args.drain(at..at + 2);
        }
    }
    if !service.user.is_empty() {
        args.extend(["--user".into(), service.user.clone()]);
    }
    if !service.cwd.is_empty() {
        args.extend(["--workdir".into(), service.cwd.clone()]);
    }
    for (key, value) in &service.env {
        args.extend(["-e".into(), format!("{key}={value}")]);
    }
    if runtime == Runtime::Docker {
        for other in &plan.services {
            args.extend(["--add-host".into(), format!("{}:127.0.0.1", other.name)]);
        }
    }
    for path in &service.data {
        let host = volumes.mount(&plan.app, &service.name, path);
        private(&host)?;
        args.extend(["-v".into(), format!("{}:{path}", host.display())]);
    }
    for written in &plan.files {
        if written.service == service.name
            && let Some(host) = files.get(&format!("{}:{}", written.service, written.path))
        {
            args.extend([
                "-v".into(),
                format!("{}:{}:ro", host.display(), written.path),
            ]);
        }
    }
    if let Some(first) = service.argv.first() {
        args.extend(["--entrypoint".into(), first.clone()]);
    }
    args.push(service.image.clone());
    let mut command = Command::new(bin(runtime));
    command.args(&args);
    if service.argv.len() > 1 {
        command.args(&service.argv[1..]);
    }
    let output = command
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("{}: {e}", bin(runtime)))?;
    if !output.status.success() {
        return Err(format!(
            "{} failed: {}",
            bin(runtime),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn wait_ready(plan: &Plan, service: &Service) -> Result {
    let Some(port) = service.ready else {
        return Ok(());
    };
    let until = Instant::now() + PATIENCE;
    let runtime = runtime_of(plan);
    let name = if runtime == Runtime::Docker && service.name == plan.services[0].name {
        infra(&plan.app)
    } else {
        container(&plan.app, &service.name)
    };
    while Instant::now() < until {
        if running(runtime, &name) || running(runtime, &container(&plan.app, &service.name)) {
            let pid = inspect_pid(runtime, &container(&plan.app, &service.name))
                .or_else(|_| inspect_pid(runtime, &infra(&plan.app)));
            if let Ok(pid) = pid {
                let check = Command::new("nsenter")
                    .args([
                        "-t",
                        &pid.to_string(),
                        "-n",
                        "--",
                        "sh",
                        "-c",
                        &format!("echo >/dev/tcp/127.0.0.1/{port}"),
                    ])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if check.map(|s| s.success()).unwrap_or(false) {
                    return Ok(());
                }
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
    Err(format!("{} didn't open port {port} in time.", service.name))
}

fn start_helper(paths: &Paths, plan: &Plan, pid: u32) -> Result<std::process::Child> {
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    Command::new("nsenter")
        .args([
            "-t",
            &pid.to_string(),
            "-n",
            "--",
            &program.to_string_lossy(),
            "container-net",
            &plan.app,
        ])
        .env("TRINE_DATA_DIR", paths.state.as_os_str())
        .env("TRINE_RUN_DIR", paths.run.as_os_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("The network helper: {e}"))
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
fn memory_used_kib(runtime: Runtime, plan: &Plan) -> u64 {
    let mut used = 0;
    for service in &plan.services {
        let name = container(&plan.app, &service.name);
        if let Ok((_, out, _)) = run_any(
            bin(runtime),
            &["stats", "--no-stream", "--format", "{{.MemUsage}}", &name],
        ) {
            let used_part = out.split('/').next().unwrap_or("").trim();
            if let Some(bytes) = parse_bytes(used_part) {
                used += bytes / 1024;
            }
        }
    }
    used
}
fn dir_bytes(path: &Path) -> u64 {
    let mut total = 0;
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += dir_bytes(&path);
        } else if let Ok(meta) = entry.metadata() {
            total += meta.len();
        }
    }
    total
}
fn vitals_of(plan: &Plan) -> Vitals {
    let runtime = runtime_of(plan);
    let services = plan
        .services
        .iter()
        .map(|service| {
            let name = container(&plan.app, &service.name);
            let up = running(runtime, &name);
            Vital {
                name: service.name.clone(),
                running: up,
                ready: up,
                restarts: 0,
                exit: None,
            }
        })
        .collect();
    let memory_total_kib = u64::from(plan.memory_mib) * 1024;
    let used_kib = memory_used_kib(runtime, plan).min(memory_total_kib);
    let disk_total_mib = u64::from(plan.disk_mib);
    let used_mib = dir_bytes(
        &Paths::default()
            .state
            .join("apps")
            .join(&plan.app)
            .join("data"),
    ) >> 20;
    Vitals {
        services,
        memory_total_kib,
        memory_available_kib: memory_total_kib.saturating_sub(used_kib),
        disk_total_mib,
        disk_free_mib: disk_total_mib.saturating_sub(used_mib),
    }
}

/// `trine container APP`: starts the app's containers and stays until asked to stop.
pub fn keep(app: &str) -> Result {
    let paths = Paths::default();
    let plan: Plan = serde_json::from_slice(
        &fs::read(paths.run.join("machines").join(app)).map_err(|e| format!("{app}: {e}"))?,
    )
    .map_err(|e| format!("{app}: {e}"))?;
    let runtime = runtime_of(&plan);
    let volumes = Volumes::new(&paths.state)?;
    let stop = bind_stop(&paths, app);
    stop_all(runtime, app);
    ensure_pod(runtime, &plan)?;
    let resolv = write_resolv(&paths, app)?;
    let files = write_files(&paths, &plan)?;
    let mut helper = None;
    for (index, service) in plan.services.iter().enumerate() {
        let network = if runtime == Runtime::Docker {
            if index == 0 {
                "none".into()
            } else {
                format!("container:{}", infra(app))
            }
        } else {
            "none".into()
        };
        if runtime == Runtime::Docker && index == 0 {
            // Hold the namespace with a pause-like process from the same image.
            let name = infra(app);
            let _ = run_any("docker", &["rm", "-f", &name]);
            run(
                "docker",
                &[
                    "run",
                    "-d",
                    "--name",
                    &name,
                    "--network",
                    "none",
                    "--entrypoint",
                    "sleep",
                    &service.image,
                    "infinity",
                ],
            )?;
        }
        run_service(runtime, &volumes, &plan, service, &resolv, &files, &network)?;
        if helper.is_none() {
            let pid = if runtime == Runtime::Docker {
                inspect_pid(runtime, &infra(app))?
            } else {
                inspect_pid(runtime, &container(app, &service.name))?
            };
            // Give the namespace a moment, then start DNS, proxy and web sockets.
            thread::sleep(Duration::from_millis(100));
            helper = Some(start_helper(&paths, &plan, pid)?);
            thread::sleep(Duration::from_millis(200));
        }
        wait_ready(&plan, service)?;
        follow_logs(runtime, app, &service.name);
    }
    let plan_for_vitals = plan.clone();
    container_net::control(&paths, app, move || vitals_of(&plan_for_vitals));
    println!("trine: started");
    // Stay in the foreground. The keeper reads this process's output as the app's log.
    wait_until_stopped(stop);
    if let Some(mut helper) = helper {
        let _ = helper.kill();
        let _ = helper.wait();
    }
    stop_all(runtime, app);
    Ok(())
}

fn bind_stop(paths: &Paths, app: &str) -> Option<std::os::unix::net::UnixListener> {
    let dir = paths.run.join("apps").join(app);
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("stop");
    let _ = fs::remove_file(&path);
    std::os::unix::net::UnixListener::bind(&path).ok()
}
fn wait_until_stopped(listener: Option<std::os::unix::net::UnixListener>) {
    let term = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    if let Some(listener) = listener {
        thread::spawn(move || {
            if listener.accept().is_ok() {
                unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
            }
        });
    }
    let mut which = 0;
    unsafe { libc::sigwait(&term, &mut which) };
}
fn follow_logs(runtime: Runtime, app: &str, service: &str) {
    let name = container(app, service);
    let program = bin(runtime);
    let service = service.to_string();
    thread::spawn(move || {
        let mut child = match Command::new(program)
            .args(["logs", "-f", &name])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => return,
        };
        if let Some(out) = child.stdout.take() {
            let service = service.to_string();
            thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
                    println!("[{service}] {line}");
                }
            });
        }
        if let Some(err) = child.stderr.take() {
            let service = service.to_string();
            thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                for line in BufReader::new(err).lines().map_while(|l| l.ok()) {
                    println!("[{service}] {line}");
                }
            });
        }
        let _ = child.wait();
    });
}

pub fn stop_all(runtime: Runtime, app: &str) {
    match runtime {
        Runtime::Podman => {
            let _ = run_any("podman", &["pod", "rm", "-f", &pod(app)]);
        }
        Runtime::Docker => {
            if let Ok((_, listed, _)) = run_any(
                "docker",
                &["ps", "-aq", "--filter", &format!("name=trine-{app}")],
            ) {
                for id in listed.split_whitespace() {
                    let _ = run_any("docker", &["rm", "-f", id]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside_the_app() {
        assert_eq!(pod("web"), "trine-web");
        assert_eq!(container("web", "db"), "trine-web-db");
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
}

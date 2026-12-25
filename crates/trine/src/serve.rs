//! `trine serve`: the engine, the dashboard, the proxy and the door, without systemd.
//!
//! Each part is a child of this process. If one ends, it is started again. SIGTERM and SIGINT stop
//! them all. Apps have keepers of their own, so they keep running when this process ends.
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use trine_core::paths::{self, Paths};

const USAGE: &str = "Usage: sudo trine serve [--data-dir FOLDER] [--run-dir FOLDER] [--stop]
  --data-dir  where the database, apps and copies are. /var/lib/trine, or TRINE_DATA_DIR
  --run-dir   sockets and the pid file. Beside the data when systemd isn't running
  --stop      ends a daemon that is already running";

struct Options {
    data: Option<PathBuf>,
    run: Option<PathBuf>,
    stop: bool,
}
fn options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        data: None,
        run: None,
        stop: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => {
                options.data = Some(args.next().ok_or("--data-dir needs a folder.")?.into())
            }
            "--run-dir" => {
                options.run = Some(args.next().ok_or("--run-dir needs a folder.")?.into())
            }
            "--stop" => options.stop = true,
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("Unknown option {other}.\n{USAGE}")),
        }
    }
    Ok(options)
}

fn apply(options: &Options) {
    if let Some(data) = &options.data {
        // SAFETY: this process is still single-threaded.
        unsafe { std::env::set_var("TRINE_DATA_DIR", data) };
    }
    if let Some(run) = &options.run {
        unsafe { std::env::set_var("TRINE_RUN_DIR", run) };
    }
    if !paths::systemd() {
        unsafe { std::env::set_var("TRINE_STANDALONE", "1") };
    }
}

fn mkdir(path: &Path, mode: u32) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn user(name: &str) -> Option<(u32, u32)> {
    let c_name = std::ffi::CString::new(name).ok()?;
    unsafe {
        libc::getpwnam(c_name.as_ptr())
            .as_ref()
            .map(|u| (u.pw_uid, u.pw_gid))
    }
}

fn ensure_user(name: &str) {
    if user(name).is_some() {
        return;
    }
    let _ = Command::new("useradd")
        .args([
            "--system",
            "--no-create-home",
            "--shell",
            "/usr/sbin/nologin",
            name,
        ])
        .status();
}

fn prepare(paths: &Paths) -> Result<(), String> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("Run `trine serve` as root.".into());
    }
    // 0755 so the web and door users can read the config and reach their sockets.
    // The database and copies stay root-only inside.
    mkdir(&paths.state, 0o755)?;
    mkdir(&paths.run, 0o755)?;
    mkdir(&paths.run.join("web"), 0o755)?;
    mkdir(&paths.run.join("proxy"), 0o755)?;
    mkdir(&paths.run.join("apps"), 0o755)?;
    mkdir(&paths.logs(), 0o700)?;
    mkdir(&paths.door(), 0o700)?;
    let web_state = paths.state.with_file_name("trine-web");
    mkdir(&web_state, 0o700)?;
    for name in ["trine-web", "trine-proxy", "trine-door"] {
        ensure_user(name);
    }
    if let Some((uid, gid)) = user("trine-web") {
        let _ = std::os::unix::fs::chown(&web_state, Some(uid), Some(gid));
        let _ = std::os::unix::fs::chown(paths.web(), Some(0), Some(gid));
        let _ = fs::set_permissions(paths.web(), fs::Permissions::from_mode(0o750));
    }
    if let Some((uid, gid)) = user("trine-door") {
        let _ = std::os::unix::fs::chown(paths.door(), Some(uid), Some(gid));
    }
    if !paths.config.exists() {
        if let Some(parent) = paths.config.parent() {
            mkdir(parent, 0o755)?;
        }
        fs::write(
            &paths.config,
            "listen = \"127.0.0.1:7474\"\nurl = \"http://localhost:7474\"\n",
        )
        .map_err(|e| format!("{}: {e}", paths.config.display()))?;
        fs::set_permissions(&paths.config, fs::Permissions::from_mode(0o644))
            .map_err(|e| format!("{}: {e}", paths.config.display()))?;
    }
    Ok(())
}

fn log_file(paths: &Paths, part: &str) -> Result<File, String> {
    let path = paths.logs().join(format!("{part}.log"));
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn spawn(paths: &Paths, part: &str, user_name: Option<&str>) -> Result<Child, String> {
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let log = log_file(paths, part)?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    command
        .arg(part)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        .env("TRINE_DATA_DIR", &paths.state)
        .env("TRINE_RUN_DIR", &paths.run)
        .env("TRINE_CONFIG", &paths.config)
        .env("TRINE_PAGES", &paths.pages)
        .env("TRINE_PROGRAMS", &paths.programs)
        .env("TRINE_APPS", &paths.apps)
        .env("TRINE_STANDALONE", "1");
    if let Some(name) = user_name
        && let Some((uid, gid)) = user(name)
    {
        command.uid(uid).gid(gid);
    }
    command
        .spawn()
        .map_err(|e| format!("Couldn't start the {part}: {e}"))
}

fn stop_pid(pid: i32) {
    unsafe { libc::kill(pid, libc::SIGTERM) };
}

fn read_pid(paths: &Paths) -> Option<i32> {
    fs::read_to_string(paths.pid()).ok()?.trim().parse().ok()
}

pub fn run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let options = options(args)?;
    apply(&options);
    let paths = Paths::default();
    if options.stop {
        let pid = read_pid(&paths).ok_or("Trine isn't running.")?;
        stop_pid(pid);
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if unsafe { libc::kill(pid, 0) } != 0 {
                let _ = fs::remove_file(paths.pid());
                println!("Trine has stopped.");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
        return Err("Trine didn't stop.".into());
    }
    prepare(&paths)?;
    if let Some(pid) = read_pid(&paths)
        && unsafe { libc::kill(pid, 0) } == 0
    {
        return Err(format!("Trine already runs as process {pid}."));
    }
    fs::write(paths.pid(), format!("{}\n", std::process::id()))
        .map_err(|e| format!("{}: {e}", paths.pid().display()))?;

    let parts: [(&str, Option<&str>); 4] = [
        ("proxy", Some("trine-proxy")),
        ("engine", None),
        ("web", Some("trine-web")),
        ("door", Some("trine-door")),
    ];
    let mut children: Vec<(&str, Option<&str>, Child)> = vec![];
    for (part, user_name) in parts {
        children.push((part, user_name, spawn(&paths, part, user_name)?));
    }

    let term = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    let stopping = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stopping.clone();
    thread::spawn(move || {
        let mut which = 0;
        unsafe { libc::sigwait(&term, &mut which) };
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    println!(
        "Trine is running. Dashboard: {}",
        trine_core::config::Config::load(&paths.config)
            .unwrap_or_default()
            .url
    );
    println!("Data: {}", paths.state.display());
    println!("Stop with: sudo trine serve --stop");
    let _ = std::io::stdout().flush();

    while !stopping.load(std::sync::atomic::Ordering::SeqCst) {
        for (part, user_name, child) in &mut children {
            if child.try_wait().ok().flatten().is_some() {
                thread::sleep(Duration::from_secs(1));
                if stopping.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                *child = spawn(&paths, part, *user_name)?;
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
    for (_, _, child) in &mut children {
        stop_pid(child.id() as i32);
    }
    let until = Instant::now() + Duration::from_secs(10);
    for (_, _, child) in &mut children {
        while Instant::now() < until {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = fs::remove_file(paths.pid());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_reads_its_folders() {
        let options = options(&[
            "--data-dir".into(),
            "/workspace/trine".into(),
            "--run-dir".into(),
            "/workspace/trine/run".into(),
        ])
        .unwrap();
        assert_eq!(options.data.unwrap(), PathBuf::from("/workspace/trine"));
        assert!(!options.stop);
        assert!(super::options(&["--wat".into()]).is_err());
    }
}

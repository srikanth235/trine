//! An app's VM on a Mac. For each app that runs, launchd has a job that runs a [`keeper`] as root.
//! The keeper starts the VM's program as a user of its own, in a sandbox, with its files already
//! open: that program can open nothing itself but its own sockets.
//!
//! Nothing of this has run on a real Mac yet.
use crate::{
    State,
    disks::{failed, private},
    keeper::{self, Event},
    named,
    system::{PROXY, WEB},
    user,
};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File},
    io::{self, Seek, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, PermissionsExt, chown},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{Sender, channel},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    api::LogLine,
    host::Result,
    launchd::{self, Job},
    paths::Paths,
    vm::{Machine, Shared},
};

/// The first of the numbers that apps' users have. They have no names, and nothing else has numbers
/// as large.
const USERS: u32 = 0x7472_0000;
/// The group of those whose app has a shared folder on this Mac. Nobody else gets to any.
const SHARING: u32 = USERS - 1;
/// What the keepers themselves have to say, which should be nothing.
const LOG: &str = "/var/log/trine/apps.log";

fn label(app: &str) -> String {
    format!("trine.app.{app}")
}
fn wait(patience: u64, good: impl Fn(&State) -> bool, app: &str) -> Result<bool> {
    let until = Instant::now() + Duration::from_secs(patience);
    while !good(&state(app)?) {
        if Instant::now() > until {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(true)
}
pub fn state(app: &str) -> Result<State> {
    keeper::state(&Paths::default(), app)
}
/// The sandbox allows each folder where it is.
pub fn place(_folders: &mut BTreeMap<String, Shared>) {}
/// A VM takes no more memory than its own, so nothing here has to limit that.
pub fn start(app: &str, _memory_mib: u32, _folders: &[Shared]) -> Result {
    let paths = Paths::default();
    for dir in ["kept", "users", "jobs"] {
        private(&paths.run.join(dir))?;
    }
    private(&paths.state.join("logs"))?;
    // The job of an app that crashed is still there.
    stop(app)?;
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let label = label(app);
    let job = Job {
        label: &label,
        run: &[&program.to_string_lossy(), "keep", app],
        user: None,
        env: &[],
        log: LOG,
        // Longer than the keeper gives the guest.
        patience: 110,
    };
    job.start("system", &paths.run.join("jobs"))?;
    if wait(15, |s| s.up || s.crashed, app)? {
        return Ok(());
    }
    let _ = stop(app);
    Err(format!(
        "{app} doesn't start. /var/log/trine/apps.log may say why."
    ))
}
/// launchd asks the keeper, which asks the guest first.
pub fn stop(app: &str) -> Result {
    let paths = Paths::default();
    // Fails when there is no such job, and sometimes says that it isn't over yet.
    let said = launchd::stop("system", &label(app));
    if !wait(120, |s| !s.active, app)? {
        said?;
        return Err(format!("{app} doesn't end."));
    }
    keeper::clear(&paths, app);
    Ok(())
}
pub fn logs(app: &str, lines: u32) -> Result<Vec<LogLine>> {
    keeper::logs(&Paths::default(), app, lines)
}
pub fn forget(app: &str) {
    keeper::forget(&Paths::default(), app);
}

/// `trine keep APP`: what an app's job runs.
pub fn keep(app: &str) -> Result {
    named(app)?;
    let paths = Paths::default();
    let (tell, told) = channel();
    listen(tell.clone());
    let (_own, number) = number(&paths.run.join("users"))?;
    let sockets = paths.run.join("apps").join(app);
    let command = || vm(&paths, app, &sockets, number);
    keeper::keep(&paths, app, &command, &sockets, (tell, told))
}
/// Passes on that launchd wants the app to end.
fn listen(tell: Sender<Event>) {
    let term = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        // Before there are other threads, so that none of them takes it.
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    thread::spawn(move || {
        let mut which = 0;
        while unsafe { libc::sigwait(&term, &mut which) } == 0 && tell.send(Event::Stop).is_ok() {}
    });
}
/// A number that no other app has while the file is open.
fn number(dir: &Path) -> Result<(File, u32)> {
    for n in 0..1000 {
        let path = dir.join(n.to_string());
        let file = File::create(&path).map_err(failed(&path))?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok((file, USERS + n));
        }
    }
    Err("Too many apps are running.".into())
}
fn folder(path: &Path, mode: u32, user: u32, group: u32) -> Result {
    DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(failed(path))?;
    give(path, mode, user, group)
}
fn give(path: &Path, mode: u32, user: u32, group: u32) -> Result {
    chown(path, Some(user), Some(group))
        // Last, because changing the owner can take bits away.
        .and_then(|_| fs::set_permissions(path, fs::Permissions::from_mode(mode)))
        .map_err(failed(path))
}
/// Lets the group as far as the files of this app's folders that are on this Mac, if it has any.
fn let_in(all: &Path, folders: &[Shared]) -> Result<bool> {
    let mut any = false;
    for folder in folders {
        // `NAME/data/files`
        if let Ok(files) = Path::new(&folder.path).strip_prefix(all) {
            let between = files.ancestors().skip(1);
            for part in between.filter(|part| !part.as_os_str().is_empty()) {
                give(&all.join(part), 0o711, 0, 0)?;
            }
            any = true;
        }
    }
    if any {
        give(all, 0o710, 0, SHARING)?;
    }
    Ok(any)
}
/// The VM's program, ready to start: with folders for its sockets, and with its files open.
fn vm(paths: &Paths, app: &str, sockets: &Path, number: u32) -> Result<Command> {
    let _ = fs::remove_dir_all(sockets);
    let all = paths.run.join("apps");
    fs::create_dir_all(&all).map_err(failed(&all))?;
    // Others can pass through to the two that are theirs. The sockets in a folder get its group,
    // which may connect to them.
    folder(sockets, 0o711, number, number)?;
    folder(&sockets.join("web"), 0o710, number, user(WEB)?.1)?;
    folder(&sockets.join("shared"), 0o710, number, user(PROXY)?.1)?;
    let out = paths.run.join("proxy").join(app);
    if out.is_dir() {
        chown(&out, None, Some(number)).map_err(failed(&out))?;
    }

    let plan = paths.run.join("machines").join(app);
    let text = fs::read(&plan).map_err(failed(&plan))?;
    let mut machine: Machine =
        serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", plan.display()))?;
    let disk = PathBuf::from(&machine.disk);
    let mut files = vec![];
    let mut open = |path: &mut String, write: bool| -> Result {
        let file = File::options().read(true).write(write).open(&*path);
        let file = file.map_err(failed(Path::new(path)))?;
        *path = format!("/dev/fd/{}", file.as_raw_fd());
        files.push(file);
        Ok(())
    };
    for image in &mut machine.images {
        open(image, false)?;
    }
    open(&mut machine.disk, true)?;
    // It has secrets, so it goes by a file that no longer has a name.
    let given = plan.with_extension("given");
    let hidden = || -> io::Result<File> {
        let mut file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&given)?;
        fs::set_permissions(&given, fs::Permissions::from_mode(0o600))?;
        fs::remove_file(&given)?;
        file.write_all(&serde_json::to_vec(&machine)?)?;
        file.rewind()?;
        Ok(file)
    };
    let hidden = hidden().map_err(failed(&given))?;

    let shared = paths.state.join("folders");
    let sharing = let_in(&shared, &machine.folders)?;
    let runner = paths.programs.join("trine-runner");
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .args([
            "-p",
            &sandbox(&runner, sockets, &out, &disk, &shared, &machine.folders)?,
        ])
        .arg(&runner)
        .arg("/dev/stdin")
        .stdin(hidden)
        .env_clear()
        .env("RUNTIME_DIRECTORY", sockets)
        .current_dir("/");
    unsafe {
        command.pre_exec(move || {
            // This process waits for this signal, but the VM's shouldn't.
            let mut none = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            libc::umask(0o007);
            for file in &files {
                if libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            // From here on it isn't root. The first group is the process's own.
            let groups = [number, SHARING];
            let count = if sharing { 2 } else { 1 };
            if libc::setgid(number) != 0
                || libc::setgroups(count, groups.as_ptr()) != 0
                || libc::setuid(number) != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    };
    Ok(command)
}
/// What macOS lets the VM's program do, on top of what its user may. It is asked about real paths,
/// and `/var` is a link.
fn sandbox(
    runner: &Path,
    sockets: &Path,
    out: &Path,
    disk: &Path,
    all: &Path,
    folders: &[Shared],
) -> Result<String> {
    let real = |path: &Path| fs::canonicalize(path).map_err(failed(path));
    let (runner, disk, own) = (real(runner)?, real(disk)?, real(sockets)?);
    // Absent when the app may reach nothing. Then this names what doesn't exist.
    let out = real(out).unwrap_or_else(|_| own.join("none"));
    let (runner, disk) = (runner.display(), disk.display());
    let (own, out) = (own.display(), out.display());
    // Those of other apps are closed to it. A rule that comes later counts more.
    let mut shared = match real(all) {
        Ok(all) => format!("(deny file-read-data (subpath \"{}\"))\n", all.display()),
        Err(_) => String::new(),
    };
    for folder in folders {
        let at = real(Path::new(&folder.path))?;
        let at = at
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let write = if folder.write { " file-write*" } else { "" };
        shared += &format!("(allow file-read*{write} (subpath \"{at}\"))\n");
    }
    Ok(format!(
        r#"(version 1)
(allow default)
(deny network*)
(allow network-bind network-inbound (local unix-socket (subpath "{own}")))
(allow network-outbound (remote unix-socket (subpath "{own}")) (remote unix-socket (subpath "{out}")))
(deny file-write*)
(allow file-write* (subpath "{own}") (literal "{disk}") (subpath "/dev"))
(deny file-read* (subpath "/Users") (subpath "/Volumes") (subpath "/private/etc/trine"))
{shared}(deny process-fork)
(deny process-exec*)
(allow process-exec* (literal "{runner}"))
(deny signal (target others))
"#
    ))
}

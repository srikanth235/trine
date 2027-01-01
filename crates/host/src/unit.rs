//! Keeps an app running: with systemd when it is PID 1, otherwise with a keeper of our own.
use crate::{State, containers, isolation, keep_linux, keeper};
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::{net::UnixStream, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use trine_core::{api::LogLine, host::Result, paths, vm::Shared};

#[cfg(target_os = "linux")]
#[path = "systemd.rs"]
mod systemd;

fn standalone() -> bool {
    !paths::systemd() || !matches!(isolation::choose(), Ok(isolation::Isolation::Kvm))
}

pub fn state(app: &str) -> Result<State> {
    if standalone() {
        let paths = paths::Paths::default();
        let mut state = keeper::state(&paths, app)?;
        if !state.active && containers::pending(&paths, app)? {
            // Machines::stopped must clean up abandoned writers before a copy or restore.
            state.waits = true;
        }
        Ok(state)
    } else {
        systemd::state(app)
    }
}
/// `folders` are the ones that a VM's program opens itself.
pub fn start(app: &str, memory_mib: u32, folders: &[Shared]) -> Result {
    if standalone() {
        keeper_start(app)
    } else {
        systemd::start(app, memory_mib, folders)
    }
}
/// A unit of systemd only sees what it lists, so each folder gets a place there.
pub fn place(folders: &mut BTreeMap<String, Shared>) {
    if !standalone() {
        for (index, folder) in folders.values_mut().enumerate() {
            folder.path = format!("/run/trine/shared/{index}");
        }
    }
}
pub fn stop(app: &str) -> Result {
    if standalone() {
        keeper_stop(app)
    } else {
        systemd::stop(app)
    }
}
pub fn logs(app: &str, lines: u32) -> Result<Vec<LogLine>> {
    if standalone() {
        keeper::logs(&paths::Paths::default(), app, lines)
    } else {
        systemd::logs(app, lines)
    }
}
pub fn forget(app: &str) {
    if standalone() {
        keeper::forget(&paths::Paths::default(), app);
    } else {
        systemd::forget(app);
    }
}

// Reserve the waiter before forking. If the engine is short of threads,
// don't start an app that nobody can reap.
fn spawn_keeper(command: &mut Command) -> Result<thread::JoinHandle<()>> {
    let (send, receive) = mpsc::channel::<Child>();
    let reaper = thread::Builder::new()
        .name("keeper wait".into())
        .spawn(move || {
            if let Ok(mut child) = receive.recv() {
                let _ = child.wait();
            }
        })
        .map_err(|e| format!("The keeper's waiter: {e}"))?;
    let child = command
        .spawn()
        .map_err(|e| format!("The app's keeper: {e}"))?;
    if let Err(mpsc::SendError(mut child)) = send.send(child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err("The keeper's waiter ended.".into());
    }
    Ok(reaper)
}

fn keeper_start(app: &str) -> Result {
    use crate::disks::private;
    let runtime = keep_linux::runtime()?;
    let paths = paths::Paths::default();
    for dir in ["kept", "jobs"] {
        private(&paths.run.join(dir))?;
    }
    private(&paths.state.join("logs"))?;
    stop_keeper(&paths, app)?;
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let mut command = Command::new(program);
    command
        .args(["keep", app])
        .stdin(Stdio::null())
        // The keeper captures runner output per app. Send its own startup
        // diagnostics through the engine's bounded service log.
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .env("TRINE_DATA_DIR", &paths.state)
        .env("TRINE_RUN_DIR", &paths.run)
        .env("TRINE_ISOLATION", runtime.program());
    // SAFETY: setsid is async-signal-safe. A normal engine restart must
    // leave the keeper and app running.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let waiter = spawn_keeper(&mut command)?;
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        let state = keeper::state(&paths, app)?;
        if state.up {
            return Ok(());
        }
        if state.crashed || waiter.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    stop_keeper(&paths, app)?;
    Err(format!(
        "{app} doesn't start. Check the keeper and app logs."
    ))
}

fn keeper_stop(app: &str) -> Result {
    stop_keeper(&paths::Paths::default(), app)
}

fn stop_keeper(paths: &paths::Paths, app: &str) -> Result {
    let stop = paths.run.join("jobs").join(format!("{app}.stop"));
    let until = Instant::now() + Duration::from_secs(120);
    let mut asked = false;
    loop {
        if let Some(_job) = keep_linux::job(paths, app)? {
            if keeper::state(paths, app)?.active {
                return Err(format!(
                    "An older keeper still runs {app}. Stop it before changing this app."
                ));
            }
            containers::cleanup(paths, app)?;
            keeper::clear(paths, app);
            let _ = fs::remove_file(stop);
            return Ok(());
        }
        if !asked {
            match UnixStream::connect(&stop) {
                Ok(_) => asked = true,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) => {}
                Err(e) => return Err(format!("Can't stop the keeper of {app}: {e}")),
            }
        }
        if Instant::now() >= until {
            // A timeout must not authorize copying or erasing a live app.
            return Err(format!(
                "The keeper of {app} is still running. Check its log before retrying."
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_production_waiter_reaps_a_finished_keeper() {
        let waiter = spawn_keeper(&mut Command::new("true")).unwrap();
        waiter.join().unwrap();
    }
    #[test]
    fn stop_waits_for_the_keeper_lock_and_ignores_old_pid_text() {
        let base = std::env::temp_dir().join(format!("trine-stop-{}", std::process::id()));
        let paths = paths::Paths::inside(&base);
        let guard = keep_linux::job(&paths, "notes").unwrap().unwrap();
        assert!(keep_linux::job(&paths, "notes").unwrap().is_none());
        let jobs = paths.run.join("jobs");
        fs::write(jobs.join("notes"), "invalid old pid record").unwrap();
        let listener = std::os::unix::net::UnixListener::bind(jobs.join("notes.stop")).unwrap();
        thread::scope(|scope| {
            let stopped = scope.spawn(|| stop_keeper(&paths, "notes"));
            listener.accept().unwrap();
            assert!(!stopped.is_finished());
            drop(guard);
            stopped.join().unwrap().unwrap();
        });
        assert!(keep_linux::job(&paths, "notes").unwrap().is_some());
        fs::remove_dir_all(base).unwrap();
    }
}

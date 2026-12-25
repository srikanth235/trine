//! Keeps an app running: with systemd when it is PID 1, otherwise with a keeper of our own.
use crate::{State, isolation, keeper};
use trine_core::{api::LogLine, host::Result, paths};

#[cfg(target_os = "linux")]
#[path = "systemd.rs"]
mod systemd;

fn standalone() -> bool {
    !paths::systemd() || !matches!(isolation::choose(), Ok(isolation::Isolation::Kvm))
}

pub fn state(app: &str) -> Result<State> {
    if standalone() {
        keeper::state(&paths::Paths::default(), app)
    } else {
        systemd::state(app)
    }
}
pub fn start(app: &str, memory_mib: u32) -> Result {
    if standalone() {
        keeper_start(app)
    } else {
        systemd::start(app, memory_mib)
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

fn keeper_start(app: &str) -> Result {
    use crate::disks::{failed, private};
    use std::{
        fs,
        os::unix::process::CommandExt,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    let paths = paths::Paths::default();
    for dir in ["kept", "jobs"] {
        private(&paths.run.join(dir))?;
    }
    private(&paths.state.join("logs"))?;
    keeper_stop(app)?;
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let log = paths.state.join("logs").join("apps.log");
    let out = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(failed(&log))?;
    let err = out.try_clone().map_err(failed(&log))?;
    let mut command = Command::new(program);
    command
        .args(["keep", app])
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .env("TRINE_DATA_DIR", &paths.state)
        .env("TRINE_RUN_DIR", &paths.run);
    // A new session, so that an engine that ends leaves the app running.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = command
        .spawn()
        .map_err(|e| format!("The app's keeper: {e}"))?;
    // The engine stays the parent after setsid. Reap the keeper when it ends, or it stays a zombie.
    thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        let state = keeper::state(&paths, app)?;
        if state.up || state.crashed {
            return if state.up {
                Ok(())
            } else {
                Err(format!(
                    "{app} doesn't start. {} may say why.",
                    paths.state.join("logs").join(app).display()
                ))
            };
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = keeper_stop(app);
    Err(format!("{app} doesn't start."))
}
fn keeper_stop(app: &str) -> Result {
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };
    let paths = paths::Paths::default();
    let pid_file = paths.run.join("jobs").join(app);
    if let Ok(text) = fs::read_to_string(&pid_file)
        && let Ok(pid) = text.trim().parse::<i32>()
    {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    let until = Instant::now() + Duration::from_secs(120);
    while Instant::now() < until {
        if !keeper::state(&paths, app)?.active {
            keeper::clear(&paths, app);
            let _ = fs::remove_file(&pid_file);
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
    }
    if let Ok(text) = fs::read_to_string(&pid_file)
        && let Ok(pid) = text.trim().parse::<i32>()
    {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    keeper::clear(&paths, app);
    let _ = fs::remove_file(pid_file);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        process::Command,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn a_finished_child_is_reaped() {
        let mut child = Command::new("true").spawn().unwrap();
        let pid = child.id();
        thread::spawn(move || {
            let _ = child.wait();
        });
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if !fs::exists(format!("/proc/{pid}")).unwrap_or(false) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("process {pid} stayed as a zombie");
    }
}

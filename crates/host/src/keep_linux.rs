//! 'trine keep APP' runs alongside the engine. An exclusive job lock
//! protects the stop socket across engine restarts, with no reusable PID.
use crate::{
    container_net,
    disks::{failed, private},
    isolation,
    keeper::{self, Event},
    named,
};
use std::{
    fs::{self, File},
    io,
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::Command,
    sync::mpsc::channel,
    thread,
};
use trine_core::{host::Result, paths::Paths};

// A standalone keeper cannot provide the runner user, device access and
// socket groups of the packaged KVM service.
pub(crate) fn runtime() -> Result<isolation::Runtime> {
    container_runtime(isolation::choose()?)
}
fn container_runtime(mode: isolation::Isolation) -> Result<isolation::Runtime> {
    match mode {
        isolation::Isolation::Container(runtime) => Ok(runtime),
        isolation::Isolation::Kvm => Err(
            "KVM on Linux requires Trine's packaged systemd service. For a standalone server, install Podman or Docker and select TRINE_ISOLATION=podman or TRINE_ISOLATION=docker.".into(),
        ),
    }
}

pub(crate) fn job(paths: &Paths, app: &str) -> Result<Option<File>> {
    named(app)?;
    let jobs = paths.run.join("jobs");
    private(&jobs)?;
    let path = jobs.join(format!("{app}.lock"));
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(failed(&path))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(format!("Can't lock the keeper of {app}: {e}")),
    }
}

pub fn keep(app: &str) -> Result {
    runtime()?;
    let paths = Paths::default();
    let _job = job(&paths, app)?.ok_or_else(|| format!("Another keeper already owns {app}."))?;
    // The lock file is retained. Removing it would allow two keepers to
    // hold locks on different files with the same name.
    let stop = paths.run.join("jobs").join(format!("{app}.stop"));
    let listener = container_net::bind_private(&stop)?;
    let (tell, told) = channel();
    listen(tell.clone())?;
    let request = tell.clone();
    thread::Builder::new()
        .spawn(move || {
            if listener.accept().is_ok() {
                let _ = request.send(Event::Stop);
            }
        })
        .map_err(|e| format!("The keeper's stop listener: {e}"))?;
    let sockets = paths.run.join("apps").join(app);
    let command = || start_command(&paths, app);
    let kept = keeper::keep(&paths, app, &command, &sockets, (tell, told));
    let _ = fs::remove_file(stop);
    kept
}
fn start_command(paths: &Paths, app: &str) -> Result<Command> {
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let mut command = Command::new(program);
    command
        .args(["container", app])
        .env("TRINE_DATA_DIR", &paths.state)
        .env("TRINE_RUN_DIR", &paths.run);
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: only async-signal-safe operations in the post-fork child.
    // A runner belongs to its keeper, even when the engine is restarted.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0
                || libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0
            {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            let mut empty = std::mem::zeroed();
            libc::sigemptyset(&mut empty);
            if libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(command)
}

fn listen(tell: std::sync::mpsc::Sender<Event>) -> Result {
    // SAFETY: called on the keeper's main thread before starting workers.
    let term = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        let code = libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        if code != 0 {
            return Err(format!(
                "The keeper's signals: {}",
                io::Error::from_raw_os_error(code)
            ));
        }
        set
    };
    thread::Builder::new()
        .spawn(move || {
            let mut which = 0;
            // SAFETY: only signals in the initialized set are awaited.
            while unsafe { libc::sigwait(&term, &mut which) } == 0 && tell.send(Event::Stop).is_ok()
            {
            }
        })
        .map_err(|e| format!("The keeper's signals: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use isolation::{Isolation, Runtime};

    #[test]
    fn standalone_never_starts_a_kvm_runner_as_root() {
        let error = container_runtime(Isolation::Kvm).unwrap_err();
        assert!(error.contains("systemd") && error.contains("TRINE_ISOLATION"));
        for runtime in [Runtime::Podman, Runtime::Docker] {
            assert_eq!(
                container_runtime(Isolation::Container(runtime)),
                Ok(runtime)
            );
        }
    }
}

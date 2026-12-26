//! Starts the agent with systemd or a standalone, unprivileged supervisor.
use super::{Outside, person, trine};
use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command},
    sync::Mutex,
};
use trine_core::{paths::Paths, wake::Job};

use trine_host::logging::{Capture, Log};

static RUNNING: Mutex<Option<(Child, Capture)>> = Mutex::new(None);

fn opened_token(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::other("Expected a private owned file."));
    }
    Ok(file)
}

fn start_here(user: &str, job: &str, token: &Path) -> Result<(), String> {
    let (uid, gid, home) = person(user)?;
    let paths = Paths::default();
    // Only this one credential crosses the UID boundary. The agent never
    // gets access to the engine's state folder or its inherited environment.
    let token = opened_token(token).map_err(|e| format!("The wake token: {e}"))?;
    let mut command = Command::new(trine()?);
    command
        .args(["woken", job, "--parent", &std::process::id().to_string()])
        .env_clear()
        .env("HOME", home)
        .env("USER", user)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("TRINE_SOCKET", paths.engine())
        .current_dir("/")
        .gid(gid)
        .uid(uid)
        .stdin(token);
    // SAFETY: only async-signal-safe operations between fork and exec. Rust
    // clears supplementary groups as part of dropping UID.
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o077);
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((child, _)) = &mut *running
        && child.try_wait().map_err(|e| e.to_string())?.is_none()
    {
        return Err("The woken agent is still running.".into());
    }
    *running = None;
    let log =
        Log::open(&paths.logs().join("wake.log")).map_err(|e| format!("The wake log: {e}"))?;
    *running = Some(log.spawn(command).map_err(|e| e.to_string())?);
    Ok(())
}

const UNIT: &str = "trine-wake.service";

/// A transient unit of its own, so that there is only ever one, it has limits, its output is in the
/// journal, and it outlives a restart of the engine. Nothing of it is left when `trine woken` ends.
pub(crate) struct System;
impl Outside for System {
    fn start(&self, user: &str, job: &Job, token: &Path) -> Result<(), String> {
        let job = serde_json::to_string(job).map_err(|e| e.to_string())?;
        if !trine_core::paths::systemd() {
            return start_here(user, &job, token);
        }
        let (_, _, home) = person(user)?;
        let out = Command::new("systemd-run")
            .args(["--unit", UNIT, "--uid", user, "--collect", "--quiet"])
            .arg("--description=The agent that Trine woke")
            .args([
                "--property=Type=exec",
                "--property=MemoryMax=2G",
                "--property=CPUQuota=200%",
                "--property=TasksMax=512",
                // No `sudo`, whatever the user may otherwise do.
                "--property=NoNewPrivileges=yes",
                "--property=PrivateTmp=yes",
                "--property=ProtectSystem=full",
            ])
            .arg(format!(
                "--property=LoadCredential=trine-token:{}",
                token.display()
            ))
            .arg(format!("--setenv=HOME={}", home.display()))
            .arg("--")
            .arg(trine()?)
            .args(["woken", &job])
            .output()
            .map_err(|e| format!("`systemd-run`: {e}"))?;
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr);
            return Err(format!("`systemd-run` refused: {}", why.trim()));
        }
        Ok(())
    }
    fn running(&self) -> bool {
        if !trine_core::paths::systemd() {
            let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((child, _)) = &mut *running {
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    return true;
                }
                *running = None;
            }
            return false;
        }
        Command::new("systemctl")
            .args(["is-active", UNIT])
            .output()
            .is_ok_and(|out| {
                let state = String::from_utf8_lossy(&out.stdout);
                matches!(state.trim(), "active" | "activating" | "deactivating")
            })
    }
}

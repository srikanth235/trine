//! Starts the agent with systemd.
use super::{Outside, person, trine};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    sync::Mutex,
};
use trine_core::wake::Job;

static RUNNING: Mutex<Option<Child>> = Mutex::new(None);

fn start_here(user: &str, job: &str, token: &Path) -> Result<(), String> {
    let (uid, home) = person(user)?;
    let token = fs::canonicalize(token).map_err(|e| format!("The token: {e}"))?;
    let mut command = Command::new(trine()?);
    command
        .args(["woken", job])
        .env("HOME", home)
        .env("TRINE_TOKEN_FILE", token)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    {
        use std::os::unix::process::CommandExt;
        command.uid(uid);
    }
    let child = command.spawn().map_err(|e| e.to_string())?;
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    Ok(())
}

const UNIT: &str = "trine-wake.service";

/// A transient unit of its own, so that there is only ever one, it has limits, its output is in the
/// journal, and it outlives a restart of the engine. Nothing of it is left when `trine woken` ends.
pub(crate) struct System;
impl Outside for System {
    fn start(&self, user: &str, job: &Job, token: &Path) -> Result<(), String> {
        let (_, home) = person(user)?;
        let job = serde_json::to_string(job).map_err(|e| e.to_string())?;
        if !trine_core::paths::systemd() {
            return start_here(user, &job, token);
        }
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
            return RUNNING.lock().ok().is_some_and(|mut child| {
                child
                    .as_mut()
                    .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
            });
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

//! Starts the agent with systemd.
use super::{Outside, person, trine};
use std::{path::Path, process::Command};
use trine_core::wake::Job;

const UNIT: &str = "trine-wake.service";

/// A transient unit of its own, so that there is only ever one, it has limits, its output is in the
/// journal, and it outlives a restart of the engine. Nothing of it is left when `trine woken` ends.
pub(crate) struct System;
impl Outside for System {
    fn start(&self, user: &str, job: &Job, token: &Path) -> Result<(), String> {
        let (_, home) = person(user)?;
        let job = serde_json::to_string(job).map_err(|e| e.to_string())?;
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
        Command::new("systemctl")
            .args(["is-active", UNIT])
            .output()
            .is_ok_and(|out| {
                let state = String::from_utf8_lossy(&out.stdout);
                matches!(state.trim(), "active" | "activating" | "deactivating")
            })
    }
}

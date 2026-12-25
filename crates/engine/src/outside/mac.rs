//! Starts the agent with launchd. It has not run on a real Mac yet.
use super::{Outside, person, trine};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, chown},
    path::Path,
};
use trine_core::{launchd, paths::Paths, wake::Job};

const LABEL: &str = "trine.wake";
const LOG: &str = "/var/log/trine/wake.log";

/// A job of its own, so that there is only ever one, and it outlives a restart of the engine.
/// Nothing of it is left when `trine woken` ends.
pub(crate) struct System;
impl Outside for System {
    fn start(&self, user: &str, job: &Job, token: &Path) -> Result<(), String> {
        let (number, _, home) = person(user)?;
        let job = serde_json::to_string(job).map_err(|e| e.to_string())?;
        let jobs = Paths::default().run.join("jobs");
        let given = Paths::default().run.join("wake-token");
        let hand_over = || {
            let mut folder = fs::DirBuilder::new();
            folder.recursive(true).mode(0o700).create(&jobs)?;
            let _ = fs::remove_file(&given);
            fs::copy(token, &given)?; // With its permissions, so nobody else reads it.
            chown(&given, Some(number), None)
        };
        hand_over().map_err(|e| format!("{}: {e}", given.display()))?;
        for domain in domains(number) {
            let _ = launchd::stop(&domain, LABEL);
        }
        // As part of what runs while they are signed in, where the agent can read its own sign-in
        // from their keychain. Without anyone signed in there is only the other place.
        let [theirs, everyone] = domains(number);
        let signed_in = launchd::exists(&theirs);
        let (domain, user) = match signed_in {
            true => (theirs, None),
            false => (everyone, Some(user)),
        };
        // They write to it themselves.
        fs::File::create(LOG)
            .and_then(|_| chown(LOG, Some(number), None))
            .map_err(|e| format!("{LOG}: {e}"))?;
        launchd::Job {
            label: LABEL,
            run: &[&trine()?.to_string_lossy(), "woken", &job],
            user,
            env: &[
                ("HOME", &home.to_string_lossy()),
                ("TRINE_TOKEN_FILE", &given.to_string_lossy()),
            ],
            log: LOG,
            patience: 10,
        }
        .start(&domain, &jobs)
    }
    fn running(&self) -> bool {
        let owner = fs::metadata(LOG).map(|log| std::os::unix::fs::MetadataExt::uid(&log));
        owner.is_ok_and(|number| domains(number).iter().any(|d| launchd::runs(d, LABEL)))
    }
}
fn domains(user: u32) -> [String; 2] {
    [format!("gui/{user}"), "system".into()]
}

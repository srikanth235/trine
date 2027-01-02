//! Administrative changes operate only on the installation's own image
//! filesystem or the vault chosen by its owner. No paths, URLs or secrets
//! are supplied by an agent.
use crate::{
    auth,
    engine::{Engine, fail, lock},
    policy::{self, Plan, Target},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use trine_core::{
    api::{Action, Actor, Code, Envelope, Failure, Request, State},
    config::Backup,
    host::Repository,
};
use trine_host::{backup, storage, vault};

pub(crate) type Reading = Result<Arc<vault::Quota>, String>;
#[derive(Default)]
struct Probe {
    result: OnceLock<(Instant, Reading)>,
    // Keep a known outage or full vault visible until a new check resolves it.
    previous_problem: Option<Reading>,
}

impl Probe {
    fn latest(&self) -> Option<Reading> {
        self.result
            .get()
            .map(|(_, r)| r.clone())
            .or_else(|| self.previous_problem.clone())
    }
}

// At most one live probe per vault. Explicit requests can join that probe.
// Status and the watchdog always return immediately, even during an outage.
#[derive(Default)]
pub(crate) struct VaultCache {
    current: Mutex<Option<Arc<Probe>>>,
}
const TTL: Duration = Duration::from_secs(20);

impl VaultCache {
    fn probe(&self, background: bool) -> (Arc<Probe>, bool) {
        let mut current = lock(&self.current);
        if let Some(cell) = current.as_ref()
            && cell
                .result
                .get()
                .is_none_or(|(at, _)| background && at.elapsed() < TTL)
        {
            return (cell.clone(), false);
        }
        let previous_problem = current
            .as_ref()
            .and_then(|p| p.latest())
            .filter(|r| !r.as_ref().is_ok_and(|q| q.allowance(true).is_ok()));
        let cell = Arc::new(Probe {
            previous_problem,
            ..Default::default()
        });
        *current = Some(cell.clone());
        (cell, true)
    }

    fn invalidate(&self) {
        *lock(&self.current) = None;
    }
}

fn fetch(repo: Result<Repository, String>) -> (Instant, Reading) {
    let reading = repo.and_then(|r| vault::inspect(&r)).map(Arc::new);
    (Instant::now(), reading)
}

impl Engine {
    fn inspect_vault(&self) -> Reading {
        let (cell, _) = self.vault_status.probe(false);
        cell.result
            .get_or_init(|| fetch(self.quota_vault()))
            .1
            .clone()
    }

    fn background_vault(&self) -> Option<Reading> {
        let (cell, start) = self.vault_status.probe(true);
        if start {
            let probe = cell.clone();
            let repo = self.quota_vault();
            if std::thread::Builder::new()
                .name("vault status".into())
                .spawn(move || {
                    probe.result.get_or_init(|| fetch(repo));
                })
                .is_err()
            {
                let _ = cell
                    .result
                    .set((Instant::now(), Err("Couldn't start a vault check.".into())));
            }
        }
        cell.latest()
    }

    /// A snapshot for this request only. The engine checks authorization and
    /// expected size again under its locks. The vault does the conditional write.
    pub(crate) fn probe_for(&self, envelope: &Envelope, from: u32) -> Option<Reading> {
        if self.simulated || !self.config().backup.as_ref().is_some_and(|b| b.vault) {
            return None;
        }
        let actor = || {
            auth::who(
                &self.store,
                &envelope.token,
                envelope.agent.as_deref(),
                from,
            )
            .ok()
            .flatten()
        };
        let is_vault =
            |action: &Action| matches!(action, Action::StorageQuota {store,..} if store=="vault");
        match &envelope.request {
            Request::Preview { action }
            | Request::Propose { action, .. }
            | Request::Submit { action, .. }
                if is_vault(action) =>
            {
                let by = actor()?;
                self.authorize(&by, Some(action)).ok()?;
                // A retry must still return its receipt when the vault is down.
                if let Request::Submit {
                    request_id: Some(key),
                    reason,
                    expected_revision,
                    ..
                } = &envelope.request
                {
                    let (key, _) = Self::receipt(&by, key, action, reason, *expected_revision);
                    if self.store.receipt(&key).ok()?.is_some() {
                        return None;
                    }
                }
            }
            Request::Approve { id, .. } => {
                if !actor()?.is_owner() {
                    return None;
                }
                let change = self.store.shown_change(*id).ok()??;
                if change.state != State::Waiting || !is_vault(&change.action) {
                    return None;
                }
                self.authorize(&change.by, Some(&change.action)).ok()?;
            }
            _ => return None,
        }
        Some(self.inspect_vault())
    }

    fn quota_vault(&self) -> Result<Repository, String> {
        let config = self.config();
        let target = config.backup.as_ref().filter(|b|b.vault)
            .ok_or("The owner has not configured a managed backup vault. Provider quotas must be set at the destination.")?;
        self.repository_of(target, String::new())
            .map_err(|_| "Check the vault configuration and private credentials.".into())
    }

    // Dashboard polling and the watchdog share a short-lived report. Explicit
    // readiness checks and all changes fetch fresh evidence from the vault.
    pub(crate) fn backup_space(&self, target: &Backup, refresh: bool) -> Value {
        let mut space = match self.where_it_is(&target.to) {
            Ok(to) => backup::space(&to, &self.paths.state),
            Err(why) => json!({"kind":"local","ready":false,"reason":why}),
        };
        if !target.vault {
            return space;
        }
        let reading = if refresh {
            Some(self.inspect_vault())
        } else {
            self.background_vault()
        };
        let report = match reading {
            Some(Ok(q)) => q.report(),
            Some(Err(_)) => json!({"kind":"vault","ready":false,"enforced":null,
                "reason":"Could not verify the backup vault quota. Check the endpoint and its private credentials before retrying."}),
            None => json!({"kind":"vault","ready":null,"enforced":null,
                "reason":"Checking the backup vault. Read readiness for the result."}),
        };
        let host_blocked = space["ready"] == false;
        for (name, value) in report.as_object().expect("quota report").iter() {
            if host_blocked && matches!(name.as_str(), "reason" | "ready") {
                continue;
            }
            space[name] = value.clone();
        }
        space
    }

    pub(crate) fn plan_quota(
        &self,
        action: &Action,
        by: &Actor,
        reading: Option<Reading>,
    ) -> Result<Plan, Failure> {
        let Action::StorageQuota {
            store,
            expected_mib,
            limit_mib,
        } = action
        else {
            unreachable!()
        };
        if self.simulated {
            return fail(
                Code::Invalid,
                "Inspect quotas on the real server. The simulation cannot enforce them.",
            );
        }
        let problem = |message: String| Failure {
            code: Code::Invalid,
            message,
        };
        let next = *limit_mib;
        let current = *expected_mib;
        let effect = match store.as_str() {
            "images" => {
                let quota = storage::image_quota(&self.paths.state);
                if quota["enforced"] != true || quota["limit_mib"].as_u64() != Some(current) {
                    return fail(
                        Code::Invalid,
                        "Check readiness for an active image filesystem and its current limit.",
                    );
                }
                if next <= current || next > 1048576 || !next.is_multiple_of(128) {
                    return fail(
                        Code::Invalid,
                        "The image store only grows, in steps of 128 MiB up to 1048576 MiB.",
                    );
                }
                if next - current
                    > storage::budget(&self.paths.state)
                        .map_err(problem)?
                        .available_mib
                {
                    return fail(
                        Code::Invalid,
                        "Insufficient host space after committed growth and reserves.",
                    );
                }
                #[cfg(target_os = "linux")]
                storage::may_grow_images(&self.paths).map_err(problem)?;
                format!(
                    "Grow the image filesystem from {current} to {next} MiB. This reserves another {} MiB on this host and cannot be undone.",
                    next - current
                )
            }
            "vault" => {
                reading
                    .ok_or_else(|| {
                        problem(
                            "Read readiness and verify that the owner configured a backup vault."
                                .into(),
                        )
                    })?
                    .and_then(|q| q.validate(current, next))
                    .map_err(problem)?;
                format!(
                    "Set the backup vault limit from {current} to {next} MiB. Existing snapshots stay in place. A smaller limit can stop future backups."
                )
            }
            _ => {
                return fail(
                    Code::Invalid,
                    "Choose images or vault and read the current limit in readiness.",
                );
            }
        };
        Ok(policy::plain(
            action,
            Target::Nothing,
            by,
            &effect,
            &["Only the owner can approve a change to shared storage capacity."],
        ))
    }

    pub(crate) fn resize_quota(&self, store: &str, current: u64, next: u64) -> Result<(), String> {
        match store {
            #[cfg(target_os = "linux")]
            "images" => storage::grow_images(&self.paths, current, next),
            "vault" => {
                let result = vault::resize(&self.quota_vault()?, current, next);
                self.vault_status.invalidate();
                result
            }
            _ => Err("This host cannot change that storage quota.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_checks_share_a_probe_and_only_status_reuses_its_result() {
        let cache = VaultCache::default();
        let (first, start) = cache.probe(true);
        assert!(start);
        let (joined, start) = cache.probe(false);
        assert!(!start && Arc::ptr_eq(&first, &joined));
        first
            .result
            .get_or_init(|| (Instant::now(), Err("offline".into())));
        assert!(Arc::ptr_eq(&cache.probe(true).0, &first));
        let (fresh, start) = cache.probe(false);
        assert!(start && !Arc::ptr_eq(&first, &fresh));
        assert!(matches!(fresh.latest(), Some(Err(_))));
        fresh
            .result
            .get_or_init(|| (Instant::now() - TTL, Err("offline".into())));
        let (refresh, start) = cache.probe(true);
        assert!(start && matches!(refresh.latest(), Some(Err(_))));
        cache.invalidate();
        refresh
            .result
            .get_or_init(|| (Instant::now(), Err("late".into())));
        let (next, start) = cache.probe(true);
        assert!(start && next.latest().is_none());
    }
}

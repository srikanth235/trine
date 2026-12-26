//! Administrative changes operate only on the installation's own image
//! filesystem or the vault chosen by its owner. No paths, URLs or secrets
//! are supplied by an agent.
use crate::{
    engine::{Engine, fail, lock},
    policy::{self, Plan, Target},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use trine_core::{
    api::{Action, Actor, Code, Failure},
    config::Backup,
    host::Repository,
};
use trine_host::{backup, storage, vault};

impl Engine {
    fn quota_vault(&self) -> Result<Repository, String> {
        let target = self.config.backup.as_ref().filter(|b|b.vault)
            .ok_or("The owner has not configured a managed backup vault. Provider quotas must be set at the destination.")?;
        self.repository_at(&target.to, String::new())
            .map_err(|_| "Check the vault configuration and private credentials.".into())
    }

    // Dashboard polling and the watchdog share a short-lived report. Explicit
    // readiness checks and all changes fetch fresh evidence from the vault.
    pub(crate) fn backup_space(&self, target: &Backup, refresh: bool) -> Value {
        let mut space = backup::space(&target.to, &self.paths.state);
        if !target.vault {
            return space;
        }
        let mut cache = lock(&self.vault_status);
        let report = if !refresh
            && let Some((at, report)) = &*cache
            && at.elapsed() < Duration::from_secs(20)
        {
            report.clone()
        } else {
            let quota = self.quota_vault().and_then(|repo| vault::inspect(&repo));
            let report = match quota {
                Ok(q) => q.report(),
                Err(_) => json!({"kind":"vault","ready":false,"enforced":null,
               "reason":"Could not verify the backup vault quota. Check the endpoint and its private credentials before retrying."}),
            };
            *cache = Some((Instant::now(), report.clone()));
            report
        };
        drop(cache);
        let host_blocked = space["ready"] == false;
        for (name, value) in report.as_object().expect("quota report").iter() {
            if host_blocked && matches!(name.as_str(), "reason" | "ready") {
                continue;
            }
            space[name] = value.clone();
        }
        space
    }

    pub(crate) fn plan_quota(&self, action: &Action, by: &Actor) -> Result<Plan, Failure> {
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
                format!(
                    "Grow the image filesystem from {current} to {next} MiB. This reserves another {} MiB on this host and cannot be undone.",
                    next - current
                )
            }
            "vault" => {
                let repo = self.quota_vault().map_err(problem)?;
                vault::inspect(&repo)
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
            "images" => storage::grow_images(&self.paths.state, current, next),
            "vault" => {
                let result = vault::resize(&self.quota_vault()?, current, next);
                *lock(&self.vault_status) = None;
                result
            }
            _ => Err("This host cannot change that storage quota.".into()),
        }
    }
}

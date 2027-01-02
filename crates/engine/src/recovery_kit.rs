//! Replacement recovery is deliberately separate from restoring a single
//! live app. Only the engine retains the original manifest while staged.
use crate::{
    engine::{Engine, fail, internal},
    now,
    policy::{self, Plan, World},
    record::{App, Link},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use trine_core::{
    api::{Action, Actor, Code, Failure},
    manifest::Manifest,
};

type Result<T> = std::result::Result<T, Failure>;
impl Engine {
    fn staged(&self, born: u64) -> Result<Option<String>> {
        self.store
            .get(&format!("isolated:{born}"))
            .map_err(internal)
    }
    fn private_route(&self) -> bool {
        let config = self.config();
        config.listen.ip().is_loopback() && config.address.is_none()
    }
    pub(crate) fn recovery_closed(&self, born: u64) -> Result<bool> {
        Ok(!self.private_route() && self.staged(born)?.is_some())
    }
    pub(crate) fn check_recovery(&self, action: &Action) -> Result<()> {
        if matches!(action, Action::RestoreIsolated { .. }) && !self.private_route() {
            return fail(
                Code::Invalid,
                "Use a clean replacement that only the server itself opens: `address` localhost, and `listen` on 127.0.0.1. Keep web proxies disconnected.",
            );
        }
        if matches!(
            action,
            Action::Backup
                | Action::RestoreBox { .. }
                | Action::Address { .. }
                | Action::BackupTo { .. }
        ) {
            for app in self.store.apps().map_err(internal)?.values() {
                if self.staged(app.born)?.is_none() {
                    continue;
                }
                return fail(
                    Code::Conflict,
                    "An isolated recovery is pending. Verify restored data and reconnect each app before normal backups, a new address or a normal whole-box restore.",
                );
            }
        }
        Ok(())
    }
    pub(crate) fn check_staging(&self, plan: &Plan) -> Result<()> {
        if !plan.app.is_empty()
            && let Some(current) = self.store.app(&plan.app).map_err(internal)?
            && self.staged(current.born)?.is_some()
            && (plan.undoes.is_some()
                || !matches!(
                    plan.action,
                    Action::Reconnect { .. }
                        | Action::Start { .. }
                        | Action::Stop { .. }
                        | Action::Restart { .. }
                        | Action::ConfirmCheck { .. }
                        | Action::Quarantine { .. }
                        | Action::Firewall { .. }
                        | Action::WebAccess { .. }
                        | Action::ShowSecret { .. }
                        | Action::Objective { .. }
                        | Action::RecoveryTarget { .. }
                        | Action::WebPolicy { .. }
                ))
        {
            return fail(
                Code::Conflict,
                "This app is isolated. Check recovery_kit and privately verify restored data before reconnecting or modifying the deployment.",
            );
        }
        Ok(())
    }
    pub(crate) fn stage_recovery(
        &self,
        name: &str,
        app: &mut App,
    ) -> std::result::Result<(), String> {
        let original =
            serde_json::to_string(&(&app.file, &app.links)).map_err(|e| e.to_string())?;
        app.manifest.network = Default::default();
        app.links.clear();
        app.file = app.manifest.to_toml();
        app.manifest.check().map_err(|e| e.to_string())?;
        let mut db = self.store.db();
        let tx = db.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "insert or replace into setting values (?1,?2)",
            [format!("isolated:{}", app.born), original],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "insert or replace into app values (?1,?2)",
            [
                name,
                &serde_json::to_string(app).map_err(|e| e.to_string())?,
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    fn restored_check(&self, app: &App) -> Result<bool> {
        Ok(self
            .store
            .checks(&app.manifest.name, app.last)
            .map_err(internal)?
            .iter()
            .any(|c| matches!(&c.action,Action::ConfirmCheck{check,..} if check=="restored_data")))
    }

    pub(crate) fn plan_reconnect(
        &self,
        world: &World,
        app: &str,
        revision: u64,
        by: &Actor,
        given: &BTreeMap<String, String>,
    ) -> Result<Plan> {
        let current = self.present(app)?;
        let Some(saved) = self.staged(current.born)? else {
            return fail(Code::Invalid, "This app is not in an isolated recovery.");
        };
        if current.last != revision || !self.restored_check(&current)? {
            return fail(
                Code::Conflict,
                "Use the current revision. Have the owner open the recovered data and approve confirm_check with restored_data first.",
            );
        }
        let (file, links): (String, BTreeMap<String, Link>) = serde_json::from_str(&saved)
            .map_err(|_| {
                internal("Cannot read the saved network. The app stays isolated.".into())
            })?;
        let manifest = Manifest::parse(&file).map_err(internal)?;
        if manifest.name != app || !current.wanted || current.removed {
            return fail(
                Code::Conflict,
                "Start the isolated app and confirm the restored data before reconnecting.",
            );
        }
        let mut plan = policy::plan(world, &Action::Apply { file }, by, given)?;
        // An unchanged manifest normally means "refresh this tag". Reconnecting
        // must use the exact images whose data the owner just checked.
        if let policy::Target::App(target) = &mut plan.target {
            // Applying an ordinary file resolves names against today's
            // providers. A replacement must never silently redirect a link.
            if target
                .links
                .iter()
                .any(|(name, link)| links.get(name) != Some(link))
            {
                return fail(
                    Code::Conflict,
                    "A service now points to a different installation. Verify the original providers before reconnecting.",
                );
            }
            if target.links != links {
                plan.preview.effects.push("Some original links are unavailable. Once their original providers return, restart this app to use them.".into());
            }
            target.links = links;
            target.images.clone_from(&current.images);
            if current.manifest == target.manifest {
                plan.preview.effects.clear();
                plan.preview
                    .effects
                    .push("Keep the verified images and current network unchanged.".into());
            }
        }
        plan.action = Action::Reconnect {
            app: app.to_owned(),
            revision,
        };
        plan.preview.effects.push(format!("Release isolated recovery for {app} revision {revision} and restore the saved network {}. Disconnect the old server and check for duplicate external jobs first.",json!(manifest.network)));
        plan.preview.effects.push("After the final reconnection, the next automatic backup can briefly pause each app. It will wait at least five minutes.".into());
        plan.preview.undoable = false;
        if matches!(by, Actor::Agent { .. }) {
            plan.preview.needs_approval.push(
                "The owner must approve reconnection after checking the recovered data.".into(),
            );
        }
        Ok(plan)
    }

    pub(crate) fn recovery_kit(&self) -> Result<Value> {
        let mut inventory = serde_json::Map::new();
        for (name, app) in self.store.apps().map_err(internal)? {
            if app.removed {
                continue;
            }
            let copies = self.in_backup(&app)?;
            let last = self
                .store
                .last_good_drill(&name, &copies)
                .map_err(internal)?;
            let staged = self.staged(app.born)?.is_some();
            let confirmed = self.restored_check(&app)?;
            let next = if staged && !confirmed {
                "Have the owner verify a known record privately before confirm_check with restored_data and this revision."
            } else if staged {
                "Ensure the old server is offline. Preview reconnect for this revision, providers first, and wait for private approval."
            } else if copies.is_empty() {
                "Create a repository backup."
            } else if last.is_none() {
                "Only when requested, preview restore_drill with this app and an exact repository copy ID."
            } else {
                "Test the replacement procedure on a separate host."
            };
            inventory.insert(
                name,
                self.with_storage(&app, json!({
                    "revision": app.last, "born": app.born, "version": app.version(),
                    "latest_repository_copy": copies.first().map(|c|c.at),
                    "latest_repository_copy_id": copies.first().map(|c|&c.id),
                    "latest_copy_requested_disk_mib": copies.first().map(|c|c.app.manifest.disk.mib),
                    "last_successful_drill": last,
                    "isolated": staged, "restored_data_confirmed": confirmed, "next": next
                })),
            );
        }
        Ok(json!({
            "apps": inventory, "as_of": now(), "simulated": self.simulated,
            "backup_configured": self.config().backup.is_some(),
            "password_retention_confirmed": self.backup_state().map_err(internal)?.is_some_and(|b|b.password_saved),
            "restore_formats": (!self.simulated).then_some(crate::reports::RESTORE_FORMATS),
            "portable_recovery": {
                "preflight": "Check readiness at the destination. Verify architecture, storage tools and space for temporary copies. Discuss shared host kernel access with the owner before moving a VM workload to containers.",
                "fetch": "On real hosts Trine converts repository copies when needed. Preserve the original if conversion fails. Never discard unrecognized data.",
                "check": "Inspect recovery for the exact copy. Only on request, preview restore_drill to test a scratch read without booting the app.",
                "replace": "For a clean replacement preview restore_isolated. Keep it private. The owner supplies repository credentials outside chat.",
                "reconnect": "After private record verification, obtain confirm_check for restored_data and reconnect approval for each current revision. Disconnect the old host first."
            },
            "scope": if self.simulated {
                "Simulated inventory. Real disk limits, format conversion and recovery on the replacement remain unverified."
            } else {
                "A drill checks one retained copy on its test host. Rebuild credentials, gateway policies, grants and confirmations separately. Keep an offline kit."
            }
        }))
    }
    pub(crate) fn private_kit(&self) -> Result<String> {
        let info = self.recovery_kit()?;
        let config = self.config();
        let location = config
            .backup
            .as_ref()
            .map(|b| {
                format!(
                    "{}, for restore_box and restore_isolated {}",
                    b.called, b.to
                )
            })
            .unwrap_or_else(|| {
                "No backup destination configured. Set one up before relying on recovery.".into()
            });
        let mut text = format!(
            "Trine {} recovery kit, Unix time {}\nBackup destination {}\n\
             Keep this document offline. Store the backup password, storage login, emergency key \
             and authenticator recovery material separately. Test that they work.\n\n",
            env!("CARGO_PKG_VERSION"),
            now(),
            location
        );
        let evidence = |at: &Value| {
            at.as_i64()
                .map_or_else(|| "unverified".into(), |t| t.to_string())
        };
        if self.simulated {
            text.push_str("Simulation only. Verify storage and recovery on a real host.\n\n");
        }
        text.push_str("App inventory (times in Unix seconds, sizes in MiB)\n");
        for (name, app) in info["apps"].as_object().into_iter().flatten() {
            text.push_str(&format!(
                "{name} version {}, revision {}, disk quota {}, observed usage {}, last repository copy {}, last successful storage drill {}.\n",
                app["version"].as_str().unwrap_or("unknown"),
                app["revision"],
                app["requested_disk_mib"],
                evidence(&app["disk"]["used_mib"]),
                evidence(&app["latest_repository_copy"]),
                evidence(&app["last_successful_drill"])
            ));
        }
        text.push_str(
            "\n1. Disconnect the old server. Install Trine from the official release on a clean \
             compatible host. Run trine set-up privately. Keep the replacement on loopback without \
             public forwarding. Check readiness for compatible images, available space and quota support. \
             Containers share the host kernel. Review this boundary before moving VM apps.\n\
             2. Plug in the drive with the backup, or have the storage's keys ready to type. Pair one \
             trusted recovery device. Allow staging \
             space for automatic conversion between ext4 VM copies and volume_tar archives.\n\
             3. Preview restore_isolated for the repository. Type the backup password only into the \
             owner's private prompt. Review recovery_kit, app health and original data in the \
             isolated apps.\n\
             4. Check who has a sign-in with people. Rebuild web restrictions, owner objectives and device grants. Confirm \
             restored_data per app only after opening a known record. Approve reconnect for \
             providers before dependents once duplicate jobs are ruled out.\n\
             5. Verify user sign-in and data again. Test a new backup and alerts. Retire lost \
             devices and rotate old credentials.",
        );
        Ok(text)
    }
}

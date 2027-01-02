//! Durable controls shared by every entry point. Decisions compare the resolved
//! target, including targets reached through rollback requests and saved copies.
use crate::{
    engine::{Engine, fail, internal},
    now,
    policy::{Plan, Target},
    record::App,
    text::time,
};
use serde_json::{Value, json};
use trine_core::{
    api::{Action, Actor, Code, Failure, State},
    manifest::{Image, Manifest, Network},
};

type Result<T> = std::result::Result<T, Failure>;
pub(crate) const REVIEW_IMAGE: &str = "The owner must review image changes privately.";

fn broad(net: &Network) -> bool {
    net.outbound.iter().any(|s| s == "https")
}
fn isolated(app: &Manifest) -> bool {
    app.network.outbound.is_empty()
        && app.uses().next().is_none()
        && app.network.provides.is_empty()
        && app.home.is_empty()
}
fn permits(mode: &str, old: &App, target: &App) -> bool {
    let previous = &old.manifest.network;
    let next = &target.manifest.network;
    let (had, has) = (&old.manifest.home, &target.manifest.home);
    match mode {
        "manifest" => true,
        "offline" => isolated(&target.manifest),
        "allowlist" => !broad(next),
        "locked" => {
            next.outbound.iter().all(|s| previous.outbound.contains(s))
                && target.manifest.uses().all(|s| {
                    old.manifest.uses().any(|had| had == s)
                        && target.links.get(s) == old.links.get(s)
                })
                && next
                    .provides
                    .iter()
                    .all(|(name, port)| previous.provides.get(name) == Some(port))
                && has.reach.iter().all(|device| had.reach.contains(device))
                && has.answer.iter().all(|port| had.answer.contains(port))
        }
        "quarantine" => !target.wanted && !target.removed && old.manifest == target.manifest,
        _ => false,
    }
}

impl Engine {
    fn setting(&self, key: &str, default: &str) -> Result<String> {
        Ok(self
            .store
            .get(key)
            .map_err(internal)?
            .unwrap_or_else(|| default.into()))
    }
    pub(crate) fn agent_mode(&self) -> Result<String> {
        self.setting("agent_guard", "normal")
    }
    pub(crate) fn traffic_watch(&self, app: &App) -> Result<bool> {
        Ok(self.setting(&format!("watch:{}", app.born), "off")? == "on")
    }
    fn firewall(&self, app: &App) -> Result<String> {
        self.setting(&format!("firewall:{}", app.born), "manifest")
    }
    pub(crate) fn image_policy(&self) -> Result<String> {
        self.setting("image_policy", "standard")
    }
    fn lock_until(&self) -> Result<i64> {
        self.setting("backup_lock", "0")?
            .parse()
            .map_err(|_| internal("Unreadable backup lock. Deletion blocked.".into()))
    }
    pub(crate) fn locked_backups(&self) -> std::result::Result<bool, String> {
        Ok(self.config().backup.as_ref().is_some_and(|b| b.append_only)
            || self.backup_lock()? > now())
    }
    pub(crate) fn backup_lock(&self) -> std::result::Result<i64, String> {
        self.lock_until().map_err(|e| e.message)
    }
    /// For a restore. It never makes a lock shorter.
    pub(crate) fn extend_backup_lock(&self, until: i64) -> std::result::Result<(), String> {
        if until > self.backup_lock()? {
            self.store.set("backup_lock", Some(&until.to_string()))?;
        }
        Ok(())
    }

    pub(crate) fn cancel_agent_work(&self) -> std::result::Result<(), String> {
        for pending in self.store.changes_in(State::Waiting)? {
            if matches!(pending.by, Actor::Agent { .. }) {
                self.turn_down(pending.id, "The owner changed server-wide agent access.")?;
            }
        }
        for (window, _, _) in self.store.windows(true)? {
            if matches!(window.by, Actor::Agent { .. }) {
                self.store
                    .close_window(window.id, "The owner changed server-wide agent access.")?;
            }
        }
        self.stop_recurring(None)?;
        Ok(())
    }

    pub(crate) fn protection_effect(&self, action: &Action) -> Result<String> {
        let current = self.store.changes_in(State::Running).map_err(internal)?;
        match action {
            Action::AgentGuard { mode } => {
                let effect = match mode.as_str() {
                    "normal" => "Restore the individual grants. Ordinary approval rules apply.",
                    "review" => {
                        "Require private owner approval of every agent change. No agent may approve in chat."
                    }
                    "frozen" => {
                        "Freeze all agent writes except proposing a new agent guard. Agents can still read."
                    }
                    "revoke" => {
                        "Disconnect all paired computers, chat apps, cloud keys and local agent accounts, invalidate outstanding pairing codes and freeze agent writes. Reconnect them individually. Devices connected for a person stay."
                    }
                    _ => return fail(Code::Invalid, "Choose normal, review, frozen or revoke."),
                };
                Ok(format!(
                    "{effect} Cancel pending agent decisions and agent maintenance windows. Work already running may finish. Owner access and automatic backups continue."
                ))
            }
            Action::LockBackups { until } => {
                if self.config().backup.is_none() {
                    return fail(Code::Invalid, "Configure a backup repository first.");
                }
                if *until <= now()
                    || *until <= self.lock_until()?
                    || *until > now() + 10 * 366 * 86400
                {
                    return fail(
                        Code::Invalid,
                        "Choose a future Unix second later than the current lock, within ten years. A lock cannot be shortened.",
                    );
                }
                if current.iter().any(|c| {
                    matches!(
                        c.action,
                        Action::Backup
                            | Action::Erase { backup: true, .. }
                            | Action::RestoreBox { .. }
                    )
                }) {
                    return fail(Code::Busy, "Wait for the repository operation to finish.");
                }
                Ok(format!(
                    "Until {} ({until}), Trine refuses deletion and skips pruning for all repository snapshots, including new ones. It reads back new copies. This uses extra space and bandwidth. The owner cannot shorten this lock. Storage administrators remain outside Trine's control.",
                    time(*until)
                ))
            }
            Action::TrafficWatch { app, enabled } => {
                let record = self.present(app)?;
                if *enabled {
                    if self.config().wake.is_none() || record.manifest.web.is_none() {
                        return fail(
                            Code::Invalid,
                            "Traffic watch requires a web app and an agent configured by the owner in [wake].",
                        );
                    }
                    Ok(format!(
                        "Wake the configured agent for a read-only investigation after three high-pressure windows on {app}, revision {}. Traffic can trigger model usage and send observations to its provider. One traffic run per hour across the server, within the daily wake budget.",
                        record.last
                    ))
                } else {
                    Ok(format!(
                        "Stop waking the agent for traffic pressure on {app}, revision {}. Local counts and alerts continue.",
                        record.last
                    ))
                }
            }
            Action::RateLimit {
                app,
                per_second,
                until,
            } => {
                let record = self.present(app)?;
                if record.manifest.web.is_none() && *per_second != 0 {
                    return fail(Code::Invalid, "This app has no HTTP listener to limit.");
                }
                let effect = match (*per_second, *until) {
                    (0, 0) => "Remove the temporary HTTP request limit".into(),
                    (1..=10000, end) if end > now() && end <= now() + 86400 => format!(
                        "Limit new requests to {per_second} per second across all clients until {} ({end}). Extra requests receive HTTP 429",
                        time(end)
                    ),
                    _ => {
                        return fail(
                            Code::Invalid,
                            "Use 1 to 10000 requests per second with a future expiry within 24 hours, or set both numbers to zero to clear.",
                        );
                    }
                };
                Ok(format!(
                    "{effect} for {app}, revision {}. Existing streams continue.",
                    record.last
                ))
            }
            Action::WebAccess { app, mode, until } => {
                let record = self.present(app)?;
                if record.manifest.web.is_none() {
                    return fail(Code::Invalid, "This app has no web route.");
                }
                let effect = match (mode.as_str(), until) {
                    ("configured", None) => {
                        "Allow new requests through the existing listener".into()
                    }
                    ("closed", None) => "Deny all new web requests".into(),
                    ("temporary", Some(t)) if *t > now() && *t <= now() + 86400 => format!(
                        "Allow everyone who can reach the existing listener to make requests until {} ({t}), then close access",
                        time(*t)
                    ),
                    _ => {
                        return fail(
                            Code::Invalid,
                            "Choose closed or configured without an expiry, or temporary with a future expiry within 24 hours.",
                        );
                    }
                };
                Ok(format!(
                    "{effect} for {app}, revision {}. App login rules still apply. Existing streams continue. No public route is created.",
                    record.last
                ))
            }
            Action::Firewall { app, mode } => {
                let record = self.present(app)?;
                if current
                    .iter()
                    .any(|c| c.app.as_ref() == Some(app) && !c.action.at_once())
                {
                    return fail(Code::Busy, "Wait for the app change to finish.");
                }
                let effect = match mode.as_str() {
                    "manifest" => "Allow reviewed changes to the app's network again",
                    "offline" => "Forbid all outbound, provided and consumed services",
                    "allowlist" => {
                        "Forbid unrestricted HTTPS. Require explicit outbound destinations"
                    }
                    "locked" => {
                        "Forbid adding destinations or service links, including during restore and undo"
                    }
                    _ => return fail(Code::Invalid, "Use offline, allowlist, locked or manifest."),
                };
                if !permits(mode, &record, &record) {
                    return fail(
                        Code::Invalid,
                        "First remove the conflicting network entries with a reviewed apply. Use quarantine to stop traffic immediately.",
                    );
                }
                Ok(format!(
                    "{effect} for {app} at revision {}. Replaces the {} policy. A stopped app stays stopped.",
                    record.last,
                    self.firewall(&record)?
                ))
            }
            Action::ImagePolicy { mode } => match mode.as_str() {
                "standard" => Ok("Allow new image tags subject to ordinary approval rules.".into()),
                "pinned" | "review" => Ok(format!(
                    "Require sha256 pins on new or changed service images. {} Existing services keep their current images.",
                    if mode == "review" {
                        REVIEW_IMAGE
                    } else {
                        "Ordinary approval rules apply."
                    }
                )),
                _ => fail(Code::Invalid, "Choose standard, pinned or review."),
            },
            _ => unreachable!(),
        }
    }

    pub(crate) fn enforce(&self, plan: &mut Plan, by: &Actor) -> Result<()> {
        let agent = matches!(by, Actor::Agent { .. });
        if agent && self.agent_mode()? == "review" {
            plan.preview
                .needs_approval
                .push("All agent changes require private owner approval.".into());
        }
        if matches!(plan.action, Action::Erase { backup: true, .. })
            && self.locked_backups().map_err(internal)?
        {
            return fail(
                Code::OwnerOnly,
                "The backup repository is locked against deletion. Read protection.",
            );
        }
        let Target::App(target) = &plan.target else {
            return Ok(());
        };
        let current = self.store.app(&plan.app).map_err(internal)?;
        if matches!(plan.action, Action::Quarantine { .. }) {
            plan.preview.effects.push("Quarantine blocks restart, apply and recovery until the owner sets a new firewall policy. No data is erased.".into());
            if agent {
                plan.preview
                    .needs_approval
                    .push("Disconnect the app and prevent automatic restart.".into());
            }
            return Ok(());
        }
        if let Some(old) = &current {
            let mode = self.firewall(old)?;
            if !permits(&mode, old, target)
                || (mode == "quarantine" && !matches!(plan.action, Action::Stop { .. }))
            {
                return fail(
                    Code::OwnerOnly,
                    format!(
                        "The {mode} firewall for {} forbids this change. Inspect protection. Only an owner-approved firewall change can release it.",
                        plan.app
                    ),
                );
            }
        }
        let policy = self.image_policy()?;
        if policy != "standard" && !target.removed {
            let mut changed = false;
            for (name, service) in &target.manifest.services {
                // Reapplying an identical file can resolve a tag again. Restoring a
                // snapshot can replace the old digest even if its tag is unchanged.
                if current.as_ref().is_some_and(|old| {
                    old.manifest
                        .services
                        .get(name)
                        .is_some_and(|s| s.image == service.image)
                        && old.images.get(name).is_some_and(|image| {
                            target
                                .images
                                .get(name)
                                .is_some_and(|next| image.digest == next.digest)
                        })
                }) {
                    continue;
                }
                changed = true;
                if Image::parse(&service.image).is_none_or(|image| image.digest.is_none()) {
                    return fail(
                        Code::Invalid,
                        format!(
                            "The image policy requires a digest on {name}. Use check_image and compare publisher evidence."
                        ),
                    );
                }
            }
            if changed && agent && policy == "review" {
                plan.preview.needs_approval.push(REVIEW_IMAGE.into());
            }
        }
        Ok(())
    }

    pub(crate) fn app_protection(&self, app: &App) -> Result<Value> {
        let m = &app.manifest;
        let unpinned: Vec<_> = m
            .services
            .iter()
            .filter_map(|(name, s)| {
                Image::parse(&s.image)
                    .is_none_or(|i| i.digest.is_none())
                    .then_some(name)
            })
            .collect();
        let mut rule = self.web_rule(app.born)?;
        let web_check = if m.web.is_some() && !app.removed {
            let policy = self.gateway(app)?;
            self.combine_limits(&policy, &mut rule)?;
            Some(self.web_check(&m.name, &policy))
        } else {
            None
        };
        let latest = self.in_backup(app)?.into_iter().next();
        let target = self
            .store
            .recovery_target(app)
            .map_err(internal)?
            .map(|(hours, _)| hours);
        let within_target = target.map(|hours| {
            latest
                .as_ref()
                .is_some_and(|c| (0..=i64::from(hours) * 3600).contains(&(now() - c.at)))
        });
        let drill = latest
            .as_ref()
            .map(|c| self.store.last_drill(&m.name, &c.id))
            .transpose()
            .map_err(internal)?
            .flatten();
        Ok(
            json!({"app":m.name,"revision":app.last,"firewall":self.firewall(app)?,
            "gateway_check":web_check,"recovery_check":{"latest_backup":latest.map(|c|c.at),"target_hours":target,
                "within_target":within_target,"latest_copy_drill":drill.map(|c|c.state),
                "scope":"Repository evidence only. Verify independent storage and app behavior separately."},
            "network":m.network,"outbound_activity":trine_host::network_activity(&self.paths,&m.name),"unrestricted_https":broad(&m.network),"unpinned_services":unpinned,
            "traffic_watch":self.traffic_watch(app)?,"web_rule":rule,"desired_running":app.wanted,"removed":app.removed,
            "limits":{"memory":m.memory,"disk":m.disk,"cpus":m.cpus}}),
        )
    }
    pub(crate) fn protection(&self, app: Option<&str>) -> Result<Value> {
        let apps = if let Some(app) = app {
            vec![self.app_protection(&self.present(app)?)?]
        } else {
            self.store
                .apps()
                .map_err(internal)?
                .values()
                .map(|a| self.app_protection(a))
                .collect::<Result<Vec<_>>>()?
        };
        let until = self.lock_until()?;
        Ok(
            json!({"now":now(),"wake_configured":self.config().wake.is_some(),"wake_limits":self.wake_limits(),
           "agent_guard":self.agent_mode()?,"image_policy":self.image_policy()?,
           "backups":{"configured":self.config().backup.is_some(),"locked":self.locked_backups().map_err(internal)?,
               "lock_until":(until>0).then_some(until),"append_only_configured":self.config().backup.as_ref().is_some_and(|b|b.append_only),
               "scope":"Trine blocks repository deletion and pruning. Enforce independent retention at the storage provider for protection against server administrators."},
           "apps":apps,"simulated":self.simulated,"network_scope":"Configured VM access. App login and external router exposure are separate."}),
        )
    }
}

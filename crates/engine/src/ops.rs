//! Operator policy. Owners approve grants, functional checks and windows privately.
//! Finishing the change commits its effect in the same database transaction.
use crate::{
    catalog,
    engine::{Answer, Engine, fail, internal, place},
    now,
    policy::{self, Plan, Target},
    record::Saved,
    text::time,
};
use serde_json::{Value, json};
use std::sync::Arc;
use trine_core::api::{Action, Actor, Code, Failure, PlaceKind, State};
use trine_core::manifest::{Image, Manifest};

pub(crate) fn release(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let version = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(version)
}

// Only replace one exact reference. Reparse the result and compare everything else,
// including credentials, storage and network policy, with the installed manifest.
pub(crate) fn patch(
    current: &crate::record::App,
    catalog: &Manifest,
    image: &str,
) -> Option<String> {
    let old = current.manifest.main()?;
    let next = Image::parse(image)?;
    let from = release(&old.tag)?;
    let to = release(&next.tag)?;
    if old.registry != next.registry
        || old.repository != next.repository
        || from >= to
        || from.0 != to.0
        || from.1 != to.1
        || catalog.main()? != next
    {
        return None;
    }
    let mut expected = current.manifest.clone();
    let (name, service) = expected
        .services
        .iter_mut()
        .find(|(_, s)| Image::parse(&s.image).as_ref() == Some(&old))?;
    let new = catalog.services.get(name)?;
    if new.image != image
        || new.data != service.data
        || current.file.matches(&service.image).count() != 1
    {
        return None;
    }
    let file = current.file.replacen(&service.image, image, 1);
    service.image = image.into();
    (Manifest::parse(&file).ok()? == expected).then_some(file)
}

impl Engine {
    pub(crate) fn grant(&self, name: &str) -> Result<Option<Action>, Failure> {
        self.is_let_in(name)?;
        self.store
            .get(&format!("grant:{name}"))
            .map_err(internal)?
            .map(|s| {
                serde_json::from_str(&s).map_err(|_| internal("Unreadable access policy.".into()))
            })
            .transpose()
    }

    pub(crate) fn authorize(&self, by: &Actor, action: Option<&Action>) -> Result<(), Failure> {
        if matches!(by, Actor::Agent { name } if name == crate::wake::OBSERVER) {
            return fail(
                Code::OwnerOnly,
                "Traffic investigations have read-only access.",
            );
        }
        if matches!(by, Actor::Agent { .. }) {
            let mode = self.agent_mode()?;
            if (mode == "frozen"
                && !matches!(
                    action,
                    Some(Action::AgentGuard { .. } | Action::Emergency { .. })
                ))
                || (mode == "review" && action.is_none())
            {
                return fail(
                    Code::OwnerOnly,
                    "Agent access is restricted. Read protection. The owner decides privately.",
                );
            }
        }
        let Some(name) = place(by) else { return Ok(()) };
        match self.grant(name)? {
            None => Ok(()),
            Some(Action::Delegate { mode, .. }) if mode == "normal" => Ok(()),
            Some(Action::Delegate {
                mode,
                app: Some(scope),
                expires: Some(until),
                ..
            }) if until > now()
                && ((matches!(mode.as_str(), "restart" | "operate")
                    && matches!(action,Some(Action::Restart{app}) if app==&scope))
                    || (mode == "operate"
                        && matches!(action, Some(Action::Start{app}|Action::Stop{app}) if app==&scope))) =>
            {
                Ok(())
            }
            _ => fail(
                Code::OwnerOnly,
                "This device cannot do that. Read permissions or ask the owner privately.",
            ),
        }
    }

    fn cancel_work(&self, name: &str) -> Result<(), String> {
        self.stop_recurring(Some(name))?;
        for (change, _, _) in self.store.windows(true)? {
            if place(&change.by) == Some(name) {
                self.store.close_window(change.id, "Access changed.")?;
            }
        }
        Ok(())
    }

    pub(crate) fn retire_grant(&self, name: &str) -> Result<(), String> {
        self.cancel_work(name)?;
        self.store.set(&format!("grant:{name}"), None)
    }

    fn patch_action(&self, app: &str, image: &str) -> Result<Action, Failure> {
        let current = self.present(app)?;
        if current.removed || !current.wanted {
            return fail(
                Code::Invalid,
                "Only running apps can be patched in a window.",
            );
        }
        let file = catalog::read(&self.paths.apps)
            .into_iter()
            .find(|(m, _)| m.name == app)
            .and_then(|(m, _)| patch(&current, &m, image));
        let Some(file) = file else {
            return fail(
                Code::Invalid,
                "Only a newer patch tag from the same catalog image and release line can be scheduled. Preview other migrations separately.",
            );
        };
        self.backed_patch(&current, file)
    }

    pub(crate) fn backed_patch(
        &self,
        current: &crate::record::App,
        file: String,
    ) -> Result<Action, Failure> {
        if !self
            .in_backup(current)?
            .iter()
            .any(|copy| copy.app.last == current.last)
        {
            return fail(
                Code::Invalid,
                "Back up this revision before scheduling its update.",
            );
        }
        Ok(Action::Apply { file })
    }

    pub(crate) fn plan_operation(&self, action: &Action, by: &Actor) -> Result<Plan, Failure> {
        let effect = match action {
            Action::Emergency { .. } => self.emergency_effect(action)?,
            Action::Alerts { .. } => self.alert_effect(action)?,
            Action::Recurring { .. } => self.recurring_effect(action)?,
            Action::Objective { .. } => self.objective_effect(action)?,
            Action::WebPolicy { .. } | Action::BlockIp { .. } | Action::Https { .. } => {
                self.gateway_effect(action)?
            }
            Action::AgentGuard { .. }
            | Action::WebAccess { .. }
            | Action::TrafficWatch { .. }
            | Action::RateLimit { .. }
            | Action::Firewall { .. }
            | Action::LockBackups { .. }
            | Action::ImagePolicy { .. } => self.protection_effect(action)?,
            Action::Delegate {
                name,
                mode,
                app,
                expires,
            } => {
                self.is_let_in(name)?;
                let place = self.store.place(name).map_err(internal)?;
                if place.is_some_and(|place| place.kind == PlaceKind::Phone) {
                    return fail(
                        Code::Invalid,
                        format!("`{name}` is the owner's own phone. No agent uses it."),
                    );
                }
                let what = match (mode.as_str(), app, expires) {
                    ("normal", None, None) => {
                        "normal agent rights, including proposing changes".into()
                    }
                    ("read_only", None, None) => "read-only access to all apps and logs".into(),
                    ("restart" | "operate", Some(app), Some(until)) if *until > now() => {
                        let record = self.present(app)?;
                        if record.removed || (!record.wanted && mode == "restart") {
                            return fail(Code::Invalid, "Choose an app that should be running.");
                        }
                        let actions = if mode == "restart" {
                            "restart"
                        } else {
                            "start, stop and restart"
                        };
                        format!(
                            "read access to all apps and logs plus {actions} of {app} until {} ({until}), then read only",
                            time(*until)
                        )
                    }
                    _ => {
                        return fail(
                            Code::Invalid,
                            "Use normal or read_only without app or expires. For restart or operate give an app and a future expiry in Unix seconds.",
                        );
                    }
                };
                format!("All agents of {name} get {what}. Cancels pending work from there.")
            }
            Action::RecoveryTarget { app, hours } => {
                let current = self.present(app)?;
                match hours {
                    0 => format!(
                        "Clear the backup age alert for {app} at revision {}. Does not delete copies.",
                        current.last
                    ),
                    _ => format!(
                        "Alert in Trine if {app} at revision {} has no repository copy within {hours} hours. This does not change the nightly schedule or send external alerts.",
                        current.last
                    ),
                }
            }
            Action::ConfirmCheck {
                app,
                check,
                revision,
            } => {
                let current = self.present(app)?;
                if current.last != *revision || current.removed {
                    return fail(
                        Code::Conflict,
                        "The app changed. Test its current revision again.",
                    );
                }
                let test = match check.as_str() {
                    "login" => "you signed in",
                    "sync" => "a test item synced to a second client",
                    "persistence" => "a test item survived a restart",
                    "delivery" => "a test notification arrived",
                    "device_access" => "your device reached the intended app",
                    "restored_data" => "you opened and checked restored data",
                    _ => {
                        return fail(
                            Code::Invalid,
                            "Choose login, sync, persistence, delivery, device_access or restored_data.",
                        );
                    }
                };
                format!(
                    "Confirm only if {test} on {app}, revision {revision}. Records your confirmation without collecting any personal data."
                )
            }
            Action::Schedule {
                task,
                app,
                image,
                start,
                end,
                window,
            } => {
                if (task == "update") != image.is_some() {
                    return fail(Code::Invalid, "Supply image only for a catalog update.");
                }
                let active = self.store.windows(true).map_err(internal)?;
                if let ("cancel", Some(id), None, None, None) =
                    (task.as_str(), window, app, start, end)
                {
                    if !active.iter().any(|(c, _, _)| c.id == *id) {
                        return fail(Code::Invalid, "There is no pending window with this ID.");
                    }
                    format!("Cancels maintenance window {id}.")
                } else {
                    let (Some(start), Some(end), None) = (start, end, window) else {
                        return fail(
                            Code::Invalid,
                            "Give start and end in Unix seconds, or cancel with window.",
                        );
                    };
                    if *start < 0 || start >= end || *end <= now() || end - start > 86400 {
                        return fail(
                            Code::Invalid,
                            "Choose an open or future window of up to 24 hours.",
                        );
                    }
                    self.check_recurring_overlap(*start, *end)?;
                    let overlaps = |c: &trine_core::api::Change| matches!(&c.action, Action::Schedule{start:Some(a),end:Some(b),..} if a<end && b>start);
                    if active.iter().any(|(c, _, _)| overlaps(c)) {
                        return fail(
                            Code::Invalid,
                            "Another approved maintenance window overlaps this one.",
                        );
                    }
                    let what = match (task.as_str(), app) {
                        ("update", Some(app)) => {
                            let image = image.as_deref().unwrap_or_default();
                            self.patch_action(app, image)?;
                            let record = self.present(app)?;
                            format!(
                                "Update {app} from {} at revision {} to {image} once. Check release notes first. The app will restart and may migrate its data",
                                record.version(),
                                record.last
                            )
                        }
                        ("restart", Some(app)) => {
                            let record = self.present(app)?;
                            if !record.wanted || record.removed {
                                return fail(
                                    Code::Invalid,
                                    "Cannot schedule a restart of a stopped or removed app.",
                                );
                            }
                            format!(
                                "Restart {app} at revision {} once, briefly interrupting it",
                                record.last
                            )
                        }
                        ("backup", None) if self.config.backup.is_some() => {
                            "Back up every app once, briefly stopping each app".into()
                        }
                        _ => {
                            return fail(
                                Code::Invalid,
                                "Use restart with an app, update with an app and catalog image, backup without an app after configuring backups, or cancel with window.",
                            );
                        }
                    };
                    format!(
                        "{what}. Start between {} ({start}) and {} ({end}). Work may finish later.",
                        time(*start),
                        time(*end)
                    )
                }
            }
            _ => unreachable!(),
        };
        let mut plan = policy::plain(action, Target::Nothing, by, &effect, &[]);
        plan.app = action.app().unwrap_or_default().into();
        Ok(plan)
    }

    pub(crate) fn save_operation(&self, id: u64, action: &Action, by: &Actor) -> Answer {
        let guard = self.decide();
        let save = || -> Result<(), Failure> {
            self.authorize(by, Some(action))?;
            let plan = self.plan_operation(action, by)?;
            let (approved, hidden) = self
                .store
                .change(id)
                .map_err(internal)?
                .ok_or_else(|| internal("Missing change.".into()))?;
            if approved.preview.effects != plan.preview.effects
                || (!plan.app.is_empty()
                    && hidden.before.as_ref().map(|a| a.last)
                        != Some(self.present(&plan.app)?.last))
            {
                return fail(Code::Conflict, "The target changed. Review a new proposal.");
            }
            if matches!(action, Action::AgentGuard { .. }) {
                self.cancel_agent_work().map_err(internal)?;
            }
            if let Action::Delegate { name, .. } = action {
                let all = Actor::Agent {
                    name: format!("agent@{name}"),
                };
                self.cancel_work(name).map_err(internal)?;
                for waiting in self.waiting_of(&all).map_err(internal)? {
                    self.turn_down(waiting.id, "The owner's access policy changed.")
                        .map_err(internal)?;
                }
            }
            Ok(())
        };
        match save() {
            Ok(()) => self.end(id, State::Done, "Done."),
            Err(e) => self.end(id, State::Failed, &e.message),
        }
        drop(guard);
        self.change(id)
    }

    pub(crate) fn maintenance(&self) -> Result<Vec<Value>, String> {
        let mut rows = vec![];
        for (c, result, child) in self.store.windows(false)? {
            if rows.len() >= 40 && (result.is_some() || child.is_some()) {
                continue;
            }
            let state = match child {
                Some(id) => self
                    .store
                    .change(id)?
                    .map(|(c, _)| json!(c.state))
                    .unwrap_or_default(),
                None => json!(result.as_deref().unwrap_or("scheduled")),
            };
            rows.push(
                json!({"window":c.id,"by":c.by,"schedule":c.action,"state":state,"change":child}),
            );
        }
        Ok(rows)
    }

    pub(crate) fn ops_tick(self: &Arc<Self>) -> Result<(), String> {
        if let Err(error) = self.alerts_tick() {
            eprintln!("Alert delivery failed. {}", self.cut(&error));
        }
        self.recurring_tick(now())?;
        for (change, _, _) in self.store.windows(true)? {
            let Action::Schedule {
                task,
                app,
                start: Some(start),
                end: Some(end),
                image,
                ..
            } = &change.action
            else {
                continue;
            };
            if now() < *start {
                continue;
            }
            let action = match (task.as_str(), app) {
                ("update", Some(app)) => {
                    match self.patch_action(app, image.as_deref().unwrap_or_default()) {
                        Ok(action) => action,
                        Err(e) => {
                            self.store.close_window(change.id, &self.cut(&e.message))?;
                            continue;
                        }
                    }
                }
                ("restart", Some(app)) => Action::Restart { app: app.clone() },
                ("backup", None) => Action::Backup,
                _ => continue,
            };
            if let Err(e) = self.run_window(&change, &action, *end) {
                if e.code == Code::Busy && now() < *end {
                    continue;
                }
                self.store.close_window(change.id, &self.cut(&e.message))?;
            }
        }
        self.sample_metrics()
    }

    pub(crate) fn drill_copy(&self, app: &str, copy: &str) -> Result<Saved, Failure> {
        let mut matches = self
            .in_backup(&self.present(app)?)?
            .into_iter()
            .filter(|c| c.id == copy);
        match (matches.next(), matches.next()) {
            (Some(c), None) => Ok(c),
            _ => fail(
                Code::Invalid,
                "Choose a unique backup copy ID from recovery. Local copies cannot test a backup.",
            ),
        }
    }
}

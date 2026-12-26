//! An objective is a ceiling on automated work, never a grant. Evaluate it
//! against the installation every time, including after an agent disconnects.
use crate::{
    engine::{Engine, fail, internal},
    now,
    record::App,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use trine_core::{
    api::{Action, Code, Failure, Problem},
    manifest::is_name,
};
type Result<T> = std::result::Result<T, Failure>;

fn list(value: Option<&str>) -> Vec<&str> {
    value.into_iter().flat_map(|s| s.split(',')).collect()
}
fn distinct(values: &[&str]) -> bool {
    values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

impl Engine {
    pub(crate) fn objective(&self, born: u64) -> Result<Option<(u64, Action)>> {
        self.store
            .get(&format!("objective:{born}"))
            .map_err(internal)?
            .map(|s| {
                serde_json::from_str(&s)
                    .map_err(|_| internal("Unreadable objective. Check the database.".into()))
            })
            .transpose()
    }

    pub(crate) fn objective_effect(&self, action: &Action) -> Result<String> {
        let Action::Objective {
            app,
            access,
            users,
            backup_hours,
            drill_days,
            repairs,
            version,
        } = action
        else {
            unreachable!()
        };
        let current = self.present(app)?;
        if current.removed {
            return fail(Code::Invalid, "Use an installed app.");
        }
        let previous = self.objective(current.born)?.map_or(0, |v| v.0);
        if version.unwrap_or_default() != previous {
            return fail(
                Code::Conflict,
                "Read objectives and use the current version.",
            );
        }
        if access == "clear" {
            if previous == 0
                || users.is_some()
                || repairs.is_some()
                || *backup_hours != 0
                || *drill_days != 0
            {
                return fail(
                    Code::Invalid,
                    "Clear an existing objective with only its app and version.",
                );
            }
            return Ok(format!(
                "Remove objective {previous} for {app} revision {}. Existing access rules and maintenance approvals will apply without this additional restriction.",
                current.last
            ));
        }
        let permitted = list(repairs.as_deref());
        if !distinct(&permitted)
            || permitted
                .iter()
                .any(|n| !matches!(*n, "restart" | "update" | "drill"))
            || *backup_hours > 8760
            || *drill_days > 365
            || (access != "mfa" && users.is_some())
        {
            return fail(
                Code::Invalid,
                "Use backup_hours 0–8760, drill_days 0–365 and a distinct comma-separated subset of restart,update,drill. Only mfa takes users.",
            );
        }
        let route = match access.as_str() {
            "configured" => "Keep the configured route and existing login rules.".to_owned(),
            "closed" if current.manifest.web.is_some() => {
                "Deny new web requests until this objective changes.".into()
            }
            "mfa" if current.manifest.web.is_some() => {
                let allowed = list(users.as_deref());
                let policy = self.gateway(&current)?.identity;
                if allowed.is_empty()
                    || !distinct(&allowed)
                    || !allowed.iter().all(|s| is_name(s))
                    || allowed.len() != policy.users.len()
                    || policy.users.iter().any(|s| !allowed.contains(&s.as_str()))
                {
                    return fail(
                        Code::Invalid,
                        "Enroll and configure gateway identity first, then give its exact users as a comma-separated list.",
                    );
                }
                format!(
                    "Require the extra password and authenticator login for {}. Close access if the named gateway policy changes.",
                    allowed.join(", ")
                )
            }
            _ => {
                return fail(
                    Code::Invalid,
                    "Choose configured, closed or mfa for a web app. Other apps require configured.",
                );
            }
        };
        let age = if *backup_hours == 0 {
            "No backup age objective.".into()
        } else {
            format!("Require a repository copy within {backup_hours} hours.")
        };
        let drill = if *drill_days == 0 {
            "No drill objective.".into()
        } else {
            format!("Require a successful repository drill within {drill_days} days.")
        };
        Ok(format!(
            "Replace objective {previous} for {app} revision {}. {route} {age} {drill} Permitted scheduled app work is {}. This never schedules work or grants access.",
            current.last,
            repairs.as_deref().unwrap_or("none")
        ))
    }

    pub(crate) fn objective_permits(&self, task: &str, app: Option<&str>) -> Result<()> {
        let Some(name) = app else { return Ok(()) };
        let current = self.present(name)?;
        if let Some((
            _,
            Action::Objective {
                access, repairs, ..
            },
        )) = self.objective(current.born)?
            && access != "clear"
            && !list(repairs.as_deref()).contains(&task)
        {
            return fail(
                Code::OwnerOnly,
                "The owner's standing objective excludes this scheduled task. Read objectives.",
            );
        }
        Ok(())
    }

    /// Fail closed if the configured login disappears or the allowed group changes.
    pub(crate) fn objective_closed(&self, born: u64) -> Result<bool> {
        let Some((_, Action::Objective { access, users, .. })) = self.objective(born)? else {
            return Ok(false);
        };
        if access != "mfa" {
            return Ok(access == "closed");
        }
        let allowed = list(users.as_deref());
        let Some(raw) = self
            .store
            .get(&format!("gateway:{born}:identity"))
            .map_err(internal)?
        else {
            return Ok(true);
        };
        let parsed = serde_json::from_str::<(u64, String)>(&raw)
            .ok()
            .and_then(|(_, raw)| {
                serde_json::from_str::<trine_core::gateway::IdentityPolicy>(&raw).ok()
            });
        Ok(parsed.is_none_or(|p| {
            p.users.is_empty()
                || p.users.len() != allowed.len()
                || p.users.iter().any(|u| !allowed.contains(&u.as_str()))
        }))
    }

    fn login_listener_ready(&self, name: &str) -> Result<bool> {
        let (policy, hosts) = self.listener(&self.store.apps().map_err(internal)?)?;
        if !hosts.iter().any(|host| host == name) {
            return Ok(false);
        }
        let Ok(domains) = policy.domains(&self.config, &hosts) else {
            return Ok(false);
        };
        let (at, runtime) = crate::engine::lock(&self.traffic).runtime();
        let https = &runtime["https"];
        Ok(at.is_some_and(|at| (0..=6).contains(&(now() - at)))
            && https["listening"] == true
            && https["mode"] == policy.mode
            && https["port"] == policy.port
            && https["domains"] == json!(domains)
            && https["certificate"]
                == if policy.mode == "local" {
                    "local"
                } else {
                    "deployed"
                }
            && https["error"].is_null())
    }

    fn evidence(&self, app: &App) -> Result<(Value, Vec<String>)> {
        let name = &app.manifest.name;
        let Some((version, desired @ Action::Objective { .. })) = self.objective(app.born)? else {
            return Ok((
                json!({"version":0,"state":"unset","born":app.born,"revision":app.last}),
                vec![],
            ));
        };
        let Action::Objective {
            access,
            backup_hours,
            drill_days,
            ..
        } = &desired
        else {
            unreachable!()
        };
        if access == "clear" {
            return Ok((
                json!({"version":version,"state":"unset","born":app.born,"revision":app.last}),
                vec![],
            ));
        }
        let at = now();
        let mut problems = vec![];
        let copies = self.in_backup(app)?;
        let latest = copies.first().map(|c| c.at);
        if *backup_hours > 0
            && !latest.is_some_and(|t| {
                (0..=i64::from(*backup_hours) * 3600).contains(&at.saturating_sub(t))
            })
        {
            problems.push(format!("No repository copy meets the {backup_hours}-hour objective. Check recovery and the backup destination."));
        }
        let drilled = self
            .store
            .last_good_drill(name, &copies)
            .map_err(internal)?;
        if *drill_days > 0
            && !drilled.is_some_and(|t| {
                (0..=i64::from(*drill_days) * 86400).contains(&at.saturating_sub(t))
            })
        {
            problems.push(format!("No successful storage drill on a retained copy within {drill_days} days. Review recovery before requesting a drill."));
        }
        let mut observed = Value::Null;
        if access != "configured" {
            let g = self.gateway(app)?;
            observed = json!(self.web_check(name, &g));
            if observed["state"] != "observed" {
                problems.push("Current gateway enforcement is unconfirmed or needs attention. Inspect gateway.".to_owned());
            }
            if access == "mfa" && !self.login_listener_ready(name)? {
                problems.push("A current HTTPS listener and certificate for this app have not been confirmed. Inspect gateway.".into());
            }
            if access == "mfa" && self.objective_closed(app.born)? {
                problems.push("The allowed login group changed. Access is closed until the named policy is restored.".into());
            }
        }
        let state = if problems.is_empty() {
            "met"
        } else {
            "attention"
        };
        Ok((
            json!({"version":version,"revision":app.last,"born":app.born,"desired":desired,"state":state,"checked_at":at,
            "latest_repository_copy":latest,"last_successful_drill":drilled,"gateway":observed,"issues":problems}),
            problems,
        ))
    }

    pub(crate) fn objectives(&self, selected: Option<&str>) -> Result<Value> {
        if let Some(name) = selected {
            self.present(name)?;
        }
        let mut result = serde_json::Map::new();
        for (name, app) in self.store.apps().map_err(internal)? {
            if !app.removed && selected.is_none_or(|s| s == name) {
                result.insert(name, self.with_storage(&app, self.evidence(&app)?.0));
            }
        }
        Ok(
            json!({"now":now(),"simulated":self.simulated,"apps":result,"scope":"Observed Trine controls and retained repository evidence. Test the actual client and independent storage separately."}),
        )
    }
    pub(crate) fn objective_problems(
        &self,
        apps: &BTreeMap<String, App>,
        checks: &crate::store::Checks,
    ) -> std::result::Result<Vec<Problem>, String> {
        let mut out = vec![];
        for (name, app) in apps
            .iter()
            .filter(|(_, a)| !a.removed && checks.objective.contains(&a.born))
        {
            let (_, messages) = self.evidence(app).map_err(|e| e.message)?;
            out.extend(messages.into_iter().map(|text| Problem {
                app: Some(name.clone()),
                text,
                since: now(),
            }));
        }
        Ok(out)
    }
}

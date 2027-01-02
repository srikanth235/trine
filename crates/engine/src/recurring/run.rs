use super::{MAX_ATTEMPTS, Plan, RETRY_SECONDS, Schedule};
use crate::{
    catalog,
    engine::{Engine, fail, internal},
    now,
    ops::{patch, release},
    record::App,
};
use std::sync::Arc;
use trine_core::{
    api::{Action, Change, Code, Failure},
    manifest::{Image, Manifest},
};

impl Engine {
    pub(super) fn catalog_patch(&self, current: &App) -> Result<Option<Action>, Failure> {
        let name = &current.manifest.name;
        let invalid = || {
            Failure{
            code:Code::Invalid,
            message:"A recurring patch requires one catalog entry on the installed major and minor release, with no other manifest changes. Request a separate review.".into()
        }
        };
        if self.config().backup.is_none() {
            return fail(
                Code::Invalid,
                "Configure backups before scheduling catalog patches.",
            );
        }
        if self.image_policy()? == "review" {
            return fail(
                Code::OwnerOnly,
                "The image policy requires a fresh review of every patch.",
            );
        }
        let mut entries = catalog::read(&self.paths.apps)
            .into_iter()
            .filter(|(m, _)| m.name == *name);
        let (catalog, _) = entries.next().ok_or_else(invalid)?;
        let old = current.manifest.main().ok_or_else(invalid)?;
        if entries.next().is_some() || release(&old.tag).is_none() {
            return Err(invalid());
        }
        if catalog == current.manifest {
            return Ok(None);
        }
        let next = catalog.main().ok_or_else(invalid)?;
        if old.digest.is_some() && next.digest.is_none() {
            return Err(invalid());
        }
        let image = catalog
            .services
            .values()
            .find(|s| Image::parse(&s.image).as_ref() == Some(&next))
            .ok_or_else(invalid)?;
        // The one-off path checks same-line advancement and a repository
        // copy of this exact revision. Here reject even ignored catalog edits.
        let file = patch(current, &catalog, &image.image).ok_or_else(invalid)?;
        if Manifest::parse(&file).ok().as_ref() != Some(&catalog) {
            return Err(invalid());
        }
        self.backed_patch(current, file).map(Some)
    }

    fn scheduled_action(&self, plan: &Plan) -> Result<Option<Action>, Failure> {
        let parent = &plan.change;
        self.authorize(&parent.by, Some(&parent.action))?;
        let Action::Recurring { task, app, .. } = &parent.action else {
            return fail(Code::Invalid, "Missing recurring task.");
        };
        if task == "backup" && app.is_none() && self.config().backup.is_some() {
            return Ok(Some(Action::Backup));
        }
        let Some(name) = app else {
            return fail(Code::Invalid, "The backup destination is unavailable.");
        };
        self.objective_permits(task, Some(name))?;
        let current = self.present(name)?;
        if current.removed || Some(current.last) != plan.progress.revision {
            return fail(
                Code::Conflict,
                "The approved app revision changed. Review the app before scheduling more work.",
            );
        }
        match task.as_str() {
            "restart" => Ok(Some(Action::Restart { app: name.clone() })),
            "update" => self.catalog_patch(&current),
            "drill" => {
                let mut copies = self.in_backup(&current)?.into_iter();
                let Some(copy) = copies.next() else {
                    return fail(Code::Invalid, "The app has no repository copy to test.");
                };
                if copies.next().is_some_and(|other| other.at == copy.at) {
                    return fail(
                        Code::Invalid,
                        "Multiple repository copies have the newest timestamp. Choose a copy privately.",
                    );
                }
                self.drill_copy(name, &copy.id)?;
                Ok(Some(Action::RestoreDrill {
                    app: name.clone(),
                    copy: copy.id,
                }))
            }
            _ => fail(Code::Invalid, "Unknown recurring task."),
        }
    }

    /// Recompute the exact child under the same decision lock that reserves
    /// work. A delayed tick cannot silently switch to a new image or copy.
    pub(crate) fn window_revision(
        &self,
        window: &Change,
        action: &Action,
    ) -> Result<Option<u64>, Failure> {
        if self.store.maintenance_busy().map_err(internal)? {
            return fail(Code::Busy, "Another maintenance change is running.");
        }
        if let Action::Schedule { .. } = &window.action {
            return Ok(self
                .store
                .change(window.id)
                .map_err(internal)?
                .and_then(|(_, hidden)| hidden.expected_revision));
        }
        let active = self.store.recurring_plans(true).map_err(internal)?;
        let at = now();
        let Some(plan) = active.iter().find(|p| {
            p.change.id == window.id
                && p.change.by == window.by
                && p.change.action == window.action
                && p.child.is_none()
                && p.progress.next <= at
                && p.progress.end > at
                && p.progress.retry_at <= at
        }) else {
            return fail(
                Code::Conflict,
                "This recurring window is no longer available.",
            );
        };
        if self.scheduled_action(plan)?.as_ref() != Some(action) {
            return fail(
                Code::Conflict,
                "The proposed maintenance work changed. Request another review.",
            );
        }
        Ok(plan.progress.revision)
    }

    pub(crate) fn recurring_tick(self: &Arc<Self>, at: i64) -> Result<(), String> {
        for mut plan in self.store.recurring_plans(true)? {
            if plan.child.is_some() || at < plan.progress.next || at < plan.progress.retry_at {
                continue;
            }
            let schedule = Schedule::read(&plan.change.action)?;
            if at >= plan.progress.end {
                // Never catch up a missed job outside its start window.
                let mut stop = None;
                while at >= plan.progress.end && stop.is_none() {
                    let busy = plan.progress.attempts > 0;
                    stop = plan.progress.advance(
                        &schedule,
                        None,
                        if busy { "busy" } else { "missed" },
                        at,
                    );
                    if busy {
                        stop = Some("No retry time remained in the window.");
                    } else if stop.is_some() && at >= schedule.until {
                        stop = Some("expired");
                    }
                }
                self.store.update_recurring(&plan, stop)?;
                continue;
            }
            let result = match self.scheduled_action(&plan) {
                Ok(Some(action)) => self.run_window(&plan.change, &action, plan.progress.end),
                Ok(None) => {
                    let stop = plan.progress.advance(&schedule, None, "current", at);
                    self.store.update_recurring(&plan, stop)?;
                    continue;
                }
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                let progress = &mut plan.progress;
                progress.attempts += 1;
                let retry = at + RETRY_SECONDS;
                if e.code == Code::Busy && progress.attempts < MAX_ATTEMPTS && retry < progress.end
                {
                    progress.retry_at = retry;
                    self.store.update_recurring(&plan, None)?;
                } else {
                    let outcome = if e.code == Code::Busy {
                        "busy"
                    } else {
                        "refused"
                    };
                    progress.advance(&schedule, None, outcome, at);
                    self.store
                        .update_recurring(&plan, Some(&self.cut(&e.message)))?;
                }
            }
        }
        Ok(())
    }
}

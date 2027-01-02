//! One decision covers a fixed set of app changes. Preview against a projected
//! inventory. Each child still uses admission, journaling, health and recovery.
use super::*;
use api::{Preview, Review, RiskTier};
use std::collections::BTreeSet;

fn revisions(apps: &BTreeMap<String, App>) -> BTreeMap<String, (u64, u64)> {
    apps.iter()
        .map(|(name, a)| (name.clone(), (a.born, a.last)))
        .collect()
}

impl Engine {
    pub(super) fn batch(
        &self,
        busy: &BTreeMap<String, Work>,
        by: &Actor,
        actions: &[Action],
    ) -> Result<Plan, Failure> {
        free(busy, "")?;
        if actions.is_empty() || actions.len() > 8 {
            return fail(Code::Invalid, "Choose one to eight application changes.");
        }
        let mut inventory = self.store.apps().map_err(internal)?;
        let versions = revisions(&inventory);
        let mut seen = BTreeSet::new();
        let mut applied = Vec::new();
        let mut previews = Vec::new();
        let mut effects = Vec::new();
        let mut reasons = Vec::new();
        let mut highest = RiskTier::T0;
        let mut private = false;
        for (index, action) in actions.iter().enumerate() {
            self.authorize(by, Some(action))?;
            self.check_recovery(action)?;
            let mut step = match action {
                Action::Apply { .. }
                | Action::Restart { .. }
                | Action::Start { .. }
                | Action::Stop { .. }
                | Action::Remove { .. } => {
                    let world = World {
                        config: &self.config(),
                        apps: &inventory,
                        coming: &coming(busy),
                        copy: None,
                        in_backup: false,
                        recent: self.recent(&match action {
                            Action::Apply { file } => trine_core::manifest::Manifest::parse(file)
                                .map(|m| m.name)
                                .unwrap_or_default(),
                            _ => action.app().unwrap_or_default().into(),
                        })?,
                        pages: &self.https_pages(&inventory),
                        folders: &self.folders()?,
                        drives: &self.called_drives([
                            action_file(action),
                            file_of(&inventory, action.app().unwrap_or_default()),
                        ]),
                    };
                    policy::plan(&world, action, by, &Typed::new())?
                }
                Action::Undo { id } => self.plan_undo(busy, *id, by)?,
                _ => {
                    return fail(
                        Code::Invalid,
                        "Use apply, start, stop, restart, remove or undo. Keep credentials, deletion and authority changes separate.",
                    );
                }
            };
            free(busy, &step.app)?;
            if !seen.insert(step.app.clone()) {
                return fail(
                    Code::Invalid,
                    "Combine changes to the same application into a single step.",
                );
            }
            if !step.preview.asks.is_empty() {
                return fail(
                    Code::OwnerOnly,
                    "First set up the app requiring secret entry privately. Never put a secret in a plan.",
                );
            }
            self.enforce(&mut step, by)?;
            self.check_staging(&step)?;
            self.classify(&mut step, by, &inventory)?;
            let Target::App(mut app) = step.target else {
                return fail(Code::Invalid, "Expected an app change.");
            };
            if app.wanted {
                self.host.admit(&app.manifest).map_err(|message| Failure {
                    code: Code::Invalid,
                    message,
                })?;
            }
            if app.born == 0 {
                app.born = u64::MAX - index as u64;
            }
            if matches!(action, Action::Apply { .. }) {
                applied.push(step.app.clone());
            }
            inventory.insert(step.app.clone(), *app);
            let review = step.preview.review.as_ref().expect("classified");
            highest = highest.max(review.risk_tier);
            private |= review.private;
            for effect in &step.preview.effects {
                effects.push(format!("{}. {} — {effect}", index + 1, step.app));
            }
            for reason in review.reasons.iter().chain(&step.preview.needs_approval) {
                let why = format!("{} — {reason}", step.app);
                if !reasons.contains(&why) {
                    reasons.push(why)
                }
            }
            previews.push(step.preview);
        }
        let applied: Vec<_> = applied.iter().map(|name| &inventory[name]).collect();
        let warning = self.check_images(&applied)?;
        let requires_totp = highest == RiskTier::T3 && self.factor_enabled()?;
        let digest = auth::hash(
            &serde_json::to_string(&(by, actions, &previews, &versions))
                .map_err(|e| internal(e.to_string()))?,
        );
        let mut plan = policy::plain(
            &Action::Plan {
                actions: actions.to_vec(),
            },
            Target::Batch(previews, versions),
            by,
            "",
            &[],
        );
        effects.push("Run in order. On failure, stop. Completed changes remain and can be reviewed for undo.".into());
        plan.preview.effects = effects;
        plan.preview.warning = warning;
        let checked = self.own_check(by, highest)?.is_some();
        if highest != RiskTier::T0 && (!by.is_owner() || checked) {
            plan.preview.needs_approval = reasons.clone();
        }
        plan.preview.review = Some(Review {
            risk_tier: highest,
            private,
            requires_totp,
            reasons,
            confirm_text: (highest == RiskTier::T2)
                .then(|| format!("run {} changes", actions.len())),
            digest,
            delegated_by: None,
        });
        Ok(plan)
    }

    pub(crate) fn run_batch(
        self: &Arc<Self>,
        id: u64,
        previews: &[Preview],
        mut versions: BTreeMap<String, (u64, u64)>,
    ) -> Result<(), Failure> {
        let parent = self
            .store
            .shown_change(id)
            .map_err(internal)?
            .ok_or_else(|| internal("Missing plan.".into()))?;
        let Action::Plan { actions } = &parent.action else {
            return fail(Code::Invalid, "Expected an ordered plan.");
        };
        for (index, (action, shown)) in actions.iter().zip(previews).enumerate() {
            let (child, ready) = {
                let _access = lock(&self.access_changes);
                let mut busy = lock(&self.busy);
                self.authorize(&parent.by, Some(&parent.action))?;
                if revisions(&self.store.apps().map_err(internal)?) != versions {
                    return fail(
                        Code::Conflict,
                        "An app changed during this plan. Review the remaining steps.",
                    );
                }
                if self
                    .store
                    .get(&format!("plan_stop:{id}"))
                    .map_err(internal)?
                    .is_some()
                {
                    return fail(Code::Conflict, "Cancelled before the next step.");
                }
                let mut plan = self.plan(&busy, action, &parent.by, &Typed::new(), None)?;
                // Earlier steps receive real revision numbers only upon admission.
                // Compare every review field except the projected digest. The
                // committed revisions are checked independently above.
                let mut expected = shown.clone();
                expected.warning.clone_from(&plan.preview.warning);
                if let (Some(review), Some(actual)) = (&mut expected.review, &plan.preview.review) {
                    review.digest.clone_from(&actual.digest);
                }
                if plan.preview != expected {
                    return fail(
                        Code::Conflict,
                        format!("Step {} changed. Preview the remaining work.", index + 1),
                    );
                }
                plan.preview.needs_approval.clear();
                if let Some(review) = &mut plan.preview.review {
                    review.delegated_by = Some(format!("Plan {id}"));
                }
                let reason = format!("Plan {id}, step {}. {}", index + 1, parent.reason);
                let (child, ready) =
                    self.record(&mut busy, &parent.by, plan, &reason, Origin::Plan(id), None)?;
                (
                    child,
                    ready.ok_or_else(|| internal("Child requires another decision.".into()))?,
                )
            };
            let held = ready
                .held
                .ok_or_else(|| internal("Plan only supports app changes.".into()))?;
            self.clone().carry_out(held, child, ready.plan);
            let result = self
                .store
                .shown_change(child)
                .map_err(internal)?
                .ok_or_else(|| internal("Missing child.".into()))?;
            self.note(
                id,
                &format!(
                    "Step {}. Change {child} finished {:?}.",
                    index + 1,
                    result.state
                ),
            );
            if result.state != State::Done {
                return fail(
                    Code::Conflict,
                    format!("Inspect change {child} before retrying."),
                );
            }
            if !matches!(action, Action::Restart { .. }) {
                let name = result
                    .app
                    .ok_or_else(|| internal("Missing step app.".into()))?;
                versions.entry(name).or_insert((child, child)).1 = child;
            }
        }
        Ok(())
    }

    pub(super) fn cancel_plan(&self, by: &Actor, id: u64) -> Answer {
        self.authorize(by, None)?;
        let parent = self
            .store
            .shown_change(id)
            .map_err(internal)?
            .ok_or_else(|| internal("Missing plan.".into()))?;
        if !matches!(parent.action, Action::Plan { .. })
            || (!by.is_owner() && (*by != parent.by || chat::asker(by).is_err()))
        {
            return fail(
                Code::OwnerOnly,
                "Only the owner or requesting client can cancel their plan.",
            );
        }
        match parent.state {
            State::Waiting => return self.reject(by, id, "Cancelled before starting."),
            State::Running => self
                .store
                .set(&format!("plan_stop:{id}"), Some("yes"))
                .map_err(internal)?,
            _ => return fail(Code::Conflict, "This plan already ended."),
        }
        self.change(id)
    }

    pub(super) fn undo_plan(self: &Arc<Self>, by: Actor, id: u64, why: &str) -> Answer {
        let parent = self
            .store
            .shown_change(id)
            .map_err(internal)?
            .ok_or_else(|| internal("Missing plan.".into()))?;
        if !matches!(parent.action, Action::Plan { .. }) || !parent.state.is_final() {
            return fail(Code::Invalid, "Choose a completed or interrupted plan.");
        }
        let mut actions = vec![];
        for child in parent.children.iter().rev() {
            let item = self
                .store
                .shown_change(*child)
                .map_err(internal)?
                .ok_or_else(|| internal("Missing child.".into()))?;
            if item.state == State::Done && item.preview.undoable {
                actions.push(Action::Undo { id: *child });
            }
        }
        self.propose(by, &Action::Plan { actions }, why, &Typed::new())
    }
}

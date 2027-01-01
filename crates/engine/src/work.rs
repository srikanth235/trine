//! Carries a change out, and puts things back when it doesn't work.
//!
//! The app's record in the database isn't touched before the new version is healthy. Whatever
//! happens before that, putting things back is always the same: make the machine match the record.
//! That is also what happens after the engine was killed halfway.
use crate::{
    auth,
    engine::{Engine, Held, lock},
    now,
    people::signs_in,
    policy::{self, Plan, Target},
    record::{App, Held as Secret, Saved, copy_id},
    settings::Kind,
    store::Hidden,
    watch::{Seen, watch},
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Instant,
};
use trine_core::{
    api::{Action, Change, LogLine, State, Step},
    home::is_shared,
    host::{Fetched, Running},
    manifest::{Manifest, PEOPLE, SIGN_IN},
};

/// Copies that changes made and that are kept, for each app. The newest one is what an undo needs.
const COPIES: usize = 5;
/// The first copy of each day is kept this many seconds as well. Otherwise a few changes in a row,
/// which an agent may make by itself, would push out the data from before them for good.
const DAYS_KEPT: i64 = 7 * 86400;
/// How often putting things back is tried, should the machine refuse.
const PUT_BACK_TRIES: u32 = 3;
/// Left free on the box after a copy.
pub(crate) const SPARE_MIB: u64 = 1024;
/// With this much data, a new version may have to convert it before it answers.
const BIG_MIB: u64 = 4096;

type Result<T = ()> = std::result::Result<T, String>;

/// Runs one step to its end even when the code has a bug, so that the change still gets a true
/// final state.
pub(crate) fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("Trine has a bug here. The engine's log says more.".into()))
}

impl Engine {
    /// Shared by requested drills and automatic checks of locked backups. The
    /// caller holds the repository and app slots until the scratch disk is gone.
    pub(crate) fn verify_snapshot(
        &self,
        id: u64,
        to: &trine_core::host::Repository,
        snapshot: &str,
        expected: &App,
    ) -> Result {
        let app = &expected.manifest.name;
        let scratch = fetched_id(id);
        let result = guarded(|| {
            let record = self.host.backup_record(to, snapshot)?;
            let restored: App =
                serde_json::from_str(&record).map_err(|_| "Unreadable backup record.")?;
            if &restored != expected {
                return Err("The saved record changed. Inspect the repository.".into());
            }
            let space = self.host.facts()?.disk;
            if u64::from(restored.manifest.disk.mib)
                > space
                    .total_mib
                    .saturating_sub(space.used_mib)
                    .saturating_sub(SPARE_MIB)
            {
                return Err("There is too little free space for a test copy.".into());
            }
            self.note(
                id,
                &format!("Reading {app} back into isolated storage without starting a guest."),
            );
            if self
                .host
                .fetch_back(to, snapshot, &restored.manifest, &scratch)?
            {
                self.note(
                    id,
                    "Verified conversion of the saved folders to this server's storage format.",
                );
            }
            if !self.host.has_copy(app, &scratch) {
                return Err("No test copy was restored.".into());
            }
            Ok(())
        });
        if self.host.has_copy(app, &scratch) {
            self.host.delete_copy(app, &scratch)?;
        }
        result?;
        self.store
            .set(&format!("readback:{snapshot}"), Some(&now().to_string()))
    }

    pub(crate) fn carry_out(self: Arc<Self>, held: Held, id: u64, plan: Plan) {
        let app = plan.app.clone();
        if let Target::Batch(previews, versions) = &plan.target {
            let result = guarded(|| {
                self.run_batch(id, previews, versions.clone())
                    .map_err(|e| e.message)
            });
            match result {
                Err(message) => self.end(
                    id,
                    State::Failed,
                    &format!("Stopped the plan. Earlier successful changes remain. {message}"),
                ),
                Ok(()) => self.end(id, State::Done, "Completed all plan steps."),
            }
            return;
        }
        if let Action::StorageQuota {
            store,
            expected_mib,
            limit_mib,
        } = &plan.action
        {
            match guarded(|| self.resize_quota(store, *expected_mib, *limit_mib)) {
                Ok(()) => self.end(id, State::Done, "Verified the new storage limit. Read readiness for actual usage and remaining space."),
                Err(why) => self.end(id, State::Failed, &why),
            }
            return;
        }
        if let Action::RestoreDrill { copy, .. } = &plan.action {
            let started = std::time::Instant::now();
            let result = guarded(|| {
                let _backup = self
                    .try_hold("", Some(id))
                    .ok_or("A backup is in progress.")?;
                let saved = self.drill_copy(&app, copy).map_err(|e| e.message)?;
                let snapshot = plan.fetch.as_deref().ok_or("Missing backup ID.")?;
                if saved.from.as_deref() != Some(snapshot) {
                    return Err("The saved record changed. Inspect the repository.".into());
                }
                let to = self
                    .repository()?
                    .ok_or("Backup destination unavailable.")?;
                self.verify_snapshot(id, &to, snapshot, &saved.app)
            });
            match result {
                Ok(()) => {
                    let elapsed = started.elapsed().as_millis();
                    let note = format!(
                        "Recovered the bytes and discarded the test copy in {elapsed} ms. App behavior remains unverified."
                    );
                    self.end(id, State::Done, &note);
                }
                Err(e) => self.end(id, State::Failed, &e),
            }
            return;
        }
        match &plan.target {
            Target::Backup => return self.run_backup(id),
            Target::Setting(new) => return self.run_setting(held, id, new),
            Target::Folder(size) => {
                let (Some(folder), Some(snapshot), Action::Restore { copy, .. }) =
                    (is_shared(&app), &plan.fetch, &plan.action)
                else {
                    unreachable!("only a restore of a folder has this target")
                };
                // The repository is for one at a time.
                return match self.try_hold("", Some(id)) {
                    Some(_backup) => self.run_restore_folder(id, folder, snapshot, *size, copy),
                    None => self.end(
                        id,
                        State::Failed,
                        "A backup is in progress. Try again later.",
                    ),
                };
            }
            Target::RestoreBox(from) => {
                let _images = self.images.read().unwrap_or_else(|e| e.into_inner());
                return self.run_restore_box(id, &from.0, &from.1);
            }
            _ => {}
        }
        let done = {
            let _images = self.images.read().unwrap_or_else(|e| e.into_inner());
            let done = guarded(|| match plan.target.clone() {
                Target::App(target) => self.attempt(id, &plan, *target),
                Target::Erased => self.erase(id, &app, &plan.action),
                Target::Backup | Target::RestoreBox(_) | Target::Setting(_) | Target::Folder(_) => {
                    unreachable!("they ran above")
                }
                Target::Batch(..) | Target::Nothing => unreachable!("it is done at once"),
            });
            if let Err(why) = &done {
                self.note(id, why);
                self.settle(id, &app, &plan.action);
            }
            done
        };
        if plan.fetch.is_some() {
            self.drop_copy(&app, &fetched_id(id));
        }
        // Whatever became of it, what Pocket ID knows may be about another version by now.
        self.people.soon();
        if done.is_ok() {
            guarded(|| self.tidy(&app)).unwrap_or_else(|e| eprintln!("Tidying up: {e}"));
        }
        // The lock goes only now, when the change is final.
        drop(held);
    }

    fn attempt(&self, id: u64, plan: &Plan, mut target: App) -> Result {
        let name = &plan.app;
        let current = self.store.app(name)?;
        if target.wanted {
            self.host.admit(&target.manifest)?;
        }
        target.images = self.images_of(id, &target)?;
        for (secret, about) in &target.manifest.secrets {
            if let (false, Some(length)) = (target.secrets.contains_key(secret), about.generate) {
                let held = Secret {
                    value: auth::random_text(length.into())?,
                    typed: false,
                };
                target.secrets.insert(secret.clone(), held);
            }
        }
        // From here on its value may turn up in logs.
        self.store.remember_secrets(name, &target)?;
        if current.is_none() {
            target.born = id;
        }
        let known = |app: &App| {
            let secret = app.secrets.get(SIGN_IN).cloned();
            (app.manifest.sign_in.clone(), secret)
        };
        if target.wanted && signs_in(&target) && current.as_ref().map(known) != Some(known(&target))
        {
            self.note(id, "Telling Pocket ID who may open it.");
            self.register(&target)?;
        }

        let same_launch = current
            .as_ref()
            .is_some_and(|c| c.runs_like(&target) && c.same_images(&target));
        let starting = matches!(plan.action, Action::Start { .. });
        let restarting = matches!(plan.action, Action::Restart { .. });
        let hands_on = !same_launch
            || plan.data.is_some()
            || starting
            || restarting
            || current.as_ref().is_some_and(|c| c.wanted != target.wanted);
        let mut copy = None;
        if hands_on {
            let before = self.host.state(name)?;
            if let Some(vitals) = &before.vitals {
                // As the guest says, but no more than its disk can hold.
                let disk = current.as_ref().unwrap_or(&target).manifest.disk.mib;
                let used = vitals.disk_total_mib.saturating_sub(vitals.disk_free_mib);
                target.used_mib = Some(used.min(disk.into()));
            }
            let save = current
                .clone()
                .filter(|_| !same_launch || plan.data.is_some());
            let copies = u64::from(save.is_some()) + u64::from(plan.fetch.is_some());
            self.check_room(&target, &before, current.as_ref(), copies)?;
            let was_healthy = current
                .as_ref()
                .is_some_and(|c| c.wanted && self.look(&c.manifest, &before).is_ok());
            // While the app still runs.
            let mut older = plan.data.clone();
            if let (Some(snapshot), Some(_)) = (&plan.fetch, &plan.data) {
                self.note(id, "Fetching the older data from the backup.");
                let to = self.repository()?.ok_or("Backups aren't set up.")?;
                let here = fetched_id(id);
                if self
                    .host
                    .fetch_back(&to, snapshot, &target.manifest, &here)?
                {
                    self.note(id, "Converted the saved folders to this server's storage format. The repository is unchanged.");
                }
                older = Some(here);
            }
            if !self.simulated && (save.is_some() || older.is_some()) {
                trine_host::storage::before_switch(
                    &self.paths.state,
                    &target.manifest,
                    save.is_some(),
                    target.used_mib,
                    older.as_deref(),
                )?;
            }
            // Fetch and space checks leave the running app alone. Mark it
            // touched only once rollback may actually have to restart it.
            self.store.edit_change(id, |_, hidden| {
                hidden.touched = true;
                hidden.was_healthy = was_healthy;
            })?;
            self.forget_seen(name);
            if before.up && !starting {
                self.note(id, &format!("Stopping {name}."));
                self.host.stop(name)?;
            }
            if let Some(app) = save {
                self.note(id, "Copying its data.");
                let saved = Saved {
                    id: copy_id(id),
                    at: now(),
                    change: Some(id),
                    app,
                    from: None,
                };
                self.host.copy(name, &saved.id)?;
                copy = Some(saved);
            }
            if let Some(from) = &older {
                self.note(id, "Putting the older data back.");
                self.host.restore(&target.manifest, from)?;
            }
            if target.wanted {
                if !(starting && before.up) {
                    self.note(id, &format!("Starting {name}."));
                    self.host.start(&self.launch(&target)?)?;
                }
                let big = !same_launch && target.used_mib.is_some_and(|used| used >= BIG_MIB);
                self.wait_until_healthy(id, &target, big)?;
                if name == PEOPLE {
                    self.prepare_people(&target)?;
                }
            }
        } else if let Some(current) = &current
            && target.wanted
            && current.manifest.web != target.manifest.web
        {
            self.wait_until_healthy(id, &target, false)?;
        }

        let data_back = copy.is_some()
            && current.as_ref().is_some_and(|c| {
                plan.data.is_some()
                    || !c.same_images(&target)
                    || c.manifest.services != target.manifest.services
            });
        // A restart leaves the record as it was, so what came before can still be undone.
        if !restarting {
            target.last = id;
        }
        if signs_in(&target) && self.nobody_signs_in() {
            self.note(id, "Nobody has a sign-in yet. The owner makes theirs first, with `invite` or under People in the dashboard.");
        }
        let end = self.step(match (target.removed, target.wanted, hands_on) {
            (true, ..) => "Removed. Its data is kept.",
            (_, false, _) => "Done. It is stopped.",
            (_, true, true) => "It is healthy.",
            (_, true, false) => "Done.",
        });
        self.store.finish(
            id,
            Some((name, &target, copy.as_ref())),
            |change, hidden| {
                finish(change, hidden, State::Done, end);
                hidden.data_back = data_back;
            },
        )
    }

    /// Gets the image of each service. One that the target already names is exactly that one, and
    /// is most likely here. An app that won't run doesn't need it, so stopping and removing an app
    /// never depends on a registry.
    pub(crate) fn images_of(&self, id: u64, target: &App) -> Result<BTreeMap<String, Fetched>> {
        let mut images = BTreeMap::new();
        let mut charged = BTreeMap::new();
        for (service, wants) in &target.manifest.services {
            let mut image = target
                .image(service)
                .ok_or_else(|| format!("`{service}` has no usable image."))?;
            let pinned = target.images.get(service);
            if let Some(pinned) = pinned {
                if !target.wanted {
                    images.insert(service.clone(), pinned.clone());
                    continue;
                }
                image.digest = Some(pinned.digest.clone());
            }
            let label = &wants.image;
            let said = Cell::new(None);
            if pinned.is_none() {
                self.note(id, &format!("Getting {label}."));
                said.set(Some(Instant::now()));
            }
            let fetched = self.host.fetch_for(&image, &mut charged, &|progress| {
                let last = said.get();
                if last.is_none_or(|at| at.elapsed().as_millis() > 500) {
                    said.set(Some(Instant::now()));
                    let step = self.step(&format!("Getting {label}: {progress}"));
                    let _ = self.store.add_step(id, step, last.is_some());
                }
            })?;
            let named = || {
                let all = wants.data.iter().chain(wants.folders.keys());
                all.chain(&wants.scratch)
            };
            let lost: Vec<_> = fetched
                .volumes
                .iter()
                .filter(|v| {
                    !named().any(|d| {
                        *v == d
                            || v.starts_with(&format!("{d}/"))
                            || d.starts_with(&format!("{v}/"))
                    })
                })
                .cloned()
                .collect();
            if !lost.is_empty() {
                self.note(
                    id,
                    &format!(
                        "Note: the image of `{service}` keeps data in {}, which isn't in `data`. It is lost at each restart.",
                        policy::list(&lost)
                    ),
                );
            }
            images.insert(service.clone(), fetched);
        }
        Ok(images)
    }

    /// Says what is missing before anything is stopped.
    fn check_room(
        &self,
        target: &App,
        before: &Running,
        current: Option<&App>,
        copies: u64,
    ) -> Result {
        let facts = self.host.facts()?;
        if target.wanted {
            self.host.admit(&target.manifest)?;
            let own = before.vitals.as_ref().map_or(0, |v| {
                v.memory_total_kib.saturating_sub(v.memory_available_kib) / 1024
            });
            let free = facts.memory.total_mib.saturating_sub(facts.memory.used_mib) + own;
            let wants = u64::from(target.manifest.memory.mib);
            if wants > free {
                return Err(format!(
                    "Not enough memory: it asks for {}, and the box has {free} MiB free. Stop another app, or give this one less.",
                    target.manifest.memory
                ));
            }
        }
        let free = facts.disk.total_mib.saturating_sub(facts.disk.used_mib);
        let old = current.map_or(0, |c| u64::from(c.manifest.disk.mib));
        let grows = u64::from(target.manifest.disk.mib).saturating_sub(old);
        if grows > free {
            return Err(format!(
                "Not enough disk: it asks for {grows} MiB more, and the box has {free} MiB free. Give it a smaller disk, or erase a removed app."
            ));
        }
        let size = target.used_mib.unwrap_or(old);
        if copies > 0 && size * copies + SPARE_MIB > free {
            return Err(format!(
                "Not enough disk to copy its data first: that takes up to {size} MiB, and the box has {free} MiB free. Make room, for example by erasing a removed app."
            ));
        }
        Ok(())
    }

    /// What is not as it should be, or nothing.
    pub(crate) fn look(&self, manifest: &Manifest, running: &Running) -> Result {
        if !running.up {
            return Err("It isn't running.".into());
        }
        let Some(vitals) = &running.vitals else {
            return Err("It is still starting.".into());
        };
        for name in manifest.services.keys() {
            let Some(service) = vitals.services.iter().find(|s| s.name == *name) else {
                return Err(format!("`{name}` hasn't started yet."));
            };
            if !service.running {
                return Err(match service.exit {
                    Some(code) => format!("`{name}` ended with exit code {code}."),
                    None => format!("`{name}` isn't running."),
                });
            }
            if !service.ready {
                return Err(match manifest.services[name].ready {
                    Some(port) => format!("`{name}` doesn't accept connections on port {port}."),
                    None => format!("`{name}` isn't ready."),
                });
            }
        }
        match &manifest.web {
            Some(web) if !self.host.answers(&manifest.name, web.port, &web.health) => Err(format!(
                "Its page {} on port {} doesn't answer as it should.",
                web.health, web.port
            )),
            _ => Ok(()),
        }
    }
    /// Two good looks in a row count. One could be an app that is about to end.
    pub(crate) fn wait_until_healthy(&self, id: u64, app: &App, big: bool) -> Result {
        self.note(id, "Checking that it works.");
        let time = if big {
            self.timing.healthy_big
        } else {
            self.timing.healthy
        };
        let name = &app.manifest.name;
        let start = Instant::now();
        let (mut good, mut down) = (0, 0);
        loop {
            let running = self.host.state(name)?;
            let look = self.look(&app.manifest, &running);
            // The machine starts it again a few times by itself. After that it stays down.
            down = if !running.up && running.crashed {
                down + 1
            } else {
                0
            };
            // A service may end a few times while it waits for another.
            let hopeless = running
                .vitals
                .iter()
                .flat_map(|v| &v.services)
                .any(|s| s.restarts >= 5);
            match look {
                Ok(()) => good += 1,
                Err(why) => {
                    good = 0;
                    if start.elapsed() >= time || down >= 3 || hopeless {
                        self.last_words(id, name);
                        return Err(format!("It isn't healthy. {why}"));
                    }
                }
            }
            if good >= 2 {
                lock(&self.seen).insert(name.clone(), Seen::healthy(running.vitals));
                return Ok(());
            }
            // Most are ready soon, so it looks often at first.
            let look = self.timing.look;
            let soon = (start.elapsed() / 8).clamp(look / 10, look);
            std::thread::sleep(if good > 0 { look } else { soon });
        }
    }
    fn last_words(&self, id: u64, app: &str) {
        let lines = self.logs_since(id, app, 200).unwrap_or_default();
        let said = last_words(&lines);
        if !said.is_empty() {
            let said: Vec<_> = said.iter().map(|text| self.cut(text)).collect();
            self.note(id, &format!("The last it wrote: {}", said.join(" / ")));
        }
    }

    /// Gives a change that didn't get to its end its final state, whatever was going on.
    pub(crate) fn settle(&self, id: u64, app: &str, action: &Action) {
        if matches!(action, Action::RestoreDrill { .. }) {
            self.drop_copy(app, &fetched_id(id));
            return self.end(
                id,
                State::Failed,
                "The recovery test was interrupted. The live app was left alone.",
            );
        }
        let mut tries = 1;
        let (state, mut text) = loop {
            match guarded(|| self.put_back(id, app, action)) {
                Ok(outcome) => break outcome,
                Err(why) if tries == PUT_BACK_TRIES => break (State::Failed, why),
                Err(why) => {
                    self.note(id, &format!("{why} Trying again."));
                    std::thread::sleep(self.timing.watch);
                    tries += 1;
                }
            }
        };
        if state == State::Failed {
            text.push_str(&self.keep_copy(id, app));
        }
        let end = self.step(&text);
        // The app stays locked until this is written down. Otherwise other changes could follow,
        // and the next start would take this one up again and put older data over newer.
        while let Err(e) = self.store.finish(id, None, |change, hidden| {
            finish(change, hidden, state, end.clone());
        }) {
            eprintln!("Change {id}: {e} Trying again.");
            std::thread::sleep(self.timing.watch);
        }
    }
    /// When things can't be put back, the copy is what the next attempt needs. Says so.
    fn keep_copy(&self, id: u64, name: &str) -> String {
        let copy = copy_id(id);
        let kept = guarded(|| {
            let Some(app) = self.store.app(name)? else {
                return Ok(false);
            };
            let known = self.host.has_copy(name, &copy);
            if known {
                let saved = Saved {
                    id: copy.clone(),
                    at: now(),
                    change: Some(id),
                    app,
                    from: None,
                };
                self.store.put_copy(name, &saved)?;
            }
            Ok(known)
        });
        match kept {
            Ok(true) => format!(" Its data from before is in the copy `{copy}`."),
            _ => String::new(),
        }
    }
    /// Makes the machine match the app's record again, and says how that went. After an error it
    /// can be done again from the beginning.
    fn put_back(&self, id: u64, name: &str, action: &Action) -> Result<(State, String)> {
        let back = |text: &str| Ok((State::RolledBack, text.to_owned()));
        let (_, hidden) = self
            .store
            .change(id)?
            .ok_or("The change is gone from the database.")?;
        if !hidden.touched {
            return back("Nothing was changed.");
        }
        if matches!(action, Action::Erase { .. }) {
            let text = "Its data may be partly erased, so there is no way back. Erase it again.";
            return Ok((State::Failed, text.into()));
        }
        let current = self.store.app(name)?;
        let same = matches!(action, Action::Restart { .. } | Action::Start { .. });
        if same && current.as_ref().is_some_and(|c| c.wanted) {
            let text = "Nothing about it was changed, but it needs a look. Trine keeps trying to start it.";
            return Ok((State::Failed, text.into()));
        }
        self.note(id, "Putting things back.");
        self.host
            .stop(name)
            .map_err(|e| format!("It can't be stopped, so nothing was put back: {e}"))?;
        let copy = copy_id(id);
        let Some(current) = current else {
            // It was new. There is no data yet that anyone could miss.
            self.host
                .erase(name)
                .map_err(|e| format!("What was installed can't be cleaned up: {e}"))?;
            return back("The app isn't installed.");
        };
        if self.host.has_copy(name, &copy) {
            self.host
                .restore(&current.manifest, &copy)
                .map_err(|e| format!("Its data can't be put back: {e}"))?;
            self.note(id, "Its data is back.");
        }
        if current.wanted {
            self.host
                .start(&self.launch(&current)?)
                .map_err(|e| format!("The version from before doesn't start: {e}"))?;
            if let Err(why) = self.wait_until_healthy(id, &current, false) {
                if hidden.was_healthy {
                    let text = format!("Everything is back as it was, but it doesn't work: {why}");
                    return Ok((State::Failed, text));
                }
                self.drop_copy(name, &copy);
                return back(&format!(
                    "Everything is back as it was. It wasn't healthy before either: {why}"
                ));
            }
        }
        // Its data is the same as the copy.
        self.drop_copy(name, &copy);
        back("Everything is back as it was.")
    }
    pub(crate) fn drop_copy(&self, app: &str, id: &str) {
        if self.host.has_copy(app, id)
            && let Err(e) = self.host.delete_copy(app, id)
        {
            eprintln!("The copy {id} of {app}: {e}");
        }
    }

    fn erase(&self, id: u64, app: &str, action: &Action) -> Result {
        // First, as it can fail: the disk may be unplugged. Then nothing here is gone yet.
        if matches!(action, Action::Erase { backup: true, .. }) {
            // A restart can resume an already-approved erase with a new
            // repository policy. Check again before touching the repository.
            if self.locked_backups()? {
                return Err("Backup deletion is locked. No data was erased.".into());
            }
            self.note(id, "Deleting its backups.");
            let to = self.repository()?.ok_or("Backups aren't set up.")?;
            self.host.open_backup(&to)?;
            self.host.forget_backups(&to, app)?;
            self.store.forget_remotes(app)?;
        }
        self.store
            .edit_change(id, |_, hidden| hidden.touched = true)?;
        if let Some(folder) = is_shared(app) {
            self.note(id, "Deleting its files.");
            self.host.erase_folder(folder)?;
        } else {
            self.note(id, "Deleting its data and copies.");
            self.host.stop(app)?;
            self.host.erase(app)?;
            self.store.forget_app(app)?;
        }
        lock(&self.seen).remove(app);
        let end = self.step("Erased.");
        self.store.finish(id, None, |change, hidden| {
            finish(change, hidden, State::Done, end);
        })
    }

    /// Deletes copies and images that nothing needs any more.
    fn tidy(&self, app: &str) -> Result {
        let old = self.store.copies(app)?;
        // Newest first.
        let by_changes: Vec<_> = old.into_iter().filter(|c| c.change.is_some()).collect();
        for (i, copy) in by_changes.iter().enumerate().skip(COPIES) {
            let older = by_changes.get(i + 1);
            let first_of_its_day = older.is_none_or(|o| o.at / 86400 != copy.at / 86400);
            if first_of_its_day && now() - copy.at < DAYS_KEPT {
                continue;
            }
            self.host.delete_copy(app, &copy.id)?;
            self.store.forget_copy(app, &copy.id)?;
        }
        self.tidy_images()
    }
    fn tidy_images(&self) -> Result {
        // Another change may just have fetched one that no record names yet.
        let Ok(_alone) = self.images.try_write() else {
            return Ok(());
        };
        let mut keep = vec![];
        for (name, app) in self.store.apps()? {
            let before = match self.store.change(app.last)? {
                Some((_, hidden)) => hidden.before,
                None => None,
            };
            let copies = self.store.copies(&name)?;
            for app in copies.iter().map(|c| &c.app).chain(&before).chain([&app]) {
                keep.extend(app.images.values().map(|image| image.digest.clone()));
            }
        }
        keep.sort();
        keep.dedup();
        self.host.keep_images(&keep)
    }

    /// Takes up what an engine that was killed left behind, then keeps an eye on the apps.
    pub fn wake(self: &Arc<Self>) -> Result {
        self.begin_backups()?;
        for name in self.store.apps()?.keys() {
            self.drop_copy(name, crate::backup::COPY);
        }
        for change in self.store.changes_in(State::Running)? {
            let name = change.app.clone().unwrap_or_default();
            let Some(held) = self.try_hold(&name, Some(change.id)) else {
                continue;
            };
            let engine = self.clone();
            std::thread::spawn(move || {
                engine.take_up(&change, &name);
                drop(held);
            });
        }
        if let Err(e) = guarded(|| self.tidy_images()) {
            eprintln!("Tidying up: {e}");
        }
        let engine = Arc::downgrade(self);
        std::thread::spawn(move || watch(&engine));
        Ok(())
    }
    fn take_up(self: &Arc<Self>, change: &Change, app: &str) {
        let _images = self.images.read().unwrap_or_else(|e| e.into_inner());
        let id = change.id;
        self.note(id, "Trine was stopped in the middle of this.");
        if let Some(kind) = Kind::of(&change.action) {
            return self.take_up_setting(change, kind);
        }
        match &change.action {
            Action::Plan {..} => self.end(id, State::Failed, "Plan interrupted. Inspect child changes for recovery. Remaining steps were not started."),
            Action::StorageQuota { .. } => self.end(id, State::Failed, "Quota change interrupted. Check readiness before proposing another change."),
            Action::RestoreDrill { .. } => self.settle(id, app, &change.action),
            // Another run does it. The apps are started again as their records say.
            Action::Backup => {
                if let Ok(apps) = self.store.apps() {
                    for name in apps.keys() {
                        self.drop_copy(name, &fetched_id(id));
                    }
                }
                self.end(
                    id,
                    State::Failed,
                    "Trine was stopped, so the backup isn't complete. It runs again by itself.",
                )
            }
            action if action.at_once() => self.end(
                id,
                State::Failed,
                "Trine was stopped in between. Ask for it again.",
            ),
            Action::RestoreIsolated { .. } => self.end(
                id,
                State::Failed,
                "Isolated recovery was interrupted. Inspect recovery_kit and retry restore_isolated for missing apps.",
            ),
            Action::Restore { .. } if is_shared(app).is_some() => self.end(
                id,
                State::Failed,
                "Not every file may be back. Ask for it again.",
            ),
            Action::RestoreBox { .. } => self.end(
                id,
                State::Failed,
                "Not every app may be back. Ask for `restore_box` again.",
            ),
            Action::Erase { .. } => {
                if let Err(why) = guarded(|| self.erase(id, app, &change.action)) {
                    self.note(id, &why);
                    self.settle(id, app, &change.action);
                }
            }
            // These only want the app to run, so they can go on.
            Action::Start { .. } | Action::Restart { .. } => {
                let done = guarded(|| {
                    let mut current = self.store.app(app)?.ok_or("The app is gone.")?;
                    let starts = !current.wanted;
                    current.wanted = true;
                    if !self.host.state(app)?.up {
                        self.host.start(&self.launch(&current)?)?;
                    }
                    self.store
                        .edit_change(id, |_, hidden| hidden.touched = true)?;
                    self.wait_until_healthy(id, &current, false)?;
                    if starts {
                        current.last = id;
                    }
                    let end = self.step("It is healthy.");
                    self.store
                        .finish(id, Some((app, &current, None)), |change, hidden| {
                            finish(change, hidden, State::Done, end);
                        })
                });
                if let Err(why) = done {
                    self.note(id, &why);
                    self.settle(id, app, &change.action);
                }
            }
            _ => {
                self.drop_copy(app, &fetched_id(id));
                self.settle(id, app, &change.action);
            }
        }
    }

    /// Gives a change without an app its final state.
    pub(crate) fn end(&self, id: u64, state: State, text: &str) {
        let end = self.step(text);
        while let Err(e) = self.store.finish(id, None, |change, hidden| {
            finish(change, hidden, state, end.clone());
        }) {
            eprintln!("Change {id}: {e} Trying again.");
            std::thread::sleep(self.timing.watch);
        }
    }

    /// Adds a step. One that can't be written down is no reason to stop halfway.
    pub(crate) fn note(&self, id: u64, text: &str) {
        let step = self.step(text);
        if let Err(e) = self.store.add_step(id, step, false) {
            eprintln!("Change {id}: {e}");
        }
    }
}
/// The copy a restore from the backup brings to the box for a moment.
fn fetched_id(change: u64) -> String {
    format!("f{change}")
}
fn finish(change: &mut Change, hidden: &mut Hidden, state: State, step: Step) {
    change.state = state;
    change.finished = Some(now());
    change.steps.push(step);
    if state != State::Done {
        hidden.before = None;
        hidden.was = None;
    }
}

/// What a log says about why an app ended. Nobody can read more of it once a new app is gone again.
pub(crate) fn last_words(lines: &[LogLine]) -> Vec<&str> {
    // What runs the app writes there too, when it ends. What the app wrote says more.
    let own = lines.iter().filter(|line| line.service.is_some());
    let mut said: Vec<_> = own.map(|line| line.text.as_str()).collect();
    if said.is_empty() {
        said = lines.iter().map(|line| line.text.as_str()).collect();
    }
    let last = said.split_off(said.len().saturating_sub(3));
    // The reason may have a long trail of calls after it.
    let reason = said.into_iter().rev().find(|text| {
        let small = text.to_ascii_lowercase();
        let bad = ["error", "exception", "fatal", "fail", "denied", "panic"];
        let trail = small.starts_with(char::is_whitespace)
            || small.starts_with("at ")
            || small.starts_with("---");
        !trail && bad.iter().any(|word| small.contains(word))
    });
    reason.into_iter().chain(last).collect()
}

//! Backups: the nightly run, what status says about them, and bringing apps back onto a new box.
//!
//! An app is stopped only while its disk is copied on the box. The copy is what goes to the backup,
//! with the app's record, which is all it takes to rebuild the app elsewhere.
use crate::{
    auth,
    engine::{Engine, Held},
    folders::{self, size_in},
    now,
    record::App,
    settings::Setting,
    sharing,
    work::{SPARE_MIB, guarded},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use trine_core::{
    api::{Actor, BackupState, Problem, State},
    config::{Backup, Config},
    home::{is_shared, shared},
    host::{Repository, Snapshot},
};

/// The copy of an app that is made for the backup and deleted after it.
pub const COPY: &str = "backup";
/// A backup older than this is overdue.
const OVERDUE: i64 = 2 * 86400;
const CHECK_EVERY: i64 = 7 * 86400;
/// After a run that didn't work, another is tried this much later.
const AGAIN: i64 = 4 * 3600;

pub(crate) const LEDGER: &str = "backup";
/// Leave time to check the apps before the first automatic backup stops them.
pub(crate) const CATCH_UP_GRACE: i64 = 300;
pub(crate) const PASSWORD: &str = "backup_password";
const SAVED: &str = "backup_password_saved";

type Result<T = ()> = std::result::Result<T, String>;

/// What Trine remembers about the backup.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Ledger {
    /// Since when there is a backup to keep up.
    pub since: i64,
    pub next: i64,
    pub last_good: Option<i64>,
    /// Why the last run didn't work at all.
    pub failed: Option<String>,
    pub skipped: BTreeMap<String, Skipped>,
    /// When part of the backup was last read back.
    pub checked: i64,
    /// Why that didn't work, and when.
    pub damaged: Option<(String, i64)>,
    /// What a `restore-box` still has to bring back, as in [`Box_`]. It stays on the backup's list
    /// until then.
    pub owed: BTreeMap<String, u64>,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Skipped {
    pub why: String,
    /// Since which run it has been left out.
    pub since: i64,
}
/// What is stored for the box as a whole.
#[derive(Serialize, Deserialize)]
struct Box_ {
    /// Each app, by the change that installed it. Shared folders have none.
    apps: BTreeMap<String, u64>,
    /// How this server treats the place. One that takes over must not delete what this one keeps.
    append_only: bool,
    vault: bool,
    locked_until: i64,
}

/// Some time between 01:00 and 05:00 on the night after `after`, local time.
fn next_night(after: i64) -> Result<i64> {
    let time = after as libc::time_t;
    // SAFETY: `localtime_r` fills the zeroed structure from a value that lives through the call.
    let local = unsafe {
        let mut local: libc::tm = std::mem::zeroed();
        libc::localtime_r(&time, &mut local);
        local
    };
    let midnight = after
        - i64::from(local.tm_hour) * 3600
        - i64::from(local.tm_min) * 60
        - i64::from(local.tm_sec);
    let spread = u32::from_le_bytes(auth::random()?) % (4 * 3600);
    Ok(midnight + 86400 + 3600 + i64::from(spread))
}

/// Six groups of four, without letters and digits that look alike, to be written down.
fn new_password() -> Result<String> {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let bytes = auth::random::<24>()?;
    let text: Vec<u8> = bytes.iter().map(|b| LETTERS[usize::from(b % 32)]).collect();
    let groups: Vec<_> = text
        .chunks(4)
        .map(|g| String::from_utf8_lossy(g).into_owned())
        .collect();
    Ok(groups.join("-"))
}

/// Such as `1 app` and `3 apps`.
pub(crate) fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}
/// An app's record from the backup, if it is one that Trine could have written for that app. Who has
/// the password can write anything there.
fn record_of(name: &str, text: &str) -> Result<App> {
    let app: App =
        serde_json::from_str(text).map_err(|e| format!("its record can't be read: {e}"))?;
    let check = app.manifest.check();
    if app.manifest.name != name || check.is_err() {
        return Err("its record isn't one of this app".into());
    }
    Ok(app)
}

impl Engine {
    pub(crate) fn ledger(&self) -> Result<Ledger> {
        let text = self.store.get(LEDGER)?;
        Ok(text
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default())
    }
    /// Only one of a backup and a restore runs at a time, so nobody else writes it meanwhile.
    pub(crate) fn save_ledger(&self, ledger: &Ledger) -> Result {
        let text = serde_json::to_string(ledger).map_err(|e| e.to_string())?;
        self.store.set(LEDGER, Some(&text))
    }

    /// Made the first time it is needed.
    pub(crate) fn backup_password(&self) -> Result<String> {
        if let Some(password) = self.store.get(PASSWORD)? {
            return Ok(password);
        }
        let password = new_password()?;
        self.store.set(PASSWORD, Some(&password))?;
        Ok(password)
    }
    pub(crate) fn password_saved(&self) -> Result {
        self.store.set(SAVED, Some("yes"))
    }

    /// Where backups go, with what opens it.
    pub(crate) fn repository(&self) -> Result<Option<Repository>> {
        let config = self.config();
        let Some(backup) = &config.backup else {
            return Ok(None);
        };
        self.repository_of(backup, self.backup_password()?)
            .map(Some)
    }

    /// Writes down when it began, so that a backup that never works is overdue one day.
    pub(crate) fn begin_backups(&self) -> Result {
        if self.config().backup.is_none() {
            return Ok(());
        }
        self.backup_password()?;
        let mut ledger = self.ledger()?;
        if ledger.since == 0 {
            ledger.since = now();
            ledger.next = ledger.since;
            self.save_ledger(&ledger)?;
        }
        Ok(())
    }

    /// Starts the nightly backup when it is time. A box that was off catches up.
    pub(crate) fn backup_if_due(self: &Arc<Self>) -> Result {
        if self.config().backup.is_none()
            || self.started.elapsed() < self.timing.catch_up
            || self.ledger()?.next > now()
        {
            return Ok(());
        }
        // It fails when one runs already.
        let _ = self.propose(
            Actor::Trine,
            &trine_core::api::Action::Backup,
            "The nightly backup.",
            &BTreeMap::new(),
        );
        Ok(())
    }

    pub(crate) fn backup_state(&self) -> Result<Option<BackupState>> {
        let config = self.config();
        let Some(backup) = &config.backup else {
            return Ok(None);
        };
        let ledger = self.ledger()?;
        // Another app may have had that name before, and its copies don't help this one.
        let mut copied = BTreeMap::new();
        let (apps, folders) = (self.store.apps()?, self.host.folders()?);
        for (name, born, at) in self.store.newest_remotes()? {
            let here = match is_shared(&name) {
                Some(folder) => folders.contains_key(folder),
                None => apps.get(&name).is_some_and(|app| app.born == born),
            };
            if here {
                copied.insert(name, at);
            }
        }
        Ok(Some(BackupState {
            copied,
            to: backup.to.clone(),
            called: backup.called.clone(),
            last_good: ledger.last_good,
            next: (ledger.next > 0).then_some(ledger.next),
            skipped: ledger
                .skipped
                .into_iter()
                .map(|(app, skipped)| (app, skipped.why))
                .collect(),
            failed: ledger.failed,
            password_saved: self.store.get(SAVED)?.is_some(),
        }))
    }

    pub(crate) fn backup_problems(
        &self,
        apps: &BTreeMap<String, App>,
        checks: &crate::store::Checks,
    ) -> Result<Vec<Problem>> {
        let mut out = vec![];
        for (name, app) in apps
            .iter()
            .filter(|(_, app)| checks.recovery.contains(&app.born))
        {
            let Some((hours, set_at)) = self.store.recovery_target(app)? else {
                continue;
            };
            let last = self
                .in_backup(app)
                .map_err(|e| e.message)?
                .first()
                .map(|c| c.at);
            let deadline = last.map(|at| at.saturating_add(i64::from(hours) * 3600));
            if deadline.is_none_or(|due| due < now()) {
                out.push(Problem{
                    app:Some(name.clone()),
                    text:format!("There is no backup of {name} within your {hours}-hour target. Check the destination and back up now."),
                    since:deadline.unwrap_or(set_at).max(set_at),
                });
            }
        }
        let config = self.config();
        let Some(target) = &config.backup else {
            return Ok(out);
        };
        if !self.simulated {
            let space = self.backup_space(target, false);
            if space["ready"] == false
                && let Some(reason) = space["reason"].as_str()
            {
                out.push(Problem {
                    app: None,
                    text: format!("Backups can't go to {} now. {reason}", target.called),
                    since: now(),
                });
            }
        }
        let ledger = self.ledger()?;
        let days = |since: i64| (now() - since) / 86400;
        let good = ledger.last_good.unwrap_or(ledger.since);
        if good > 0 && now() - good > OVERDUE {
            let why = ledger.failed.as_deref().unwrap_or("");
            out.push(Problem {
                app: None,
                text: format!(
                    "Nothing was backed up for {} days. {why} Look at the drive or address, then run a backup.",
                    days(good)
                ),
                since: good,
            });
        } else {
            for (name, skipped) in &ledger.skipped {
                let what = match is_shared(name) {
                    Some(folder) => format!("The shared folder {folder}"),
                    None if apps.contains_key(name) => "It".into(),
                    None => continue,
                };
                if now() - skipped.since > OVERDUE {
                    out.push(Problem {
                        app: Some(name.clone()).filter(|name| apps.contains_key(name)),
                        text: format!(
                            "{what} wasn't backed up for {} days. {}",
                            days(skipped.since),
                            skipped.why
                        ),
                        since: skipped.since,
                    });
                }
            }
        }
        if let Some((why, since)) = ledger.damaged {
            out.push(Problem {
                app: None,
                text: format!(
                    "The backup failed its check, so a restore from it may not work. {why} Run `restic check` on it, or have backups go to another place with `backup_to`."
                ),
                since,
            });
        }
        Ok(out)
    }

    /// Waits for whatever else is being done to the app.
    pub(crate) fn lock_for(self: &Arc<Self>, app: &str, change: u64) -> Result<Held> {
        let start = Instant::now();
        loop {
            if let Some(held) = self.try_hold(app, Some(change)) {
                return Ok(held);
            }
            if start.elapsed() >= self.timing.lock_wait {
                return Err("A change was being made to it.".into());
            }
            std::thread::sleep(self.timing.look);
        }
    }
    /// Says how far something is in one step that is replaced, a few times a second at most.
    pub(crate) fn progress<'a>(&'a self, id: u64, label: String) -> impl Fn(&str) + 'a {
        let said = Cell::new(None::<Instant>);
        move |progress: &str| {
            let last = said.get();
            if last.is_none_or(|at| at.elapsed() > Duration::from_millis(500)) {
                said.set(Some(Instant::now()));
                let step = self.step(&format!("{label}: {progress}"));
                let _ = self.store.add_step(id, step, last.is_some());
            }
        }
    }

    /// Carries out a `backup` change and writes down how it went.
    pub(crate) fn run_backup(self: &Arc<Self>, id: u64) {
        let done = guarded(|| self.back_up_all(id));
        let noted = (|| {
            let mut ledger = self.ledger()?;
            let next = next_night(now())?;
            match &done {
                Ok(_) => {
                    ledger.last_good = Some(now());
                    ledger.failed = None;
                    ledger.next = next;
                }
                Err(why) => {
                    ledger.failed = Some(self.cut(why));
                    ledger.next = next.min(now() + AGAIN);
                }
            }
            self.save_ledger(&ledger)
        })();
        if let Err(e) = noted {
            eprintln!("Change {id}: {e}");
        }
        match done {
            Ok(text) => self.end(id, State::Done, &text),
            Err(why) => self.end(id, State::Failed, &why),
        }
    }

    fn check_if_due(&self, id: u64, to: &Repository, ledger: &mut Ledger) -> Result {
        if now() - ledger.checked < CHECK_EVERY && ledger.damaged.is_none() {
            return Ok(());
        }
        self.note(id, "Reading a part of the backup back to check it.");
        ledger.checked = now();
        if let Err(why) = self.host.check_backup(to) {
            let since = ledger
                .damaged
                .as_ref()
                .map_or_else(now, |(_, since)| *since);
            let why = self.cut(&why);
            ledger.damaged = Some((why.clone(), since));
            self.save_ledger(ledger)?;
            return Err(format!(
                "The backup check failed. Keeping all snapshots. {why}"
            ));
        }
        ledger.damaged = None;
        self.save_ledger(ledger)
    }

    fn back_up_all(self: &Arc<Self>, id: u64) -> Result<String> {
        let to = self.repository()?.ok_or("Backups aren't set up.")?;
        if trine_host::vault::enabled(&to) {
            trine_host::vault::inspect(&to)?.allowance(false)?;
        }
        let setting = self.config().backup.clone().unwrap_or_default();
        self.note(id, &format!("Opening {}.", setting.called));
        self.host.open_backup(&to)?;
        let apps = self.store.apps()?;
        let mut ledger = self.ledger()?;
        // Check existing history before writing or pruning. Otherwise restic
        // can forget the very snapshot whose missing pack we need to report.
        let first = ledger.last_good.is_none() && ledger.damaged.is_none();
        if !first {
            self.check_if_due(id, &to, &mut ledger)?;
        }
        let mut folders = self.host.folders()?;
        folders.retain(|name, _| !sharing::left_out(&apps, name));
        let mut listed = ledger.owed.clone();
        listed.extend(apps.iter().map(|(name, app)| (name.clone(), app.born)));
        listed.extend(folders.keys().map(|name| (shared(name), 0)));
        // An empty box would hide the apps of an earlier one from `restore-box`.
        if !listed.is_empty() {
            let record = serde_json::to_string(&Box_ {
                apps: listed,
                append_only: setting.append_only,
                vault: setting.vault,
                locked_until: self.backup_lock()?,
            })
            .map_err(|e| e.to_string())?;
            self.host.back_up(&to, None, &record, &|_| {})?;
        }

        // Give small backups a chance even if a large one could consume
        // nearly everything. Retry previous skips after the other apps. What apps share
        // comes last, because it has the big files.
        let of_apps = apps.iter().map(|(name, app)| {
            let size = app.used_mib.unwrap_or(app.manifest.disk.mib.into());
            (false, size, name.clone())
        });
        let of_folders = folders.iter().map(|(name, room)| {
            let size = room.used_mib.unwrap_or(room.size_mib);
            (true, size, shared(name))
        });
        let mut order: Vec<_> = of_apps.chain(of_folders).collect();
        ledger
            .skipped
            .retain(|name, _| order.iter().any(|(.., one)| one == name));
        order.sort_by_key(|(folder, size, name)| {
            (ledger.skipped.contains_key(name), *folder, *size)
        });
        let all = order.len();
        // Whose older backups may go. Not those of an app that may have damaged data.
        let mut prune = vec![None];
        for (.., name) in &order {
            let done = guarded(|| match is_shared(name) {
                Some(folder) => self.back_up_folder(id, &to, folder).map(|()| true),
                None => self.back_up_app(id, &to, name),
            });
            match done {
                Ok(sound) => {
                    ledger.skipped.remove(name);
                    if sound {
                        prune.push(Some(name.clone()));
                    }
                }
                Err(why) => {
                    let why = self.cut(&why);
                    self.note(id, &format!("{name} was left out: {why}"));
                    let since = ledger.skipped.get(name).map_or_else(now, |s| s.since);
                    ledger.skipped.insert(name.clone(), Skipped { why, since });
                    self.save_ledger(&ledger)?;
                    // Without a place to send it to, the others needn't stop for a copy.
                    self.host.open_backup(&to)?;
                }
            }
        }
        self.save_ledger(&ledger)?;
        if all > 0 && ledger.skipped.len() == all {
            let why = ledger.skipped.values().next().map_or("", |s| &s.why);
            return Err(format!("Nothing could be backed up. {why}"));
        }

        if first {
            self.check_if_due(id, &to, &mut ledger)?;
        }
        if self.locked_backups()? {
            self.note(id, "Backup lock active. Keeping all repository snapshots.");
        } else {
            self.note(id, "Letting go of old backups.");
            if let Err(why) = self.host.prune_backups(&to, &prune) {
                self.note(id, &format!("Old backups weren't removed: {why}"));
            }
        }
        self.list_backups(&to)?;

        let (folders, apps): (Vec<_>, Vec<_>) = order
            .iter()
            .map(|(.., name)| name)
            .filter(|name| !ledger.skipped.contains_key(*name))
            .partition(|name| is_shared(name).is_some());
        let what = match (apps.len(), folders.len()) {
            (0, 0) => {
                return Ok("There is no app to back up yet. The place for backups works.".into());
            }
            (n, 0) => count(n, "app"),
            (0, n) => count(n, "shared folder"),
            (n, m) => format!("{} and {}", count(n, "app"), count(m, "shared folder")),
        };
        let mut text = format!("Backed up {what}.");
        if !ledger.skipped.is_empty() {
            let names: Vec<_> = ledger.skipped.keys().map(String::as_str).collect();
            text.push_str(&format!(" Left out: {}.", names.join(", ")));
        }
        Ok(text)
    }

    /// Says whether its older backups may be removed.
    fn back_up_app(self: &Arc<Self>, id: u64, to: &Repository, name: &str) -> Result<bool> {
        let held = self.lock_for(name, id)?;
        let Some(app) = self.store.app(name)? else {
            return Ok(false);
        };
        let record = serde_json::to_string(&app).map_err(|e| e.to_string())?;
        self.drop_copy(name, COPY);
        let running = self.host.state(name)?;
        let used = running
            .vitals
            .as_ref()
            .map(|v| {
                let used = v.disk_total_mib.saturating_sub(v.disk_free_mib);
                used.min(app.manifest.disk.mib.into())
            })
            .or(app.used_mib);
        if self.simulated {
            let disk = self.host.facts()?.disk;
            let free = disk.total_mib.saturating_sub(disk.used_mib);
            let size = used.unwrap_or(app.manifest.disk.mib.into());
            if size.saturating_add(SPARE_MIB) > free {
                return Err(format!(
                    "There isn't room on the box to copy it first: that takes up to {size} MiB, and {free} MiB are free."
                ));
            }
        } else {
            if trine_host::vault::enabled(to) {
                trine_host::vault::inspect(to)?.allowance(true)?;
            }
            trine_host::backup::before_copy(&to.to, &self.paths.state, name, used)?;
        }
        let sound = !app.wanted || self.look(&app.manifest, &running).is_ok();

        self.note(id, &format!("Copying {name}."));
        if running.up {
            self.forget_seen(name);
            self.host.stop(name)?;
        }
        let copied = guarded(|| self.host.copy(name, COPY));
        // Whether or not the copy worked.
        if running.up
            && app.wanted
            && let Err(why) = guarded(|| self.host.start(&self.launch(&app)?))
        {
            self.note(
                id,
                &format!("{name} didn't start again: {why} Trine keeps trying."),
            );
        }
        drop(held);
        if let Err(why) = copied {
            self.drop_copy(name, COPY);
            return Err(why);
        }

        self.note(id, &format!("Sending {name} to the backup."));
        let progress = self.progress(id, format!("Sending {name} to the backup"));
        let sent = guarded(|| {
            self.host
                .back_up(to, Some((name, COPY)), &record, &progress)
        });
        self.drop_copy(name, COPY);
        let snapshot = sent?;
        self.store.put_remote(&snapshot, name, now(), &record)?;
        if self.locked_backups()? {
            let _held = self.lock_for(name, id)?;
            self.verify_snapshot(id, to, &snapshot, &app)?;
            self.note(
                id,
                &format!("Read back {name} and discarded its test disk."),
            );
        }
        Ok(sound)
    }

    /// Makes what Trine knows of the backup match what is in it.
    pub(crate) fn list_backups(&self, to: &Repository) -> Result {
        let found = self.host.backups(to)?;
        let known = self.store.remote_ids()?;
        if self.locked_backups()? && known.iter().any(|id| !found.iter().any(|s| s.id == *id)) {
            return Err("A protected snapshot is missing. Check the repository and independent storage retention.".into());
        }
        for gone in known
            .iter()
            .filter(|id| !found.iter().any(|s| s.id == **id))
        {
            self.store.forget_remote(gone)?;
        }
        for snapshot in found.iter().filter(|s| !known.contains(&s.id)) {
            if let Some(app) = &snapshot.app {
                let record = self.host.backup_record(to, &snapshot.id)?;
                let right = match is_shared(app) {
                    Some(folder) => size_in(folder, &record).is_ok(),
                    None => record_of(app, &record).is_ok(),
                };
                // One that isn't right is not offered to restore from.
                if right {
                    self.store
                        .put_remote(&snapshot.id, app, snapshot.at, &record)?;
                }
            }
        }
        Ok(())
    }

    /// Brings back every app from a backup.
    pub(crate) fn run_restore_box(self: &Arc<Self>, id: u64, from: &Backup, password: &str) {
        let done = guarded(|| self.restore_all(id, from, password));
        match done {
            Ok((true, text)) => self.end(id, State::Done, &text),
            Ok((false, text)) => self.end(id, State::Failed, &text),
            Err(why) => self.end(id, State::Failed, &why),
        }
    }

    /// Says whether everything is back and healthy.
    fn restore_all(
        self: &Arc<Self>,
        id: u64,
        from: &Backup,
        password: &str,
    ) -> Result<(bool, String)> {
        self.note(id, &format!("Looking in {}.", from.called));
        let to = &self.repository_of(from, password.into())?;
        let mut found = self.host.backups(to)?;
        found.sort_by_key(|s| std::cmp::Reverse(s.at));
        let box_ = found
            .iter()
            .find(|s| s.app.is_none())
            .ok_or("There is no backup of a Trine server there.")?;
        let listed: Box_ = serde_json::from_str(&self.host.backup_record(to, &box_.id)?)
            .map_err(|e| format!("The backup's list of apps can't be read: {e}"))?;

        // It opened, so this is the password to go on with.
        self.store.set(PASSWORD, Some(&to.password))?;
        self.password_saved()?;
        self.extend_backup_lock(listed.locked_until)?;
        let goes_there = |config: &Config| config.backup.as_ref().is_some_and(|b| b.to == from.to);
        if !goes_there(&self.config()) {
            let kept = Backup {
                append_only: listed.append_only,
                vault: listed.vault,
                ..from.clone()
            };
            self.save_setting(id, Setting::Backup(Some(kept)))?;
            self.store.forget_all_remote()?;
            self.start_ledger(&found)?;
        }
        let present = self.store.apps()?;
        let mut ledger = self.ledger()?;
        // A folder can be here in part, so only this tells whether it still has to come.
        let again = std::mem::take(&mut ledger.owed);
        let missing: BTreeMap<_, _> = listed
            .apps
            .into_iter()
            .filter(|(name, born)| match is_shared(name) {
                Some(_) => again.is_empty() || again.contains_key(name),
                None => present.get(name).is_none_or(|app| app.born != *born),
            })
            .collect();
        ledger.owed = missing.clone();
        self.save_ledger(&ledger)?;

        let mut back = vec![];
        let mut lost = vec![];
        let (folders, missing): (BTreeMap<_, _>, BTreeMap<_, _>) = missing
            .into_iter()
            .partition(|(name, _)| is_shared(name).is_some());
        // First, or an app would forget what it knows of files that aren't there.
        for name in folders.keys() {
            let folder = is_shared(name).unwrap_or_default();
            match guarded(|| self.fetch_newest_folder(id, to, &found, folder)) {
                Ok(()) => {
                    ledger.owed.remove(name);
                    self.save_ledger(&ledger)?;
                }
                Err(why) => lost.push(format!("the shared folder {folder}: {}", self.cut(&why))),
            }
        }
        for (name, born) in &missing {
            if present.contains_key(name) {
                lost.push(format!("{name}: there is another app with that name here"));
                continue;
            }
            let waits = |app: &App| {
                let mut all = folders::here(app);
                all.find(|folder| ledger.owed.contains_key(&shared(folder)))
                    .cloned()
            };
            match self.newest_of(to, &found, name, *born) {
                Ok((snapshot, app)) => match waits(&app) {
                    Some(folder) => {
                        lost.push(format!("{name}: it needs the shared folder {folder}"))
                    }
                    None => back.push((name.clone(), snapshot, app)),
                },
                Err(why) => lost.push(format!("{name}: {why}")),
            }
        }
        // An app that provides something comes before those that use it.
        let mut ordered: Vec<(String, Snapshot, App)> = vec![];
        while !back.is_empty() {
            let next = back
                .iter()
                .position(|(_, _, app)| {
                    app.links
                        .values()
                        .all(|link| !back.iter().any(|(name, ..)| *name == link.app))
                })
                .unwrap_or(0);
            ordered.push(back.remove(next));
        }
        // So that new changes don't get the numbers these apps go by.
        let highest = ordered.iter().map(|(_, _, app)| app.born.max(app.last));
        self.store.reserve_changes(highest.max().unwrap_or(0))?;

        let isolated = self.store.change(id)?.is_some_and(|(c, _)| {
            matches!(c.action, trine_core::api::Action::RestoreIsolated { .. })
        });
        let mut unwell = vec![];
        let mut brought = 0;
        for (name, snapshot, app) in ordered {
            match guarded(|| self.restore_app(id, to, &name, &snapshot, app, isolated)) {
                Ok(healthy) => {
                    brought += 1;
                    ledger.owed.remove(&name);
                    self.save_ledger(&ledger)?;
                    if let Err(why) = healthy {
                        unwell.push(format!("{name}: {why}"));
                    }
                }
                Err(why) => lost.push(format!("{name}: {}", self.cut(&why))),
            }
        }
        self.list_backups(to)?;

        let mut text = format!("Brought back {brought} of {} apps.", missing.len());
        if !folders.is_empty() {
            let owed = folders
                .keys()
                .filter(|name| ledger.owed.contains_key(*name));
            let here = folders.len() - owed.count();
            text.push_str(&format!(
                " And {here} of {}.",
                count(folders.len(), "shared folder")
            ));
        }
        if !unwell.is_empty() {
            text.push_str(&format!(" Not healthy yet: {}.", unwell.join("; ")));
        }
        if !lost.is_empty() {
            let retry = if isolated {
                "Retry restore_isolated to recover the missing apps without reconnecting them."
            } else {
                "For these, ask for `restore_box` again."
            };
            text.push_str(&format!(" Not brought back: {}. {retry}", lost.join("; ")));
        }
        Ok((unwell.is_empty() && lost.is_empty(), text))
    }

    /// The newest backup of the app that was installed by that change.
    fn newest_of(
        &self,
        to: &Repository,
        newest_first: &[Snapshot],
        name: &str,
        born: u64,
    ) -> Result<(Snapshot, App)> {
        for snapshot in newest_first
            .iter()
            .filter(|s| s.app.as_deref() == Some(name))
        {
            let record = self.host.backup_record(to, &snapshot.id)?;
            if let Ok(app) = record_of(name, &record)
                && app.born == born
            {
                return Ok((snapshot.clone(), app));
            }
        }
        Err("there is no backup of its data".into())
    }

    /// An error leaves no trace of the app. Once it is here, the result says whether it is healthy.
    fn restore_app(
        self: &Arc<Self>,
        id: u64,
        to: &Repository,
        name: &str,
        snapshot: &Snapshot,
        mut app: App,
        isolated: bool,
    ) -> Result<Result> {
        let _held = self.lock_for(name, id)?;
        app.images = self.images_of(id, &app)?;
        self.note(id, &format!("Fetching the data of {name}."));
        self.drop_copy(name, COPY);
        let brought = self
            .host
            .fetch_back(to, &snapshot.id, &app.manifest, COPY)
            .and_then(|converted| {
                if converted {
                    self.note(id, &format!("Converted {name}'s kept folders to the local storage format. The repository is unchanged."));
                }
                self.host.restore(&app.manifest, COPY)
            });
        self.drop_copy(name, COPY);
        brought?;
        app.last = id;
        self.store.remember_secrets(name, &app)?;
        // Removed apps retain their data without running. They cannot be
        // checked or reconnected, so never block a replacement's backups on them.
        if isolated && !app.removed {
            self.stage_recovery(name, &mut app)?;
        } else {
            self.store.put_app(name, &app)?;
        }
        if !app.wanted || app.removed {
            return Ok(Ok(()));
        }
        self.note(id, &format!("Starting {name}."));
        Ok(self
            .launch(&app)
            .and_then(|launch| self.host.start(&launch))
            .and_then(|()| self.wait_until_healthy(id, &app, false)))
    }
}

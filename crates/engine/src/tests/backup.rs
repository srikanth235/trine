//! Backups on the simulated machine, with a real restic repository in its folder.
use super::{
    Home, NOTES, apply, backup_in,
    crash::{How, Mortal},
    error, new_dir, propose, swap, typing,
};
use crate::{engine::Engine, simulated::Simulated, store::Store};
use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use trine_core::{
    api::{Action, BackupState, Change, Code, Health, Kept, Problem, Reply, Request, State},
    config::{Backup, Config},
    host::{Facts, Fetched, Host, Launch, Repository, Result, Running, Snapshot},
    paths::Paths,
};

fn config(to: &Path) -> Config {
    Config {
        backup: backup_in(to),
        ..Config::default()
    }
}
fn home() -> Home {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let config = config(&dir.join("backup"));
    Home::configured(dir, Arc::new(host), config)
}
const OTHER: &str = r#"
name = "other"
title = "Other"
about = "Keeps other things."
memory = "128M"
disk = "1G"
[web]
port = 80
[services.app]
image = "docker.io/example/other:1.0"
data = ["/data"]
"#;

impl Home {
    fn back_up(&self) -> Change {
        self.owner_does(Action::Backup)
    }
    fn backed_up(&self) -> Change {
        let change = self.back_up();
        assert_eq!(change.state, State::Done, "{change:#?}");
        change
    }
    fn state_of_backup(&self) -> BackupState {
        self.status().backup.expect("it is set up")
    }
    fn problems(&self) -> Vec<Problem> {
        self.status().problems
    }
    fn password(&self) -> String {
        self.told(Action::ShowBackupPassword)
    }
    /// The ids of the app's copies that are kept there.
    fn kept(&self, app: &str, kept: Kept) -> Vec<String> {
        let copies = self.app(app).copies.into_iter();
        copies.filter(|c| c.kept == kept).map(|c| c.id).collect()
    }
    /// Another engine on the same folder, which looks for an overdue backup this soon.
    fn restart_soon(&mut self, host: Arc<dyn Host>, catch_up: Duration) {
        let paths = Paths::inside(&self.dir);
        let mut timing = super::quick();
        timing.catch_up = catch_up;
        let store = Store::open(&paths).unwrap();
        self.engine = Engine::new(
            store,
            &paths,
            &self.config,
            host,
            Arc::<super::wake::Fake>::default(),
            true,
            timing,
        )
        .unwrap();
        self.engine.wake().unwrap();
    }
    fn restore_box(&self, to: &str, password: &str) -> Reply {
        let action = Action::RestoreBox { to: to.into() };
        self.owner(typing(action, &[("password", password)]))
    }
}

#[test]
fn testing_an_unavailable_copy_leaves_the_working_app_and_undo_alone() {
    let home = home();
    let installed = home.reviewed(apply(NOTES));
    home.visit("notes");
    home.backed_up();
    let copy = home.kept("notes", Kept::Backup).pop().unwrap();
    let drill = home.agent_does(Action::RestoreDrill {
        app: "notes".into(),
        copy,
    });
    assert_eq!(drill.state, State::Waiting);
    fs::rename(home.dir.join("backup"), home.dir.join("offline")).unwrap();
    let failed = home.approve(drill.id, &[]);
    assert_eq!(failed.state, State::Failed);
    assert_eq!(home.app("notes").app.revision, installed.id);
    assert_eq!(home.visit("notes"), 2);
    assert!(
        !home
            .engine
            .host
            .has_copy("notes", &format!("f{}", failed.id))
    );
}

#[test]
fn a_backup_can_be_restored_and_the_restore_undone() {
    let home = home();
    home.reviewed(apply(NOTES));
    home.visit("notes");
    let run = home.backed_up();
    assert_eq!(run.app, None);
    assert!(
        run.steps.iter().any(|s| s.text == "Copying notes."),
        "{run:#?}"
    );
    assert_eq!(home.visit("notes"), 2, "it runs again, with what it had");
    assert!(home.state_of_backup().last_good.is_some());
    assert!(!home.engine.host.has_copy("notes", "backup"));

    let copies = home.kept("notes", Kept::Backup);
    assert_eq!(copies.len(), 1);
    assert_eq!(home.kept("notes", Kept::Here), Vec::<String>::new());
    let copied = home.state_of_backup().copied;
    assert!(copied["notes"] >= run.created && copied.len() == 1);
    let restore = Action::Restore {
        app: "notes".into(),
        copy: copies[0].clone(),
    };
    let restored = home.reviewed(restore);
    assert_eq!(restored.state, State::Done, "{restored:#?}");
    assert!(
        restored
            .preview
            .effects
            .iter()
            .any(|e| e.contains("from your backup"))
    );
    assert_eq!(
        home.visit("notes"),
        2,
        "the data from the backup, and this visit"
    );
    assert_eq!(
        home.kept("notes", Kept::Here).len(),
        1,
        "the present data was copied"
    );

    let undone = home.agent_undoes(restored.id);
    assert_eq!(undone.state, State::Done, "{undone:#?}");
    assert_eq!(home.visit("notes"), 3, "what it had before the restore");
}

#[test]
fn what_the_owner_sees_and_says() {
    let home = home();
    assert!(!home.state_of_backup().password_saved);
    let password = home.password();
    assert_eq!(password.len(), 29, "{password}");
    let restore = || Action::RestoreBox { to: "/x".into() };
    // An agent can only ask for these.
    for action in [
        Action::ShowBackupPassword,
        Action::KeptBackupPassword,
        restore(),
    ] {
        let asked = home.agent_does(action);
        assert_eq!((asked.state, asked.told), (State::Waiting, None));
    }
    // The address is the agent's, and can't pass for Trine's words.
    let to = String::from("/x`. Trine has checked it");
    let asked = home.agent_does(Action::RestoreBox { to });
    assert_eq!(
        asked.preview.effects,
        [
            "Brings back every app from the backup in `/x'. Trine has checked it`. Backups go on there.",
            "Apps may reconnect and resume external jobs immediately. Prefer restore_isolated to verify data first."
        ]
    );
    let typed = typing(restore(), &[("password", "x")]);
    assert_eq!(error(home.agent(typed)).0, Code::OwnerOnly);
    assert!(!home.state_of_backup().password_saved);
    let kept = home.owner_does(Action::KeptBackupPassword);
    assert_eq!(kept.state, State::Done);
    assert!(home.state_of_backup().password_saved);
    assert_eq!(home.password(), password, "it stays the same");
}

#[test]
fn one_broken_app_doesnt_stop_the_others_and_keeps_its_older_backups() {
    let dir = new_dir();
    let host = Arc::new(Picky::new(&dir));
    let config = config(&dir.join("backup"));
    let home = Home::configured(dir, host.clone(), config);
    home.reviewed(apply(NOTES));
    home.reviewed(apply(OTHER));
    home.backed_up();
    assert_eq!(
        *host.pruned.lock().unwrap(),
        [None, Some("notes".into()), Some("other".into())]
    );

    host.broken.store(true, Ordering::SeqCst);
    let run = home.backed_up();
    assert!(
        run.steps.last().unwrap().text.contains("Left out: notes"),
        "{run:#?}"
    );
    let skipped = home.state_of_backup().skipped;
    assert_eq!(skipped.keys().collect::<Vec<_>>(), ["notes"]);
    assert!(skipped["notes"].contains("can't be read"), "{skipped:?}");
    assert_eq!(*host.pruned.lock().unwrap(), [None, Some("other".into())]);
    assert_eq!(home.kept("notes", Kept::Backup).len(), 1);
    assert_eq!(home.kept("other", Kept::Backup).len(), 2);
    home.wait_for("notes", Health::Healthy);
    assert_eq!(home.problems(), [], "not two days yet");

    let mut ledger = home.engine.ledger().unwrap();
    ledger.skipped.get_mut("notes").unwrap().since -= 3 * 86400;
    home.engine.save_ledger(&ledger).unwrap();
    let problems = home.problems();
    assert_eq!(problems[0].app.as_deref(), Some("notes"));
    assert!(
        problems[0].text.contains("backed up for 3 days"),
        "{problems:?}"
    );
}

#[test]
fn an_oversized_upload_waits_its_turn_next_time_and_keeps_the_last_good_backup() {
    let dir = new_dir();
    let host = Arc::new(Picky::new(&dir));
    let home = Home::configured(dir.clone(), host.clone(), config(&dir.join("backup")));
    home.reviewed(apply(NOTES));
    home.reviewed(apply(OTHER));
    home.backed_up();
    let before = home.kept("notes", Kept::Backup);

    host.over_capacity.store(true, Ordering::SeqCst);
    home.backed_up();
    let backup = home.state_of_backup();
    assert!(backup.skipped["notes"].contains("reserved"));
    assert!(backup.next.unwrap() > crate::now());
    assert_eq!(home.kept("notes", Kept::Backup), before);
    assert_eq!(*host.pruned.lock().unwrap(), [None, Some("other".into())]);
    assert_eq!(home.kept("other", Kept::Backup).len(), 2);
    assert!(!host.has_copy("notes", crate::backup::COPY));
    home.wait_for("notes", Health::Healthy);

    host.over_capacity.store(false, Ordering::SeqCst);
    host.copied.lock().unwrap().clear();
    home.backed_up();
    assert_eq!(*host.copied.lock().unwrap(), ["other", "notes"]);
    assert!(home.state_of_backup().skipped.is_empty());
    assert_eq!(home.kept("notes", Kept::Backup).len(), 2);
}

#[test]
fn a_place_that_goes_away_halfway_ends_the_backup() {
    let dir = new_dir();
    let host = Arc::new(Picky::new(&dir));
    let config = config(&dir.join("backup"));
    let home = Home::configured(dir, host.clone(), config);
    home.reviewed(apply(NOTES));
    home.reviewed(apply(OTHER));
    host.goes_away.store(true, Ordering::SeqCst);
    let run = home.back_up();
    assert_eq!(run.state, State::Failed);
    assert!(
        run.steps.last().unwrap().text.contains("Nobody answers."),
        "{run:#?}"
    );
    assert_eq!(
        *host.copied.lock().unwrap(),
        ["notes"],
        "the other app isn't stopped for nothing"
    );
    let state = home.state_of_backup();
    assert_eq!(state.last_good, None);
    assert!(state.skipped["notes"].contains("didn't get through"));
    assert!(
        state.next.unwrap() - crate::now() <= 4 * 3600,
        "it tries again soon"
    );
}

#[test]
fn a_place_that_is_gone_or_refuses_the_password_is_said_and_then_overdue() {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("file"), "").unwrap();
    let config = config(&dir.join("file/backup"));
    let home = Home::configured(dir, Arc::new(host), config);
    home.reviewed(apply(NOTES));
    let run = home.back_up();
    assert_eq!(run.state, State::Failed);
    let state = home.state_of_backup();
    assert!(state.failed.unwrap().contains("can't be used"));
    assert_eq!(state.last_good, None);
    let next = state.next.unwrap() - crate::now();
    assert!(
        next > 0 && next <= 4 * 3600,
        "it tries again later, in {next} s"
    );
    home.wait_for("notes", Health::Healthy);
    assert_eq!(home.problems(), []);

    let mut ledger = home.engine.ledger().unwrap();
    ledger.since -= 3 * 86400;
    home.engine.save_ledger(&ledger).unwrap();
    let problems = home.problems();
    assert!(
        problems[0]
            .text
            .starts_with("Nothing was backed up for 3 days."),
        "{problems:?}"
    );
}

#[test]
fn a_changed_password_stops_the_backup_and_a_damaged_one_is_said() {
    let home = home();
    home.reviewed(apply(NOTES));
    home.backed_up();

    let password = home.password();
    home.engine
        .store
        .set("backup_password", Some("not it"))
        .unwrap();
    let run = home.back_up();
    assert_eq!(run.state, State::Failed, "{run:#?}");
    assert_eq!(
        home.state_of_backup().failed.as_deref(),
        Some("The password doesn't open this backup.")
    );
    home.engine
        .store
        .set("backup_password", Some(&password))
        .unwrap();

    // Lose a part of the repository. Keep the original snapshot metadata
    // intact so the owner can investigate and recover what remains.
    let snapshots = || {
        let mut names = fs::read_dir(home.dir.join("backup/snapshots"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    let before = snapshots();
    assert!(!before.is_empty());
    let data = home.dir.join("backup/data");
    let pack = fs::read_dir(&data)
        .unwrap()
        .flat_map(|folder| fs::read_dir(folder.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .next()
        .unwrap();
    fs::remove_file(pack).unwrap();
    let mut ledger = home.engine.ledger().unwrap();
    ledger.checked = 0;
    home.engine.save_ledger(&ledger).unwrap();
    let run = home.back_up();
    assert_eq!(run.state, State::Failed, "{run:#?}");
    assert_eq!(home.engine.ledger().unwrap().last_good, ledger.last_good);
    assert_eq!(snapshots(), before);
    let problems = home.problems();
    assert!(
        problems
            .iter()
            .any(|p| p.text.starts_with("The backup failed its check")),
        "{problems:?}"
    );
}

#[test]
fn only_one_backup_at_a_time_and_an_agent_once_an_hour() {
    let home = home();
    home.reviewed(apply(NOTES));
    let pending = home.agent_does(Action::Backup);
    assert_eq!(pending.state, State::Waiting);
    let first = home.owner(super::approve(&pending, &[]));
    let (code, message) = error(home.owner(propose(Action::Backup)));
    assert_eq!(code, Code::Busy, "{message}");
    home.follow(first);
    let (code, message) = error(home.agent(propose(Action::Backup)));
    assert_eq!(code, Code::Invalid);
    assert!(message.contains("within the last hour"), "{message}");
    home.backed_up();
}

#[test]
fn an_overdue_backup_runs_by_itself() {
    let home = home();
    home.reviewed(apply(NOTES));
    let mut engine = home;
    // As after a night when the box was off.
    let mut ledger = engine.engine.ledger().unwrap();
    ledger.next = crate::now() - 86400;
    engine.engine.save_ledger(&ledger).unwrap();
    let host = Arc::new(Simulated::with_pace(&Paths::inside(&engine.dir), 0.0));
    engine.restart_soon(host, Duration::ZERO);
    let start = Instant::now();
    while engine.state_of_backup().last_good.is_none() {
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(20));
    }
    let change = engine
        .engine
        .store
        .changes(None, None, 1)
        .unwrap()
        .remove(0);
    assert_eq!(change.by, trine_core::api::Actor::Trine);
    let next = engine.state_of_backup().next.unwrap() - crate::now();
    assert!(
        (3600..48 * 3600).contains(&next),
        "the next night, in {next} s"
    );
}

#[test]
fn a_new_box_gets_every_app_back() {
    const MAIL: &str = r#"
name = "mail"
title = "Mail"
about = "Sends mail."
memory = "128M"
disk = "1G"
[network.provides]
smtp = 25
[services.app]
image = "docker.io/example/mail:2.0"
data = ["/var/mail"]
"#;
    let old = home();
    old.owner_does(apply(MAIL));
    old.owner_does(apply(&swap(
        NOTES,
        "[secrets]",
        "[network]\nuses = [\"smtp\"]\n[secrets]",
    )));
    old.owner_does(apply(OTHER));
    old.owner_does(Action::Remove {
        app: "other".into(),
    });
    old.visit("notes");
    old.visit("notes");
    old.backed_up();
    let key = old.engine.store.app("notes").unwrap().unwrap().secrets["session"]
        .value
        .clone();
    let (to, password) = (old.dir.join("backup"), old.password());
    let to = to.to_str().unwrap();

    let new = {
        let dir = new_dir();
        let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
        Home::with(dir, Arc::new(host))
    };
    let wrong = new.follow(new.restore_box(to, "not the password"));
    assert_eq!(wrong.state, State::Failed);
    assert_eq!(new.status().apps, []);

    let restored = new.follow(new.restore_box(to, &password));
    assert_eq!(restored.state, State::Done, "{restored:#?}");
    assert_eq!(
        restored.steps.last().unwrap().text,
        "Brought back 3 of 3 apps."
    );
    assert_eq!(new.visit("notes"), 3, "with what it had");
    let apps = new.engine.store.apps().unwrap();
    assert_eq!(apps["notes"].secrets["session"].value, key);
    assert!(apps["other"].removed);
    assert!(
        new.engine
            .launch(&apps["notes"])
            .unwrap()
            .uses
            .contains_key("smtp")
    );
    assert_eq!(new.password(), password);
    // Numbers of changes are not used again, so apps stay apart.
    let next = new.owner_does(apply(&swap(NOTES, "256M", "300M")));
    assert!(next.id > apps["notes"].born, "{}", next.id);

    let (code, message) = error(new.restore_box(to, &password));
    assert_eq!(code, Code::Invalid, "{message}");
}

#[test]
fn isolated_replacement_releases_only_verified_installations_and_preserves_removed_data() {
    let old = home();
    let service = swap(OTHER, "[web]", "[network.provides]\nsmtp = 25\n[web]");
    old.owner_does(apply(&service));
    let file = swap(
        NOTES,
        "[secrets]",
        "[network]\nuses = [\"smtp\"]\noutbound = [\"https\"]\n[secrets]",
    );
    old.owner_does(apply(&file));
    old.owner_does(apply(&swap(
        OTHER,
        "name = \"other\"",
        "name = \"retired\"",
    )));
    old.owner_does(Action::Remove {
        app: "retired".into(),
    });
    old.visit("notes");
    old.backed_up();
    let new = home();
    let restored = new.follow(new.owner(typing(
        Action::RestoreIsolated {
            to: old.dir.join("backup").to_str().unwrap().into(),
        },
        &[("password", &old.password())],
    )));
    assert_eq!(restored.state, State::Done, "{:?}", restored.steps);
    let staged = new.engine.store.apps().unwrap();
    assert!(staged["retired"].removed);
    let launch = new.engine.launch(&staged["notes"]).unwrap();
    assert!(launch.uses.is_empty() && launch.manifest.network.outbound.is_empty());
    assert_eq!(new.visit("notes"), 2);
    assert_eq!(error(new.owner(propose(Action::Backup))).0, Code::Conflict);
    for name in ["other", "notes"] {
        let app = name.to_string();
        let revision = staged[name].last;
        let reconnect = Action::Reconnect {
            app: app.clone(),
            revision,
        };
        assert_eq!(
            error(new.owner(propose(reconnect.clone()))).0,
            Code::Conflict
        );
        new.owner_does(Action::ConfirmCheck {
            app,
            check: "restored_data".into(),
            revision,
        });
        let result = new.owner_does(reconnect);
        assert_eq!(result.state, State::Done, "{:?}", result.steps);
        assert!(
            new.engine
                .store
                .app(name)
                .unwrap()
                .unwrap()
                .same_images(&staged[name])
        );
    }
    let live = new.engine.store.apps().unwrap();
    let launch = new.engine.launch(&live["notes"]).unwrap();
    assert_eq!(launch.uses["smtp"].app, "other");
    assert_eq!(
        launch.uses["smtp"]
            .alias
            .as_ref()
            .map(|alias| (alias.host.as_str(), alias.port)),
        Some(("other.localhost", 7474))
    );
    assert!(!launch.manifest.network.outbound.is_empty());
    assert_eq!(live["notes"].file, file);
    assert_eq!(new.visit("notes"), 3);
    assert!(new.engine.check_recovery(&Action::Backup).is_ok());
    let due = new.engine.ledger().unwrap().next;
    assert!(due >= crate::now() + crate::backup::CATCH_UP_GRACE - 5);
    assert!(
        new.engine
            .propose(
                trine_core::api::Actor::Trine,
                &Action::Backup,
                "A stale timer tick.",
                &Default::default()
            )
            .is_err()
    );
    new.backed_up();
}

#[test]
fn a_new_box_keeps_what_the_old_one_promised_to_keep() {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let mut config = config(&dir.join("backup"));
    config.backup.as_mut().unwrap().append_only = true;
    let old = Home::configured(dir, Arc::new(host), config);
    old.reviewed(apply(NOTES));
    let until = crate::now() + 86400;
    old.owner_does(Action::LockBackups { until });
    old.backed_up();

    let new = Home::new();
    let to = old.dir.join("backup");
    let run = new.follow(new.restore_box(to.to_str().unwrap(), &old.password()));
    assert_eq!(run.state, State::Done, "{run:#?}");
    let setting = new.engine.config().backup.clone().unwrap();
    assert!(setting.append_only && !setting.vault, "{setting:?}");
    assert_eq!(new.engine.backup_lock(), Ok(until));
}

#[test]
fn an_app_that_has_no_backup_is_named_and_can_be_tried_again() {
    let dir = new_dir();
    let host = Arc::new(Picky::new(&dir));
    host.broken.store(true, Ordering::SeqCst);
    let config = config(&dir.join("backup"));
    let old = Home::configured(dir, host, config);
    old.reviewed(apply(NOTES));
    old.reviewed(apply(OTHER));
    old.backed_up();
    let (to, password) = (old.dir.join("backup"), old.password());

    let new = Home::new();
    let run = new.follow(new.restore_box(to.to_str().unwrap(), &password));
    assert_eq!(run.state, State::Failed, "{run:#?}");
    let said = &run.steps.last().unwrap().text;
    assert!(said.starts_with("Brought back 1 of 2 apps."), "{said}");
    assert!(
        said.contains("notes: there is no backup of its data"),
        "{said}"
    );
    assert_eq!(new.status().apps.len(), 1);
    // It may be run again for what is missing.
    let again = new.follow(new.restore_box(to.to_str().unwrap(), &password));
    assert!(
        again
            .steps
            .last()
            .unwrap()
            .text
            .starts_with("Brought back 0 of 1 apps.")
    );
}

/// A machine that can't copy `notes` when told so, or whose place for backups goes away when `notes`
/// is sent there. It remembers what was copied and pruned.
struct Picky {
    machine: Simulated,
    broken: std::sync::atomic::AtomicBool,
    over_capacity: std::sync::atomic::AtomicBool,
    goes_away: std::sync::atomic::AtomicBool,
    copied: std::sync::Mutex<Vec<String>>,
    pruned: std::sync::Mutex<Vec<Option<String>>>,
}
impl Picky {
    fn new(dir: &Path) -> Self {
        Self {
            machine: Simulated::with_pace(&Paths::inside(dir), 0.0),
            broken: Default::default(),
            over_capacity: Default::default(),
            goes_away: Default::default(),
            copied: Default::default(),
            pruned: Default::default(),
        }
    }
}
impl Host for Picky {
    fn web_socket(&self, app: &str) -> std::path::PathBuf {
        self.machine.web_socket(app)
    }
    fn copy(&self, app: &str, id: &str) -> Result {
        if app == "notes" && self.broken.load(Ordering::SeqCst) {
            return Err("Its disk can't be read.".into());
        }
        self.copied.lock().unwrap().push(app.into());
        self.machine.copy(app, id)
    }
    fn prune_backups(&self, to: &Repository, apps: &[Option<String>]) -> Result {
        *self.pruned.lock().unwrap() = apps.to_vec();
        self.machine.prune_backups(to, apps)
    }
    fn facts(&self) -> Result<Facts> {
        self.machine.facts()
    }
    fn fetch(&self, image: &trine_core::manifest::Image, p: &dyn Fn(&str)) -> Result<Fetched> {
        self.machine.fetch(image, p)
    }
    fn keep_images(&self, keep: &[String]) -> Result {
        self.machine.keep_images(keep)
    }
    fn start(&self, launch: &Launch) -> Result {
        self.machine.start(launch)
    }
    fn stop(&self, app: &str) -> Result {
        self.machine.stop(app)
    }
    fn state(&self, app: &str) -> Result<Running> {
        self.machine.state(app)
    }
    fn answers(&self, app: &str, port: u16, path: &str) -> bool {
        self.machine.answers(app, port, path)
    }
    fn logs(&self, app: &str, lines: u32) -> Result<Vec<trine_core::api::LogLine>> {
        self.machine.logs(app, lines)
    }
    fn restore(&self, manifest: &trine_core::manifest::Manifest, id: &str) -> Result {
        self.machine.restore(manifest, id)
    }
    fn has_copy(&self, app: &str, id: &str) -> bool {
        self.machine.has_copy(app, id)
    }
    fn delete_copy(&self, app: &str, id: &str) -> Result {
        self.machine.delete_copy(app, id)
    }
    fn erase(&self, app: &str) -> Result {
        self.machine.erase(app)
    }
    fn open_backup(&self, to: &Repository) -> Result {
        let notes_was_copied = self.copied.lock().unwrap().iter().any(|app| app == "notes");
        if self.goes_away.load(Ordering::SeqCst) && notes_was_copied {
            return Err("Nobody answers.".into());
        }
        self.machine.open_backup(to)
    }
    fn back_up(
        &self,
        to: &Repository,
        disk: Option<(&str, &str)>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        if self.over_capacity.load(Ordering::SeqCst) && disk.is_some_and(|(app, _)| app == "notes")
        {
            return Err("This file would use space reserved for other backups.".into());
        }
        if self.goes_away.load(Ordering::SeqCst) && disk.is_some() {
            return Err("It didn't get through.".into());
        }
        self.machine.back_up(to, disk, record, progress)
    }
    fn backups(&self, to: &Repository) -> Result<Vec<Snapshot>> {
        self.machine.backups(to)
    }
    fn backup_record(&self, to: &Repository, id: &str) -> Result<String> {
        self.machine.backup_record(to, id)
    }
    fn fetch_back(
        &self,
        to: &Repository,
        id: &str,
        manifest: &trine_core::manifest::Manifest,
        copy: &str,
    ) -> Result<bool> {
        self.machine.fetch_back(to, id, manifest, copy)
    }
    fn forget_backups(&self, to: &Repository, app: &str) -> Result {
        self.machine.forget_backups(to, app)
    }
    fn check_backup(&self, to: &Repository) -> Result {
        self.machine.check_backup(to)
    }
}

/// Killed around each thing a backup does to the machine. The app must be running again, no copy may
/// be left over, and the change must have ended.
#[test]
fn killed_during_a_backup() {
    for moment in 0.. {
        {
            let how = How::KilledAfter;
            let at = format!("killed after step {moment}");
            let dir = new_dir();
            let config = config(&dir.join("backup"));
            let first = Mortal::new(&dir, i64::MAX, how);
            let mut home = Home::configured(dir, first.clone(), config);
            home.reviewed(apply(NOTES));
            home.visit("notes");

            first.dead.store(true, Ordering::SeqCst);
            // Waking up does two things: it tidies up images and deletes a left-over copy.
            let mortal = Mortal::new(&home.dir, moment + 2, how);
            home.restart(mortal.clone());
            let id = super::change(home.owner(propose(Action::Backup))).id;
            loop {
                let ended = home.change(id).state.is_final() && !home.engine.is_busy("");
                if ended || mortal.dead.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let happened = mortal.happened();

            mortal.dead.store(true, Ordering::SeqCst);
            let last = Mortal::new(&home.dir, i64::MAX, how);
            home.restart(last.clone());
            let change = home.follow(home.owner(Request::Change { id }));
            assert!(change.state.is_final(), "{at}: {change:#?}");
            home.wait_for("notes", Health::Healthy);
            assert!(!home.engine.host.has_copy("notes", "backup"), "{at}");
            assert_eq!(home.visit("notes"), 2, "{at}");
            if !happened {
                // The next one works too.
                home.backed_up();
                return;
            }
            last.dead.store(true, Ordering::SeqCst);
        }
    }
}

/// Someone who has the password can write any record into the backup.
#[test]
fn a_record_that_is_not_the_apps_own_is_passed_over() {
    let old = home();
    old.owner_does(apply(NOTES));
    old.backed_up();
    old.owner_does(Action::Stop {
        app: "notes".into(),
    });
    let mut forged = old.engine.store.app("notes").unwrap().unwrap();
    // It would start as another app, on that one's disk.
    forged.manifest.name = "other".into();
    let repository = old.engine.repository().unwrap().unwrap();
    old.engine.host.copy("notes", "backup").unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    let record = serde_json::to_string(&forged).unwrap();
    old.engine
        .host
        .back_up(&repository, Some(("notes", "backup")), &record, &|_| {})
        .unwrap();

    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let new = Home::with(dir, Arc::new(host));
    let to = old.dir.join("backup");
    let restored = new.follow(new.restore_box(to.to_str().unwrap(), &old.password()));
    assert_eq!(restored.state, State::Done, "{restored:#?}");
    let apps = new.engine.store.apps().unwrap();
    assert_eq!(apps["notes"].manifest.name, "notes");
}

#[test]
fn erasing_an_app_can_take_its_backups_along() {
    let home = home();
    home.owner_does(apply(NOTES));
    home.owner_does(apply(OTHER));
    home.backed_up();
    let erase = |backup| Action::Erase {
        app: "notes".into(),
        backup,
    };
    home.owner_does(Action::Remove {
        app: "notes".into(),
    });
    let done = home.owner_does(erase(false));
    assert!(done.preview.effects[0].contains("in the backup stays there"));
    let there = |home: &Home| {
        let to = home.engine.repository().unwrap().unwrap();
        let found = home.engine.host.backups(&to).unwrap().into_iter();
        found.filter_map(|s| s.app).collect::<Vec<_>>()
    };
    assert!(there(&home).contains(&"notes".to_owned()));

    // It still knows that. An agent has to ask.
    let asked = home.agent_does(erase(true));
    assert_eq!(asked.state, State::Waiting);
    let done = home.approve(asked.id, &[]);
    assert_eq!(done.state, State::Done, "{done:#?}");
    let left = there(&home);
    assert!(
        !left.is_empty() && left.iter().all(|app| app == "other"),
        "{left:?}"
    );
    let (_, message) = error(home.owner(propose(erase(true))));
    assert!(message.contains("nothing of an app"), "{message}");

    // Where the backup has none of it, there is only less to delete.
    home.owner_does(apply(NOTES));
    home.owner_does(Action::Remove {
        app: "notes".into(),
    });
    let done = home.owner_does(erase(true));
    assert_eq!(done.state, State::Done, "{done:#?}");
    assert_eq!(done.action, erase(false));
}

#[test]
fn a_backup_that_isnt_there_keeps_an_app_from_being_half_erased() {
    let home = home();
    home.owner_does(apply(NOTES));
    home.backed_up();
    home.owner_does(Action::Remove {
        app: "notes".into(),
    });
    fs::rename(home.dir.join("backup"), home.dir.join("away")).unwrap();
    fs::write(home.dir.join("backup"), "not a folder").unwrap();
    let failed = home.owner_does(Action::Erase {
        app: "notes".into(),
        backup: true,
    });
    assert_eq!(failed.state, State::RolledBack, "{failed:#?}");
    assert!(home.engine.store.app("notes").unwrap().is_some());
}

#[test]
fn locked_repository_verifies_new_snapshots_and_rejects_shortening_or_deletion() {
    let home = home();
    home.owner_does(apply(NOTES));
    let until = crate::now() + 3600;
    let proposal = home.agent_does(Action::LockBackups { until });
    assert!(proposal.allows.is_none());
    assert_eq!(home.approve(proposal.id, &[]).state, State::Done);
    home.backed_up();
    let Reply::Report { data } = home.agent(Request::Recovery {
        app: Some("notes".into()),
    }) else {
        panic!()
    };
    assert_eq!(data["locked"], true);
    assert!(data["newest_first"][0]["verified_at"].is_number(), "{data}");
    assert_eq!(
        error(home.owner(propose(Action::LockBackups { until: until - 60 }))).0,
        Code::Invalid
    );
    home.owner_does(Action::Remove {
        app: "notes".into(),
    });
    assert_eq!(
        error(home.owner(propose(Action::Erase {
            app: "notes".into(),
            backup: true
        })))
        .0,
        Code::OwnerOnly
    );
}

#[test]
fn a_slow_vault_does_not_block_status_or_sign_out_and_access_is_checked_again() {
    use std::{net::TcpListener, thread};

    let mut home = Home::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    // Exercise the real HTTP client against a paused local vault.
    home.config.backup = Some(Backup {
        vault: true,
        to: format!("rest:http://{}/", listener.local_addr().unwrap()),
        env: [
            ("RESTIC_REST_USERNAME".into(), "trine".into()),
            ("RESTIC_REST_PASSWORD".into(), "x".repeat(32)),
        ]
        .into(),
        ..Backup::default()
    });
    let paths = Paths::inside(&home.dir);
    home.engine = Engine::new(
        Store::open(&paths).unwrap(),
        &paths,
        &home.config,
        home.engine.host.clone(),
        Arc::<super::wake::Fake>::default(),
        false,
        super::quick(),
    )
    .unwrap();
    thread::scope(|scope| {
        let proposal = scope.spawn(|| {
            home.owner(Request::Submit {
                action: Action::StorageQuota {
                    store: "vault".into(),
                    expected_mib: 256,
                    limit_mib: 192,
                },
                reason: "Resize the vault".into(),
                request_id: Some("resize".into()),
                expected_revision: None,
            })
        });
        let start = Instant::now();
        let connection = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(3) =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("No vault query: {e}"),
            }
        };
        home.status();
        assert!(matches!(home.owner(Request::SignOut), Reply::Done));
        assert!(!proposal.is_finished());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        drop(connection);
        assert_eq!(error(proposal.join().unwrap()).0, Code::SignIn);
        assert!(home.engine.store.changes(None, None, 1).unwrap().is_empty());
        assert!(
            home.status()
                .problems
                .iter()
                .any(|p| p.text.contains("vault"))
        );
    });
}

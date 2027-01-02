//! The engine is killed right before and right after each thing it does to the machine, and
//! started again. Or that thing fails. Whatever the engine was doing, the app must end up entirely
//! as before or as wanted, or the change must say that it didn't.
use super::{Home, NOTES, apply, new_dir, propose, swap, undo};
use crate::{record::App, simulated::Simulated};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};
use trine_core::{
    api::{Action, Fault, Health, LogLine, Request, State},
    home::Place,
    host::{Drive, Facts, Fetched, Host, Launch, Repository, Result, Room, Running, Snapshot},
    manifest::Image,
    paths::Paths,
};

/// A machine whose engine dies at a given moment. A dead engine's threads wait here for ever, so
/// nothing after that moment happens.
pub(super) struct Mortal {
    machine: Simulated,
    left: AtomicI64,
    how: How,
    pub(super) dead: AtomicBool,
    /// What is plugged in instead of the machine's own drive.
    pub(super) plugged: Mutex<Option<Vec<Drive>>>,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum How {
    KilledBefore,
    KilledAfter,
    Fails,
}
impl Mortal {
    pub(super) fn new(dir: &Path, left: i64, how: How) -> Arc<Self> {
        Arc::new(Self {
            machine: Simulated::with_pace(&Paths::inside(dir), 0.0),
            left: AtomicI64::new(left),
            how,
            dead: AtomicBool::new(false),
            plugged: Mutex::default(),
        })
    }
    fn die_if_dead(&self) {
        while self.dead.load(Ordering::SeqCst) {
            std::thread::park();
        }
    }
    fn act<T>(&self, act: impl FnOnce() -> T) -> T {
        self.die_if_dead();
        let last = self.left.fetch_sub(1, Ordering::SeqCst) == 0;
        assert!(!last || self.how != How::Fails, "this fails on purpose");
        if last && self.how == How::KilledBefore {
            self.dead.store(true, Ordering::SeqCst);
            self.die_if_dead();
        }
        let result = act();
        if last {
            self.dead.store(true, Ordering::SeqCst);
        }
        self.die_if_dead();
        result
    }
}
impl Host for Mortal {
    fn web_socket(&self, app: &str) -> std::path::PathBuf {
        self.machine.web_socket(app)
    }
    fn facts(&self) -> Result<Facts> {
        self.die_if_dead();
        self.machine.facts()
    }
    fn fetch(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched> {
        self.act(|| self.machine.fetch(image, progress))
    }
    fn keep_images(&self, keep: &[String]) -> Result {
        self.act(|| self.machine.keep_images(keep))
    }
    fn start(&self, launch: &Launch) -> Result {
        self.act(|| {
            let drives = self.drives()?;
            for (folder, shared) in &launch.manifest.folders {
                if let Place::Drive { id, .. } = shared.place(folder)
                    && !drives.iter().any(|drive| drive.id == id)
                {
                    return Err("That drive isn't plugged in.".into());
                }
            }
            self.machine.start(launch)
        })
    }
    fn stop(&self, app: &str) -> Result {
        self.act(|| self.machine.stop(app))
    }
    fn state(&self, app: &str) -> Result<Running> {
        self.die_if_dead();
        self.machine.state(app)
    }
    fn answers(&self, app: &str, port: u16, path: &str) -> bool {
        self.die_if_dead();
        self.machine.answers(app, port, path)
    }
    fn logs(&self, app: &str, lines: u32) -> Result<Vec<LogLine>> {
        self.die_if_dead();
        self.machine.logs(app, lines)
    }
    fn copy(&self, app: &str, id: &str) -> Result {
        self.act(|| self.machine.copy(app, id))
    }
    fn restore(&self, manifest: &trine_core::manifest::Manifest, id: &str) -> Result {
        self.act(|| self.machine.restore(manifest, id))
    }
    fn has_copy(&self, app: &str, id: &str) -> bool {
        self.die_if_dead();
        self.machine.has_copy(app, id)
    }
    fn delete_copy(&self, app: &str, id: &str) -> Result {
        self.act(|| self.machine.delete_copy(app, id))
    }
    fn erase(&self, app: &str) -> Result {
        self.act(|| self.machine.erase(app))
    }
    fn drives(&self) -> Result<Vec<Drive>> {
        self.die_if_dead();
        let plugged = self.plugged.lock().unwrap().clone();
        plugged.map_or_else(|| self.machine.drives(), Ok)
    }
    fn open_drive(&self, id: &str) -> Result<std::path::PathBuf> {
        self.act(|| self.machine.open_drive(id))
    }
    fn folders(&self) -> Result<BTreeMap<String, Room>> {
        self.die_if_dead();
        self.machine.folders()
    }
    fn erase_folder(&self, name: &str) -> Result {
        self.act(|| self.machine.erase_folder(name))
    }
    fn open_backup(&self, to: &Repository) -> Result {
        self.act(|| self.machine.open_backup(to))
    }
    fn back_up(
        &self,
        to: &Repository,
        disk: Option<(&str, &str)>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        self.act(|| self.machine.back_up(to, disk, record, progress))
    }
    fn backups(&self, to: &Repository) -> Result<Vec<Snapshot>> {
        self.die_if_dead();
        self.machine.backups(to)
    }
    fn backup_record(&self, to: &Repository, id: &str) -> Result<String> {
        self.die_if_dead();
        self.machine.backup_record(to, id)
    }
    fn fetch_back(
        &self,
        to: &Repository,
        id: &str,
        manifest: &trine_core::manifest::Manifest,
        copy: &str,
    ) -> Result<bool> {
        self.act(|| self.machine.fetch_back(to, id, manifest, copy))
    }
    fn prune_backups(&self, to: &Repository, apps: &[Option<String>]) -> Result {
        self.act(|| self.machine.prune_backups(to, apps))
    }
    fn forget_backups(&self, to: &Repository, app: &str) -> Result {
        self.act(|| self.machine.forget_backups(to, app))
    }
    fn check_backup(&self, to: &Repository) -> Result {
        self.act(|| self.machine.check_backup(to))
    }
    fn fault(&self, app: &str, fault: Fault) -> Result {
        self.machine.fault(app, fault)
    }
}

impl Mortal {
    /// Whether it lived long enough to die, or to fail.
    pub(super) fn happened(&self) -> bool {
        self.left.load(Ordering::SeqCst) < 0
    }
}
fn record(home: &Home) -> Option<App> {
    home.engine.store.app("notes").unwrap()
}
/// What the machine itself has: the entries in the app's data and the names of its copies.
fn on_disk(dir: &Path) -> Option<(u64, Vec<String>)> {
    let text = std::fs::read(Paths::inside(dir).state.join("simulated.json")).unwrap();
    let world: serde_json::Value = serde_json::from_slice(&text).unwrap();
    let app = world["apps"].get("notes")?;
    let copies = app["copies"].as_object().unwrap().keys().cloned().collect();
    Some((app["data"]["entries"].as_u64().unwrap(), copies))
}

/// Hits the engine at every moment of `request`, which `prepare` makes possible.
fn hit_at_every_step(prepare: fn(&Home), request: fn(&Home) -> Request) {
    for moment in 0.. {
        for how in [How::KilledBefore, How::KilledAfter, How::Fails] {
            let at = format!("{how:?} at step {moment}");
            let dir = new_dir();
            let first = Mortal::new(&dir, i64::MAX, how);
            let mut home = Home::with(dir, first.clone());
            prepare(&home);
            let request = request(&home);
            home.settle();
            let before = record(&home);
            let data_before = on_disk(&home.dir).map(|(entries, _)| entries);

            first.dead.store(true, Ordering::SeqCst);
            // `wake` itself does one thing: it tidies up images.
            let mortal = Mortal::new(&home.dir, moment + 1, how);
            home.restart(mortal.clone());
            let id = super::change(home.owner(request)).id;
            loop {
                let ended = home.change(id).state.is_final() && !home.engine.is_busy("notes");
                if ended || mortal.dead.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let happened = mortal.left.load(Ordering::SeqCst) < 0;

            mortal.dead.store(true, Ordering::SeqCst);
            let last = Mortal::new(&home.dir, i64::MAX, how);
            home.restart(last.clone());
            let change = home.follow(home.owner(Request::Change { id }));
            home.settle();
            let now = record(&home);
            let running = home.engine.host.state("notes").unwrap().up;
            assert_eq!(
                running,
                now.as_ref().is_some_and(|a| a.wanted),
                "{at}: {change:#?}"
            );
            match change.state {
                State::Done => assert!(change.steps.last().is_some()),
                State::RolledBack => {
                    assert_eq!(now, before, "{at}: {change:#?}");
                    let data = on_disk(&home.dir).map(|(entries, _)| entries);
                    assert_eq!(data, data_before, "{at}: {change:#?}");
                }
                // A restart has nothing to put back.
                State::Failed if how == How::Fails => assert_eq!(now, before, "{at}: {change:#?}"),
                state => panic!("{at}: {state:?} {change:#?}"),
            }
            let known: Vec<_> = home.engine.store.copies("notes").unwrap();
            let known: Vec<_> = known.into_iter().map(|copy| copy.id).collect();
            for copy in on_disk(&home.dir).map_or(vec![], |(_, copies)| copies) {
                assert!(known.contains(&copy), "{at}: nobody knows of {copy}");
            }
            // And life goes on.
            if now.is_some_and(|app| !app.removed) {
                let next = home.owner_does(apply(&swap(NOTES, "256M", "300M")));
                assert_eq!(next.state, State::Done, "{at}: {next:#?}");
            }
            last.dead.store(true, Ordering::SeqCst);
            if !happened {
                return;
            }
        }
    }
}
impl Home {
    fn settle(&self) {
        while self.engine.is_busy("notes") {
            std::thread::sleep(Duration::from_millis(1));
        }
        if record(self).is_some_and(|app| app.wanted) {
            self.wait_for("notes", Health::Healthy);
        }
    }
}
fn installed(home: &Home) {
    assert_eq!(home.reviewed(apply(NOTES)).state, State::Done);
    home.visit("notes");
}
fn updated(home: &Home) {
    installed(home);
    home.reviewed(apply(&swap(NOTES, ":1.0", ":1.1")));
    home.visit("notes");
}
fn app() -> String {
    "notes".into()
}

#[test]
fn during_an_install() {
    hit_at_every_step(|_| {}, |_| propose(apply(NOTES)));
}
#[test]
fn during_an_update() {
    hit_at_every_step(installed, |_| propose(apply(&swap(NOTES, ":1.0", ":1.1"))));
}
#[test]
fn during_an_update_that_doesnt_work() {
    hit_at_every_step(
        |home| {
            installed(home);
            home.fault("notes", Fault::BadUpdate);
        },
        |_| propose(apply(&swap(NOTES, ":1.0", ":1.1"))),
    );
}
#[test]
fn during_an_undo() {
    hit_at_every_step(updated, |home| undo(home.newest()));
}
#[test]
fn during_a_restore() {
    hit_at_every_step(updated, |home| {
        let copy = home.app("notes").copies[0].id.clone();
        propose(Action::Restore { app: app(), copy })
    });
}
#[test]
fn during_a_new_secret() {
    hit_at_every_step(installed, |_| {
        propose(Action::SetSecret {
            app: app(),
            secret: "session".into(),
        })
    });
}
#[test]
fn during_a_removal_and_its_undo() {
    hit_at_every_step(installed, |_| propose(Action::Remove { app: app() }));
    hit_at_every_step(
        |home| {
            installed(home);
            home.reviewed(Action::Remove { app: app() });
        },
        |home| undo(home.newest()),
    );
}
#[test]
fn during_an_erasure() {
    hit_at_every_step(
        |home| {
            updated(home);
            home.reviewed(Action::Remove { app: app() });
        },
        |_| {
            propose(Action::Erase {
                app: app(),
                backup: false,
            })
        },
    );
}
#[test]
fn during_a_stop_a_start_and_a_restart() {
    hit_at_every_step(installed, |_| propose(Action::Stop { app: app() }));
    hit_at_every_step(
        |home| {
            installed(home);
            home.reviewed(Action::Stop { app: app() });
        },
        |_| propose(Action::Start { app: app() }),
    );
    hit_at_every_step(installed, |_| propose(Action::Restart { app: app() }));
}

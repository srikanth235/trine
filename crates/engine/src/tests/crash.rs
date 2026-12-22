//! The engine is killed right before and right after each thing it does to the machine, and
//! started again. Whatever it was doing, the app must end up entirely as before or as wanted.
use super::{Home, NOTES, apply, new_dir, propose, swap, undo};
use crate::{record::App, simulated::Simulated};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};
use trine_core::{
    api::{Action, Fault, Health, LogLine, Request, State},
    host::{Facts, Fetched, Host, Launch, Result, Running},
    manifest::Image,
    paths::Paths,
};

/// A machine whose engine dies at a given moment. A dead engine's threads wait here for ever, so
/// nothing after that moment happens.
struct Mortal {
    machine: Simulated,
    left: AtomicI64,
    /// Whether the last thing still happens.
    after: bool,
    dead: AtomicBool,
}
impl Mortal {
    fn new(dir: &Path, left: i64, after: bool) -> Arc<Self> {
        Arc::new(Self {
            machine: Simulated::with_pace(&Paths::inside(dir), 0.0),
            left: AtomicI64::new(left),
            after,
            dead: AtomicBool::new(false),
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
        if last && !self.after {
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
        self.act(|| self.machine.start(launch))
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
    fn restore(&self, app: &str, id: &str) -> Result {
        self.act(|| self.machine.restore(app, id))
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
    fn fault(&self, app: &str, fault: Fault) -> Result {
        self.machine.fault(app, fault)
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

/// Kills the engine at every moment of `request`, which `prepare` makes possible.
fn killed_at_every_step(prepare: fn(&Home), request: fn(&Home) -> Request) {
    for moment in 0.. {
        for after in [false, true] {
            let at = format!(
                "killed {} step {moment}",
                if after { "after" } else { "before" }
            );
            let dir = new_dir();
            let first = Mortal::new(&dir, i64::MAX, false);
            let mut home = Home::with(dir, first.clone());
            prepare(&home);
            let request = request(&home);
            home.settle();
            let before = record(&home);
            let data_before = on_disk(&home.dir).map(|(entries, _)| entries);

            first.dead.store(true, Ordering::SeqCst);
            // `wake` itself does one thing: it tidies up images.
            let mortal = Mortal::new(&home.dir, moment + 1, after);
            home.restart(mortal.clone());
            let id = super::change(home.owner(request)).id;
            loop {
                let ended = home.change(id).state.is_final() && !home.engine.is_busy("notes");
                if ended || mortal.dead.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let died = mortal.dead.load(Ordering::SeqCst);

            mortal.dead.store(true, Ordering::SeqCst);
            let last = Mortal::new(&home.dir, i64::MAX, false);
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
            if !died {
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
    assert_eq!(home.agent_does(apply(NOTES)).state, State::Done);
    home.visit("notes");
}
fn updated(home: &Home) {
    installed(home);
    home.agent_does(apply(&swap(NOTES, ":1.0", ":1.1")));
    home.visit("notes");
}
fn app() -> String {
    "notes".into()
}

#[test]
fn during_an_install() {
    killed_at_every_step(|_| {}, |_| propose(apply(NOTES)));
}
#[test]
fn during_an_update() {
    killed_at_every_step(installed, |_| propose(apply(&swap(NOTES, ":1.0", ":1.1"))));
}
#[test]
fn during_an_update_that_doesnt_work() {
    killed_at_every_step(
        |home| {
            installed(home);
            home.fault("notes", Fault::BadUpdate);
        },
        |_| propose(apply(&swap(NOTES, ":1.0", ":1.1"))),
    );
}
#[test]
fn during_an_undo() {
    killed_at_every_step(updated, |home| undo(home.newest()));
}
#[test]
fn during_a_restore() {
    killed_at_every_step(updated, |home| {
        let copy = home.app("notes").copies[0].id.clone();
        propose(Action::Restore { app: app(), copy })
    });
}
#[test]
fn during_a_new_secret() {
    killed_at_every_step(installed, |_| {
        propose(Action::SetSecret {
            app: app(),
            secret: "session".into(),
            value: None,
        })
    });
}
#[test]
fn during_a_removal_and_its_undo() {
    killed_at_every_step(installed, |_| propose(Action::Remove { app: app() }));
    killed_at_every_step(
        |home| {
            installed(home);
            home.agent_does(Action::Remove { app: app() });
        },
        |home| undo(home.newest()),
    );
}
#[test]
fn during_an_erasure() {
    killed_at_every_step(
        |home| {
            updated(home);
            home.agent_does(Action::Remove { app: app() });
        },
        |_| propose(Action::Erase { app: app() }),
    );
}
#[test]
fn during_a_stop_a_start_and_a_restart() {
    killed_at_every_step(installed, |_| propose(Action::Stop { app: app() }));
    killed_at_every_step(
        |home| {
            installed(home);
            home.agent_does(Action::Stop { app: app() });
        },
        |_| propose(Action::Start { app: app() }),
    );
    killed_at_every_step(installed, |_| propose(Action::Restart { app: app() }));
}

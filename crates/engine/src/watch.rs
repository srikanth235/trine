//! Keeps apps running without an AI, and starts the nightly backup. `wake` takes over when starting
//! an app again doesn't help.
use crate::{
    engine::{Engine, lock},
    now,
    record::App,
    work::guarded,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    time::Instant,
};
use trine_core::{
    api::{Health, Problem, Usage},
    vm::Vitals,
};

/// What the last look at an app found.
#[derive(Debug, Clone)]
pub struct Seen {
    pub health: Health,
    pub vitals: Option<Vitals>,
    /// What is wrong, and since when.
    problem: Option<(String, i64)>,
    /// How often it was started again without becoming healthy.
    tries: u32,
    /// When it may be started again.
    next: Instant,
    /// Why it couldn't even be started the last time, such as a drive that isn't plugged in.
    refused: Option<String>,
    /// Since when it runs without being healthy.
    unwell_since: Option<Instant>,
}
impl Default for Seen {
    fn default() -> Self {
        Self {
            health: Health::Starting,
            vitals: None,
            problem: None,
            tries: 0,
            next: Instant::now(),
            refused: None,
            unwell_since: None,
        }
    }
}
impl Seen {
    pub fn disk(&self, wanted: bool) -> Option<Usage> {
        self.vitals
            .as_ref()
            .filter(|v| wanted && v.disk_total_mib > 0)
            .map(|v| Usage {
                total_mib: v.disk_total_mib,
                used_mib: v.disk_total_mib.saturating_sub(v.disk_free_mib),
            })
    }

    pub fn healthy(vitals: Option<Vitals>) -> Self {
        Self {
            health: Health::Healthy,
            vitals,
            ..Self::default()
        }
    }
}

/// Goes on for as long as there is an engine.
pub fn watch(engine: &Weak<Engine>) {
    while let Some(engine) = engine.upgrade() {
        if let Err(e) = engine.look_after_all() {
            eprintln!("{e}");
        }
        if let Err(e) = guarded(|| engine.ops_tick()) {
            eprintln!("Operations: {}", engine.cut(&e));
        }
        if let Err(e) = guarded(|| engine.people_tick()) {
            eprintln!("People: {}", engine.cut(&e));
        }
        if let Err(e) = guarded(|| engine.backup_if_due()) {
            eprintln!("The backup: {}", engine.cut(&e));
        }
        if let Err(e) = guarded(|| engine.follow_up()) {
            eprintln!("Waking: {e}");
        }
        let pause = engine.timing.watch;
        drop(engine);
        std::thread::sleep(pause);
    }
}

impl Engine {
    fn look_after_all(self: &Arc<Self>) -> Result<(), String> {
        for (name, app) in self.store.apps()?.iter().filter(|(_, app)| !app.removed) {
            if self.is_busy(name) {
                continue;
            }
            if let Err(e) = guarded(|| self.look_after(name, app)) {
                eprintln!("{name}: {}", self.cut(&e));
            }
        }
        Ok(())
    }
    fn look_after(self: &Arc<Self>, name: &str, app: &App) -> Result<(), String> {
        let running = self.host.state(name)?;
        if !app.wanted {
            if running.up
                && let Some(_held) = self.try_hold(name, None)
                && self.store.app(name)?.is_some_and(|app| !app.wanted)
            {
                self.host.stop(name)?;
            }
            return Ok(());
        }
        let look = self.look(&app.manifest, &running);
        let mut seen = lock(&self.seen).get(name).cloned().unwrap_or_default();
        seen.vitals = running.vitals.clone();
        let why = match look {
            Ok(()) => {
                let since = seen.tries;
                seen = Seen::healthy(running.vitals);
                // One that ends again right away should still wait longer each time.
                seen.tries = since.saturating_sub(1);
                return self.remember(name, seen);
            }
            Err(why) => why,
        };
        if running.up {
            let since = *seen.unwell_since.get_or_insert_with(Instant::now);
            if since.elapsed() < self.timing.healthy && seen.health != Health::Healthy {
                if seen.health != Health::Unwell {
                    seen.health = Health::Starting;
                }
            } else {
                seen.health = Health::Unwell;
                seen.set_problem(format!("It runs, but isn't healthy. {why}"));
            }
            return self.remember(name, seen);
        }
        seen.unwell_since = None;
        seen.health = Health::Down;
        // The first start after the box or Trine started isn't a problem.
        let ended = running.crashed || seen.tries > 0;
        if Instant::now() >= seen.next {
            let Some(_held) = self.try_hold(name, None) else {
                return Ok(());
            };
            // A change may have finished since the look.
            let Some(app) = self.store.app(name)?.filter(|a| a.wanted && !a.removed) else {
                return Ok(());
            };
            if self.host.state(name)?.up {
                return Ok(());
            }
            seen.tries += 1;
            let started = self
                .launch(&app)
                .and_then(|launch| self.host.start(&launch));
            if started.is_ok() {
                seen.health = Health::Starting;
            }
            seen.refused = started.err().map(|e| self.cut(&e));
            // What was in the way may be gone soon: someone plugs the drive in again.
            let most = match seen.refused {
                Some(_) => self.timing.retry_most.min(self.timing.retry * 6),
                None => self.timing.retry_most,
            };
            let wait = self.timing.retry * 2_u32.pow((seen.tries - 1).min(10));
            seen.next = Instant::now() + wait.min(most);
        }
        if let Some(why) = &seen.refused {
            seen.set_problem(format!("It doesn't start: {why}"));
        } else if seen.tries > 3 {
            seen.set_problem(format!(
                "It keeps ending by itself. Trine started it {} times. Its logs may say why.",
                seen.tries
            ));
        } else if ended {
            seen.set_problem("It ended by itself. Trine starts it again.".into());
        }
        self.remember(name, seen)
    }
    /// Unless a change took over in the meantime.
    fn remember(&self, name: &str, seen: Seen) -> Result<(), String> {
        if !self.is_busy(name) {
            let shows = |s: &Seen| (s.health, s.vitals.clone(), s.problem.clone());
            let now = shows(&seen);
            let before = lock(&self.seen).insert(name.into(), seen);
            if before.is_none_or(|before| shows(&before) != now) {
                self.store.news.tell();
            }
        }
        Ok(())
    }

    /// Until the next look, it counts as starting.
    pub(crate) fn forget_seen(&self, app: &str) {
        lock(&self.seen).remove(app);
        self.store.news.tell();
    }

    /// What is wrong now, in sentences.
    pub(crate) fn problems(&self, apps: &BTreeMap<String, App>, disk: Usage) -> Vec<Problem> {
        let mut out = vec![];
        let free = disk.total_mib.saturating_sub(disk.used_mib);
        if free < disk.total_mib / 20 {
            out.push(Problem {
                app: None,
                text: format!("The box's disk is almost full: {free} MiB are free."),
                since: now(),
            });
        } else if !self.simulated
            && let Ok(space) = trine_host::storage::budget(&self.paths.state)
            && space.available_mib < 256
        {
            out.push(Problem {
                app: None,
                text: format!("Only {} MiB are available after app growth, logs and the host reserve. Check readiness before adding apps or making copies.", space.available_mib),
                since: now(),
            });
        }
        for (name, room) in self.host.folders().unwrap_or_default() {
            let free = room.size_mib.saturating_sub(room.used_mib.unwrap_or(0));
            if free < room.size_mib / 20 {
                out.push(Problem {
                    app: None,
                    text: format!("The shared folder `{name}` is almost full: {free} MiB are free. Give it a bigger `size` in the file of an app that has it."),
                    since: now(),
                });
            }
        }
        let seen = lock(&self.seen);
        for (name, app) in apps.iter().filter(|(_, app)| app.wanted && !app.removed) {
            let Some(seen) = seen.get(name) else { continue };
            if let Some((text, since)) = &seen.problem {
                out.push(Problem {
                    app: Some(name.clone()),
                    text: text.clone(),
                    since: *since,
                });
            }
            if seen.vitals.is_some()
                && !app.manifest.home.answer.is_empty()
                && let Some(text) = self.host.closed_at_home(name)
            {
                out.push(Problem {
                    app: Some(name.clone()),
                    text,
                    since: now(),
                });
            }
            if let Some(vitals) = &seen.vitals
                && vitals.disk_free_mib < vitals.disk_total_mib / 20
            {
                out.push(Problem {
                    app: Some(name.clone()),
                    text: format!(
                        "Its disk is almost full: {} MiB are free. Give it a bigger `disk`, which is {} now.",
                        vitals.disk_free_mib, app.manifest.disk
                    ),
                    since: now(),
                });
            }
        }
        out
    }
}
impl Seen {
    pub fn has_problem(&self) -> bool {
        self.problem.is_some()
    }
    /// Keeps the time at which it began.
    fn set_problem(&mut self, text: String) {
        let since = self.problem.as_ref().map_or_else(now, |(_, since)| *since);
        self.problem = Some((text, since));
    }
}

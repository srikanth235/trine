//! The actual policy, database and worker on the simulated machine. Only the
//! timer is manual so that a test can put a grant change between two ticks.
use super::{Home, NOTES, apply, change, error, new_dir, online, propose, quick};
use crate::{
    auth,
    engine::Engine,
    now,
    simulated::Simulated,
    store::{Known, Store},
};
use serde_json::Value;
use std::{fs, sync::Arc};
use trine_core::{
    api::{Action, Change, Code, Fault, Reply, Request, State},
    config::{Backup, Config},
    paths::Paths,
};

fn home() -> Home {
    let dir = new_dir();
    let mut paths = Paths::inside(&dir);
    paths.apps = dir.join("catalog");
    fs::create_dir_all(&paths.apps).unwrap();
    let config = Config {
        backup: Some(Backup {
            to: dir.join("repository").to_str().unwrap().into(),
            credentials: None,
            append_only: false,
            vault: false,
        }),
        ..Config::default()
    };
    let host = Arc::new(Simulated::with_pace(&paths, 0.0));
    let engine = Engine::new(
        Store::open(&paths).unwrap(),
        &paths,
        &config,
        host,
        Arc::<super::wake::Fake>::default(),
        true,
        quick(),
    );
    let owner = auth::new_session(&engine.store).unwrap();
    let agent = auth::new_token().unwrap();
    engine
        .store
        .put_agent("helper", &auth::hash(&agent))
        .unwrap();
    Home {
        dir,
        engine,
        owner,
        agent,
        config,
    }
}

fn recurring(task: &str, start: i64) -> Action {
    Action::Recurring {
        task: task.into(),
        app: (task != "backup").then(|| "notes".into()),
        start: Some(start),
        minutes: Some(10),
        every_hours: Some(2),
        until: Some(start + 86400),
        max_runs: Some(3),
        plan: None,
    }
}
fn cancel(id: u64) -> Action {
    Action::Recurring {
        task: "cancel".into(),
        plan: Some(id),
        app: None,
        start: None,
        minutes: None,
        every_hours: None,
        until: None,
        max_runs: None,
    }
}
fn report(h: &Home, id: u64) -> Value {
    let Reply::Report { data } = h.agent(Request::Maintenance) else {
        panic!("Missing maintenance report")
    };
    data["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan"] == id)
        .unwrap()
        .clone()
}
fn run(h: &Home) -> Change {
    let before = h.newest();
    h.engine.ops_tick().unwrap();
    let child = h.newest();
    assert!(child > before);
    h.follow(h.agent(Request::Change { id: child }))
}
fn approve_plan(h: &Home, task: &str) -> u64 {
    let waiting = h.agent_does(recurring(task, now() - 1));
    assert_eq!(waiting.state, State::Waiting);
    assert!(waiting.allows.is_none());
    let approved = h.approve(waiting.id, &[]);
    assert_eq!(approved.state, State::Done, "{approved:?}");
    approved.id
}

#[test]
fn a_restart_claim_survives_reopening_the_engine_and_cannot_be_claimed_twice() {
    let mut h = home();
    let installed = h.owner_does(apply(NOTES));
    let plan = approve_plan(&h, "restart");
    std::thread::scope(|scope| {
        let t = scope.spawn(|| h.engine.ops_tick().unwrap());
        h.engine.ops_tick().unwrap();
        t.join().unwrap();
    });
    let child = h.follow(h.agent(Request::Change { id: h.newest() }));
    assert_eq!(child.id, plan + 1);
    assert_eq!(child.state, State::Done);
    assert!(matches!(child.action, Action::Restart { .. }));
    h.restart(h.engine.host.clone());
    h.engine.ops_tick().unwrap();
    assert_eq!(h.newest(), child.id);
    let row = report(&h, plan);
    assert_eq!(row["revision"], installed.id);
    assert_eq!(row["runs"][0]["change"], child.id);
    assert_eq!(row["runs"][0]["outcome"], "done");
    assert_eq!(row["state"], "scheduled");
    h.owner_does(cancel(plan));
    assert_eq!(report(&h, plan)["state"], "cancelled");
}

#[test]
fn recovering_an_interrupted_backup_settles_the_original_child_and_stops_the_plan() {
    let mut h = home();
    h.owner_does(apply(NOTES));
    let plan = approve_plan(&h, "backup");
    // Simulate process loss after the child reservation commits, before spawning its worker.
    let mut child = h.change(plan);
    child.id = 0;
    child.state = State::Running;
    child.action = Action::Backup;
    child.finished = None;
    child.steps.clear();
    let hidden = crate::store::Hidden::default();
    let link = || crate::store::Origin::Window(plan);
    h.engine
        .store
        .add_change(&mut child, &hidden, link())
        .unwrap();
    let mut duplicate = child.clone();
    assert!(
        h.engine
            .store
            .add_change(&mut duplicate, &hidden, link())
            .is_err()
    );
    assert_eq!(h.newest(), child.id);
    h.restart(h.engine.host.clone());
    let recovered = h.follow(h.agent(Request::Change { id: child.id }));
    assert_eq!(recovered.state, State::Failed);
    let row = report(&h, plan);
    assert_eq!(row["state"], "stopped");
    assert_eq!(row["runs"][0]["change"], child.id);
    assert_eq!(row["runs"][0]["outcome"], "failed");
    h.engine.ops_tick().unwrap();
    assert_eq!(h.newest(), child.id);
}

#[test]
fn windows_are_bounded_and_collisions_include_future_repetitions() {
    let h = home();
    h.owner_does(apply(NOTES));
    let start = now() + 3600;
    for parameter in ["minutes", "every_hours", "max_runs", "until"] {
        let mut bad = recurring("restart", start);
        if let Action::Recurring {
            minutes,
            every_hours,
            max_runs,
            until,
            ..
        } = &mut bad
        {
            match parameter {
                "minutes" => *minutes = Some(61),
                "every_hours" => *every_hours = Some(0),
                "max_runs" => *max_runs = Some(367),
                _ => *until = Some(i64::MAX),
            }
        }
        assert_eq!(error(h.owner(propose(bad))).0, Code::Invalid);
    }
    let one = |at| Action::Schedule {
        task: "restart".into(),
        app: Some("notes".into()),
        start: Some(at),
        end: Some(at + 100),
        image: None,
        window: None,
    };
    let plan = h.owner_does(recurring("restart", start));
    assert_eq!(
        error(h.owner(propose(recurring("restart", start + 7199)))).0,
        Code::Invalid
    );
    assert_eq!(error(h.owner(propose(one(start + 14400)))).0, Code::Invalid);
    h.owner_does(cancel(plan.id));
    h.owner_does(one(start + 14400));
    assert_eq!(
        error(h.owner(propose(recurring("restart", start)))).0,
        Code::Invalid
    );
    assert_eq!(
        h.owner_does(recurring("restart", start + 100)).state,
        State::Done
    );
}

#[test]
fn a_changed_revision_a_revoked_device_and_a_frozen_agent_stop_queued_work() {
    let h = home();
    h.owner_does(apply(NOTES));
    let first = approve_plan(&h, "restart");
    let changed = h.owner_does(online("example.com"));
    h.engine.ops_tick().unwrap();
    assert_eq!(h.newest(), changed.id);
    assert_eq!(report(&h, first)["runs"][0]["outcome"], "refused");
    h.engine
        .store
        .put_place("root", &Known::User(0), now())
        .unwrap();
    let waiting = change(h.as_user(0, "first", propose(recurring("restart", now() - 1))));
    h.approve(waiting.id, &[]);
    h.owner_does(Action::Delegate {
        name: "root".into(),
        mode: "read_only".into(),
        app: None,
        expires: None,
    });
    assert_eq!(report(&h, waiting.id)["state"], "stopped");
    let last = approve_plan(&h, "restart");
    let freeze = h.owner_does(Action::AgentGuard {
        mode: "frozen".into(),
    });
    h.engine.ops_tick().unwrap();
    assert_eq!(h.newest(), freeze.id);
    assert_eq!(report(&h, last)["state"], "stopped");
}

#[test]
fn expired_windows_record_misses_without_starting_a_backlog() {
    let h = home();
    h.owner_does(apply(NOTES));
    let start = now() + 3600;
    let plan = h.owner_does(recurring("restart", start));
    h.engine.recurring_tick(start + 86401).unwrap();
    let row = report(&h, plan.id);
    assert_eq!(row["state"], "expired");
    assert_eq!(row["windows_used"], 3);
    for run in row["runs"].as_array().unwrap() {
        assert_eq!(run["outcome"], "missed");
        assert!(run["change"].is_null());
    }
    assert_eq!(h.newest(), plan.id);
}

#[test]
fn an_objective_can_stop_approved_repairs_and_prevent_new_plans() {
    let h = home();
    h.owner_does(apply(NOTES));
    let plan = approve_plan(&h, "restart");
    let rule = h.owner_does(Action::Objective {
        app: "notes".into(),
        access: "configured".into(),
        users: None,
        backup_hours: 0,
        drill_days: 0,
        repairs: None,
        version: None,
    });
    h.engine.ops_tick().unwrap();
    assert_eq!(h.newest(), rule.id);
    assert_eq!(report(&h, plan)["state"], "stopped");
    assert_eq!(
        error(h.agent(propose(recurring("restart", now() + 3600)))).0,
        Code::OwnerOnly
    );
}

#[test]
fn a_pending_decision_delays_start_at_most_twice() {
    let h = home();
    h.owner_does(apply(NOTES));
    let plan = approve_plan(&h, "restart");
    let pending = h.agent_does(online("example.org"));
    assert_eq!(pending.state, State::Waiting);
    for attempt in 1..=3 {
        h.engine.ops_tick().unwrap();
        h.engine.ops_tick().unwrap();
        let row = report(&h, plan);
        if attempt < 3 {
            assert_eq!(row["attempts"], attempt);
            assert_eq!(row["state"], "retrying");
            // Move only the retry timer forward without waiting a real minute.
            h.engine
                .store
                .db()
                .execute(
                    "update recurring set progress=json_set(progress,'$.retry_at',0) where id=?1",
                    [plan as i64],
                )
                .unwrap();
        } else {
            assert_eq!(row["state"], "stopped");
            assert_eq!(row["runs"][0]["attempts"], 3);
            assert_eq!(row["runs"][0]["outcome"], "busy");
        }
    }
    assert_eq!(h.newest(), pending.id);
}

fn release(version: &str) -> String {
    let digest = version.as_bytes().last().unwrap();
    let hash = format!("{digest:02x}").repeat(32);
    NOTES.replace("notes:1.0", &format!("notes:{version}@sha256:{hash}"))
}
fn catalog(h: &Home, body: String) {
    fs::write(h.engine.paths.apps.join("notes.toml"), body).unwrap();
}
#[test]
fn an_up_to_date_app_is_left_alone_and_a_permission_change_requires_review() {
    let h = home();
    let initial = release("1.0.0");
    h.owner_does(apply(&initial));
    catalog(&h, initial);
    let plan = approve_plan(&h, "update");
    h.engine.ops_tick().unwrap();
    assert_eq!(report(&h, plan)["runs"][0]["outcome"], "current");
    h.owner_does(cancel(plan));
    let plan = approve_plan(&h, "update");
    catalog(
        &h,
        format!("{}\n[network]\noutbound=[\"https\"]\n", release("1.0.1")),
    );
    h.engine.ops_tick().unwrap();
    assert_eq!(h.newest(), plan);
    assert_eq!(report(&h, plan)["state"], "stopped");
    assert!(
        report(&h, plan)["reason"]
            .as_str()
            .unwrap()
            .contains("manifest changes")
    );
}

#[test]
fn recurring_backup_storage_drill_patch_and_failed_migration_use_the_normal_worker() {
    let h = home();
    h.owner_does(apply(&release("1.0.0")));
    let plan = approve_plan(&h, "backup");
    let backup = run(&h);
    assert_eq!(backup.state, State::Done, "{backup:?}");
    assert_eq!(report(&h, plan)["runs"][0]["outcome"], "done");
    h.owner_does(cancel(plan));
    catalog(&h, release("1.0.1"));
    let plan = approve_plan(&h, "update");
    let patch = run(&h);
    assert_eq!(patch.state, State::Done, "{patch:?}");
    assert_eq!(report(&h, plan)["revision"], patch.id);
    assert_eq!(h.engine.present("notes").unwrap().version(), "1.0.1");
    h.owner_does(cancel(plan));
    assert_eq!(h.owner_does(Action::Backup).state, State::Done);
    catalog(&h, release("1.0.2"));
    let plan = approve_plan(&h, "update");
    h.fault("notes", Fault::BadUpdate);
    let broken = run(&h);
    assert_eq!(broken.state, State::RolledBack, "{broken:?}");
    assert_eq!(h.engine.present("notes").unwrap().version(), "1.0.1");
    h.engine.ops_tick().unwrap();
    assert_eq!(h.newest(), broken.id);
    assert_eq!(report(&h, plan)["reason"], "rolled_back");

    let copies = h
        .engine
        .in_backup(&h.engine.present("notes").unwrap())
        .unwrap();
    assert!(copies.len() >= 2);
    let plan = approve_plan(&h, "drill");
    let drill = run(&h);
    assert_eq!(drill.state, State::Done, "{drill:?}");
    assert!(matches!(drill.action, Action::RestoreDrill { copy, .. } if copy==copies[0].id));
    h.owner_does(cancel(plan));
}

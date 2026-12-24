//! A device may reconnect under a different client name and run older, delayed work.
use super::{Home, NOTES, apply, approve, change, error, online, propose};
use crate::{now, store::Known};
use trine_core::api::{Action, Code, Reply, Request, State};

fn restart() -> Action {
    Action::Restart {
        app: "notes".into(),
    }
}
fn schedule(start: i64) -> Action {
    Action::Schedule {
        task: "restart".into(),
        image: None,
        app: Some("notes".into()),
        start: Some(start),
        end: Some(start + 600),
        window: None,
    }
}
fn grant(mode: &str, expiry: Option<i64>) -> Action {
    Action::Delegate {
        name: "root".into(),
        mode: mode.into(),
        app: expiry.map(|_| "notes".into()),
        expires: expiry,
    }
}
fn guarded(action: Action, revision: u64) -> Request {
    Request::Submit {
        action,
        reason: "Do this once.".into(),
        request_id: Some("first".into()),
        expected_revision: Some(revision),
    }
}

#[test]
fn a_reconnected_client_gets_the_original_change_even_after_a_restart() {
    let mut home = Home::new();
    let installed = home.owner_does(apply(NOTES));
    let request = guarded(
        Action::Stop {
            app: "notes".into(),
        },
        installed.id,
    );
    let done = home.follow(home.agent(request.clone()));
    home.restart(home.engine.host.clone());
    assert_eq!(change(home.agent(request)).id, done.id);
    assert_eq!(home.newest(), done.id);
    assert_eq!(
        error(home.agent(guarded(
            Action::Start {
                app: "notes".into()
            },
            installed.id
        )))
        .0,
        Code::Invalid
    );
    assert_eq!(home.app("notes").app.revision, done.id);
}

#[test]
fn a_guarded_approval_cannot_overwrite_the_new_revision() {
    let home = Home::new();
    let installed = home.owner_does(apply(NOTES));
    let request = guarded(online("example.com"), installed.id);
    let waiting = change(home.agent(request.clone()));
    assert_eq!(waiting.state, State::Waiting);
    let newer = home.owner_does(Action::Stop {
        app: "notes".into(),
    });
    assert_eq!(
        error(home.owner(approve(waiting.id, &[]))).0,
        Code::Conflict
    );
    assert_eq!(change(home.agent(request)).id, waiting.id);
    assert_eq!(home.app("notes").app.revision, newer.id);
}

#[test]
fn grants_cover_the_whole_place_and_cancel_pending_work() {
    let home = Home::new();
    home.engine
        .store
        .put_place("root", &Known::User(0), now())
        .unwrap();
    home.owner_does(apply(NOTES));
    let call = |who, request| home.as_user(0, who, request);
    let planned = change(call("first", propose(schedule(now() + 3600))));
    assert_eq!(home.approve(planned.id, &[]).state, State::Done);
    let older = change(call("first", propose(online("example.com"))));
    let grant_request = change(call("second", propose(grant("read_only", None))));
    assert_eq!(grant_request.state, State::Waiting);
    assert!(grant_request.allows.is_none());
    home.approve(grant_request.id, &[]);
    assert_eq!(home.change(older.id).state, State::Rejected);
    assert!(home.engine.store.windows(true).unwrap().is_empty());
    assert!(matches!(call("third", Request::Status), Reply::Status(_)));
    for request in [
        propose(restart()),
        propose(grant("normal", None)),
        propose(Action::Backup),
        Request::Reject {
            id: older.id,
            why: String::new(),
        },
    ] {
        assert_eq!(error(call("third", request)).0, Code::OwnerOnly);
    }
    home.owner_does(grant("restart", Some(now() + 600)));
    assert_eq!(
        home.follow(call("other", propose(restart()))).state,
        State::Done
    );
    assert_eq!(
        error(call(
            "other",
            propose(Action::Restart {
                app: "another".into()
            })
        ))
        .0,
        Code::OwnerOnly
    );
    assert_eq!(
        error(call(
            "other",
            propose(Action::Stop {
                app: "notes".into()
            })
        ))
        .0,
        Code::OwnerOnly
    );
    home.engine
        .store
        .set(
            "grant:root",
            Some(&serde_json::to_string(&grant("restart", Some(now() - 1))).unwrap()),
        )
        .unwrap();
    assert_eq!(error(call("other", propose(restart()))).0, Code::OwnerOnly);
    home.owner_does(grant("normal", None));
    assert!(matches!(
        call("other", Request::Preview { action: restart() }),
        Reply::Preview(_)
    ));
}

#[test]
fn a_replacement_app_does_not_inherit_a_grant_or_an_alert() {
    let home = Home::new();
    home.engine
        .store
        .put_place("root", &Known::User(0), now())
        .unwrap();
    home.owner_does(apply(NOTES));
    home.owner_does(grant("restart", Some(now() + 600)));
    home.owner_does(Action::RecoveryTarget {
        app: "notes".into(),
        hours: 12,
    });
    assert!(
        home.status()
            .problems
            .iter()
            .any(|p| p.text.contains("12-hour"))
    );
    home.owner_does(Action::Remove {
        app: "notes".into(),
    });
    let erased = home.owner_does(Action::Erase {
        app: "notes".into(),
        backup: false,
    });
    assert_eq!(erased.state, State::Done);
    home.owner_does(apply(NOTES));
    assert!(
        !home
            .status()
            .problems
            .iter()
            .any(|p| p.text.contains("12-hour"))
    );
    assert_eq!(
        error(home.as_user(0, "new", propose(restart()))).0,
        Code::OwnerOnly
    );
}

#[test]
fn two_clients_cannot_submit_the_same_work_twice() {
    let home = Home::new();
    let installed = home.owner_does(apply(NOTES));
    let request = guarded(restart(), installed.id);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| change(home.agent(request.clone())));
        let other = change(home.agent(request.clone()));
        assert_eq!(first.join().unwrap().id, other.id);
        home.follow(home.agent(request.clone()));
        assert_eq!(home.newest(), other.id);
    });
}

#[test]
fn maintenance_runs_once_and_skips_a_stale_revision() {
    let home = Home::new();
    home.owner_does(apply(NOTES));
    let scheduled = home.owner_does(schedule(now() - 1));
    assert_eq!(scheduled.state, State::Done);
    home.engine.ops_tick().unwrap();
    let child = home.engine.store.windows(false).unwrap()[0].2.unwrap();
    let ran = home.follow(home.agent(Request::Change { id: child }));
    assert_eq!(ran.action, restart());
    home.engine.ops_tick().unwrap();
    assert_eq!(home.newest(), child);
    let future = home.owner_does(schedule(now() + 3600));
    assert_eq!(
        error(home.owner(propose(schedule(now() + 3601)))).0,
        Code::Invalid
    );
    home.owner_does(Action::Stop {
        app: "notes".into(),
    });
    assert_eq!(
        home.engine
            .run_window(&future, &restart(), now() + 600)
            .unwrap_err()
            .code,
        Code::Conflict
    );
    assert_eq!(
        home.app("notes").app.health,
        trine_core::api::Health::Stopped
    );
    assert!(
        home.engine
            .run_window(&future, &restart(), now() - 1)
            .is_err()
    );
}

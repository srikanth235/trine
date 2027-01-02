//! Real engine authentication, approval, records and scheduling with synthetic
//! device keys, owner sessions and a disposable simulated host.
use super::*;
use crate::{now, store::Known};
use serde_json::{Value, json};
use trine_core::api::PlaceKind;

const NEW_PASSWORD: &str = "synthetic recovery test password";
fn emergency(mode: &str, device: Option<&str>) -> Action {
    Action::Emergency {
        mode: mode.into(),
        device: device.map(String::from),
    }
}
fn status(home: &Home) -> Value {
    match home.owner(Request::EmergencyStatus) {
        Reply::Report { data } => data,
        _ => panic!("the owner should see emergency status"),
    }
}
fn issue(home: &Home) -> String {
    home.told(emergency("prepare", None))
}
fn recover(key: &str, drill: bool) -> Request {
    Request::RecoverOwner {
        code: key.into(),
        password: if drill {
            String::new()
        } else {
            NEW_PASSWORD.into()
        },
        drill,
    }
}
fn console(home: &Home, request: Request) -> Reply {
    // SAFETY: geteuid has no preconditions. A simulated engine runs as the test user.
    let uid = unsafe { libc::geteuid() };
    home.engine.handle(
        Envelope {
            token: String::new(),
            agent: None,
            request,
        },
        uid,
    )
}
fn login(home: &mut Home, password: &str) {
    let Reply::Token { token } = console(
        home,
        Request::SignIn {
            password: password.into(),
        },
    ) else {
        panic!("new owner password was refused");
    };
    home.owner = token;
}
fn device(home: &Home, name: &str) -> String {
    let token = auth::new_token().unwrap();
    home.engine
        .store
        .put_place(
            name,
            &Known::Device {
                tokens: vec![auth::hash(&token)],
                kind: PlaceKind::Device,
            },
            1234,
        )
        .unwrap();
    token
}

#[test]
fn only_private_approval_receives_the_key_and_rotation_survives_restart() {
    let mut home = Home::new();
    let change = home.agent_does(emergency("prepare", None));
    assert_eq!(change.state, State::Waiting);
    assert!(change.allows.is_none() && change.told.is_none());
    assert_eq!(error(home.agent(approve(&change, &[]))).0, Code::OwnerOnly);
    assert_eq!(status(&home)["key_ready"], false);
    let approved = home.approve(change.id, &[]);
    assert_eq!(approved.state, State::Done);
    let key = approved.told.unwrap().text;
    let report = home.agent(Request::EmergencyStatus);
    let history = home.agent(Request::Changes {
        app: None,
        before: None,
        limit: 20,
    });
    for reply in [
        report,
        history,
        home.owner(Request::Change { id: change.id }),
    ] {
        let text = serde_json::to_string(&reply).unwrap();
        assert!(!text.contains(&key) && !text.contains(&auth::hash(&key)));
    }
    assert!(home.change(change.id).told.is_none());
    assert_eq!(error(home.agent(recover(&key, true))).0, Code::Invalid);
    assert_eq!(
        error(home.as_user(0, "agent", recover(&key, true))).0,
        Code::SignIn
    );
    assert_eq!(console(&home, recover(&key, true)), Reply::Done);
    assert!(status(&home)["key_checked_at"].is_number());
    let next = issue(&home);
    assert!(next != key);
    home.restart(home.engine.host.clone());
    assert!(status(&home)["key_checked_at"].is_null());
    assert_eq!(error(console(&home, recover(&key, false))).0, Code::SignIn);
    assert_eq!(console(&home, recover(&next, true)), Reply::Done);
    assert_eq!(status(&home)["key_ready"], true);
}

#[test]
fn a_repaired_phone_requires_another_review_and_lockdown_keeps_other_devices_read_only() {
    let mut home = Home::new();
    auth::set_password(&home.engine.store, NEW_PASSWORD).unwrap();
    login(&mut home, NEW_PASSWORD);
    let first = device(&home, "phone");
    let other = device(&home, "laptop");
    let action = emergency("lockdown", Some("phone"));
    let waiting = home.agent_does(action);
    assert!(waiting.allows.is_none());
    let second = device(&home, "phone");
    assert_eq!(error(home.ask(&first, Request::Status)).0, Code::SignIn);
    assert_eq!(home.approve(waiting.id, &[]).state, State::Waiting);
    assert!(matches!(
        home.ask(&second, Request::Status),
        Reply::Status(_)
    ));
    assert_eq!(home.approve(waiting.id, &[]).state, State::Done);
    assert_eq!(error(home.ask(&second, Request::Status)).0, Code::SignIn);
    assert_eq!(error(home.owner(Request::Status)).0, Code::SignIn);
    assert!(matches!(
        home.ask(&other, Request::Status),
        Reply::Status(_)
    ));
    assert_eq!(
        error(home.ask(&other, propose(apply(NOTES)))).0,
        Code::OwnerOnly
    );
    login(&mut home, NEW_PASSWORD);
    let state = status(&home);
    assert_eq!(state["agent_guard"], "frozen");
    assert_eq!(state["last_lockdown"]["device"], "phone");
    assert_eq!(state["last_lockdown"]["places_revoked"], 1);
    assert_eq!(
        home.owner_does(Action::AgentGuard {
            mode: "normal".into()
        })
        .state,
        State::Done
    );
    assert_eq!(error(home.ask(&second, Request::Status)).0, Code::SignIn);
    assert!(matches!(
        home.ask(
            &other,
            Request::Preview {
                action: apply(NOTES)
            }
        ),
        Reply::Preview(_)
    ));
}

#[test]
fn offline_recovery_freezes_writes_cancels_outstanding_work_and_allows_fresh_access() {
    let mut home = Home::new();
    home.owner_does(apply(NOTES));
    let phone = device(&home, "phone");
    let setup = auth::new_setup_code(&home.engine.store).unwrap();
    home.engine
        .store
        .invite(
            "tablet",
            PlaceKind::Device,
            &auth::hash("synthetic pair code"),
            Some("synthetic room"),
            now() + 600,
        )
        .unwrap();
    let key = issue(&home);
    let window = home.owner_does(Action::Schedule {
        task: "restart".into(),
        image: None,
        app: Some("notes".into()),
        start: Some(now() + 3600),
        end: Some(now() + 4200),
        window: None,
    });
    let recurring = home.owner_does(Action::Recurring {
        task: "restart".into(),
        app: Some("notes".into()),
        start: Some(now() + 7200),
        minutes: Some(10),
        every_hours: Some(24),
        until: Some(now() + 172800),
        max_runs: Some(2),
        plan: None,
    });
    let pending = home.agent_does(online("example.org"));
    let before = status(&home);
    assert_eq!(before["waiting"], json!([pending.id]));
    assert_eq!(before["queued_windows"], json!([window.id]));
    assert_eq!(before["recurring"], json!([recurring.id]));
    assert_eq!(console(&home, recover(&key, false)), Reply::Done);
    assert_eq!(error(home.ask(&phone, Request::Status)).0, Code::SignIn);
    assert_eq!(error(home.agent(Request::Status)).0, Code::SignIn);
    assert_eq!(error(home.owner(Request::Status)).0, Code::SignIn);
    assert!(!auth::is_setup_code(&home.engine.store, &setup).unwrap());
    let door = home.engine.store.door(now(), 0).unwrap();
    assert!(door.devices.is_empty() && !door.expects);
    home.restart(home.engine.host.clone());
    assert_eq!(error(console(&home, recover(&key, false))).0, Code::SignIn);
    login(&mut home, NEW_PASSWORD);
    let state = status(&home);
    assert_eq!(state["key_ready"], false);
    assert_eq!(state["agent_guard"], "frozen");
    assert_eq!(state["last_lockdown"]["owner_recovery"], true);
    assert_eq!(state["last_lockdown"]["requests"], json!([pending.id]));
    assert_eq!(state["last_lockdown"]["windows"], json!([window.id]));
    assert_eq!(state["last_lockdown"]["recurring"], json!([recurring.id]));
    for section in ["waiting", "queued_windows", "recurring"] {
        assert_eq!(state[section], json!([]));
    }
    assert_eq!(
        change(home.owner(Request::Change { id: pending.id })).state,
        State::Rejected
    );
    let fresh = device(&home, "phone");
    assert!(matches!(
        home.ask(&fresh, Request::Status),
        Reply::Status(_)
    ));
    assert_eq!(error(home.ask(&phone, Request::Status)).0, Code::SignIn);
    assert_eq!(
        error(home.ask(
            &fresh,
            propose(Action::Restart {
                app: "notes".into()
            })
        ))
        .0,
        Code::OwnerOnly
    );
    assert!(home.visit("notes") > 0);
}

#[test]
fn disposable_drill_rolls_back_the_recovery_including_existing_credentials_and_queues() {
    let home = Home::new();
    let key = issue(&home);
    let phone = device(&home, "phone");
    let pending = home.agent_does(online("example.org"));
    let drill = home.agent_does(emergency("drill", None));
    assert_eq!(drill.state, State::Waiting);
    assert!(drill.allows.is_none());
    let result = home.approve(drill.id, &[]);
    assert_eq!(result.state, State::Done);
    assert!(result.told.is_none());
    let state = status(&home);
    assert_eq!(state["last_drill"]["rolled_back"], true);
    assert_eq!(state["last_drill"]["would_cancel"]["requests_cancelled"], 1);
    assert_eq!(state["agent_guard"], "normal");
    assert!(state["last_lockdown"].is_null());
    assert_eq!(home.change(pending.id).state, State::Waiting);
    assert_eq!(console(&home, recover(&key, true)), Reply::Done);
    assert!(matches!(
        home.ask(&phone, Request::Status),
        Reply::Status(_)
    ));
}

#[test]
fn a_database_failure_leaves_the_key_and_access_intact_and_only_one_retry_can_win() {
    let home = Home::new();
    let key = issue(&home);
    let pending = home.agent_does(online("example.org"));
    home.engine
        .store
        .db()
        .execute_batch(
            "create temp trigger fail_emergency before update on change when new.state='rejected'
        begin select raise(abort,'synthetic failure'); end;",
        )
        .unwrap();
    assert!(matches!(
        console(&home, recover(&key, false)),
        Reply::Error(_)
    ));
    assert_eq!(status(&home)["agent_guard"], "normal");
    assert_eq!(home.change(pending.id).state, State::Waiting);
    assert!(!auth::has_password(&home.engine.store).unwrap());
    home.engine
        .store
        .db()
        .execute_batch("drop trigger fail_emergency")
        .unwrap();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| console(&home, recover(&key, false)));
        let second = console(&home, recover(&key, false));
        let answers = [first.join().unwrap(), second];
        assert_eq!(answers.iter().filter(|r| **r == Reply::Done).count(), 1);
        assert_eq!(
            answers
                .iter()
                .filter(|r| matches!(r,Reply::Error(e) if e.code==Code::SignIn))
                .count(),
            1
        );
    });
}

#[test]
fn racing_owner_writes_cannot_reopen_access_after_recovery() {
    let home = Home::new();
    let key = issue(&home);
    // SAFETY: geteuid takes no arguments. A simulated door has the test uid.
    let uid = unsafe { libc::geteuid() };
    home.engine.at_the_door("test-door".into(), 0, uid).unwrap();
    let race = std::sync::Barrier::new(3);
    let submit = |action| {
        race.wait();
        match home.owner(propose(action)) {
            // A request committed before lockdown or the old session is refused.
            Reply::Change(c) => assert_eq!(c.state, State::Done),
            Reply::Error(e) => assert_eq!(e.code, Code::SignIn),
            _ => panic!("Unexpected response to a concurrent change"),
        }
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            submit(Action::Pair {
                name: Some("cloud".into()),
                cloud: true,
                phone: false,
                person: None,
            })
        });
        scope.spawn(|| {
            submit(Action::AgentGuard {
                mode: "normal".into(),
            })
        });
        race.wait();
        assert_eq!(console(&home, recover(&key, false)), Reply::Done);
    });
    assert!(home.engine.store.door(now(), 0).unwrap().devices.is_empty());
    assert_eq!(home.engine.agent_mode().unwrap(), "frozen");
}

#[test]
fn invalid_recovery_requests_leave_the_offline_key_usable() {
    let home = Home::new();
    let key = issue(&home);
    for weak in ["weak", "  nine char  "] {
        let mut request = recover(&key, false);
        if let Request::RecoverOwner { password, .. } = &mut request {
            *password = weak.into();
        }
        assert_eq!(error(console(&home, request)).0, Code::Invalid);
    }
    let envelope = Envelope {
        token: String::new(),
        agent: None,
        request: recover(&key, false),
    };
    assert_eq!(
        error(home.engine.handle(envelope, u32::MAX)).0,
        Code::OwnerOnly
    );
    for action in [
        emergency("prepare", Some("unexpected")),
        emergency("lockdown", Some("missing")),
        emergency("drill", Some("unexpected")),
        emergency("unknown", None),
    ] {
        assert_eq!(
            error(home.agent(Request::Preview { action })).0,
            Code::Invalid
        );
    }
    assert_eq!(console(&home, recover(&key, true)), Reply::Done);
    assert_eq!(status(&home)["agent_guard"], "normal");
}

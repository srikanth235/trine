//! A device may reconnect under a different client name and run older, delayed work.
use super::{Home, NOTES, apply, approve, change, error, online, propose};
use crate::{now, store::Known, work::last_words};
use trine_core::api::{Action, Code, LogLine, Reply, Request, State};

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
    let pending = home.follow(home.agent(request.clone()));
    assert_eq!(pending.state, State::Waiting);
    let done = home.approve(pending.id, &[]);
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
    assert_eq!(error(home.owner(approve(&waiting, &[]))).0, Code::Conflict);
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

#[test]
fn review_freeze_and_revoke_apply_across_sessions() {
    let mut home = Home::new();
    home.owner_does(apply(NOTES));
    let guard = |mode: &str| Action::AgentGuard { mode: mode.into() };
    let older = home.agent_does(online("example.com"));
    let pending = home.agent_does(guard("review"));
    assert_eq!(pending.state, State::Waiting);
    assert!(pending.allows.is_none());
    assert_eq!(home.approve(pending.id, &[]).state, State::Done);
    assert_eq!(home.change(older.id).state, State::Rejected);
    home.restart(home.engine.host.clone());
    let blocked = home.agent_does(restart());
    assert_eq!(blocked.state, State::Waiting);
    assert!(blocked.allows.is_none());
    assert_eq!(error(home.agent(approve(&blocked, &[]))).0, Code::OwnerOnly);
    home.owner_does(guard("frozen"));
    assert_eq!(error(home.agent(propose(restart()))).0, Code::OwnerOnly);
    assert!(matches!(home.agent(Request::Status), Reply::Status(_)));
    let request = home.agent_does(guard("normal"));
    assert_eq!(request.state, State::Waiting);
    home.approve(request.id, &[]);
    assert_eq!(home.reviewed(restart()).state, State::Done);
    home.owner_does(guard("revoke"));
    assert!(matches!(home.agent(Request::Status), Reply::Error(_)));
    assert!(matches!(home.owner(Request::Status), Reply::Status(_)));
}

#[test]
fn locked_network_rejects_rollback_and_quarantine_survives_restart() {
    let mut home = Home::new();
    home.owner_does(online("example.com"));
    let changed = home.owner_does(apply(NOTES));
    let firewall = |mode: &str| Action::Firewall {
        app: "notes".into(),
        mode: mode.into(),
    };
    home.owner_does(firewall("locked"));
    assert_eq!(
        error(home.owner(super::undo(changed.id))).0,
        Code::OwnerOnly
    );
    assert_eq!(
        error(home.agent(propose(online("example.com")))).0,
        Code::OwnerOnly
    );
    let pending = home.agent_does(Action::Quarantine {
        app: "notes".into(),
    });
    assert!(pending.allows.is_none());
    assert_eq!(home.approve(pending.id, &[]).state, State::Done);
    home.restart(home.engine.host.clone());
    assert_eq!(
        error(home.owner(propose(Action::Start {
            app: "notes".into()
        })))
        .0,
        Code::OwnerOnly
    );
    assert_eq!(error(home.agent(propose(apply(NOTES)))).0, Code::OwnerOnly);
    home.owner_does(firewall("offline"));
    assert_eq!(
        home.owner_does(Action::Start {
            app: "notes".into()
        })
        .state,
        State::Done
    );
    assert_eq!(
        error(home.owner(propose(online("example.com")))).0,
        Code::OwnerOnly
    );
}

#[test]
fn digest_policy_preserves_existing_images_and_rejects_new_tags() {
    let home = Home::new();
    home.owner_does(apply(NOTES));
    let pending = home.agent_does(Action::ImagePolicy {
        mode: "pinned".into(),
    });
    assert!(pending.allows.is_none());
    home.approve(pending.id, &[]);
    assert_eq!(home.reviewed(restart()).state, State::Done);
    let next = NOTES.replace("notes:1.0", "notes:1.1");
    assert_eq!(error(home.owner(propose(apply(NOTES)))).0, Code::Invalid);
    assert_eq!(error(home.owner(propose(apply(&next)))).0, Code::Invalid);
    assert_eq!(
        error(home.agent(propose(apply(&NOTES.replace("notes", "paper"))))).0,
        Code::Invalid
    );
}

#[test]
fn operator_can_control_only_the_named_app_and_cannot_reconfigure_it() {
    let home = Home::new();
    home.engine
        .store
        .put_place("root", &Known::User(0), now())
        .unwrap();
    home.owner_does(apply(NOTES));
    home.owner_does(grant("operate", Some(now() + 600)));
    let call = |action| home.as_user(0, "ops", propose(action));
    assert_eq!(
        home.follow(call(Action::Stop {
            app: "notes".into()
        }))
        .state,
        State::Done
    );
    assert_eq!(
        home.follow(call(Action::Start {
            app: "notes".into()
        }))
        .state,
        State::Done
    );
    assert_eq!(
        error(call(Action::Stop {
            app: "other".into()
        }))
        .0,
        Code::OwnerOnly
    );
    assert_eq!(error(call(online("example.com"))).0, Code::OwnerOnly);
}

#[test]
fn traffic_alerts_use_only_local_web_samples_and_preserve_completed_windows() {
    use trine_core::api::{WebCounts, WebSample};
    let home = Home::new();
    home.owner_does(apply(NOTES));
    let counts = WebCounts {
        requests: 1200,
        ..Default::default()
    };
    let burst = WebSample {
        seconds: 10,
        total: counts.clone(),
        apps: [("notes".into(), counts.clone()), ("unknown".into(), counts)].into(),
        ..Default::default()
    };
    assert!(matches!(
        home.agent(Request::WebSample {
            sample: burst.clone()
        }),
        Reply::Error(_)
    ));
    // SAFETY: geteuid takes no arguments and cannot fail. A simulated web process shares our uid.
    let uid = unsafe { libc::geteuid() };
    home.engine.web_sample(burst, uid).unwrap();
    home.engine.web_sample(WebSample::default(), uid).unwrap();
    let Reply::Report { data } = home.agent(Request::Traffic {
        app: Some("notes".into()),
    }) else {
        panic!()
    };
    assert_eq!(data["sample"]["total"]["requests"], 0);
    assert_eq!(data["recent_windows"][0]["counts"]["requests"], 1200);
    assert_eq!(data["alerts"].as_array().unwrap().len(), 2);
    assert!(
        home.status()
            .problems
            .iter()
            .any(|p| p.app.as_deref() == Some("notes") && p.text.contains("flood"))
    );
    for _ in 0..35 {
        home.engine
            .web_sample(
                WebSample {
                    seconds: 10,
                    ..Default::default()
                },
                uid,
            )
            .unwrap();
    }
    let Reply::Report { data } = home.agent(Request::Traffic { app: None }) else {
        panic!()
    };
    assert_eq!(data["recent_windows"].as_array().unwrap().len(), 30);
}

#[test]
fn status_finds_all_configured_checks_by_installation() {
    let home = Home::new();
    let store = &home.engine.store;
    for key in [
        "gateway:1:sources",
        "objective:2",
        "ip:3:2001:db8::1",
        "block_version:4",
        "recovery:5",
        "unrelated:6",
    ] {
        store.set(key, Some("1")).unwrap();
    }
    let checks = store.status_checks().unwrap();
    assert_eq!(checks.gateway, [1, 2, 3, 4].into());
    assert_eq!(checks.objective, [2].into());
    assert_eq!(checks.recovery, [5].into());
    store.set("objective:2", None).unwrap();
    let checks = store.status_checks().unwrap();
    assert!(!checks.gateway.contains(&2));
    assert!(checks.objective.is_empty());
}

#[test]
fn readiness_reuses_only_configuration_and_sees_replacements_and_erasure() {
    use crate::{engine::lock, watch::Seen};
    use std::sync::Arc;
    use trine_core::vm::Vitals;

    let mut home = Home::new();
    home.reviewed(apply(NOTES));
    // No watcher on this connection. Each live observation below is deliberate.
    home.engine = super::engine_in(&home.dir, home.engine.host.clone(), &home.config);
    let store = &home.engine.store;
    let read = || match home.agent(Request::Readiness) {
        Reply::Report { data } => data,
        other => panic!("{other:?}"),
    };
    let original = store.inventory().unwrap();
    assert_eq!(original["notes"].disk_mib, 1024);
    for free in [150, 93] {
        let seen = Seen::healthy(Some(Vitals {
            disk_total_mib: 980,
            disk_free_mib: free,
            ..Default::default()
        }));
        lock(&home.engine.seen).insert("notes".into(), seen);
        let ready = read();
        assert_eq!(ready["apps"]["notes"]["free_disk_mib"], free);
        assert_eq!(ready["requested_memory_mib"], 256);
        assert_eq!(ready["requested_disk_mib"], 1024);
        assert!(Arc::ptr_eq(&original, &store.inventory().unwrap()));
    }
    let mut record = store.app("notes").unwrap().unwrap();
    record.wanted = false;
    record.manifest.disk.mib = 2048;
    record.last += 1;
    store.put_app("notes", &record).unwrap();
    let ready = read();
    assert_eq!(ready["apps"]["notes"]["revision"], record.last);
    assert!(ready["apps"]["notes"]["disk"].is_null());
    assert_eq!(ready["requested_memory_mib"], 0);
    assert_eq!(ready["requested_disk_mib"], 2048);
    assert!(!Arc::ptr_eq(&original, &store.inventory().unwrap()));

    let second = super::Store::open(&home.engine.paths).unwrap();
    second.forget_app("notes").unwrap();
    assert_eq!(read()["apps"], serde_json::json!({}));
    second.put_app("notes", &record).unwrap();
    assert_eq!(read()["requested_disk_mib"], 2048);
    store.forget_app("notes").unwrap();
    assert_eq!(read()["requested_disk_mib"], 0);
}
#[test]
fn a_failed_change_says_what_the_app_itself_said_last_and_why_it_ended() {
    let line = |service: Option<&str>, text: &str| LogLine {
        at: 1,
        service: service.map(String::from),
        text: text.into(),
    };
    let app = |text| line(Some("app"), text);
    let mut log = vec![
        app("An error from before."),
        app("Unhandled exception. The path `/config` has too little room."),
        app("   at Startup.Error()"),
        app("--- End of exception trail ---"),
        app("one"),
        app("two"),
        app("three"),
        line(None, "Service app stopped (exited, exit 1)."),
        line(None, "It ended too often, so it isn't started again."),
    ];
    let reason = "Unhandled exception. The path `/config` has too little room.";
    assert_eq!(last_words(&log), [reason, "one", "two", "three"]);
    log.drain(..7);
    assert_eq!(last_words(&log)[1], log[1].text);
    assert!(last_words(&[]).is_empty());
}
#[test]
fn an_app_is_warned_of_data_its_image_loses_unless_its_file_says_so() {
    let home = Home::new();
    let warned = |folders: &str| {
        let file = NOTES
            .replace(
                "docker.io/example/notes:1.0",
                "docker.io/library/mariadb:12",
            )
            .replace("data = [\"/data\"]", folders);
        let change = home.owner_does(apply(&file));
        assert_eq!(change.state, State::Done, "{:?}", change.steps);
        let lost = |text: &str| text.contains("keeps data in `/var/lib/mysql`");
        change.steps.iter().any(|step| lost(&step.text))
    };
    assert!(warned("data = [\"/data\"]"));
    assert!(!warned(
        "data = [\"/data\"]\nscratch = [\"/var/lib/mysql\"]"
    ));
}

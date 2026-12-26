//! Owner consent, effective access and current evidence are distinct.
use super::*;
use crate::now;
use serde_json::{Value, json};
use trine_core::{api::WebSample, config::Backup};

const URL: &str = "https://home.example.org:8443";

fn configured(backup: bool) -> Home {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let config = Config {
        url: URL.into(),
        backup: backup.then(|| Backup {
            to: dir.join("repo").to_str().unwrap().into(),
            credentials: None,
            append_only: false,
            vault: false,
        }),
        ..Config::default()
    };
    let h = Home::configured(dir, Arc::new(host), config);
    h.owner_does(apply(NOTES));
    h
}
fn objective(access: &str, version: Option<u64>) -> Action {
    Action::Objective {
        app: "notes".into(),
        access: access.into(),
        version,
        users: (access == "mfa").then(|| "alex".into()),
        repairs: None,
        backup_hours: 0,
        drill_days: 0,
    }
}
fn observed(h: &Home) -> Value {
    match h.agent(Request::Objectives {
        app: Some("notes".into()),
    }) {
        Reply::Report { data } => data["apps"]["notes"].clone(),
        other => panic!("Expected objectives, got {other:?}"),
    }
}
fn sample(h: &Home, at: i64, gateway: Value) -> Value {
    // SAFETY: the simulated local web worker shares this process's UID.
    let uid = unsafe { libc::geteuid() };
    let sample = WebSample {
        seconds: 1,
        gateway,
        ..WebSample::default()
    };
    match h.engine.web_sample_at(sample, uid, at).unwrap() {
        Reply::Report { data } => data,
        reply => panic!("{reply:?}"),
    }
}
fn seen(dispatch: &Value) -> Value {
    let policy = &dispatch["gateways"]["notes"];
    json!({"apps":{"notes":{"born":policy["born"],"versions":policy["versions"],"identity":{"missing_enrollments":0}}}})
}

#[test]
fn the_owner_decides_privately_and_stale_approvals_cannot_restore_an_old_rule() {
    let h = configured(false);
    assert_eq!(observed(&h)["state"], "unset");
    let waiting = h.agent_does(objective("closed", None));
    assert_eq!(waiting.state, State::Waiting);
    assert!(waiting.allows.is_none());
    assert_eq!(observed(&h)["state"], "unset");
    assert_eq!(h.approve(waiting.id, &[]).state, State::Done);
    assert_eq!(
        error(h.agent(propose(objective("configured", None)))).0,
        Code::Conflict
    );
    let old = h.agent_does(objective("configured", Some(waiting.id)));
    let clear = h.owner_does(objective("clear", Some(waiting.id)));
    assert_eq!(error(h.owner(approve(old.id, &[]))).0, Code::Conflict);
    let report = observed(&h);
    assert_eq!(report["version"], clear.id);
    assert_eq!(report["state"], "unset");
    assert_eq!(
        error(h.agent(propose(objective("closed", None)))).0,
        Code::Conflict
    );
}

#[test]
fn a_closed_route_requires_current_enforcement_evidence_and_ignores_a_reopen() {
    let h = configured(false);
    let objective = h.owner_does(objective("closed", None));
    assert_eq!(observed(&h)["state"], "attention");
    h.owner_does(Action::WebAccess {
        app: "notes".into(),
        mode: "configured".into(),
        until: None,
    });
    let dispatch = sample(&h, now(), json!({}));
    assert_eq!(dispatch["rules"]["notes"]["closed"], true);
    assert_eq!(
        dispatch["gateways"]["notes"]["versions"]["objective"],
        objective.id
    );
    assert_eq!(observed(&h)["gateway"]["state"], "pending");
    let evidence = seen(&dispatch);
    sample(&h, now() - 60, evidence.clone());
    assert_eq!(observed(&h)["gateway"]["state"], "stale");
    let mut old = evidence.clone();
    old["apps"]["notes"]["versions"]["objective"] = json!(0);
    sample(&h, now(), old);
    assert_eq!(observed(&h)["state"], "attention");
    sample(&h, now(), evidence);
    assert_eq!(observed(&h)["state"], "met");
}

fn login(version: u64, user: &str) -> Action {
    Action::WebPolicy {
        app: "notes".into(),
        section: "identity".into(),
        version: Some(version),
        policy: json!({"users":[user],"session_minutes":30}).to_string(),
    }
}
fn mfa() -> (Home, Value, u64) {
    let h = configured(false);
    assert_eq!(
        error(h.agent(propose(objective("mfa", None)))).0,
        Code::Invalid
    );
    let login = h.owner_does(login(0, "alex"));
    let born = h.engine.present("notes").unwrap().born;
    let https = h.owner_does(Action::Https {
        mode: "local".into(),
        port: 8443,
        url: Some(URL.into()),
        hosts: Some(format!("notes:{born}")),
    });
    assert_eq!(https.state, State::Done);
    h.owner_does(objective("mfa", None));
    let dispatch = sample(&h, now(), json!({}));
    let mut evidence = seen(&dispatch);
    evidence["https"] = json!({"mode":"local","port":8443,"listening":true,"certificate":"local","error":null,
        "domains":["home.example.org","notes.home.example.org"]});
    (h, evidence, login.id)
}

#[test]
fn a_changed_login_group_closes_the_route_even_if_the_new_policy_was_observed() {
    let (h, mut evidence, version) = mfa();
    let dispatch = sample(&h, now(), evidence.clone());
    assert_eq!(dispatch["rules"]["notes"]["closed"], false);
    assert_eq!(observed(&h)["state"], "met");
    evidence["apps"]["notes"]["identity"]["missing_enrollments"] = json!(1);
    sample(&h, now(), evidence.clone());
    assert_eq!(observed(&h)["state"], "attention");
    let changed = h.owner_does(login(version, "pat"));
    let dispatch = sample(&h, now(), json!({}));
    assert_eq!(dispatch["rules"]["notes"]["closed"], true);
    evidence["apps"] = seen(&dispatch)["apps"].clone();
    sample(&h, now(), evidence.clone());
    assert_eq!(observed(&h)["state"], "attention");
    h.owner_does(login(changed.id, "alex"));
    let dispatch = sample(&h, now(), json!({}));
    assert_eq!(dispatch["rules"]["notes"]["closed"], false);
    evidence["apps"] = seen(&dispatch)["apps"].clone();
    sample(&h, now(), evidence);
    assert_eq!(observed(&h)["state"], "met");
}

#[test]
fn the_login_goal_needs_a_listener_and_certificate_for_this_installation() {
    let (h, evidence, _) = mfa();
    for (field, value) in [
        ("mode", json!("disabled")),
        ("listening", json!(false)),
        ("certificate", json!("off")),
        ("domains", json!(["home.example.org"])),
        ("port", json!(9443)),
        ("error", json!("unavailable")),
    ] {
        let mut missing = evidence.clone();
        missing["https"][field] = value;
        sample(&h, now(), missing);
        assert_eq!(observed(&h)["state"], "attention", "{field}");
    }
    let mut missing = evidence.clone();
    missing.as_object_mut().unwrap().remove("https");
    sample(&h, now(), missing);
    assert_eq!(observed(&h)["state"], "attention");
    sample(&h, now(), evidence);
    assert_eq!(observed(&h)["state"], "met");
}

#[test]
fn an_objective_limits_scheduled_repairs_even_after_approval() {
    let h = configured(false);
    let mut rule = objective("configured", None);
    if let Action::Objective { repairs, .. } = &mut rule {
        *repairs = Some("restart".into());
    }
    let first = h.owner_does(rule);
    let at = now() + 3600;
    let schedule = Action::Schedule {
        task: "restart".into(),
        app: Some("notes".into()),
        start: Some(at),
        end: Some(at + 300),
        image: None,
        window: None,
    };
    let pending = h.agent_does(schedule.clone());
    assert_eq!(pending.state, State::Waiting);
    let approved = h.approve(pending.id, &[]);
    h.owner_does(objective("configured", Some(first.id)));
    assert_eq!(error(h.owner(propose(schedule))).0, Code::OwnerOnly);
    let child = Action::Restart {
        app: "notes".into(),
    };
    assert_eq!(
        h.engine
            .run_window(&approved, &child, at + 300)
            .unwrap_err()
            .code,
        Code::OwnerOnly
    );
}

#[test]
fn a_missing_old_or_removed_repository_copy_cannot_satisfy_a_recovery_goal() {
    let h = configured(true);
    let mut rule = objective("configured", None);
    if let Action::Objective {
        backup_hours,
        drill_days,
        ..
    } = &mut rule
    {
        *backup_hours = 24;
        *drill_days = 7;
    }
    h.owner_does(rule);
    let missing = observed(&h);
    assert_eq!(missing["state"], "attention");
    assert_eq!(missing["issues"].as_array().unwrap().len(), 2);
    assert!(missing["latest_repository_copy"].is_null());
    assert!(missing["last_successful_drill"].is_null());
    assert_eq!(h.owner_does(Action::Backup).state, State::Done);
    let app = h.engine.present("notes").unwrap();
    let copy = h.engine.in_backup(&app).unwrap().remove(0);
    assert_eq!(observed(&h)["issues"].as_array().unwrap().len(), 1);
    let drill = h.owner_does(Action::RestoreDrill {
        app: "notes".into(),
        copy: copy.id,
    });
    assert_eq!(drill.state, State::Done);
    assert_eq!(observed(&h)["state"], "met");
    let id = copy.from.unwrap();
    let record = serde_json::to_string(&copy.app).unwrap();
    for age in [2 * 86400, -86400] {
        h.engine
            .store
            .put_remote(&id, "notes", now() - age, &record)
            .unwrap();
        assert_eq!(observed(&h)["state"], "attention");
    }
    h.engine
        .store
        .put_remote(&id, "notes", now(), &record)
        .unwrap();
    h.engine
        .store
        .edit_change(drill.id, |change, _| {
            change.finished = Some(now() - 8 * 86400)
        })
        .unwrap();
    assert_eq!(observed(&h)["state"], "attention");
    h.engine.store.forget_remote(&id).unwrap();
    let missing = observed(&h);
    assert!(missing["last_successful_drill"].is_null());
    assert_eq!(missing["issues"].as_array().unwrap().len(), 2);
}

#[test]
fn quota_and_live_use_are_distinct_even_without_an_objective() {
    let h = configured(false);
    let report = |request| {
        let Reply::Report { data } = h.agent(request) else {
            panic!("Expected a report")
        };
        data
    };
    let summary = h.app("notes").app;
    let usage = summary.disk.expect("simulation has a sample");
    assert_eq!(summary.requested_disk_mib, Some(1024));
    let mut legacy = json!(summary);
    legacy.as_object_mut().unwrap().remove("requested_disk_mib");
    assert!(
        serde_json::from_value::<trine_core::api::App>(legacy)
            .unwrap()
            .requested_disk_mib
            .is_none()
    );
    let ready = report(Request::Readiness);
    assert_eq!(ready["simulated"], true);
    assert_eq!(ready["requested_disk_mib"], 1024);
    assert_eq!(
        ready["virtual_disk_limits_mib"],
        ready["requested_disk_mib"]
    );
    assert!(ready["disk_limit_enforced"].is_null());
    assert!(ready["restore_formats"].is_null());
    assert_eq!(observed(&h)["state"], "unset");
    let details = [
        ready["apps"]["notes"].clone(),
        observed(&h),
        report(Request::Monitoring {
            app: Some("notes".into()),
            before: None,
        })["live"]["apps"]["notes"]
            .clone(),
        report(Request::Recovery { app: None })["apps"][0].clone(),
        report(Request::UpdatePlan { app: None })["apps"][0].clone(),
        report(Request::VerifyApp {
            app: "notes".into(),
        }),
        report(Request::SecurityReview {
            app: "notes".into(),
        }),
    ];
    for row in details {
        assert_eq!(row["disk"], json!(usage));
        assert_eq!(row["requested_disk_mib"], 1024);
        assert_eq!(row["free_disk_mib"], usage.total_mib - usage.used_mib);
    }
    h.owner_does(Action::Stop {
        app: "notes".into(),
    });
    for row in [
        observed(&h),
        report(Request::RecoveryKit)["apps"]["notes"].clone(),
    ] {
        assert_eq!(row["requested_disk_mib"], 1024);
        assert_eq!(row.get("disk"), Some(&Value::Null));
        assert_eq!(row.get("free_disk_mib"), Some(&Value::Null));
    }
}

#[test]
fn a_saved_disk_size_is_independent_of_later_growth_and_the_drill_needs_consent() {
    let h = configured(true);
    assert_eq!(h.owner_does(Action::Backup).state, State::Done);
    let growth = h.owner_does(apply(&NOTES.replace("1G", "2G")));
    assert_eq!(growth.state, State::Done);
    let kit = h.engine.recovery_kit().unwrap();
    assert_eq!(kit["simulated"], true);
    assert!(kit["restore_formats"].is_null());
    let entry = &kit["apps"]["notes"];
    assert_eq!(entry["requested_disk_mib"], 2048);
    assert_eq!(entry["latest_copy_requested_disk_mib"], 1024);
    assert!(entry["last_successful_drill"].is_null());
    assert_eq!(observed(&h)["requested_disk_mib"], 2048);
    let Reply::Report { data } = h.agent(Request::Recovery {
        app: Some("notes".into()),
    }) else {
        panic!()
    };
    let saved = &data["newest_first"][0];
    assert_eq!(saved["requested_disk_mib"], 1024);
    assert_eq!(saved["copy"], entry["latest_repository_copy_id"]);
    let drill = h.agent_does(Action::RestoreDrill {
        app: "notes".into(),
        copy: saved["copy"].as_str().unwrap().into(),
    });
    assert_eq!(drill.state, State::Waiting);
    assert!(drill.allows.is_none());
    assert_eq!(h.approve(drill.id, &[]).state, State::Done);
    assert_eq!(h.app("notes").app.revision, growth.id);
    assert!(h.engine.recovery_kit().unwrap()["apps"]["notes"]["last_successful_drill"].is_number());
    assert_eq!(h.app("notes").app.requested_disk_mib, Some(2048));
}

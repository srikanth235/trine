use super::*;

#[test]
fn freshness_installation_and_version_are_all_needed() {
    let mut policy = Gateway {
        born: 2,
        ..Default::default()
    };
    policy.versions.insert("blocks".into(), 3);
    let mut runtime = json!({"apps":{"notes":{"born":1,"versions":{"blocks":3}}}});
    let at = now();
    assert_eq!(check("notes", &policy, None, &runtime).state, "stale");
    assert_eq!(check("notes", &policy, Some(at), &runtime).state, "pending");
    runtime["apps"]["notes"]["born"] = json!(2);
    assert_eq!(
        check("notes", &policy, Some(at), &runtime).state,
        "observed"
    );
    assert_eq!(
        check("notes", &policy, Some(at - 7), &runtime).state,
        "stale"
    );
    policy.versions.insert("blocks".into(), 4);
    assert_eq!(check("notes", &policy, Some(at), &runtime).state, "pending");
}

#[test]
fn only_active_controls_raise_problems() {
    let mut policy = Gateway::default();
    let runtime = json!({"apps":{"notes":{"born":0,"versions":{},"filter":{"active_lockouts":1},
        "identity":{"missing_enrollments":1}}}});
    assert!(
        check("notes", &policy, Some(now()), &runtime)
            .issues
            .is_empty()
    );
    policy.identity.users.push("alex".into());
    policy.filter.login = Some(trine_core::filter::Login {
        path: "/login".into(),
        failures: 5,
        window_seconds: 60,
        ban_seconds: 300,
    });
    let report = check("notes", &policy, Some(now()), &runtime);
    assert_eq!(report.state, "attention");
    assert_eq!(report.issues.len(), 2);
    assert!(!json!(report).to_string().contains("alex"));
}

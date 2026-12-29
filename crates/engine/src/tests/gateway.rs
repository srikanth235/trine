//! The owner controls the scope. A paired agent can read the applied policy
//! and propose changes, while only the local web service supplies evidence.
use super::*;
use serde_json::{Value, json};
use trine_core::api::{WebCounts, WebSample};

const URL: &str = "https://home.example.org";

fn installed() -> Home {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let home = Home::configured(
        dir,
        Arc::new(host),
        Config {
            url: URL.to_owned(),
            ..Default::default()
        },
    );
    assert_eq!(home.owner_does(apply(NOTES)).state, State::Done);
    home
}

fn policy(section: &str, version: u64, value: Value) -> Action {
    Action::WebPolicy {
        app: "notes".into(),
        section: section.into(),
        policy: value.to_string(),
        version: Some(version),
    }
}

fn https(url: &str, hosts: &str) -> Action {
    Action::Https {
        mode: "staging".into(),
        port: 8443,
        url: Some(url.into()),
        hosts: Some(hosts.into()),
    }
}

fn report(home: &Home) -> Value {
    match home.agent(Request::Gateway { app: None }) {
        Reply::Report { data } => data,
        e => panic!("{e:?}"),
    }
}

fn approved(home: &Home, action: Action) -> u64 {
    let pending = home.agent_does(action);
    assert_eq!(pending.state, State::Waiting);
    assert!(pending.allows.is_none());
    let done = home.approve(pending.id, &[]);
    assert_eq!(done.state, State::Done, "{done:?}");
    done.id
}

fn sample(home: &Home, at: i64, seconds: u32, requests: u64) -> Value {
    let counts = WebCounts {
        requests,
        ..Default::default()
    };
    let sample = WebSample {
        seconds,
        total: counts.clone(),
        apps: [("notes".into(), counts)].into(),
        ..Default::default()
    };
    // SAFETY: geteuid has no preconditions. The simulated web worker shares our uid.
    let uid = unsafe { libc::geteuid() };
    match home.engine.web_sample_at(sample, uid, at).unwrap() {
        Reply::Report { data } => data,
        e => panic!("{e:?}"),
    }
}

#[test]
fn replacing_a_section_preserves_the_others_and_stale_approvals_are_refused() {
    let home = installed();
    let identity = policy(
        "identity",
        0,
        json!({"users":["alex"],"session_minutes":60}),
    );
    let Reply::Preview(preview) = home.agent(Request::Preview {
        action: identity.clone(),
    }) else {
        panic!("Expected a preview")
    };
    assert!(!preview.needs_approval.is_empty());
    assert!(preview.effects.iter().any(|text| text.contains("alex")));
    let version = approved(&home, identity.clone());
    let filter = approved(&home, policy("filter", 0, json!({"waf":true})));
    assert_eq!(error(home.agent(propose(identity))).0, Code::Conflict);
    let pending = home.agent_does(policy("identity", version, json!({})));
    assert_eq!(pending.state, State::Waiting);
    let update = home.owner_does(policy(
        "identity",
        version,
        json!({"users":["pat"],"session_minutes":5}),
    ));
    assert_eq!(update.state, State::Done);
    assert_eq!(error(home.owner(approve(&pending, &[]))).0, Code::Conflict);
    let data = report(&home);
    let notes = &data["apps"]["notes"];
    assert_eq!(notes["versions"]["identity"], update.id);
    assert_eq!(notes["versions"]["filter"], filter);
    assert_eq!(notes["filter"]["waf"], true);
    assert_eq!(notes["identity"]["users"], json!(["pat"]));
    assert!(notes["identity"].get("revision").is_none());
    let dispatch = sample(&home, crate::now(), 1, 0);
    assert_eq!(
        dispatch["gateways"]["notes"]["identity"]["revision"],
        update.id
    );
    approved(&home, policy("filter", filter, json!({})));
    assert_eq!(
        report(&home)["apps"]["notes"]["identity"],
        notes["identity"]
    );
}

#[test]
fn invalid_rules_and_mismatched_domains_are_rejected_before_approval() {
    let home = installed();
    for action in [
        policy(
            "identity",
            0,
            json!({"users":["alex","alex"],"session_minutes":10}),
        ),
        policy(
            "identity",
            0,
            json!({"users":["alex"],"session_minutes":1441}),
        ),
        policy(
            "identity",
            0,
            json!({"users":["alex"],"session_minutes":1,"revision":2}),
        ),
        policy("cache", 0, json!({"paths":["/assets/../"],"seconds":2})),
        policy("sources", 0, json!({"deny":["192.0.2.4/24"]})),
        policy(
            "sources",
            0,
            json!({"allow_countries":["US"],"deny_countries":["DE"]}),
        ),
        policy(
            "mitigation",
            0,
            json!({"per_second":5,"duration_seconds":5,"cooldown_seconds":60}),
        ),
        Action::BlockIp {
            app: "notes".into(),
            address: "192.0.2.0/24".into(),
            until: crate::now() - 1,
        },
        https("https://different.example.org", "notes:1"),
        https(URL, "notes:0"),
    ] {
        assert_eq!(
            error(home.agent(Request::Preview { action })).0,
            Code::Invalid
        );
    }
    let http = Home::new();
    http.owner_does(apply(NOTES));
    let guarded = policy("identity", 0, json!({"users":["alex"],"session_minutes":1}));
    assert_eq!(error(http.agent(propose(guarded))).0, Code::Invalid);
}

#[test]
fn approved_hosts_are_pinned_to_the_configured_url_and_the_app_installation() {
    let mut home = installed();
    let before = report(&home);
    let host = before["https"]["eligible_hosts"][0].as_str().unwrap();
    approved(&home, https(URL, host));
    approved(
        &home,
        policy("cache", 0, json!({"paths":["/assets/"],"seconds":60})),
    );
    let block = |until| Action::BlockIp {
        app: "notes".into(),
        address: "192.0.2.0/24".into(),
        until,
    };
    let until = crate::now() + 3600;
    approved(&home, block(until));
    let data = sample(&home, crate::now(), 1, 0);
    assert_eq!(data["hosts"], json!(["notes"]));
    assert_eq!(data["gateways"]["notes"]["blocks"]["192.0.2.0/24"], until);
    approved(&home, block(0));
    assert_eq!(report(&home)["apps"]["notes"]["blocks"], json!({}));
    let restart = |home: &mut Home, url: &str| {
        home.config.url = url.to_owned();
        let host = Simulated::with_pace(&Paths::inside(&home.dir), 0.0);
        home.restart(Arc::new(host));
    };
    restart(&mut home, "https://different.example.org");
    assert_eq!(report(&home)["https"]["effective"]["mode"], "disabled");
    restart(&mut home, URL);
    assert_eq!(report(&home)["https"]["effective"]["mode"], "staging");
    let remove = || Action::Remove {
        app: "notes".into(),
    };
    let removed = home.owner_does(remove());
    assert_eq!(removed.state, State::Done);
    assert_eq!(report(&home)["https"]["app_names"], json!([]));
    assert_eq!(
        home.owner_does(Action::Undo { id: removed.id }).state,
        State::Done
    );
    assert_eq!(report(&home)["https"]["app_names"], json!(["notes"]));
    assert_eq!(home.owner_does(remove()).state, State::Done);
    assert_eq!(
        home.owner_does(Action::Erase {
            app: "notes".into(),
            backup: false
        })
        .state,
        State::Done
    );
    assert_eq!(home.owner_does(apply(NOTES)).state, State::Done);
    let after = report(&home);
    assert_ne!(
        after["apps"]["notes"]["born"],
        before["apps"]["notes"]["born"]
    );
    assert_eq!(after["https"]["app_names"], json!([]));
    assert_eq!(after["apps"]["notes"]["versions"], json!({}));
    assert_eq!(
        error(home.agent(propose(https(URL, host)))).0,
        Code::Invalid
    );
}

fn arm(home: &Home, version: u64) -> u64 {
    approved(
        home,
        policy(
            "mitigation",
            version,
            json!({"per_second":10,"duration_seconds":30,"cooldown_seconds":60}),
        ),
    )
}

#[test]
fn only_consecutive_complete_pressured_windows_under_the_current_policy_count() {
    let home = installed();
    let version = arm(&home, 0);
    let at = crate::now();
    let high = |offset| sample(&home, at + offset, 10, 1000);
    high(-120);
    high(-110);
    // An extended gap, a quiet window and a new approval all reset the streak.
    high(-80);
    high(-70);
    sample(&home, at - 60, 10, 1);
    high(-50);
    high(-40);
    let current = arm(&home, version);
    high(-20);
    sample(&home, at - 14, 6, 1200);
    high(-10);
    assert_eq!(report(&home)["apps"]["notes"]["activations"], json!([]));
    let active = high(0);
    assert_eq!(active["rules"]["notes"]["per_second"], 10);
    let data = report(&home);
    let activation = &data["apps"]["notes"]["activations"][0];
    assert_eq!(activation["policy"], current);
    assert_eq!(activation["last_window_requests"], 1000);
    assert_eq!(activation["started"], at);
    assert_eq!(activation["until"], at + 30);
    assert_eq!(activation["cooldown_until"], at + 90);
}

#[test]
fn automatic_limits_expire_wait_through_cooldown_and_respect_manual_rules() {
    let home = installed();
    let version = arm(&home, 0);
    // Deliver an earlier burst so its limit has expired by the time the agent
    // reads the report. No wall clock sleeps or fabricated store records.
    let now = crate::now();
    let burst = |offset| sample(&home, now + offset, 10, 1000);
    for offset in [-110, -100, -90] {
        burst(offset);
    }
    let data = report(&home);
    let notes = &data["apps"]["notes"];
    assert_eq!(notes["activations"][0]["until"], now - 60);
    assert_eq!(notes["activations"][0]["cooldown_until"], now);
    assert_eq!(notes["web_rule"]["per_second"], 0);
    for step in 1..9 {
        burst(-90 + step * 10);
    }
    let count = || {
        report(&home)["apps"]["notes"]["activations"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(count(), 1);
    let active = burst(0);
    assert_eq!(active["rules"]["notes"]["limit_until"], now + 30);
    assert_eq!(count(), 2);
    let manual = |per_second| Action::RateLimit {
        app: "notes".into(),
        per_second,
        until: now + 300,
    };
    let rule = || sample(&home, now, 1, 0)["rules"]["notes"].clone();
    approved(&home, manual(4));
    assert_eq!(rule()["per_second"], 4);
    assert_eq!(rule()["limit_until"], now + 300);
    approved(&home, manual(40));
    assert_eq!(rule()["per_second"], 10);
    assert_eq!(rule()["limit_until"], now + 30);
    approved(&home, policy("mitigation", version, json!({})));
    assert_eq!(rule()["per_second"], 40);
    assert_eq!(rule()["limit_until"], now + 300);
    for offset in [90, 100, 110] {
        burst(offset);
    }
    assert_eq!(count(), 2);
}

/// `notes` signs people in, and `reader` sends them there.
fn sign_in(url: &str) -> Home {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let config = Config {
        url: url.into(),
        ..Default::default()
    };
    let home = Home::configured(dir, Arc::new(host), config);
    let provider = swap(
        NOTES,
        "[secrets]",
        "[network.provides]\noidc = 1411\n[secrets]",
    );
    assert_eq!(home.owner_does(apply(&provider)).state, State::Done);
    home
}
fn reader() -> Action {
    let named = swap(NOTES, "name = \"notes\"", "name = \"reader\"");
    apply(&swap(
        &named,
        "[secrets]",
        "[network]\nuses = [\"oidc\"]\n[secrets]",
    ))
}
fn expects(home: &Home) -> Vec<String> {
    let Reply::Preview(preview) = home.agent(Request::Preview { action: reader() }) else {
        panic!("Expected a preview")
    };
    let mut effects = preview.effects;
    assert!(effects.contains(&"It can reach `oidc`, which `notes` provides.".into()));
    effects.retain(|text| text.contains("https://"));
    effects
}

#[test]
fn an_approved_link_says_whether_the_address_is_https() {
    for (url, host, port, tls) in [
        ("http://localhost:7474", "notes.localhost", 7474, false),
        (URL, "notes.home.example.org", 443, true),
    ] {
        let home = sign_in(url);
        assert_eq!(home.owner_does(reader()).state, State::Done);
        let apps = home.engine.store.apps().unwrap();
        let alias = home.engine.launch(&apps["reader"]).unwrap().uses["oidc"]
            .alias
            .clone()
            .unwrap();
        assert_eq!(
            (alias.host.as_str(), alias.port, alias.tls),
            (host, port, tls)
        );
    }
}

#[test]
fn the_proxy_hears_where_https_is_served_whenever_that_changes() {
    let home = sign_in(URL);
    let file = home.dir.join("run/proxy/https.json");
    let told = || {
        sample(&home, crate::now(), 1, 0);
        let text = std::fs::read(&file).ok()?;
        Some(serde_json::from_slice::<Value>(&text).unwrap())
    };
    assert_eq!(told(), None);
    let born = |home: &Home| home.engine.store.apps().unwrap()["notes"].born;
    approved(&home, https(URL, &format!("notes:{}", born(&home))));
    let both = json!({"port":8443,"names":["home.example.org","notes.home.example.org"]});
    assert_eq!(told(), Some(both.clone()));

    // An app that is gone, or another one of the same name, isn't served.
    let notes = || "notes".to_string();
    home.owner_does(Action::Remove { app: notes() });
    let alone = json!({"port":8443,"names":["home.example.org"]});
    assert_eq!(told(), Some(alone.clone()));
    home.owner_does(Action::Erase {
        app: notes(),
        backup: false,
    });
    home.owner_does(apply(NOTES));
    assert_eq!(told(), Some(alone));
    approved(&home, https(URL, &format!("notes:{}", born(&home))));
    assert_eq!(told(), Some(both));
    approved(
        &home,
        Action::Https {
            mode: "disabled".into(),
            port: 8443,
            url: None,
            hosts: None,
        },
    );
    assert_eq!(told(), None);
}

#[test]
fn a_preview_says_what_a_linked_app_can_expect_of_an_https_address() {
    assert_eq!(expects(&sign_in("http://localhost:7474")), [""; 0]);
    let home = sign_in(URL);
    let expected = |part: &str| {
        let said = expects(&home);
        assert!(
            said.len() == 1 && said[0].contains(part),
            "{part}: {said:?}"
        );
    };
    expected("Check that the server itself can open it.");
    let born = home.engine.store.apps().unwrap()["notes"].born;
    for (mode, served, part) in [
        ("production", false, "until the owner adds `notes`"),
        ("staging", true, "told to trust its certificate"),
        ("production", true, "through Trine's HTTPS listener."),
    ] {
        let setting = Action::Https {
            mode: mode.into(),
            port: 8443,
            url: Some(URL.into()),
            hosts: served.then(|| format!("notes:{born}")),
        };
        approved(&home, setting);
        expected(part);
    }
}

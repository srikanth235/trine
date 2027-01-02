//! The whole simulated engine, real HTTP on loopback, private owner approval.
use super::*;
use crate::alerts::{Channel, Endpoint};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::symlink,
};

fn ask(mode: &str, incident: Option<u64>) -> Action {
    Action::Alerts {
        mode: mode.into(),
        incident,
    }
}

fn approve_alert(home: &Home, mode: &str, incident: Option<u64>) {
    let pending = home.agent_does(ask(mode, incident));
    assert_eq!(pending.state, State::Waiting);
    assert_eq!(pending.allows.is_some(), mode == "test");
    assert!(
        !serde_json::to_string(&pending)
            .unwrap()
            .contains("private-hook")
    );
    assert_eq!(home.approve(pending.id, &[]).state, State::Done);
}

fn report(home: &Home) -> Value {
    let Reply::Report { data } = home.agent(Request::Notifications) else {
        panic!("Expected notification evidence");
    };
    assert!(!data.to_string().contains("private-hook"));
    assert!(!data.to_string().contains("private-response"));
    data["alerts"].clone()
}

fn wait(home: &Home, predicate: impl Fn(&Value) -> bool) -> Value {
    let began = Instant::now();
    loop {
        let status = report(home);
        if predicate(&status) {
            return status;
        }
        assert!(began.elapsed() < Duration::from_secs(6), "{status}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn receiver(home: &Home) -> TcpListener {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let target = home.dir.join("alerts.url");
    fs::write(
        &target,
        format!("http://{}/private-hook\n", listener.local_addr().unwrap()),
    )
    .unwrap();
    fs::set_permissions(target, fs::Permissions::from_mode(0o600)).unwrap();
    listener
}

fn receive(listener: &TcpListener, event: &str, status: &str) -> Value {
    let began = Instant::now();
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(began.elapsed() < Duration::from_secs(6), "Missing {event}");
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("{e}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut input = BufReader::new(&stream);
    let mut line = String::new();
    let mut length = None;
    let mut key = None;
    loop {
        line.clear();
        assert!(input.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length: ") {
            length = n.trim().parse::<usize>().ok();
        }
        if let Some(n) = line.strip_prefix("Idempotency-Key: ") {
            key = Some(n.trim().to_owned());
        }
    }
    let mut data = vec![0; length.unwrap()];
    input.read_exact(&mut data).unwrap();
    let body: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(body["source"], "server");
    assert_eq!(body["event"], event);
    assert_eq!(body["id"], key.unwrap());
    assert_eq!(body.as_object().unwrap().len(), 5);
    assert!(!body.to_string().contains("notes"));
    write!(stream,"HTTP/1.1 {status}\r\nLocation: /other\r\nContent-Length: 16\r\nConnection: close\r\n\r\nprivate-response").unwrap();
    body
}

#[test]
fn local_delivery_requires_a_private_test_and_never_follows_redirects() {
    let home = Home::new();
    assert_eq!(report(&home)["configured"], false);
    assert_eq!(
        error(home.agent(propose(ask("test", None)))).0,
        Code::Invalid
    );
    let sink = receiver(&home);
    let path = home.dir.join("alerts.url");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(report(&home)["configured"], false);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let copy = home.dir.join("private-hook");
    fs::rename(&path, &copy).unwrap();
    symlink(&copy, &path).unwrap();
    assert_eq!(report(&home)["configured"], false);
    fs::rename(&copy, &path).unwrap();
    approve_alert(&home, "test", None);
    receive(&sink, "test", "302 Found");
    let failed = wait(&home, |r| r["test"]["failed_at"].is_number());
    assert_eq!(failed["tested"], false);
    assert!(sink.accept().is_err());
    assert_eq!(
        error(home.agent(propose(ask("enable", None)))).0,
        Code::Invalid
    );
    approve_alert(&home, "test", None);
    receive(&sink, "test", "200 OK");
    wait(&home, |r| r["tested"] == true);
    let changed = receiver(&home);
    assert_eq!(report(&home)["tested"], false);
    assert_eq!(
        error(home.agent(propose(ask("enable", None)))).0,
        Code::Invalid
    );
    assert!(changed.accept().is_err());
}

#[test]
fn one_delivery_across_restart_acknowledgement_and_recovery() {
    let mut home = Home::new();
    assert_eq!(home.owner_does(apply(NOTES)).state, State::Done);
    let sink = receiver(&home);
    approve_alert(&home, "test", None);
    receive(&sink, "test", "200 OK");
    wait(&home, |r| r["tested"] == true);
    approve_alert(&home, "enable", None);
    let target = |hours| Action::RecoveryTarget {
        app: "notes".into(),
        hours,
    };
    assert_eq!(home.owner_does(target(24)).state, State::Done);
    let event = receive(&sink, "opened", "200 OK");
    let id = event["incident"].as_u64().unwrap();
    let data = wait(&home, |r| {
        r["incidents"][0]["opened"]["delivered_at"].is_number()
    });
    assert_eq!(data["incidents"][0]["scope"], "app:notes");
    let host = home.engine.host.clone();
    home.restart_with(host, &Config::default(), Arc::default());
    approve_alert(&home, "acknowledge", Some(id));
    let data = report(&home);
    assert!(data["incidents"][0]["acknowledged_at"].is_number());
    assert!(data["incidents"][0]["recovered"].is_null());
    assert_eq!(
        error(home.agent(propose(ask("acknowledge", Some(id))))).0,
        Code::Conflict
    );
    assert_eq!(home.owner_does(target(0)).state, State::Done);
    let recovered = receive(&sink, "recovered", "200 OK");
    assert_eq!(recovered["incident"], id);
    assert_ne!(recovered["id"], event["id"]);
    let data = wait(&home, |r| {
        r["incidents"][0]["recovered"]["delivered_at"].is_number()
    });
    assert_eq!(data["incidents"].as_array().unwrap().len(), 1);
    approve_alert(&home, "disable", None);
    assert_eq!(report(&home)["enabled"], false);
    assert!(sink.accept().is_err());
}

#[test]
fn retries_share_a_receipt_id_and_stop_at_the_attempt_budget() {
    let home = Home::new();
    let _sink = receiver(&home);
    let endpoint = Endpoint::load(&home.dir.join("alerts.url")).unwrap();
    let mut channel = Channel::default();
    channel.test().unwrap();
    let test = channel.claim(&endpoint, crate::now()).unwrap();
    channel.complete(&test, true);
    channel.enable().unwrap();
    let active = BTreeSet::from(["server".to_owned()]);
    channel.observe(&active).unwrap();
    let id = channel.report(Some(&endpoint))["incidents"][0]["opened"]["id"].clone();
    let mut at = crate::now();
    for attempt in 1..=8 {
        let notice = channel.claim(&endpoint, at).unwrap();
        channel.complete(&notice, false);
        channel = serde_json::from_value(serde_json::to_value(channel).unwrap()).unwrap();
        channel.observe(&active).unwrap();
        let report = channel.report(Some(&endpoint));
        let opened = &report["incidents"][0]["opened"];
        assert_eq!(opened["id"], id);
        assert_eq!(opened["attempts"], attempt);
        assert!(channel.claim(&endpoint, at + 1).is_none());
        at += 3600;
    }
    assert!(channel.claim(&endpoint, at).is_none());
}

#[test]
fn disabling_or_acknowledging_cancels_retries_and_a_changed_receiver_gets_no_replay() {
    let home = Home::new();
    let _sink = receiver(&home);
    let endpoint = Endpoint::load(&home.dir.join("alerts.url")).unwrap();
    let mut channel = Channel::default();
    channel.test().unwrap();
    let test = channel.claim(&endpoint, crate::now()).unwrap();
    channel.complete(&test, true);
    channel.enable().unwrap();
    channel.observe(&BTreeSet::from(["server".into()])).unwrap();
    let opening = channel.claim(&endpoint, crate::now()).unwrap();
    channel.complete(&opening, false);
    let _other = receiver(&home);
    let changed = Endpoint::load(&home.dir.join("alerts.url")).unwrap();
    let later = crate::now() + 3600;
    assert_eq!(channel.report(Some(&changed))["destination_changed"], true);
    assert!(channel.claim(&changed, later).is_none());
    channel.acknowledge(1).unwrap();
    assert!(channel.claim(&endpoint, later).is_none());
    channel.observe(&BTreeSet::new()).unwrap();
    let recovery = channel.claim(&endpoint, later).unwrap();
    channel.complete(&recovery, false);
    channel.disable();
    assert!(channel.claim(&endpoint, later + 3600).is_none());
}

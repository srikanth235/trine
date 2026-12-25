//! A paired computer can observe an outage even while the engine is offline.
//! Probe the authenticated engine's news counter. Never ask for app contents.
use crate::{client, commands};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use trine_core::api::{Failure, Reply, Request};
use trine_door::Key;
use trine_engine::alerts::{Channel, Endpoint};

const INTERVAL: i64 = 30;
const MISSES: u8 = 2;
const PAIR: &str = "Use a second computer paired with trine join and its private key file.";
const STORAGE: &str =
    "Check ownership, permissions and free space in the observer's private folder.";
const TEST: &str = "Configure the device's private alerts.url and run trine observe test first.";

#[derive(Default, Serialize, Deserialize)]
struct Observer {
    pairing: Option<[u8; 32]>,
    last_checked: Option<i64>,
    misses: u8,
    channel: Channel,
}

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Status,
    Test,
    Start,
    Check,
    Disable,
    Acknowledge(u64),
}

fn error(text: &str) -> Failure {
    client::internal(text.to_owned())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn folder() -> client::Result<PathBuf> {
    client::key_file()
        .and_then(|file| file.parent().map(Path::to_owned))
        .ok_or_else(|| error(PAIR))
}

fn private(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };
    meta.uid() == uid && meta.is_file() && meta.mode() & 0o077 == 0
}

fn contents(file: &Path, limit: u64) -> client::Result<Option<Vec<u8>>> {
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file);
    let input = match input {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(error(STORAGE)),
    };
    if !input.metadata().is_ok_and(|m| private(&m)) {
        return Err(error(STORAGE));
    }
    let mut bytes = Vec::new();
    input
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| error(STORAGE))?;
    if bytes.len() as u64 > limit {
        return Err(error(STORAGE));
    }
    Ok(Some(bytes))
}

fn exclusive(dir: &Path) -> client::Result<File> {
    let meta = fs::symlink_metadata(dir).map_err(|_| error(PAIR))?;
    // SAFETY: geteuid takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(error(STORAGE));
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("observer.lock"))
        .map_err(|_| error(STORAGE))?;
    if !lock.metadata().is_ok_and(|m| private(&m)) {
        return Err(error(STORAGE));
    }
    lock.try_lock()
        .map_err(|_| error("Another observer check is running. Read observer_status."))?;
    Ok(lock)
}

// The observer is bound to the device's on-disk pairing. Never fall back to
// an engine socket, a cloud session or a destination from an MCP request.
fn paired_key(dir: &Path) -> client::Result<(Key, [u8; 32])> {
    let raw = contents(&dir.join("key"), 4096)?.ok_or_else(|| error(PAIR))?;
    let key = std::str::from_utf8(&raw)
        .ok()
        .and_then(|s| s.parse::<Key>().ok())
        .filter(|key| !key.is_code())
        .ok_or_else(|| error(PAIR))?;
    Ok((key, Sha256::digest(&raw).into()))
}

fn probe(key: Key) -> bool {
    let Ok(link) = client::link(key) else {
        return false;
    };
    let Ok(answer) = link.ask("observer".into(), Request::News { since: 0 }) else {
        return false;
    };
    matches!(
        serde_json::from_str::<Reply>(&answer),
        Ok(Reply::News { .. })
    )
}

impl Observer {
    fn load(dir: &Path) -> client::Result<Self> {
        let Some(bytes) = contents(&dir.join("observer.json"), 256 * 1024)? else {
            return Ok(Self::default());
        };
        serde_json::from_slice(&bytes)
            .map_err(|_| error("The observer record is unreadable. Check it before retrying."))
    }
    fn save(&self, dir: &Path) -> client::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| error(STORAGE))?;
        let bytes = serde_json::to_vec(self).map_err(|_| error(STORAGE))?;
        file.write_all(&bytes)
            .and_then(|()| file.as_file().sync_all())
            .map_err(|_| error(STORAGE))?;
        file.persist(dir.join("observer.json"))
            .map_err(|_| error(STORAGE))?;
        Ok(())
    }
    fn record(&mut self, up: bool) -> client::Result<()> {
        self.last_checked = Some(now());
        self.misses = if up { 0 } else { self.misses.saturating_add(1) };
        let mut active = BTreeSet::new();
        if self.misses >= MISSES {
            active.insert("paired_connection".into());
        }
        self.channel.observe(&active).map_err(client::internal)
    }
    fn ready(&self, endpoint: Option<&Endpoint>, pairing: Option<[u8; 32]>) -> bool {
        pairing.is_some()
            && self.pairing == pairing
            && endpoint.is_some_and(|e| self.channel.enabled_for(e))
    }
    fn due(&self) -> bool {
        self.last_checked
            .is_none_or(|t| now().abs_diff(t) >= INTERVAL as u64)
    }
    fn report(
        &self,
        endpoint: Option<&Endpoint>,
        pairing: Option<[u8; 32]>,
        probed: bool,
    ) -> Value {
        let mut report = self.channel.report(endpoint);
        let ready = self.ready(endpoint, pairing);
        report["paired_key_available"] = pairing.is_some().into();
        report["pairing_changed"] = (self.pairing.is_some() && self.pairing != pairing).into();
        report["ready"] = ready.into();
        report["probe_due"] = (ready && self.due()).into();
        report["probe_performed"] = probed.into();
        report["last_checked"] = self.last_checked.into();
        report["last_reachable"] = self.last_checked.map(|_| self.misses == 0).into();
        report["consecutive_misses"] = self.misses.into();
        report["stale"] = self
            .last_checked
            .is_none_or(|t| now().abs_diff(t) > 180)
            .into();
        report["interval_seconds"] = INTERVAL.into();
        report["scope"] = "This device's paired connection. A failure can also mean a relay, network or authorization problem.".into();
        report
    }
}

fn perform(dir: &Path, task: Task) -> client::Result<Value> {
    let _lock = (task != Task::Status).then(|| exclusive(dir)).transpose()?;
    let mut observer = Observer::load(dir)?;
    let endpoint = Endpoint::load(&dir.join("alerts.url"));
    let pair = paired_key(dir);
    let identity = pair.as_ref().ok().map(|(_, fingerprint)| *fingerprint);
    match task {
        Task::Status => return Ok(observer.report(endpoint.as_ref(), identity, false)),
        Task::Disable => {
            observer.channel.disable();
            // An old timer invoking "once" must not re-arm a stopped device.
            observer.pairing = None;
            observer.misses = 0;
            observer.last_checked = None;
            observer.save(dir)?;
            return Ok(observer.report(endpoint.as_ref(), identity, false));
        }
        Task::Acknowledge(id) => {
            observer.channel.acknowledge(id).map_err(client::internal)?;
            observer.save(dir)?;
            return Ok(observer.report(endpoint.as_ref(), identity, false));
        }
        Task::Check | Task::Start if !observer.ready(endpoint.as_ref(), identity) => {
            return Err(error(
                "The device owner must pair this computer and run trine observe test for its current local receiver.",
            ));
        }
        Task::Check if !observer.due() => {
            return Ok(observer.report(endpoint.as_ref(), identity, false));
        }
        _ => {}
    }
    let (key, _) = pair?;
    let sink = endpoint.as_ref().ok_or_else(|| error(TEST))?;
    if task == Task::Test {
        if observer.channel.enabled() && !observer.ready(endpoint.as_ref(), identity) {
            return Err(error(
                "Disable the previous observer before changing pairings or destinations.",
            ));
        }
        // Keep a pending private test out of the saved outbox so an agent's
        // later check can never send or replay it after a crash.
        observer.channel.test().map_err(client::internal)?;
        let work = observer
            .channel
            .claim(sink, now())
            .ok_or_else(|| error(TEST))?;
        let ok = sink.send(&work, true);
        observer.channel.complete(&work, ok);
        if ok {
            observer.channel.enable().map_err(client::internal)?;
            observer.pairing = identity;
        }
        observer.save(dir)?;
        if !ok {
            return Err(error(
                "The local receiver did not accept the test. Check observer_status.",
            ));
        }
        return Ok(observer.report(endpoint.as_ref(), identity, false));
    }
    observer.record(probe(key))?;
    let claim = observer.channel.claim(sink, now());
    observer.save(dir)?;
    if let Some(work) = claim {
        let ok = sink.send(&work, true);
        observer.channel.complete(&work, ok);
        observer.save(dir)?;
    }
    Ok(observer.report(endpoint.as_ref(), identity, true))
}

/// Read-only status or a due probe on a device the owner has already armed.
pub(crate) fn report(check: bool) -> client::Result<Value> {
    perform(&folder()?, if check { Task::Check } else { Task::Status })
}

pub(crate) fn run(args: &[String]) -> commands::Result {
    let dir = folder()?;
    let task = match args {
        [] => Task::Start,
        [word] if word == "once" => Task::Start,
        [word] if word == "status" => Task::Status,
        [word] if word == "test" => Task::Test,
        [word] if word == "disable" => Task::Disable,
        [word, id] if word == "acknowledge" => Task::Acknowledge(
            id.parse()
                .map_err(|_| "Supply the incident number.".to_owned())?,
        ),
        _ => {
            return Err("Choose once, status, test, disable or acknowledge ID."
                .to_owned()
                .into());
        }
    };
    let state = perform(&dir, task)?;
    println!("{state}");
    while args.is_empty() {
        std::thread::sleep(Duration::from_secs(INTERVAL as u64));
        match perform(&dir, Task::Check) {
            Ok(status) => println!("{status}"),
            Err(_) if !Observer::load(&dir)?.channel.enabled() => break,
            // An overlapping manual check can hold the local file lock.
            Err(e) => eprintln!("{} Retrying on the next interval.", e.message),
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn an_agent_cannot_arm_or_redirect_the_observer() {
        let dir = tempfile::tempdir().unwrap();
        let before = perform(dir.path(), Task::Status).unwrap();
        assert_eq!(before["enabled"], false);
        assert_eq!(before["ready"], false);
        assert_eq!(before["paired_key_available"], false);
        assert_eq!(before["probe_performed"], false);
        assert!(before["last_reachable"].is_null());
        assert!(perform(dir.path(), Task::Check).is_err());
        assert!(!dir.path().join("observer.json").exists());
        assert!(perform(dir.path(), Task::Start).is_err());
    }

    #[test]
    fn two_misses_open_one_incident_and_reconnection_delivers_one_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let route = dir.path().join("alerts.url");
        fs::write(&route, "http://127.0.0.1:8050/private-receiver").unwrap();
        fs::set_permissions(&route, fs::Permissions::from_mode(0o600)).unwrap();
        let sink = Endpoint::load(&route).unwrap();
        let mut observer = Observer::default();
        observer.channel.test().unwrap();
        let test = observer.channel.claim(&sink, now()).unwrap();
        observer.channel.complete(&test, true);
        observer.channel.enable().unwrap();
        observer.record(true).unwrap();
        observer.record(false).unwrap();
        observer.save(dir.path()).unwrap();
        let mut observer = Observer::load(dir.path()).unwrap();
        assert!(observer.channel.claim(&sink, now()).is_none());
        observer.record(false).unwrap();
        let opening = observer.channel.claim(&sink, now()).unwrap();
        observer.channel.complete(&opening, true);
        observer.save(dir.path()).unwrap();
        let status = perform(dir.path(), Task::Acknowledge(1)).unwrap();
        assert!(status["incidents"][0]["acknowledged_at"].is_number());
        assert!(!status.to_string().contains("private-receiver"));
        let mut observer = Observer::load(dir.path()).unwrap();
        observer.record(false).unwrap();
        assert!(observer.channel.claim(&sink, now()).is_none());
        observer.record(true).unwrap();
        let recovery = observer.channel.claim(&sink, now()).unwrap();
        observer.channel.complete(&recovery, true);
        observer.record(true).unwrap();
        assert!(observer.channel.claim(&sink, now()).is_none());
        let report = observer.report(Some(&sink), None, true);
        assert_eq!(report["incidents"].as_array().unwrap().len(), 1);
        assert!(report["incidents"][0]["recovered"]["delivered_at"].is_number());
        assert_eq!(report["last_reachable"], true);
        observer.pairing = Some([1; 32]);
        assert!(observer.ready(Some(&sink), Some([1; 32])));
        assert!(!observer.ready(None, Some([1; 32])));
        let changed = observer.report(Some(&sink), Some([2; 32]), false);
        assert_eq!(changed["pairing_changed"], true);
        assert_eq!(changed["ready"], false);
        assert_eq!(changed["probe_due"], false);
        assert!(!changed.to_string().contains("private-receiver"));
        observer.save(dir.path()).unwrap();
        let disabled = perform(dir.path(), Task::Disable).unwrap();
        assert_eq!(disabled["enabled"], false);
        assert!(Observer::load(dir.path()).unwrap().pairing.is_none());
        assert!(perform(dir.path(), Task::Check).is_err());
    }
}

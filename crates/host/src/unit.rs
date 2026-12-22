//! An app's systemd unit and its journal.
use crate::{disks::failed, registry::digest, run::run};
use serde_json::Value;
use std::{fs, path::PathBuf};
use trine_core::{api::LogLine, host::Result, manifest::is_name};

fn name(app: &str) -> String {
    format!("trine-app@{app}.service")
}
#[derive(Debug, PartialEq, Default)]
pub struct State {
    /// The VM's process runs.
    pub up: bool,
    /// Something of it is running, or is about to.
    pub active: bool,
    /// It ended, and systemd will start it again in a moment.
    pub waits: bool,
    /// It ended by itself too often, so systemd has given up.
    pub crashed: bool,
}
fn read(said: &str) -> State {
    let value = |key: &str| {
        let mut pairs = said.lines().filter_map(|l| l.split_once('='));
        pairs.find(|(k, _)| *k == key).map_or("", |(_, v)| v)
    };
    let (state, sub) = (value("ActiveState"), value("SubState"));
    State {
        up: state == "active",
        active: !matches!(state, "inactive" | "failed"),
        waits: sub.starts_with("auto-restart"),
        crashed: state == "failed",
    }
}
pub fn state(app: &str) -> Result<State> {
    run(
        "systemctl",
        &["show", "--property=ActiveState,SubState", &name(app)],
    )
    .map(|said| read(&said))
}
/// systemd would give all instances of a unit the same throwaway user, so each needs a name of its
/// own. User names have at most 31 letters, one less than apps, so long ones are cut. App names
/// can't have an underscore, so a cut name is never another app's.
fn user(app: &str) -> String {
    if app.len() <= 27 {
        return format!("app-{app}");
    }
    let hash = digest(app.as_bytes());
    let hash = hash.trim_start_matches("sha256:");
    format!("app-{}_{}", &app[..18], &hash[..8])
}
pub fn start(app: &str, memory_mib: u32) -> Result {
    let unit = name(app);
    // What differs between apps is added to the unit file they share.
    let folder = PathBuf::from(format!("/run/systemd/system/{unit}.d"));
    let file = folder.join("app.conf");
    let user = user(app);
    let text = format!("[Service]\nUser={user}\nMemoryMax={memory_mib}M\n");
    fs::create_dir_all(&folder)
        .and_then(|_| fs::write(&file, text))
        .map_err(failed(&file))?;
    run("systemctl", &["daemon-reload"])?;
    // It may have used up its restarts. That is over once someone starts it.
    let _ = run("systemctl", &["reset-failed", &unit]);
    run("systemctl", &["start", &unit]).map(drop)
}
/// The unit asks the guest first. Also calls off a restart that systemd has planned.
pub fn stop(app: &str) -> Result {
    let unit = name(app);
    run("systemctl", &["stop", &unit])?;
    let _ = run("systemctl", &["reset-failed", &unit]);
    Ok(())
}
pub fn logs(app: &str, lines: u32) -> Result<Vec<LogLine>> {
    // journald itself writes which unit a line is from.
    let unit = format!("_SYSTEMD_UNIT={}", name(app));
    let lines = format!("--lines={lines}");
    let said = run(
        "journalctl",
        &[
            "--output=json",
            "--all",
            "--quiet",
            "--no-pager",
            &lines,
            &unit,
        ],
    )?;
    Ok(said.lines().filter_map(entry).collect())
}
fn entry(line: &str) -> Option<LogLine> {
    let entry: Value = serde_json::from_str(line).ok()?;
    let at: i64 = entry["__REALTIME_TIMESTAMP"].as_str()?.parse().ok()?;
    let text = match &entry["MESSAGE"] {
        Value::String(text) => text.clone(),
        // Text that isn't UTF-8 comes as numbers.
        Value::Array(bytes) => {
            let bytes: Vec<u8> = bytes
                .iter()
                .filter_map(|b| b.as_u64().map(|b| b as u8))
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => return None,
    };
    // The guest puts `[service] ` before each line that a service writes.
    let labelled = text
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "));
    let (service, text) = match labelled.filter(|(name, _)| is_name(name)) {
        Some((name, text)) => (Some(name.into()), text.to_string()),
        None => (None, text),
    };
    Some(LogLine {
        at: at / 1_000_000,
        service,
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_systemd_says() {
        let state = |up, active, waits, crashed| State {
            up,
            active,
            waits,
            crashed,
        };
        for (said, means) in [
            (
                "ActiveState=active\nSubState=running\n",
                state(true, true, false, false),
            ),
            (
                "ActiveState=activating\nSubState=auto-restart\n",
                state(false, true, true, false),
            ),
            (
                "ActiveState=activating\nSubState=start\n",
                state(false, true, false, false),
            ),
            (
                "ActiveState=deactivating\nSubState=stop\n",
                state(false, true, false, false),
            ),
            (
                "ActiveState=failed\nSubState=failed\n",
                state(false, false, false, true),
            ),
            (
                "ActiveState=inactive\nSubState=dead\n",
                state(false, false, false, false),
            ),
        ] {
            assert_eq!(read(said), means, "{said}");
        }
    }
    #[test]
    fn every_app_has_its_own_user() {
        assert_eq!(user("web"), "app-web");
        let long = "a-very-long-name-for-an-app-one";
        let other = "a-very-long-name-for-an-app-two";
        assert_ne!(user(long), user(other));
        assert!(user(long).len() <= 31 && user(long).contains('_'));
    }
    #[test]
    fn journal_lines() {
        let line = |message: &str| {
            entry(&format!(
                r#"{{"__REALTIME_TIMESTAMP":"1700000000123456","MESSAGE":{message}}}"#
            ))
        };
        let db = line(r#""[db] ready [app] x""#).unwrap();
        assert_eq!((db.at, db.service.as_deref()), (1_700_000_000, Some("db")));
        assert_eq!(db.text, "ready [app] x");
        for own in [r#""trine: started""#, r#""[    0.1] kernel""#, r#""[db]x""#] {
            assert_eq!(line(own).unwrap().service, None, "{own}");
        }
        assert_eq!(line("[91,97,93,32,255]").unwrap().text, "\u{fffd}");
        assert!(line("null").is_none());
        assert!(entry("not json").is_none());
    }
}

//! An app's systemd unit and its journal. Used when systemd runs the box.
use crate::{
    State,
    disks::failed,
    log_line,
    registry::digest,
    run::{probe, run},
};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
};
use trine_core::{
    api::LogLine,
    host::{APP_LOG_FILE_BYTES, APP_LOG_FILES, APP_LOG_RECORD_BYTES, Result},
    vm::Shared,
};

fn name(app: &str) -> String {
    format!("trine-app@{app}.service")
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
    probe(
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
/// Spelled so that systemd reads it as one path, whatever a drive's folder is called.
fn quoted(path: &str) -> String {
    let path = path.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", path.replace('%', "%%"))
}
/// With the folders, which it only has for as long as their drives are there.
fn settings(app: &str, memory_mib: u32, folders: &[Shared]) -> String {
    let mut needs = String::from("[Unit]\n");
    let mut sees = format!("[Service]\nUser={}\nMemoryMax={memory_mib}M\n", user(app));
    for folder in folders {
        let from = quoted(&folder.from);
        let only = if folder.write { "" } else { "ReadOnly" };
        needs += &format!("RequiresMountsFor={from}\n");
        sees += &format!("Bind{only}Paths={from}:{}\n", folder.path);
    }
    needs + &sees
}
pub fn start(app: &str, memory_mib: u32, folders: &[Shared]) -> Result {
    let unit = name(app);
    // What differs between apps is added to the unit file they share.
    let folder = PathBuf::from(format!("/run/systemd/system/{unit}.d"));
    let file = folder.join("app.conf");
    fs::create_dir_all(&folder)
        .and_then(|_| fs::write(&file, settings(app, memory_mib, folders)))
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
// Limit both record count and encoded output. --all is required for long
// guest messages, but raw non-UTF8 fields can expand into large JSON arrays.
const JOURNAL_BYTES: u64 = APP_LOG_FILE_BYTES * APP_LOG_FILES;
pub fn logs(app: &str, lines: u32) -> Result<Vec<LogLine>> {
    let lines = lines.min(crate::logging::MAX_LINES);
    if lines == 0 {
        return Ok(vec![]);
    }
    let mut child = Command::new("journalctl")
        .args([
            // An upgrade leaves existing VMs running with their previous
            // stdout descriptors. Include their old journal until it ages out.
            "--namespace=+trine",
            "--output=json",
            "--output-fields=MESSAGE",
            "--all",
            "--quiet",
            "--no-pager",
            "--reverse",
            &format!("--lines={lines}"),
            &format!("_SYSTEMD_UNIT={}", name(app)),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| crate::run::missing("journalctl", e))?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes);
    let full = bytes.len() as u64 > JOURNAL_BYTES;
    if full || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| format!("journalctl: {e}"))?;
    read.map_err(|e| format!("journalctl: {e}"))?;
    if !full && !status.success() {
        return Err(format!("journalctl failed ({status})."));
    }
    Ok(journal_lines(&bytes, lines))
}

fn journal_lines(bytes: &[u8], lines: u32) -> Vec<LogLine> {
    let mut newest: Vec<_> = bytes
        .split(|&b| b == b'\n')
        .filter(|line| line.len() as u64 <= 6 * APP_LOG_RECORD_BYTES + 1024)
        .filter_map(|line| entry(std::str::from_utf8(line).ok()?))
        .take(lines as usize)
        .collect();
    newest.reverse();
    newest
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
    if text.len() as u64 > APP_LOG_RECORD_BYTES {
        return Some(log_line(
            at / 1_000_000,
            "trine: omitted an oversized log line".into(),
        ));
    }
    Some(log_line(at / 1_000_000, text))
}
/// Nothing is left of an app that was erased. The journal clears itself.
pub fn forget(_app: &str) {}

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
    fn a_unit_sees_the_folders_that_its_app_shares() {
        let folder = |from: &str, path: &str, write| Shared {
            from: from.into(),
            path: path.into(),
            write,
        };
        let folders = [
            folder(
                "/var/lib/trine/folders/music/data",
                "/run/trine/shared/0",
                false,
            ),
            folder(
                r#"/media/ana/My "100%" \o/: Films"#,
                "/run/trine/shared/1",
                true,
            ),
        ];
        assert_eq!(
            settings("player", 384, &folders),
            r#"[Unit]
RequiresMountsFor="/var/lib/trine/folders/music/data"
RequiresMountsFor="/media/ana/My \"100%%\" \\o/: Films"
[Service]
User=app-player
MemoryMax=384M
BindReadOnlyPaths="/var/lib/trine/folders/music/data":/run/trine/shared/0
BindPaths="/media/ana/My \"100%%\" \\o/: Films":/run/trine/shared/1
"#
        );
        assert_eq!(
            settings("player", 64, &[]),
            "[Unit]\n[Service]\nUser=app-player\nMemoryMax=64M\n"
        );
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
    fn the_newest_complete_journal_records_are_returned_in_time_order() {
        let record =
            |s: &str| format!(r#"{{"__REALTIME_TIMESTAMP":"1700000000123456","MESSAGE":"{s}"}}"#);
        let too_big = "x".repeat(APP_LOG_RECORD_BYTES as usize + 1);
        let recent = [
            record("third"),
            record(&too_big),
            record("first"),
            record("older"),
        ]
        .join("\n");
        let result = super::journal_lines(recent.as_bytes(), 3);
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].text, "first");
        assert!(result[1].text.contains("omitted"));
        assert_eq!(result[2].text, "third");
        assert!(super::journal_lines(b"{incomplete", 1).is_empty());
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

use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
fn ssh(cmd: &str) -> Command {
    let mut c = Command::new("/usr/bin/ssh");
    c.args([
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "BatchMode=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=10",
        "-o",
        "ServerAliveCountMax=3",
        "pi@raspberrypi4.local",
        cmd,
    ])
    .stdin(Stdio::null());
    c
}
fn digest(p: &Path) -> Result<String> {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(p)
        .output()?;
    if !out.status.success() {
        return Err("checksum failed".into());
    }
    Ok(String::from_utf8(out.stdout)?
        .split_whitespace()
        .next()
        .ok_or("empty checksum")?
        .to_owned())
}
fn save(p: &str, data: &str) -> Result {
    let tmp = format!("{p}.next");
    let mut f = File::options()
        .create(true)
        .truncate(true)
        .mode(0o600)
        .write(true)
        .open(&tmp)?;
    f.write_all(data.as_bytes())?;
    f.sync_all()?;
    fs::rename(tmp, p)?;
    Ok(())
}
fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn notify(msg: &str) -> Result {
    let mut log = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .open("alerts.log")?;
    writeln!(log, "{} {msg}", timestamp())?;
    let ok = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"Trine · Raspberry Pi\"",
            "-e",
            "end run",
            "--",
            msg,
        ])
        .status()?;
    if !ok.success() {
        return Err("Notification delivery failed".into());
    }
    Ok(())
}
fn transition(issue: &str) -> Result {
    let previous = fs::read_to_string("notice").unwrap_or("ok".into());
    if previous == issue {
        return Ok(());
    }
    let msg = match issue {
        "ok" => "Pi checks passed. Encrypted backup is current.".into(),
        "offline" => "Cannot reach your Pi. Backup copy will retry automatically.".into(),
        "copy" => {
            "Backup copy failed verification. Retained previous copies and scheduled a retry."
                .into()
        }
        _ => format!(
            "Check your Pi. Attention needed for {}",
            issue.replace(',', ", ")
        ),
    };
    notify(&msg)?;
    save("notice", issue)
}
fn valid(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|x| x.is_ascii_hexdigit())
}
fn copy(id: &str, hash: &str) -> Result {
    if !valid(id) || !valid(hash) {
        return Err("No verified backup available".into());
    }
    let file = format!("{id}.tar");
    let target = Path::new(&file);
    let side = format!("{file}.sha256");
    let receipt = format!("{hash}  {file}\n");
    if !target.exists()
        || fs::read_to_string(&side).unwrap_or_default() != receipt
        || digest(target)? != hash
    {
        let tmp = Path::new("download.part");
        let f = File::options()
            .create(true)
            .truncate(true)
            .mode(0o600)
            .write(true)
            .open(tmp)?;
        let status = ssh("cat /var/lib/trine-export/current.tar")
            .stdout(f.try_clone()?)
            .status()?;
        f.sync_all()?;
        if !status.success() || digest(tmp)? != hash {
            fs::remove_file(tmp)?;
            return Err("Incomplete or changed export".into());
        }
        let list = Command::new("/usr/bin/tar").arg("-tf").arg(tmp).output()?;
        let files = String::from_utf8(list.stdout)?;
        if !list.status.success()
            || !files.lines().any(|s| s == "restic/config")
            || !files.lines().any(|s| s == format!("restic/snapshots/{id}"))
            || files
                .lines()
                .any(|s| !s.starts_with("restic/") || s.split('/').any(|c| c == ".."))
        {
            return Err("Invalid repository archive".into());
        }
        fs::rename(tmp, target)?;
        save(&side, &receipt)?;
        println!(
            "Verified encrypted archive {id} ({} bytes)",
            target.metadata()?.len()
        );
        let mut previous = vec![];
        for entry in fs::read_dir(".")? {
            let p = entry?.path();
            if let Some(name) = p
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|f| f.strip_suffix(".tar"))
            {
                if valid(name)
                    && name != id
                    && p.is_file()
                    && p.with_extension("tar.sha256").is_file()
                {
                    previous.push((p.metadata()?.modified()?, p))
                }
            }
        }
        previous.sort();
        while previous.len() > 6 {
            let (_, p) = previous.remove(0);
            fs::remove_file(p.with_extension("tar.sha256"))?;
            fs::remove_file(p)?;
        }
    }
    save("last-verified", &format!("{} {id}\n", timestamp()))
}
fn sync() -> Result {
    let output = ssh("/opt/trine/trine-admin monitor").output()?;
    if !output.status.success() {
        let missed = fs::read_to_string("missed")
            .unwrap_or_default()
            .parse::<u32>()
            .unwrap_or(0)
            .saturating_add(1);
        save("missed", &missed.to_string())?;
        if missed >= 2 {
            transition("offline")?
        }
        return Err("Pi unavailable".into());
    }
    save("missed", "0")?;
    let info = String::from_utf8(output.stdout)?;
    let fields = info.split_whitespace().collect::<Vec<_>>();
    let [id, hash, problems] = fields.as_slice() else {
        return Err("Invalid Pi response".into());
    };
    if problems.len() > 200
        || !problems
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b",-".contains(&b))
    {
        return Err("Unrecognized alert".into());
    }
    if let Err(e) = copy(id, hash) {
        transition("copy")?;
        return Err(e);
    }
    transition(problems)
}
fn main() -> Result {
    let path = Path::new(&env::var("HOME")?).join("Library/Application Support/Trine/Automatic");
    fs::create_dir_all(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    env::set_current_dir(path)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .mode(0o600)
        .write(true)
        .open("tick.lock")?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("--test-alert") {
        return notify("Notification test. Trine can contact this Mac.");
    }
    sync().inspect_err(|e| {
        let _ = writeln!(io::stderr(), "Trine sync {e}");
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_and_alert() -> Result {
        let root = env::temp_dir().join(format!("trine-check-{}", std::process::id()));
        fs::create_dir(&root)?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        env::set_current_dir(&root)?;
        let out = ssh("/opt/trine/trine-admin monitor").output()?;
        let info = String::from_utf8(out.stdout)?;
        let fields = info.split_whitespace().collect::<Vec<_>>();
        let [id, hash, _] = fields.as_slice() else {
            return Err("Expected live export".into());
        };
        save("download.part", "interrupted download")?;
        assert!(copy(id, &"0".repeat(64)).is_err());
        assert!(!Path::new(&format!("{id}.tar")).exists());
        transition("test-backup-failure")?;
        transition("test-backup-failure")?;
        assert_eq!(fs::read_to_string("alerts.log")?.lines().count(), 1);
        sync()?;
        assert_eq!(fs::read_to_string("notice")?, "ok");
        assert_eq!(fs::read_to_string("alerts.log")?.lines().count(), 2);
        assert_eq!(digest(Path::new(&format!("{id}.tar")))?, *hash);
        env::set_current_dir(env::temp_dir())?;
        fs::remove_dir_all(root)?;
        Ok(())
    }
}

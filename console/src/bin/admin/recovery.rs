use super::*;
use rusqlite::{Connection, OpenFlags};
use std::os::unix::fs::chown;
const DB: &str = "/var/lib/trine-ui/control.db";
const ACCOUNTS: &str = "/home/pi/.config/trine/private.json";
const ADMIN: &str = "/etc/trine/key";
const EXPORT: &str = "/var/lib/trine-export";
use trine_control::{
    environment::{self, VAULT},
    vault::{Key, Record},
};

pub fn store(value: &Value) -> Result {
    let data = Record::Settings.seal(&serde_json::to_vec(value)?)?;
    atomic(VAULT, &data, 0o600)
}
pub fn verify_store() -> Result {
    let data = environment::read()?;
    if !data.is_object() {
        return Err("Invalid settings".into());
    }
    trine_control::settings::validate(&data, &Manifest::load()?)?;
    println!("Encrypted application settings authenticated and validated");
    Ok(())
}
pub fn seal_store() -> Result {
    let path = "/etc/trine/app-secrets.json";
    checked(path, 0)?;
    let meta = fs::metadata(path)?;
    if meta.mode() & 0o077 != 0 || meta.len() > 1024 * 1024 {
        return Err("Unsafe application settings".into());
    }
    let old: Value = serde_json::from_slice(&fs::read(path)?)?;
    if !old.is_object() {
        return Err("Invalid application settings".into());
    }
    trine_control::settings::validate(&old, &Manifest::load()?)?;
    if !Path::new(VAULT).try_exists()? {
        store(&old)?;
    }
    if environment::read()? != old {
        return Err("Store verification failed".into());
    }
    verify_store()
}
const FILES: [&str; 5] = [
    "trine.toml",
    "control.db",
    "admin.key",
    "accounts.json",
    "paused.json",
];
const SECRETS: &str = "secrets.enc";
/// The key that opens `secrets.enc`. The live copy is sealed to this Pi, so without this one
/// a new Pi couldn't read the settings. Restic encrypts it with the rest of the snapshot.
const STORE_KEY: &str = "store.key";
/// Settings from snapshots older than `secrets.enc`.
const PLAIN: &str = "secrets.json";

fn checked(path: &str, uid: u32) -> Result {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() || m.uid() != uid || m.nlink() != 1 || m.mode() & 0o007 != 0 {
        return Err(format!("Unsafe controller file {path}").into());
    }
    Ok(())
}
fn db(path: &str) -> Result<Connection> {
    let c = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    c.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
    Ok(c)
}
fn validate(root: &str) -> Result {
    let manifest = Manifest::parse(&fs::read_to_string(format!("{root}/trine.toml"))?)?;
    let c = db(&format!("{root}/control.db"))?;
    if c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err("Controller integrity check failed".into());
    }
    let events = c.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, u64>(0))?;
    for a in &manifest.apps {
        let name = c.query_row("SELECT name FROM vms WHERE id=?", [a.id], |r| {
            r.get::<_, String>(0)
        })?;
        if name != a.name {
            return Err("Manifest and controller disagree".into());
        }
    }
    let accounts: Value = serde_json::from_slice(&fs::read(format!("{root}/accounts.json"))?)?;
    for k in ["owner", "notes", "forgejo", "mail-admin"] {
        if accounts[k].as_str().is_none_or(|v| v.len() < 16) {
            return Err("Incomplete credential set".into());
        }
    }
    if !hex(fs::read_to_string(format!("{root}/admin.key"))?.trim(), 64) {
        return Err("Invalid controller credential".into());
    }
    let paused: Vec<u8> = serde_json::from_slice(&fs::read(format!("{root}/paused.json"))?)?;
    if paused.iter().any(|id| manifest.app(*id).is_none()) {
        return Err("Unknown paused VM".into());
    }
    for f in FILES {
        checked(&format!("{root}/{f}"), 0)?;
    }
    println!(
        "Controller valid, {} policies, {events} events, credentials and pause list verified",
        manifest.apps.len()
    );
    Ok(())
}
/// Opens the settings in `root` with the key saved beside them. Snapshots without one need
/// the key of the Pi that made them.
fn validate_secrets(root: &str) -> Result {
    let plain = format!("{root}/{PLAIN}");
    let data = if Path::new(&plain).try_exists()? {
        checked(&plain, 0)?;
        fs::read(plain)?
    } else {
        let saved = format!("{root}/{STORE_KEY}");
        let key = if Path::new(&saved).try_exists()? {
            Key::open(&saved)?
        } else {
            Key::load()?
        };
        Record::Settings.read_with(&format!("{root}/{SECRETS}"), &key)?
    };
    let secrets: Value =
        serde_json::from_slice(&data).map_err(|_| "Invalid application secret store")?;
    if !secrets.is_object() {
        return Err("Invalid application secret store".into());
    }
    let manifest = Manifest::parse(&fs::read_to_string(format!("{root}/trine.toml"))?)?;
    trine_control::settings::validate(&secrets, &manifest)?;
    println!("Application settings opened and verified");
    Ok(())
}
pub fn capture(m: &Manifest) -> Result {
    checked(DB, 999)?;
    checked(ACCOUNTS, 1000)?;
    checked(ADMIN, 0)?;
    checked(VAULT, 0)?;
    let target = format!("{STAGE}/control.db");
    db(DB)?.backup(rusqlite::MAIN_DB, &target, None)?;
    fs::set_permissions(target, fs::Permissions::from_mode(0o600))?;
    for (src, dst) in [
        (CONF, "trine.toml"),
        (ADMIN, "admin.key"),
        (ACCOUNTS, "accounts.json"),
        (VAULT, SECRETS),
    ] {
        atomic(&format!("{STAGE}/{dst}"), &fs::read(src)?, 0o600)?;
    }
    atomic(&format!("{STAGE}/{STORE_KEY}"), Key::load()?.bytes(), 0o600)?;
    let paused = m
        .apps
        .iter()
        .map(|a| a.id)
        .filter(|id| Path::new(&format!("{STATE}/paused/{id}")).exists())
        .collect::<Vec<_>>();
    atomic(
        &format!("{STAGE}/paused.json"),
        &serde_json::to_vec(&paused)?,
        0o600,
    )?;
    validate(STAGE)?;
    validate_secrets(STAGE)
}
pub fn recover_control(id: &str) -> Result {
    if !hex(id, 64) {
        return Err("Full snapshot ID required".into());
    }
    let dir = format!("/var/lib/trine-backups/recovered-{id}");
    if Path::new(&dir).try_exists()? {
        return Err("Recovery directory already exists".into());
    }
    let tmp = format!("{dir}.pending");
    fs::create_dir(&tmp)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700))?;
    let result = (|| -> Result {
        let listing = restic(&["ls", "--json", id])?;
        let held = listing
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|row| {
                row["path"]
                    .as_str()?
                    .strip_prefix(&format!("{STAGE}/"))
                    .map(String::from)
            })
            .collect::<Vec<_>>();
        let extra = [SECRETS, STORE_KEY, PLAIN];
        for f in FILES
            .into_iter()
            .chain(extra.into_iter().filter(|f| held.iter().any(|h| h == f)))
        {
            let file = File::options()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(format!("{tmp}/{f}"))?;
            let status = restic_cmd()
                .args(["dump", id, &format!("{STAGE}/{f}")])
                .stdout(file.try_clone()?)
                .status()?;
            if !status.success() {
                return Err("Controller data missing from snapshot".into());
            }
            file.sync_all()?;
        }
        validate(&tmp)?;
        let secrets = validate_secrets(&tmp);
        fs::rename(&tmp, &dir)?;
        println!("Recovered in {dir}. Live state unchanged.");
        match secrets {
            // The rest of the recovery is still good, so keep it.
            Err(e) => eprintln!(
                "Warning: this snapshot's application settings could not be opened ({e}). \
                 It may need the key of the Pi that made it. Enter shared secrets and app variables again."
            ),
            Ok(()) if Path::new(&format!("{dir}/{PLAIN}")).try_exists()? => {
                println!(
                    "To use its settings on a new Pi, run as root:\n  \
                     head -c 32 /dev/urandom | systemd-creds encrypt --name=trine-store - /etc/trine/app-store.cred\n  \
                     install -m 600 {dir}/{PLAIN} /etc/trine/app-secrets.json\n  \
                     {} seal-store\nThen delete both copies of {PLAIN}.",
                    std::env::current_exe()?.display()
                )
            }
            Ok(()) if Path::new(&format!("{dir}/{STORE_KEY}")).try_exists()? => println!(
                "To use its settings on a new Pi, run as root:\n  \
                 systemd-creds encrypt --name=trine-store {dir}/{STORE_KEY} /etc/trine/app-store.cred\n  \
                 install -m 600 {dir}/{SECRETS} {VAULT}\n  \
                 {} verify-store\nThen delete {dir}/{STORE_KEY}.",
                std::env::current_exe()?.display()
            ),
            Ok(()) => (),
        }
        Ok(())
    })();
    if result.is_err() {
        fs::remove_dir_all(tmp)?;
    }
    result
}
pub fn publish(snapshots: &[Value], id: &str) -> Result {
    if !hex(id, 64) {
        return Err("Invalid snapshot".into());
    }
    let mut items = vec![];
    for snap in snapshots {
        let snap_id = snap["id"]
            .as_str()
            .filter(|v| hex(v, 64))
            .ok_or("Snapshot ID missing")?;
        let files = restic(&["ls", "--json", snap_id])?;
        let mut ids = vec![];
        let mut controller = false;
        for line in files.lines() {
            let row: Value = serde_json::from_str(line)?;
            let Some(name) = row["path"]
                .as_str()
                .and_then(|p| p.strip_prefix(&format!("{STAGE}/")))
            else {
                continue;
            };
            if name == "control.db" {
                controller = true
            }
            if let Some(i) = name
                .strip_suffix(".ext4")
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|i| trine_control::valid(*i))
            {
                ids.push(i)
            }
        }
        items.push(json!({"id":snap_id,"time":snap["time"],"apps":ids,"controller":controller}));
    }
    items.sort_by(|a, b| b["time"].as_str().cmp(&a["time"].as_str()));
    atomic(
        &format!("{STATE}/snapshots.json"),
        &serde_json::to_vec(&items)?,
        0o644,
    )?;
    let tmp = format!("{EXPORT}/current.part");
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    let st = Command::new("/usr/bin/tar")
        .args([
            "-C",
            "/var/lib/trine-backups",
            "--exclude=restic/locks/*",
            "-cf",
            "-",
            "restic",
        ])
        .stdout(file.try_clone()?)
        .status()?;
    if !st.success() {
        return Err("Could not export encrypted repository".into());
    }
    let digest = run("/usr/bin/sha256sum", &[&tmp])?
        .split_whitespace()
        .next()
        .ok_or("Missing checksum")?
        .to_string();
    if !hex(&digest, 64) {
        return Err("Invalid checksum".into());
    }
    chown(&tmp, Some(0), Some(1000))?;
    file.set_permissions(fs::Permissions::from_mode(0o640))?;
    file.sync_all()?;
    fs::rename(tmp, format!("{EXPORT}/current.tar"))?;
    atomic(
        &format!("{EXPORT}/receipt"),
        format!("{id} {digest}\n").as_bytes(),
        0o644,
    )?;
    Ok(())
}
pub fn monitor() -> Result {
    let m = Manifest::load()?;
    let s = status()?;
    let mut issues = vec![];
    let record = format!("{STATE}/job.json");
    if Path::new(&record).try_exists()?
        && serde_json::from_slice::<Value>(&fs::read(&record)?)?["phase"] == "failed"
    {
        issues.push("maintenance".to_string());
    }
    for name in ["web", "broker", "gate"] {
        if ctl(&[
            "show",
            "--value",
            "-p",
            "ActiveState",
            &format!("trine-{name}.service"),
        ])? == "failed"
        {
            issues.push(format!("{name}-service"));
        }
    }
    if s["phase"] == "failed" {
        issues.push("backup".to_string())
    }
    for id in s["skipped"].as_array().into_iter().flatten() {
        issues.push(format!("backup-{id}"));
    }
    if now().saturating_sub(s["last"].as_u64().unwrap_or(0)) > 30 * 3600 {
        issues.push("stale".into())
    }
    for (name, what) in [
        ("trine-backup.timer", "timer"),
        ("trine-web.socket", "dashboard"),
        ("trine-broker.socket", "broker"),
        ("trine-gate.socket", "gate"),
    ] {
        if ctl(&["show", "--value", "-p", "ActiveState", name])? != "active" {
            issues.push(what.into())
        }
    }
    let in_job = s["phase"] == "running" || Path::new(&format!("{STATE}/working")).exists();
    if !in_job {
        for a in &m.apps {
            let state = active(a.id)?;
            let lost = s["down"]
                .as_array()
                .is_some_and(|v| v.iter().any(|id| *id == a.id))
                && state == "active"
                && !healthy(a.id).unwrap_or(false);
            if state == "failed"
                || lost
                || (a.autostart
                    && state != "active"
                    && !Path::new(&format!("{STATE}/paused/{}", a.id)).try_exists()?)
            {
                issues.push(format!("vm-{}", a.id));
            }
        }
    }
    let receipt = fs::read_to_string(format!("{EXPORT}/receipt")).unwrap_or_else(|_| "- -".into());
    println!(
        "{} {}",
        receipt.trim(),
        if issues.is_empty() {
            "ok".into()
        } else {
            issues.join(",")
        }
    );
    Ok(())
}

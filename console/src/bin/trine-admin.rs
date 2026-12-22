#[path = "admin/jobs.rs"]
mod jobs;
#[path = "admin/link.rs"]
mod link;
#[path = "admin/recovery.rs"]
mod recovery;
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use trine_control::manifest::{App, Manifest, Profile};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
const STATE: &str = "/var/lib/trine-control";
const CONF: &str = "/etc/trine/trine.toml";
const OLD: &str = "/etc/trine/previous.toml";
const UNITS: &str = "/etc/systemd/system";
const STATUS: &str = "/var/lib/trine-control/status.json";
const RESUME: &str = "/var/lib/trine-control/resume";
const STAGE: &str = "/var/lib/trine-backups/staging";
const REPO: &str = "/var/lib/trine-backups/restic";
const KEY: &str = "/etc/trine/restic.password";
const MIB: u64 = 1048576;

fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd.stderr(Stdio::inherit()).output()?;
    if !out.status.success() {
        return Err(format!("{:?} returned {}", cmd.get_program(), out.status).into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().into())
}
fn run(p: &str, args: &[&str]) -> Result<String> {
    output(Command::new(p).args(args))
}
fn ctl(args: &[&str]) -> Result<String> {
    run("/usr/bin/systemctl", args)
}
fn unit(id: u8) -> String {
    format!("trine-vm@{id}.service")
}
fn disk(id: u8) -> String {
    format!("/var/lib/private/trine-vm-{id}/data.ext4")
}
fn atomic(path: &str, b: &[u8], mode: u32) -> Result {
    let p = Path::new(path);
    let parent = p.parent().ok_or("missing parent")?;
    if !parent.exists() {
        fs::create_dir(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755))?
    }
    let tmp = p.with_extension("pending");
    let mut f = File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(b)?;
    f.set_permissions(fs::Permissions::from_mode(mode))?;
    f.sync_all()?;
    fs::rename(tmp, p)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
fn check_disk(id: u8, size: u32) -> Result {
    let d = disk(id);
    let m = fs::symlink_metadata(&d)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.len() != u64::from(size) * MIB
        || Path::new(&d).parent().unwrap().is_symlink()
    {
        return Err(format!("Unexpected disk for slot {id}").into());
    }
    Ok(())
}
fn restic(args: &[&str]) -> Result<String> {
    let m = fs::symlink_metadata(KEY)?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o077 != 0 {
        return Err("Unsafe repository password permissions".into());
    }
    output(restic_cmd().args(args))
}
fn restic_cmd() -> Command {
    let mut c = Command::new("/opt/trine/restic");
    c.env_clear()
        .env("GOMAXPROCS", "2")
        .env("GOMEMLIMIT", "140MiB")
        .args(["--no-cache", "--pack-size", "8", "-r", REPO, "-p", KEY]);
    c
}
fn apply(input: &str, dry: bool) -> Result {
    let text = fs::read_to_string(input)?;
    let m = Manifest::parse(&text)?;
    if !(1..=4).all(|i| m.app(i).is_some()) {
        return Err("Four private slots required".into());
    }
    if !fs::read_to_string("/sys/fs/cgroup/cgroup.controllers")?
        .split_whitespace()
        .any(|x| x == "memory")
    {
        return Err("Memory controller missing".into());
    }
    let mut files = vec![(CONF.to_owned(), text.clone())];
    if Path::new(CONF).exists() {
        let current = fs::read_to_string(CONF)?;
        if Manifest::parse(&current)?
            .apps
            .iter()
            .any(|a| m.app(a.id).is_none())
        {
            return Err("Implicit app removal refused".into());
        }
        if current != text {
            files.push((OLD.into(), current))
        }
    }
    let mut wants = vec![];
    let mut verify = vec![
        "verify".to_string(),
        "trine-backup.service".into(),
        "trine-web.service".into(),
        "trine-broker.service".into(),
    ];
    for a in &m.apps {
        let id = a.id;
        if a.profile
            != match id {
                3 => Profile::Forgejo,
                4 => Profile::Stalwart,
                5 if a.profile == Profile::Miniflux => Profile::Miniflux,
                6 if a.profile == Profile::OpenCode => Profile::OpenCode,
                _ => Profile::Zola,
            }
        {
            return Err("Incompatible private integration".into());
        }
        check_disk(id, a.disk_mib)?;
        for (name, digest) in [("worker", &a.worker_sha256), ("root.ext4", &a.image_sha256)] {
            let path = format!("/opt/trine/{}/{name}", a.bundle_dir());
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_file()
                || meta.uid() != 0
                || meta.mode() & 0o022 != 0
                || run("/usr/bin/sha256sum", &[&path])?
                    .split_whitespace()
                    .next()
                    != Some(digest)
            {
                return Err(format!("Untrusted or mismatched {path}").into());
            }
        }
        let u = unit(id);
        if a.autostart {
            wants.push(u.clone())
        }
        files.push((format!("{UNITS}/{u}.d/zz-trine.conf"), a.drop_in()));
        verify.push(u);
        println!("Checked {id} {} {} MiB", a.name, a.limit_mib);
    }
    restic(&["cat", "config"])?;
    let clock = format!("*-*-* {}:00 Asia/Kolkata", m.backups.daily);
    run("/usr/bin/systemd-analyze", &["calendar", &clock])?;
    files.push((format!("{UNITS}/trine-apps.target"),format!("[Unit]\nDescription=Trine local apps\nWants={}\n[Install]\nWantedBy=multi-user.target\n",wants.join(" "))));
    files.push((format!("{UNITS}/trine-backup.timer"),format!("[Unit]\nDescription=Trine daily backup\n[Timer]\nPersistent=true\nOnCalendar={clock}\n[Install]\nWantedBy=timers.target\n")));
    files.push((
        format!("{UNITS}/trine-backup.service"),
        include_str!("../../autonomy/trine-backup.service").into(),
    ));
    for role in ["web", "broker"] {
        let mut policy = "[Service]\nRestart=on-failure\nRestartSec=3s\n".to_owned();
        if role == "broker" {
            policy.push_str("ReadWritePaths=/var/lib/trine-control\n")
        }
        files.push((
            format!("{UNITS}/trine-{role}.service.d/zz-trine.conf"),
            policy,
        ));
    }
    let mut changes = vec![];
    for (path, data) in files {
        let old = match fs::read_to_string(&path) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if old.as_ref() != Some(&data) {
            println!("Update {path}");
            changes.push((path, data, old))
        }
    }
    println!("{} changed files", changes.len());
    if dry {
        return Ok(());
    }
    let enabled = [
        "trine-apps.target",
        "trine-broker.socket",
        "trine-web.socket",
        "trine-backup.timer",
    ];
    let install = || -> Result {
        for (p, data, _) in &changes {
            atomic(p, data.as_bytes(), 0o644)?
        }
        ctl(&["daemon-reload"])?;
        verify.extend(enabled.map(String::from));
        output(Command::new("/usr/bin/systemd-analyze").args(verify))?;
        output(
            Command::new("/usr/bin/systemctl")
                .arg("enable")
                .args(enabled),
        )?;
        output(
            Command::new("/usr/bin/systemctl")
                .arg("start")
                .args(enabled),
        )?;
        if !changes.is_empty() {
            ctl(&[
                "restart",
                "trine-backup.timer",
                "trine-broker.service",
                "trine-web.service",
            ])?;
        }
        Ok(())
    };
    if let Err(e) = install() {
        for (p, _, prior) in changes.iter().rev() {
            if let Some(old) = prior {
                atomic(p, old.as_bytes(), 0o644)?
            } else if Path::new(p).exists() {
                fs::remove_file(p)?
            }
        }
        ctl(&["daemon-reload"])?;
        ctl(&[
            "try-restart",
            "trine-backup.timer",
            "trine-broker.service",
            "trine-web.service",
        ])?;
        return Err(e);
    }
    Ok(())
}
fn healthy(id: u8) -> io::Result<bool> {
    let mut sock = UnixStream::connect(format!("/run/trine-vm-{id}/http.sock"))?;
    sock.set_read_timeout(Some(Duration::from_secs(1)))?;
    let mut response = [0; 12];
    sock.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
    sock.read_exact(&mut response)?;
    Ok(response == *b"HTTP/1.1 200")
}
fn health(id: u8) -> Result {
    for _ in 0..100 {
        if healthy(id).unwrap_or(false) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(400));
    }
    Err(format!("VM {id} did not become healthy").into())
}
fn recover() -> Result {
    if Path::new(RESUME).try_exists()? {
        let id = fs::read_to_string(RESUME)?.parse::<u8>()?;
        if Manifest::load()?.app(id).is_none() {
            return Err("Unknown resume slot".into());
        }
        if !Path::new(&format!("{STATE}/paused/{id}")).try_exists()? {
            ctl(&["start", &unit(id)])?;
            health(id)?;
            ctl(&["reset-failed", &unit(id)])?;
        }
        fs::remove_file(RESUME)?;
    }
    Ok(())
}
fn active(id: u8) -> Result<String> {
    ctl(&["show", "--value", "-p", "ActiveState", &unit(id)])
}
/// Waits out a start, stop or automatic restart.
fn settled(id: u8) -> Result<String> {
    for _ in 0..60 {
        let state = active(id)?;
        if matches!(state.as_str(), "active" | "inactive" | "failed") {
            return Ok(state);
        }
        thread::sleep(Duration::from_millis(500));
    }
    Err(format!("{} keeps restarting", unit(id)).into())
}
/// Stops the app if it runs and hands over its idle disk. `recover` starts it again.
fn idle<T>(a: &App, work: impl FnOnce(&str) -> Result<T>) -> Result<T> {
    let i = a.id;
    let u = unit(i);
    if settled(i)? == "active" {
        atomic(RESUME, i.to_string().as_bytes(), 0o600)?;
        ctl(&["stop", &u])?;
    }
    let lock = File::open(format!("/var/lib/private/trine-vm-{i}/worker.lock"))?;
    lock.try_lock()?;
    check_disk(i, a.disk_mib)?;
    if !matches!(active(i)?.as_str(), "inactive" | "failed") {
        return Err("VM still active".into());
    }
    work(&disk(i))
}
/// Writes the app's disk to standard output.
fn snapshot(a: &App) -> Result {
    let result = idle(a, |d| {
        run("/usr/sbin/e2fsck", &["-fn", d])?;
        let status = Command::new("/usr/bin/gzip").args(["-1c", d]).status()?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| "gzip failed".into())
    });
    recover()?;
    result
}
/// Copies an idle disk. After a crash the disk still holds unfinished journal entries, so those
/// are applied to the copy. The app's own disk is only read.
fn copy_disk(from: &str, to: &str) -> Result {
    let clean = |path: &str| run("/usr/sbin/e2fsck", &["-fn", path]);
    let copied = (|| -> Result {
        let sound = clean(from).is_ok();
        run(
            "/usr/bin/cp",
            &["--reflink=auto", "--sparse=always", from, to],
        )?;
        if !sound {
            println!("{from} was not shut down cleanly. Repairing its copy.");
            let code = Command::new("/usr/sbin/e2fsck")
                .args(["-fp", to])
                .status()?
                .code();
            if !matches!(code, Some(0 | 1)) || clean(to).is_err() {
                return Err("Its disk is damaged".into());
            }
        }
        Ok(())
    })();
    if copied.is_err() && Path::new(to).try_exists()? {
        fs::remove_file(to)?
    }
    copied
}
/// Copies each app on its own, so one that is broken costs only its own copy.
fn copy_apps(apps: &[&App], s: &mut Value) -> Result {
    let mut skipped = vec![];
    let mut down = vec![];
    for (index, a) in apps.iter().enumerate() {
        s["slot"] = json!(a.id);
        report(s)?;
        let start = std::time::Instant::now();
        if let Err(e) = idle(a, |d| copy_disk(d, &format!("{STAGE}/{}.ext4", a.id))) {
            eprintln!("Skipped VM {}: {e}", a.id);
            skipped.push(a.id);
        }
        if let Err(e) = recover() {
            eprintln!("VM {} after its copy: {e}", a.id);
            forget_resume()?;
            down.push(a.id);
        }
        println!(
            "VM {} offline operation and health check took {:?}",
            a.id,
            start.elapsed()
        );
        s["count"] = json!(index + 1);
    }
    s["slot"] = Value::Null;
    down.retain(|id| {
        let again = atomic(RESUME, id.to_string().as_bytes(), 0o600).and_then(|_| recover());
        if let Err(e) = &again {
            eprintln!("VM {id} is still down: {e}");
        }
        again.is_err()
    });
    forget_resume()?;
    s["skipped"] = json!(skipped);
    s["down"] = json!(down);
    report(s)?;
    if skipped.len() == apps.len() {
        return Err("No app could be copied".into());
    }
    Ok(())
}
fn forget_resume() -> Result {
    if Path::new(RESUME).try_exists()? {
        fs::remove_file(RESUME)?
    }
    Ok(())
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn status() -> Result<Value> {
    if Path::new(STATUS).try_exists()? {
        let s: Value = serde_json::from_slice(&fs::read(STATUS)?)?;
        if s["engine"] == "restic" {
            return Ok(s);
        }
    }
    Ok(json!({"engine":"restic","phase":"ready"}))
}
fn report(s: &Value) -> Result {
    atomic(STATUS, &serde_json::to_vec(s)?, 0o644)
}
fn cleanup() -> Result {
    if Path::new(STAGE).try_exists()? {
        fs::remove_dir_all(STAGE)?
    }
    Ok(())
}
fn space(available: u64, total: u64, reserve: u32) -> bool {
    available >= total * 2 + u64::from(reserve) + 128
}
fn backup(s: &mut Value) -> Result {
    if let Err(e) = recover() {
        eprintln!("Left over from an earlier run: {e}");
        forget_resume()?;
    }
    cleanup()?;
    let m = Manifest::load()?;
    let apps = m.apps.iter().filter(|a| a.backup).collect::<Vec<_>>();
    let total = apps.iter().map(|a| u64::from(a.disk_mib)).sum();
    let free = run("/usr/bin/df", &["--output=avail", "-B1", REPO])?
        .split_whitespace()
        .last()
        .ok_or("Missing space")?
        .parse::<u64>()?
        / MIB;
    if !space(free, total, m.backups.reserve_mib) {
        return Err("Insufficient disk reserve".into());
    }
    if apps.is_empty() {
        return Err("No disks selected".into());
    }
    restic(&["cat", "config"])?;
    fs::create_dir(STAGE)?;
    fs::set_permissions(STAGE, fs::Permissions::from_mode(0o700))?;
    recovery::capture(&m)?;
    s["total"] = json!(apps.len());
    copy_apps(&apps, s)?;
    let log = restic(&[
        "backup",
        "--tag",
        "trine",
        "--read-concurrency",
        "1",
        "--force",
        "--json",
        STAGE,
    ])?;
    let summary: Value = serde_json::from_str(log.lines().last().ok_or("No backup summary")?)?;
    if summary["message_type"] != "summary" || !summary["snapshot_id"].is_string() {
        return Err("Missing snapshot ID".into());
    }
    cleanup()?;
    restic(&["check", "--read-data"])?;
    if s["skipped"].as_array().is_some_and(|v| v.is_empty()) {
        let keep = m.backups.keep.to_string();
        restic(&[
            "forget",
            "--group-by",
            "host,paths",
            "--tag",
            "trine",
            "--keep-last",
            &keep,
            "--prune",
            "--max-repack-size",
            "64M",
        ])?;
        restic(&["check"])?;
    } else {
        // Retention counts snapshots, so it would drop the last good copy of a skipped app.
        println!("Keeping older snapshots until every app is copied again");
    }
    let snapshots: Vec<Value> =
        serde_json::from_str(&restic(&["snapshots", "--tag", "trine", "--json"])?)?;
    if !snapshots.iter().any(|v| v["id"] == summary["snapshot_id"]) {
        return Err("Snapshot absent after retention".into());
    }
    recovery::publish(
        &snapshots,
        summary["snapshot_id"].as_str().ok_or("Missing ID")?,
    )?;
    s["sets"] = json!(snapshots.len());
    s["archive"] = summary["snapshot_id"].clone();
    s["bytes"] = summary["data_added_packed"].clone();
    s["last"] = json!(now());
    s["phase"] = json!("complete");
    println!(
        "Verified {} snapshots, {} new packed bytes",
        snapshots.len(),
        s["bytes"]
    );
    Ok(())
}
fn scheduled(post: bool) -> Result {
    let mut s = status()?;
    if post {
        if s["phase"] == "running" {
            s["phase"] = json!("failed");
            report(&s)?
        }
        let recovered = recover();
        cleanup()?;
        return recovered;
    }
    s["phase"] = json!("running");
    s["started"] = json!(now());
    s["slot"] = Value::Null;
    s["count"] = json!(0);
    s["skipped"] = json!([]);
    s["down"] = json!([]);
    report(&s)?;
    let result = backup(&mut s);
    if result.is_err() {
        s["phase"] = json!("failed")
    }
    report(&s)?;
    cleanup()?;
    result
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|x| x.is_ascii_hexdigit())
}
fn sample(id: u8, tag: &str, snapshot: Option<&str>, finish: bool) -> Result {
    if !trine_control::valid(id) || !hex(tag, 24) {
        return Err("Invalid recovery request".into());
    }
    let target = id + 90;
    let u = unit(target);
    let base = format!("/var/lib/private/trine-vm-{target}");
    let marker = format!("/run/trine-restore-{target}");
    let dir = format!("/run/systemd/system/{u}.d");
    let cfg = format!("{dir}/trine.conf");
    if finish {
        if fs::read_to_string(&marker)? != tag {
            return Err("Recovery tag mismatch".into());
        }
        if active(target)? == "active" {
            let mut s = UnixStream::connect(format!("/run/trine-vm-{target}/http.sock"))?;
            s.write_all(b"TRINE EXIT\n")?;
            for _ in 0..100 {
                if active(target)? == "inactive" {
                    break;
                }
                thread::sleep(Duration::from_millis(300))
            }
        }
        if active(target)? != "inactive" {
            return Err("Test VM is busy".into());
        }
        ctl(&["clean", "--what=state", &u])?;
        if Path::new(&cfg).exists() {
            fs::remove_file(cfg)?;
            fs::remove_dir(dir)?;
            ctl(&["daemon-reload"])?;
        }
        fs::remove_file(marker)?;
        println!("Retired test VM {target}");
        return Ok(());
    }
    if Path::new(&marker).try_exists()?
        || active(target)? != "inactive"
        || Path::new(&base).try_exists()?
        || Path::new(&dir).try_exists()?
    {
        return Err("Occupied restore slot".into());
    }
    let manifest = Manifest::load()?;
    let app = manifest.app(id).ok_or("Unknown VM")?;
    let mut command = if let Some(snap) = snapshot {
        if !hex(snap, 64) {
            return Err("Expected full snapshot ID".into());
        }
        let mut c = restic_cmd();
        c.args(["dump", snap, &format!("{STAGE}/{id}.ext4")]);
        c
    } else {
        let mut c = Command::new("/usr/bin/gzip");
        c.arg("-dc");
        c
    };
    fs::create_dir(&base)?;
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700))?;
    let path = disk(target);
    let mut out = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    let mut child = command.stdout(Stdio::piped()).spawn()?;
    let mut input = child.stdout.take().ok_or("Missing restore stream")?;
    let result = (|| -> Result {
        use std::io::{Seek, SeekFrom};
        let mut buf = vec![0; MIB as usize];
        for _ in 0..app.disk_mib {
            input.read_exact(&mut buf)?;
            if buf.iter().all(|x| *x == 0) {
                out.seek(SeekFrom::Current(MIB as i64))?;
            } else {
                out.write_all(&buf)?
            }
        }
        if input.read(&mut [0])? != 0 {
            return Err("Oversized disk".into());
        }
        out.set_len(u64::from(app.disk_mib) * MIB)?;
        out.sync_all()?;
        Ok(())
    })();
    drop(input);
    drop(out);
    if !child.wait()?.success() || result.is_err() {
        fs::remove_file(&path)?;
        fs::remove_dir(&base)?;
        return Err("Invalid restore stream".into());
    }
    check_disk(target, app.disk_mib)?;
    run("/usr/sbin/e2fsck", &["-fn", &path])?;
    run("/usr/bin/chown", &["65534:65534", &path, &base])?;
    let policy = format!(
        "[Service]\nWorkingDirectory=/opt/trine/{}\nExecStart=\nExecStart=/opt/trine/{}/worker\nLimitAS=2048M\nMemoryMax={}M\nTimeoutStartSec=40s\n",
        app.bundle_dir(),
        app.bundle_dir(),
        app.limit_mib
    );
    atomic(&cfg, policy.as_bytes(), 0o644)?;
    ctl(&["daemon-reload"])?;
    atomic(&marker, tag.as_bytes(), 0o600)?;
    ctl(&["start", &u])?;
    health(target)?;
    println!("Verified filesystem and guest health in slot {target}");
    Ok(())
}
fn main() -> Result {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args == ["monitor"] {
        return recovery::monitor();
    }
    let lock = File::open(format!("{STATE}/operations.lock"))?;
    if args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "backup" | "recover" | "job" | "reconcile"))
    {
        lock.lock()?
    } else {
        lock.try_lock()?
    }
    match args.as_slice(){
        [op] if op=="job"||op=="reconcile"=>jobs::execute(op=="reconcile"),
        [op] if op=="probe"=>{println!("Forward {}, reverse {}",link::probe(3)?,link::probe(4)?);Ok(())},
        [op] if op=="mail-preflight"=>link::preflight(),
        [op] if op=="seal-store"=>recovery::seal_store(),
        [op] if op=="verify-store"=>recovery::verify_store(),
        [op,id] if op=="recover-control"=>recovery::recover_control(id),
        [op,file] if op=="apply"||op=="check"=>apply(file,op=="check"),
        [op] if op=="rollback"=>apply(OLD,false),
        [op] if op=="backup"||op=="recover"=>scheduled(op=="recover"),
        [op,id] if op=="snapshot"=>{recover()?;snapshot(Manifest::load()?.app(id.parse()?).ok_or("Unknown VM")?)},
        [op,id,tag] if op=="finish"||op=="restore"=>sample(id.parse()?,tag,None,op=="finish"),
        [op,id,tag,snap] if op=="rehearse"=>sample(id.parse()?,tag,Some(snap),false),
        _=>Err("Expected check|apply FILE, rollback, backup, recover, snapshot ID, rehearse ID TAG SNAPSHOT, restore|finish ID TAG".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserve_before_interruption() {
        assert!(!space(5823, 1824, 2048));
        assert!(space(5824, 1824, 2048))
    }
    #[test]
    fn invalid_restores() {
        assert!(sample(0, "", None, false).is_err());
        assert!(sample(91, &"a".repeat(24), None, true).is_err());
        assert!(!hex("../not-a-snapshot", 64));
    }
    #[test]
    fn crashed_disks_are_repaired_in_the_copy_only() -> Result {
        let dir = env::temp_dir().join(format!("trine-copy-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = |name: &str| dir.join(name).to_str().unwrap().to_owned();
        let (from, to) = (path("data.ext4"), path("copy.ext4"));
        File::create(&from)?.set_len(16 * MIB)?;
        run("/usr/sbin/mkfs.ext4", &["-qF", &from])?;
        copy_disk(&from, &to)?;
        assert!(fs::read(&from)? == fs::read(&to)?);
        // A block that a crash left marked as used.
        run("/usr/sbin/debugfs", &["-w", "-R", "setb 3000", &from])?;
        let before = fs::read(&from)?;
        assert!(run("/usr/sbin/e2fsck", &["-fn", &from]).is_err());
        copy_disk(&from, &to)?;
        run("/usr/sbin/e2fsck", &["-fn", &to])?;
        assert!(fs::read(&from)? == before);
        // Beyond repair, so nothing is left to back up as if it were good.
        fs::write(&from, vec![0; MIB as usize])?;
        assert!(copy_disk(&from, &to).is_err());
        assert!(!Path::new(&to).exists());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}

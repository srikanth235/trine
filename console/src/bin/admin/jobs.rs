use super::*;
use std::os::unix::fs::chown;
use trine_control::jobs::Job;
use trine_control::vault::Record;
use trine_control::{JOB_BOOT, boot_id};
const WORK: &str = "/var/lib/trine-control/working";
const RECORD: &str = "/var/lib/trine-control/job.json";
const UNDO: &str = "/var/lib/private/trine-undo";
pub const PENDING: &str = "/var/lib/trine-control/job-resume";
const CATALOG: &str = "/etc/trine/catalog.json";

fn sha(p: &str, digest: &str) -> Result {
    let meta = fs::symlink_metadata(p)?;
    if !meta.is_file()
        || meta.mode() & 0o022 != 0
        || meta.uid() != 0
        || run("/usr/bin/sha256sum", &[p])?.split_whitespace().next() != Some(digest)
    {
        return Err("Release integrity failure".into());
    }
    Ok(())
}
fn verified(a: &App) -> Result {
    let path = format!("/opt/trine/{}", a.bundle_dir());
    sha(
        &format!("{path}/Image"),
        "33a4b76b1fd62e4a04dea64051b6c95f3827f550c2a962cf339afbe3f1833f49",
    )?;
    sha(&format!("{path}/worker"), &a.worker_sha256)?;
    sha(&format!("{path}/root.ext4"), &a.image_sha256)?;
    if a.profile != Profile::Zola
        && fs::read_to_string(format!("{path}/profile"))?.trim() != a.profile.bundle()
    {
        return Err("Profile mismatch".into());
    }
    Ok(())
}
fn catalog() -> Result<Vec<App>> {
    Ok(serde_json::from_slice(&fs::read(CATALOG)?)?)
}
fn write_manifest(m: &Manifest, id: u8) -> Result {
    let text = toml::to_string(m)?;
    Manifest::parse(&text)?;
    let file = format!("{UNITS}/{}.d/zz-trine.conf", unit(id));
    if let Some(app) = m.app(id) {
        check_disk(id, app.disk_mib)?;
        atomic(&file, app.drop_in().as_bytes(), 0o644)?;
    } else if Path::new(&file).exists() {
        fs::remove_file(file)?
    }
    let wants = m
        .apps
        .iter()
        .filter(|a| a.autostart)
        .map(|a| unit(a.id))
        .collect::<Vec<_>>()
        .join(" ");
    atomic(&format!("{UNITS}/trine-apps.target"),format!("[Unit]\nDescription=Trine local apps\nWants={wants}\n[Install]\nWantedBy=multi-user.target\n").as_bytes(),0o644)?;
    atomic(CONF, text.as_bytes(), 0o644)?;
    ctl(&["daemon-reload"])?;
    run(
        "/usr/bin/systemd-analyze",
        &["verify", &unit(id), "trine-apps.target"],
    )?;
    Ok(())
}
pub fn require_active(id: u8) -> Result {
    if active(id)? != "active" || Path::new(&format!("{STATE}/paused/{id}")).exists() {
        return Err("Start the VM before this operation".into());
    }
    Ok(())
}
pub fn running(id: u8) -> Result {
    ctl(&["start", &unit(id)])?;
    health(id)?;
    ctl(&["reset-failed", &unit(id)])?;
    Ok(())
}
pub fn stop(id: u8) -> Result {
    ctl(&["stop", &unit(id)])?;
    if active(id)? != "inactive"
        || ctl(&["show", "-p", "Result", "--value", &unit(id)])? != "success"
    {
        return Err("Guest did not stop cleanly".into());
    }
    Ok(())
}
fn install(source: Option<u8>, name: String, backup: bool, autostart: bool) -> Result<String> {
    let old = Manifest::load()?;
    let mut m = old.clone();
    let db = rusqlite::Connection::open_with_flags(
        "/var/lib/trine-ui/control.db",
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let last: u8 = db.query_row("SELECT COALESCE(MAX(id),0) FROM vms", [], |r| r.get(0))?;
    let id = last + 1;
    if !trine_control::valid(id)
        || m.app(id).is_some()
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM vms WHERE name=?)",
            [&name],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err("Occupied name or slot".into());
    }
    if mem_available()? < 704 {
        return Err("Insufficient headroom".into());
    }
    let mut app = catalog()?
        .into_iter()
        .find(|a| a.profile == Profile::Zola && a.packaged)
        .ok_or("No pinned Zola package")?;
    app.name = name;
    app.autostart = autostart;
    app.backup = backup;
    app.id = id;
    m.apps.push(app.clone());
    Manifest::parse(&toml::to_string(&m)?)?;
    verified(&app)?;
    let blank = format!("/opt/trine/{}/blank.ext4", app.bundle_dir());
    sha(
        &blank,
        "b0f505efa1513aed04b792bdb1aecd918d6a897c78f08971f81c977ad6bf189f",
    )?;
    let dir = format!("/var/lib/private/trine-vm-{id}");
    if active(id)? != "inactive" || Path::new(&format!("{UNITS}/{}.d", unit(id))).exists() {
        return Err("Slot has existing state".into());
    }
    fs::create_dir(&dir)?;
    let result = (|| -> Result {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let d = disk(id);
        if let Some(src) = source {
            let parent = old.app(src).ok_or("Missing site")?;
            if parent.profile != Profile::Zola || parent.archived {
                return Err("Only active Zola sites can be copied".into());
            }
            require_active(src)?;
            atomic(PENDING, src.to_string().as_bytes(), 0o600)?;
            stop(src)?;
            let result = check_disk(src, parent.disk_mib).and_then(|_| {
                fs::copy(disk(src), &d)?;
                Ok(())
            });
            running(src)?;
            fs::remove_file(PENDING)?;
            result?;
        } else {
            fs::copy(blank, &d)?;
        }
        fs::set_permissions(&d, fs::Permissions::from_mode(0o600))?;
        run("/usr/sbin/e2fsck", &["-fn", &d])?;
        chown(&d, Some(65534), Some(65534))?;
        chown(&dir, Some(65534), Some(65534))?;
        write_manifest(&m, id)?;
        running(id)?;
        Ok(())
    })();
    if let Err(e) = result {
        ctl(&["stop", &unit(id)])?;
        let _ = ctl(&["reset-failed", &unit(id)]);
        write_manifest(&old, id)?;
        if active(id)? == "inactive" {
            fs::remove_dir_all(&dir)?;
            let _ = fs::remove_dir(format!("{UNITS}/{}.d", unit(id)));
        }
        return Err(e);
    }
    Ok(format!("Installed Zola in VM {id}. The site is healthy."))
}
fn policy(id: u8, job: Job) -> Result<String> {
    let old = Manifest::load()?;
    let mut next = old.clone();
    let app = next.apps.iter_mut().find(|a| a.id == id).ok_or("No app")?;
    let prior = active(id)?;
    if !matches!(prior.as_str(), "active" | "inactive") {
        return Err("Unstable service".into());
    }
    let was_running = prior == "active";
    let message = match job {
        Job::Configure {
            weight,
            limit_mib,
            autostart,
            backup,
            restart,
            ..
        } if !app.archived => {
            if was_running && limit_mib < app.limit_mib {
                let used =
                    ctl(&["show", "--value", "-p", "MemoryCurrent", &unit(id)])?.parse::<u64>()?;
                if used + 32 * MIB > u64::from(limit_mib) * MIB {
                    return Err("Stop this app before reducing its cap".into());
                }
            }
            app.weight = weight;
            app.limit_mib = limit_mib;
            app.autostart = autostart;
            app.backup = backup;
            app.restart = restart;
            "Resource and backup settings saved"
        }
        Job::Archive { archived, .. }
            if id > 5 && app.profile == Profile::Zola && app.archived != archived =>
        {
            app.archived = archived;
            app.autostart = false;
            app.restart = !archived;
            if archived {
                "Site removed. Its disk and backup preference are retained."
            } else {
                "Site restored. Start it when ready."
            }
        }
        _ => return Err("Invalid operation".into()),
    };
    let off = app.archived && was_running;
    Manifest::parse(&toml::to_string(&next)?)?;
    if off {
        stop(id)?;
    }
    if let Err(err) = write_manifest(&next, id) {
        write_manifest(&old, id)?;
        if off {
            running(id)?;
        }
        return Err(err);
    }
    Ok(message.into())
}
fn mem_available() -> Result<u64> {
    Ok(trine_control::mem()?.1 / 1024)
}
fn update(id: u8, image: &str) -> Result<String> {
    let old = Manifest::load()?;
    let current = old.app(id).ok_or("Unknown app")?;
    require_active(id)?;
    let package = catalog()?
        .into_iter()
        .find(|v| v.profile == current.profile && v.image_sha256 == image)
        .ok_or("Unregistered version")?;
    if current.image_sha256 == image {
        return Err("Already running".into());
    }
    if matches!(id, 3 | 4) && !package.packaged && super::link::connected()? {
        return Err("Disable mail route first".into());
    }
    if !package.packaged
        && !trine_control::environment::settings(&trine_control::environment::read()?, id)?
            .is_empty()
    {
        return Err("Remove runtime settings before downgrading".into());
    }
    verified(&package)?;
    let mut m = old.clone();
    let app = m.apps.iter_mut().find(|a| a.id == id).unwrap();
    app.image_sha256 = package.image_sha256;
    app.worker_sha256 = package.worker_sha256;
    app.packaged = package.packaged;
    app.version = package.version.clone();
    Manifest::parse(&toml::to_string(&m)?)?;
    atomic(PENDING, id.to_string().as_bytes(), 0o600)?;
    stop(id)?;
    if let Err(e) = write_manifest(&m, id).and_then(|_| running(id)) {
        ctl(&["stop", &unit(id)])?;
        write_manifest(&old, id)?;
        let _ = ctl(&["reset-failed", &unit(id)]);
        running(id)?;
        return Err(e);
    }
    fs::remove_file(PENDING)?;
    Ok(format!(
        "VM {id} now runs {}. Health check passed.",
        package.version
    ))
}
fn exchange(a: &str, b: &str) -> Result {
    let a = std::ffi::CString::new(a)?;
    let b = std::ffi::CString::new(b)?;
    if unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    for file in [&a, &b] {
        File::open(Path::new(file.to_str()?).parent().unwrap())?.sync_all()?;
    }
    Ok(())
}
fn download(id: u8, snap: &str, dest: &str, size: u32) -> Result {
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(format!("{STATE}/snapshots.json"))?)?;
    if !rows.iter().any(|v| {
        v["id"] == snap
            && v["apps"]
                .as_array()
                .is_some_and(|ids| ids.contains(&json!(id)))
    }) {
        return Err("Snapshot does not contain this app".into());
    }
    let original = Manifest::parse(&restic(&["dump", snap, &format!("{STAGE}/trine.toml")])?)?;
    let saved = original.app(id).ok_or("No matching app")?;
    let live = Manifest::load()?;
    let app = live.app(id).ok_or("Unknown app")?;
    if saved.profile != app.profile || saved.disk_mib != size {
        return Err("Incompatible disk".into());
    }
    let mut out = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dest)?;
    let mut child = restic_cmd()
        .args(["dump", snap, &format!("{STAGE}/{id}.ext4")])
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdout.take().ok_or("Missing restore input")?;
    let n = io::copy(&mut input.take(u64::from(size) * MIB + 1), &mut out);
    if !child.wait()?.success() || n? != u64::from(size) * MIB {
        return Err("Bad disk stream".into());
    }
    out.sync_all()?;
    chown(dest, Some(65534), Some(65534))?;
    Ok(())
}
/// Finishes or discards a restore that was cut short. `swap` holds the inode of the disk being
/// swapped in, so a live disk with that inode means the staged file is now the previous disk.
/// Returns true when the previous disk was kept for undo.
fn settle_files(staged: &str, saved: &str, swap: &str, live: u64) -> Result<bool> {
    let mut kept = false;
    if Path::new(staged).try_exists()? {
        match fs::read_to_string(swap) {
            Ok(inode) if inode == live.to_string() => {
                fs::rename(staged, saved)?;
                kept = true;
            }
            Ok(_) => fs::remove_file(staged)?,
            // Left by a release that kept no record. It may be the only previous disk.
            Err(_) => fs::rename(staged, format!("{staged}.unknown"))?,
        }
    }
    match fs::remove_file(swap) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(kept),
    }
}
fn settle(id: u8) -> Result {
    let kept = settle_files(
        &format!("{UNDO}/{id}.next"),
        &format!("{UNDO}/{id}.ext4"),
        &format!("{UNDO}/{id}.swap"),
        fs::symlink_metadata(disk(id))?.ino(),
    )?;
    if kept {
        mark_undo(id)?;
    }
    Ok(())
}
fn mark_undo(id: u8) -> Result {
    atomic(
        &format!("{STATE}/undo-{id}"),
        now().to_string().as_bytes(),
        0o644,
    )
}
fn paused(id: u8) -> bool {
    Path::new(&format!("{STATE}/paused/{id}")).exists()
}
fn restore(id: u8, snap: Option<&str>) -> Result<String> {
    let m = Manifest::load()?;
    let app = m.app(id).ok_or("Unknown VM")?;
    if app.archived {
        return Err("Reattach this app before restoring it".into());
    }
    check_disk(id, app.disk_mib)?;
    if matches!(id, 3 | 4) && super::link::connected()? {
        return Err("Revoke the active route before restoring its endpoints".into());
    }
    // A failed app is started again on its restored disk. A stopped one stays stopped.
    let prior = active(id)?;
    let start = prior != "inactive" && !paused(id);
    fs::create_dir_all(UNDO)?;
    fs::set_permissions(UNDO, fs::Permissions::from_mode(0o700))?;
    settle(id)?;
    let saved = format!("{UNDO}/{id}.ext4");
    let staged = format!("{UNDO}/{id}.next");
    let swap = format!("{UNDO}/{id}.swap");
    let source = if let Some(snapshot) = snap {
        let available = run("/usr/bin/df", &["--output=avail", "-B1", UNDO])?
            .split_whitespace()
            .last()
            .ok_or("Missing space")?
            .parse::<u64>()?;
        if available < (u64::from(app.disk_mib) + u64::from(m.backups.reserve_mib)) * MIB {
            return Err("Insufficient space for restore".into());
        }
        atomic(&swap, b"download", 0o600)?;
        if let Err(e) = download(id, snapshot, &staged, app.disk_mib) {
            settle(id)?;
            return Err(e);
        }
        &staged
    } else {
        &saved
    };
    let meta = fs::symlink_metadata(source)?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() != u64::from(app.disk_mib) * MIB {
        return Err("Unsafe disk".into());
    }
    run("/usr/sbin/e2fsck", &["-fn", source])?;
    if start {
        atomic(PENDING, id.to_string().as_bytes(), 0o600)?;
    }
    let d = disk(id);
    if prior == "active" {
        stop(id)?;
        run("/usr/sbin/e2fsck", &["-fn", &d])?;
    } else if prior != "inactive" {
        // A damaged live disk may be why it failed, so it is replaced without a check.
        ctl(&["stop", &unit(id)])?;
        let _ = ctl(&["reset-failed", &unit(id)]);
        if active(id)? != "inactive" {
            return Err("Guest did not stop".into());
        }
    }
    atomic(&swap, meta.ino().to_string().as_bytes(), 0o600)?;
    exchange(source, &d)?;
    if start && let Err(e) = running(id) {
        ctl(&["stop", &unit(id)])?;
        exchange(source, &d)?;
        settle(id)?;
        let _ = ctl(&["reset-failed", &unit(id)]);
        if prior == "active" {
            running(id)?;
        }
        fs::remove_file(PENDING)?;
        return Err(e);
    }
    settle(id)?;
    mark_undo(id)?;
    if start {
        fs::remove_file(PENDING)?;
        Ok(format!(
            "VM {id} is healthy. Its previous disk is available for undo."
        ))
    } else {
        Ok(format!(
            "VM {id} has the restored disk and is still stopped. Its previous disk is available for undo."
        ))
    }
}
/// What a job did and to which app, for the activity list.
fn subject(job: &Job) -> (&'static str, Option<u8>) {
    use trine_control::settings::Edit;
    match job {
        Job::Install { .. } => ("install", None),
        Job::Clone { .. } => ("clone", None),
        Job::Settings { edit, .. } => match edit {
            Edit::SaveFile { .. } | Edit::DeleteFile { .. } => ("files", Some(6)),
            Edit::Grant { id, .. } => ("grant", Some(*id)),
            Edit::Revoke { id, .. } => ("revoke", Some(*id)),
            _ => ("secrets", None),
        },
        Job::Environment { id, .. } => ("environment", Some(*id)),
        Job::Configure { id, .. } => ("configure", Some(*id)),
        Job::Archive { id, archived } => {
            (if *archived { "archive" } else { "reattach" }, Some(*id))
        }
        Job::Update { id, .. } => ("update", Some(*id)),
        Job::Restore { id, .. } => ("restore", Some(*id)),
        Job::Undo { id } => ("undo", Some(*id)),
        Job::Connect {} => ("connect", Some(3)),
        Job::Disconnect {} => ("disconnect", Some(3)),
        Job::Rotate {} => ("rotate", Some(3)),
        Job::Probe {} => ("probe", Some(3)),
    }
}
fn write_result(state: &str, message: &str, (kind, id): (&str, Option<u8>)) -> Result {
    atomic(
        RECORD,
        &serde_json::to_vec(
            &json!({"phase":state,"message":message,"at":now(),"kind":kind,"id":id}),
        )?,
        0o644,
    )
}
fn queued() -> Result<Job> {
    Ok(serde_json::from_slice(&Record::Job.read(WORK)?)?)
}
fn resume() -> Result {
    let id = fs::read_to_string(PENDING)?.parse::<u8>()?;
    if Manifest::load()?.app(id).is_some_and(|a| !a.archived) {
        if Path::new(UNDO).try_exists()? {
            settle(id)?;
        }
        if !paused(id) {
            running(id)?;
        }
    }
    Ok(())
}
#[test]
fn interrupted_restore() -> Result {
    let dir = env::temp_dir().join(format!("trine-settle-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let (staged, saved, swap) = (at("3.next"), at("3.ext4"), at("3.swap"));
    // Cut short while downloading: the partial copy goes, the undo disk stays.
    fs::write(&staged, "partial")?;
    fs::write(&saved, "undo")?;
    fs::write(&swap, "download")?;
    assert!(!settle_files(&staged, &saved, &swap, 7)?);
    assert!(!Path::new(&staged).exists() && !Path::new(&swap).exists());
    assert_eq!(fs::read_to_string(&saved)?, "undo");
    // Cut short after the swap: the staged file is the previous disk and becomes the undo disk.
    fs::write(&staged, "previous")?;
    fs::write(&swap, "7")?;
    assert!(settle_files(&staged, &saved, &swap, 7)?);
    assert_eq!(fs::read_to_string(&saved)?, "previous");
    // Without a record, nothing is thrown away.
    fs::write(&staged, "legacy")?;
    assert!(!settle_files(&staged, &saved, &swap, 7)?);
    assert_eq!(fs::read_to_string(at("3.next.unknown"))?, "legacy");
    assert_eq!(fs::read_to_string(&saved)?, "previous");
    fs::remove_dir_all(dir)?;
    Ok(())
}

const ROLLBACK: &str = "/etc/trine/settings-rollback.enc";
fn rollback_settings() -> Result {
    if !Path::new(ROLLBACK).try_exists()? {
        return Ok(());
    }
    let (vault, ids): (Value, Vec<u8>) = serde_json::from_slice(&Record::Rollback.read(ROLLBACK)?)?;
    super::recovery::store(&vault)?;
    let mut failed = false;
    for id in ids {
        if active(id)? == "active" && stop(id).is_err() {
            failed = true;
            continue;
        }
        let _ = ctl(&["reset-failed", &unit(id)]);
        if running(id).is_err() {
            failed = true
        }
    }
    if failed {
        return Err("Check guest health after settings recovery".into());
    }
    fs::remove_file(ROLLBACK)?;
    Ok(())
}
fn apply_settings(job: &Job) -> Result<String> {
    use trine_control::{environment as env, settings};
    let manifest = Manifest::load()?;
    let previous = env::read()?;
    let (next, ids) = match job {
        Job::Settings { revision, edit } => {
            settings::change(&previous, *revision, edit, &manifest)?
        }
        Job::Environment { id, set, remove } => (
            settings::edit_local(&previous, *id, set, remove)?,
            vec![*id],
        ),
        _ => return Err("Invalid settings request".into()),
    };
    let mut live = vec![];
    for &id in &ids {
        let app = manifest.app(id).ok_or("Missing app")?;
        if !app.packaged || app.archived || app.profile == Profile::Zola {
            return Err("Install the current app runtime".into());
        }
        match active(id)?.as_str() {
            "active" => {
                require_active(id)?;
                live.push(id)
            }
            "inactive" => {}
            _ => return Err("Wait for app to settle".into()),
        }
    }
    if Path::new(ROLLBACK).try_exists()? {
        return Err("Settings recovery pending".into());
    }
    if !live.is_empty() {
        atomic(
            ROLLBACK,
            &Record::Rollback.seal(&serde_json::to_vec(&(&previous, &live))?)?,
            0o600,
        )?;
    }
    let apply = (|| -> Result {
        super::recovery::store(&next)?;
        for &id in &live {
            stop(id)?;
            running(id)?;
        }
        Ok(())
    })();
    if let Err(err) = apply {
        rollback_settings()?;
        return Err(err);
    }
    if !live.is_empty() {
        fs::remove_file(ROLLBACK)?;
    }
    Ok(match (live.len(), ids.len()) {
        (0, 0) => "Shared secrets updated. No apps restarted.".into(),
        (0, _) => "Settings saved. Changes apply at the next start.".into(),
        (1, 1) => format!(
            "VM {} restarted with new settings. Health check passed.",
            live[0]
        ),
        (n, _) => format!(
            "Settings saved. {n} running apps restarted and passed health checks. Stopped apps update at startup."
        ),
    })
}
pub fn execute(post: bool) -> Result {
    if post {
        // Every step runs, and the lock is always released. A step that fails keeps its own
        // record and is tried again after the next job.
        let mut failure = None;
        for step in [rollback_settings, super::link::finish_setup] {
            if let Err(e) = step() {
                eprintln!("Recovery: {e}");
                failure = Some(e);
            }
        }
        if Path::new(PENDING).try_exists()? {
            if let Err(e) = resume() {
                eprintln!("Recovery: {e}");
                failure = Some(e);
            }
            fs::remove_file(PENDING)?;
        }
        if Path::new(WORK).try_exists()? {
            let about = queued().map_or(("change", None), |job| subject(&job));
            write_result(
                "failed",
                "This change was interrupted. Check the app, then try again.",
                about,
            )?;
            fs::remove_file(WORK)?;
        }
        return failure.map_or(Ok(()), Err);
    }
    if fs::read_to_string(JOB_BOOT).ok() != Some(boot_id()?) {
        return Err("The Pi restarted before this job finished".into());
    }
    let job = queued()?;
    if !job.validate() {
        return Err("Invalid operation".into());
    }
    let (kind, mut id) = subject(&job);
    write_result("running", "Maintenance in progress", (kind, id))?;
    let created = match &job {
        Job::Install { name, .. } | Job::Clone { name, .. } => Some(name.clone()),
        _ => None,
    };
    let result = match job {
        Job::Environment { .. } | Job::Settings { .. } => apply_settings(&job),
        Job::Install {
            name,
            backup,
            autostart,
        } => install(None, name, backup, autostart),
        Job::Clone {
            id,
            name,
            backup,
            autostart,
        } => install(Some(id), name, backup, autostart),
        Job::Configure { id, .. } | Job::Archive { id, .. } => policy(id, job),
        Job::Update { id, image } => update(id, &image),
        Job::Restore { id, snapshot } => restore(id, Some(&snapshot)),
        Job::Undo { id } => restore(id, None),
        other => super::link::change(other),
    };
    if let (Ok(_), Some(name)) = (&result, created) {
        id = Manifest::load()?
            .apps
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.id);
    }
    match &result {
        Ok(text) => write_result("complete", text, (kind, id))?,
        Err(_) => write_result(
            "failed",
            "The change failed and was undone where possible. Check the maintenance journal before you retry.",
            (kind, id),
        )?,
    }
    fs::remove_file(WORK)?;
    result.map(|_| ())
}

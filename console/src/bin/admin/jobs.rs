use super::*;
use std::os::unix::fs::chown;
use trine_control::jobs::Job;
use trine_control::vault::Record;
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
fn restore(id: u8, snap: Option<&str>) -> Result<String> {
    let m = Manifest::load()?;
    let app = m.app(id).ok_or("Unknown VM")?;
    require_active(id)?;
    check_disk(id, app.disk_mib)?;
    if matches!(id, 3 | 4) && super::link::connected()? {
        return Err("Revoke the active route before restoring its endpoints".into());
    }
    fs::create_dir_all(UNDO)?;
    fs::set_permissions(UNDO, fs::Permissions::from_mode(0o700))?;
    let saved = format!("{UNDO}/{id}.ext4");
    let staged = format!("{UNDO}/{id}.next");
    let marker = format!("{STATE}/undo-{id}");
    let source = if let Some(snapshot) = snap {
        let available = run("/usr/bin/df", &["--output=avail", "-B1", UNDO])?
            .split_whitespace()
            .last()
            .ok_or("Missing space")?
            .parse::<u64>()?;
        if available < (u64::from(app.disk_mib) + u64::from(m.backups.reserve_mib)) * MIB {
            return Err("Insufficient space for restore".into());
        }
        if Path::new(&staged).try_exists()? {
            return Err("Previous restore needs inspection".into());
        }
        if let Err(e) = download(id, snapshot, &staged, app.disk_mib) {
            let _ = fs::remove_file(&staged);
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
    atomic(PENDING, id.to_string().as_bytes(), 0o600)?;
    stop(id)?;
    let d = disk(id);
    run("/usr/sbin/e2fsck", &["-fn", &d])?;
    if let Err(e) = exchange(source, &d) {
        if source == &staged {
            let _ = fs::remove_file(source);
        }
        return Err(e);
    }
    if let Err(e) = running(id) {
        ctl(&["stop", &unit(id)])?;
        exchange(source, &d)?;
        if source == &staged {
            fs::remove_file(source)?;
        }
        let _ = ctl(&["reset-failed", &unit(id)]);
        running(id)?;
        return Err(e);
    }
    if source == &staged {
        fs::rename(&staged, &saved)?
    }
    atomic(&marker, now().to_string().as_bytes(), 0o644)?;
    fs::remove_file(PENDING)?;
    Ok(format!(
        "VM {id} is healthy. Its previous disk is available for undo."
    ))
}
fn write_result(state: &str, message: &str) -> Result {
    atomic(
        RECORD,
        &serde_json::to_vec(&json!({"phase":state,"message":message,"at":now()}))?,
        0o644,
    )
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
        rollback_settings()?;
        super::link::finish_setup()?;
        if Path::new(PENDING).try_exists()? {
            let id = fs::read_to_string(PENDING)?.parse::<u8>()?;
            if Manifest::load()?.app(id).is_some() {
                running(id)?;
            }
            fs::remove_file(PENDING)?;
        }
        if Path::new(WORK).try_exists()? {
            write_result("failed", "Maintenance interrupted. Check the Pi journal.")?;
            fs::remove_file(WORK)?;
        }
        return Ok(());
    }
    let job: Job = serde_json::from_slice(&Record::Job.read(WORK)?)?;
    if !job.validate() {
        return Err("Invalid operation".into());
    }
    write_result("running", "Maintenance in progress")?;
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
    match &result {
        Ok(text) => write_result("complete", text)?,
        Err(_) => write_result(
            "failed",
            "Operation failed. Check the maintenance journal before retrying.",
        )?,
    }
    fs::remove_file(WORK)?;
    result.map(|_| ())
}

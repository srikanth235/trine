//! Admission for work on a shared filesystem. App writes can race the engine,
//! so count the unallocated part of every sparse disk as already spoken for.
use crate::{disks::failed, room};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{Mutex, MutexGuard},
};
use trine_core::{host::Result, manifest::Manifest};

pub const HOST_RESERVE_MIB: u64 = 512;
pub const IMAGE_LIMIT_MIB: u64 = 8 * 1024;
pub const IMAGE_CACHE_MIB: u64 = 16 * 1024;
pub(crate) const MIB: u64 = 1 << 20;

// At most eight services per app, plus the keeper's current and rotated log.
// Keep the allowance even for stopped apps, so a restart can still log.
pub const LOG_ALLOWANCE_MIB: u64 = 8 * crate::RUNTIME_LOG_MIB
    + trine_core::host::APP_LOG_FILES * trine_core::host::APP_LOG_FILE_BYTES / MIB;
#[allow(clippy::unnecessary_cast)]
pub(crate) fn check_inodes(path: &Path, entries: u64) -> Result {
    use std::ffi::CString;
    let path =
        CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "Invalid store path.")?;
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: path is a live C string and libc initializes the output on success.
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return Err(format!(
                "Cannot check available inodes: {}",
                io::Error::last_os_error()
            ));
        }
        info.assume_init()
    };
    if info.f_files != 0 && (info.f_favail as u64) < entries.saturating_mul(2) + 4096 {
        return Err("Too few filesystem inodes to unpack this image safely.".into());
    }
    Ok(())
}

// One engine owns the installation. Serialize allocating operations, including
// measuring their starting space, without holding a database or app state lock.
pub(crate) fn writer() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Budget {
    pub free_mib: u64,
    pub sparse_growth_mib: u64,
    pub log_allowance_mib: u64,
    pub available_mib: u64,
}

impl Budget {
    fn new(free_mib: u64, sparse_growth_mib: u64, apps: u64) -> Self {
        let log_allowance_mib = apps.saturating_mul(LOG_ALLOWANCE_MIB);
        let available_mib = free_mib
            .saturating_sub(HOST_RESERVE_MIB)
            .saturating_sub(sparse_growth_mib)
            .saturating_sub(log_allowance_mib);
        Self {
            free_mib,
            sparse_growth_mib,
            log_allowance_mib,
            available_mib,
        }
    }

    pub(crate) fn require(&self, mib: u64, purpose: &str) -> Result {
        if mib > self.available_mib {
            return Err(format!(
                "Not enough disk for {purpose}. Need {mib} MiB, {} MiB available after app growth, logs and the {HOST_RESERVE_MIB} MiB host reserve. Check readiness and free space before retrying.",
                self.available_mib
            ));
        }
        Ok(())
    }
}

fn file(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(m)),
        Ok(_) => Err("Expected a regular app disk.".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(path)(e)),
    }
}

fn allocated(m: &fs::Metadata) -> u64 {
    m.blocks().saturating_mul(512)
}

pub fn budget(state: &Path) -> Result<Budget> {
    budget_at(state, state)
}

// Runtime layers can be on a separate filesystem. Charge outstanding disk
// growth only once when data and runtime share a filesystem.
pub(crate) fn budget_at(state: &Path, path: &Path) -> Result<Budget> {
    let dev = path.metadata().map_err(failed(path))?.dev();
    let apps = state.join("apps");
    let mut count = 0u64;
    // The sparse image filesystem is another promise on the host disk.
    // Charge its unallocated blocks here, never against its own mount.
    let mut growth = file(&state.join("image-store.ext4"))?
        .filter(|m| m.dev() == dev)
        .map_or(0, |m| m.len().saturating_sub(allocated(&m)));
    match fs::read_dir(&apps) {
        Ok(dirs) => {
            for item in dirs {
                let item = item.map_err(failed(&apps))?;
                if !item.file_type().map_err(failed(&apps))?.is_dir() {
                    continue;
                }
                let mut provisioned = false;
                for name in ["disk", "volume.ext4"] {
                    if let Some(m) = file(&item.path().join(name))? {
                        provisioned = true;
                        if m.dev() == dev {
                            growth = growth.saturating_add(m.len().saturating_sub(allocated(&m)));
                        }
                    }
                }
                count += u64::from(provisioned);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(failed(&apps)(e)),
    }
    let usage = room(path).map_err(failed(path))?;
    Ok(Budget::new(
        usage.total_mib.saturating_sub(usage.used_mib),
        growth.div_ceil(MIB),
        count,
    ))
}

/// VM copies can use the whole logical disk, even if most blocks are holes
/// right now. Container archives only store kept files. Their size is an
/// estimate here and the archive writer enforces the remaining budget.
pub(crate) fn copy_mib(state: &Path, app: &str, used_mib: u64) -> Result<u64> {
    crate::named(app)?;
    let disk = file(&state.join("apps").join(app).join("disk"))?;
    Ok(disk.map_or(used_mib, |m| m.len().div_ceil(MIB)))
}

/// Once downloads are complete, leave enough room to save the current
/// installation and stage its replacement or put it back on failure.
pub fn before_switch(
    state: &Path,
    manifest: &Manifest,
    saving: Option<u64>,
    previous_mib: u64,
) -> Result {
    let copy = match saving {
        Some(used) => copy_mib(state, &manifest.name, used)?,
        None => 0,
    };
    let stage = u64::from(manifest.disk.mib).max(previous_mib);
    let logs = if previous_mib == 0 {
        LOG_ALLOWANCE_MIB
    } else {
        0
    };
    budget(state)?.require(
        copy.saturating_add(stage).saturating_add(logs),
        "the copy and staged app disk",
    )
}

pub(crate) fn admit(state: &Path, manifest: &Manifest, container: bool) -> Result {
    crate::named(&manifest.name)?;
    let base = state.join("apps").join(&manifest.name);
    let current = file(&base.join(if container { "volume.ext4" } else { "disk" }))?;
    let size = u64::from(manifest.disk.mib);
    let need = match current {
        Some(old) => size.saturating_sub(old.len() / MIB),
        None => size + LOG_ALLOWANCE_MIB,
    };
    // Existing apps must still restart when the host is under pressure.
    if need == 0 {
        return Ok(());
    }
    budget(state)?.require(need, &format!("{}'s disk and logs", manifest.name))
}

/// Keep an unexpectedly large archive from using the host reserve. In
/// particular a sparse file or several hard links can expand when archived.
pub(crate) struct Limited<W> {
    pub out: W,
    pub left: u64,
}
impl<W: io::Write> io::Write for Limited<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.left {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Copy would exceed the app archive budget or consume reserved host space.",
            ));
        }
        let n = self.out.write(data)?;
        self.left -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

pub(crate) fn archive_mib(size: u64) -> u64 {
    size.saturating_add(size / 4).saturating_add(1)
}

/// Public disk accounting uses sizes only. Paths, image references, log
/// content and repository credentials must never enter an agent report.
pub fn image_sizes(state: &Path) -> Result<std::collections::BTreeMap<String, u64>> {
    crate::images::inventory(&image_dir(state))
}
pub fn runtime_available(state: &Path, rt: crate::Runtime) -> Result<u64> {
    Ok(budget_at(state, &crate::images::runtime_root(rt)?)?.available_mib)
}
pub fn log_mib(state: &Path, app: &str) -> Result<u64> {
    crate::named(app)?;
    let log = state.join("logs").join(app);
    let mut bytes = 0;
    for path in [&log, &log.with_extension("old")] {
        if let Some(m) = file(path)? {
            bytes += m.len();
        }
    }
    Ok(bytes.div_ceil(MIB))
}
pub fn copies_mib(state: &Path, app: &str) -> Result<u64> {
    crate::named(app)?;
    let path = state.join("copies").join(app);
    let entries = match fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(failed(&path)(e)),
    };
    let mut bytes = 0u64;
    for entry in entries {
        if let Some(m) = file(&entry.map_err(failed(&path))?.path())? {
            bytes = bytes.saturating_add(allocated(&m));
        }
    }
    Ok(bytes.div_ceil(MIB))
}

pub(crate) fn image_dir(state: &Path) -> std::path::PathBuf {
    if cfg!(target_os = "linux") {
        state.join("image-store/images")
    } else {
        state.join("images")
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn verify_images(state: &Path) -> Result<u64> {
    let limit = crate::image_store::limit(state)?;
    crate::image_store::verify(state, limit)?;
    Ok(limit)
}

/// Report the filesystem ceiling separately from the expanded layer estimate.
pub fn image_quota(state: &Path) -> serde_json::Value {
    #[cfg(target_os = "linux")]
    {
        if let Ok(limit) = verify_images(state)
            && let Ok(usage) = room(&state.join("image-store"))
        {
            let remaining = usage.total_mib.saturating_sub(usage.used_mib);
            return serde_json::json!({
                "enforced":true, "backend":"ext4", "limit_mib":limit, "usable_mib":usage.total_mib,
                "used_mib":usage.used_mib, "free_mib":remaining, "growth_step_mib":128,
                "ready":remaining > HOST_RESERVE_MIB, "scope":"VM images or private runtime, layers and staging"
            });
        }
    }
    let _ = state;
    serde_json::json!({"enforced":false,"backend":"admission","ready":!cfg!(target_os="linux")})
}

#[cfg(target_os = "linux")]
fn validate_growth(state: &Path, expected: u64, next: u64) -> Result {
    if !(1024..=1048576).contains(&next) || !next.is_multiple_of(128) || next <= expected {
        return Err(
            "Only image store growth in 128 MiB steps up to 1048576 MiB is supported.".into(),
        );
    }
    if verify_images(state)? != expected {
        return Err("The image limit changed. Read readiness and preview again.".into());
    }
    budget(state)?.require(next - expected, "image store growth")
}

/// The engine only creates a request containing two numbers. The supervisor
/// (or a separate oneshot on packaged hosts) owns mount and resize privileges.
#[cfg(target_os = "linux")]
pub fn apply_pending(state: &Path) -> Result {
    use crate::image_store;
    let request = state.join("image-request-mib");
    let m = file(&request)?.ok_or("No image growth request.")?;
    if m.uid() != 0 || m.mode() & 0o077 != 0 || m.len() > 64 {
        return Err("Invalid image growth request.".into());
    }
    let (expected, next): (u64, u64) =
        serde_json::from_slice(&fs::read(&request).map_err(failed(&request))?)
            .map_err(|_| "Invalid image growth request.")?;
    let result = (|| {
        if verify_images(state).ok() == Some(next) {
            return Ok(());
        }
        validate_growth(state, expected, next)?;
        image_store::set_limit(state, next)?;
        image_store::prepare(state, next)?;
        image_store::verify(state, next)
    })();
    fs::remove_file(&request).map_err(failed(&request))?;
    result
}

#[cfg(target_os = "linux")]
pub fn grow_images(state: &Path, expected: u64, next: u64) -> Result {
    use std::{
        io::Write,
        time::{Duration, Instant},
    };
    let _permit = writer();
    validate_growth(state, expected, next)?;
    let request = state.join("image-request-mib");
    let mut part = tempfile::NamedTempFile::new_in(state).map_err(failed(state))?;
    write!(part, "[{expected},{next}]").map_err(failed(state))?;
    part.as_file().sync_all().map_err(failed(state))?;
    part.persist_noclobber(&request)
        .map_err(|_| "Another image growth request is pending.")?;
    if trine_core::paths::systemd() {
        crate::run::run("systemctl", &["start", "trine-image-growth.service"])?;
    }
    let end = Instant::now() + Duration::from_secs(90);
    while request.try_exists().map_err(failed(&request))? {
        if Instant::now() > end {
            return Err("Resize not confirmed. Inspect readiness before retrying.".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if verify_images(state)? != next {
        return Err("The image store did not grow. Check the supervisor and host capacity.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn one_app_cannot_spend_space_promised_to_others() {
        let b = Budget::new(1536, 768, 2);
        assert_eq!(b.available_mib, 176);
        b.require(176, "update").unwrap();
        assert!(b.require(177, "update").unwrap_err().contains("reserve"));
        assert_eq!(Budget::new(1, u64::MAX, 2).available_mib, 0);
    }
    #[test]
    fn a_sparse_disk_counts_even_while_the_app_is_stopped() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let app = state.join("apps/first");
        fs::create_dir_all(&app).unwrap();
        let path = app.join("volume.ext4");
        fs::File::create(&path).unwrap().set_len(768 * MIB).unwrap();
        let b = budget(state).unwrap();
        assert_eq!(b.sparse_growth_mib, 768);
        assert_eq!(b.log_allowance_mib, LOG_ALLOWANCE_MIB);
        fs::remove_file(path).unwrap();
        assert_eq!(budget(state).unwrap().sparse_growth_mib, 0);
    }
    #[test]
    fn reserved_image_growth_is_charged_to_the_host() {
        let root = tempfile::tempdir().unwrap();
        fs::File::create(root.path().join("image-store.ext4"))
            .unwrap()
            .set_len(2048 * MIB)
            .unwrap();
        assert_eq!(budget(root.path()).unwrap().sparse_growth_mib, 2048);
        assert_eq!(image_quota(root.path())["enforced"], false);
    }
    #[test]
    fn a_vm_copy_needs_its_whole_disk_before_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("apps/one");
        fs::create_dir_all(&app).unwrap();
        assert_eq!(copy_mib(dir.path(), "one", 20).unwrap(), 20);
        fs::File::create(app.join("disk"))
            .unwrap()
            .set_len(512 * MIB)
            .unwrap();
        assert_eq!(copy_mib(dir.path(), "one", 20).unwrap(), 512);
        assert_eq!(copy_mib(dir.path(), "one", 0).unwrap(), 512);
    }
    #[test]
    fn archives_cannot_cross_their_allocated_limit() {
        let mut file = Limited {
            out: Vec::new(),
            left: 3,
        };
        file.write_all(b"abc").unwrap();
        assert_eq!(
            file.write_all(b"d").unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        assert_eq!(file.out, b"abc");
    }
}

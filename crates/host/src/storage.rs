//! Admission for work on a shared filesystem. App writes can race the engine,
//! so count the unallocated part of every sparse disk as already spoken for.
use crate::{disks::failed, room, sizes::Space};
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use trine_core::{api::Usage, host::Result, manifest::Manifest, paths::Paths};

pub const HOST_RESERVE_MIB: u64 = 512;
pub const IMAGE_LIMIT_MIB: u64 = 8 * 1024;
pub const IMAGE_CACHE_MIB: u64 = 16 * 1024;
pub(crate) const MIB: u64 = 1 << 20;
// A report returns an unknown size instead of traversing an arbitrarily
// large directory or presenting a partial total as complete.
pub(crate) const REPORT_ENTRIES: usize = 16_384;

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

/// An image download takes minutes, so it doesn't hold `writer`: other apps go on starting and being
/// copied. What it may still fill is set aside instead, and everyone counts that as gone.
/// Downloads take turns.
pub(crate) struct Download<'a> {
    state: &'a Path,
    _turn: MutexGuard<'static, ()>,
}
struct Aside {
    state: PathBuf,
    dev: u64,
    mib: u64,
}
fn aside() -> MutexGuard<'static, Option<Aside>> {
    static ASIDE: Mutex<Option<Aside>> = Mutex::new(None);
    ASIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
pub(crate) fn download(state: &Path) -> Download<'_> {
    static TURN: Mutex<()> = Mutex::new(());
    Download {
        state,
        _turn: TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
    }
}
impl Download<'_> {
    /// In place of what it set aside before.
    pub(crate) fn set_aside(&self, path: &Path, mib: u64, purpose: &str) -> Result {
        let _permit = writer();
        *aside() = None;
        budget_at(self.state, path)?.require(mib, purpose)?;
        *aside() = Some(Aside {
            state: self.state.into(),
            dev: path.metadata().map_err(failed(path))?.dev(),
            mib,
        });
        Ok(())
    }
}
impl Drop for Download<'_> {
    fn drop(&mut self) {
        *aside() = None;
    }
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

fn folders(inside: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(inside) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        entries => entries.map_err(failed(inside))?,
    };
    let mut out = vec![];
    for entry in entries {
        let entry = entry.map_err(failed(inside))?;
        if entry.file_type().map_err(failed(inside))?.is_dir() {
            out.push(entry.path());
        }
    }
    Ok(out)
}

pub(crate) fn allocated(m: &fs::Metadata) -> u64 {
    m.blocks().saturating_mul(512)
}

pub fn budget(state: &Path) -> Result<Budget> {
    budget_at(state, state)
}

// Readiness needs both the host and runtime budget. Gather the outstanding
// charges once per report, keeping sparse promises on their backing device.
// Every admission still starts with fresh measurements under its writer lock.
#[derive(Default)]
struct Charges {
    growth: BTreeMap<u64, u64>,
    apps: u64,
}
impl Charges {
    fn add(&mut self, m: &fs::Metadata) {
        let bytes = self.growth.entry(m.dev()).or_default();
        *bytes = bytes.saturating_add(m.len().saturating_sub(allocated(m)));
    }

    fn read(state: &Path) -> Result<Self> {
        let mut charges = Self::default();
        // The sparse image filesystem is another promise on the host disk.
        if let Some(m) = file(&state.join("image-store.ext4"))? {
            charges.add(&m);
        }
        if let Some(download) = aside().as_ref().filter(|a| a.state == state) {
            let bytes = charges.growth.entry(download.dev).or_default();
            *bytes = bytes.saturating_add(download.mib.saturating_mul(MIB));
        }
        for path in folders(&state.join("apps"))? {
            let mut provisioned = false;
            for name in ["disk", "volume.ext4"] {
                if let Some(m) = file(&path.join(name))? {
                    provisioned = true;
                    charges.add(&m);
                }
            }
            charges.apps += u64::from(provisioned);
        }
        for path in folders(&state.join("folders"))? {
            if let Some(m) = file(&path.join("volume.ext4"))? {
                charges.add(&m);
            }
        }
        Ok(charges)
    }

    fn on(&self, dev: u64, usage: Usage) -> Budget {
        Budget::new(
            usage.total_mib.saturating_sub(usage.used_mib),
            self.growth.get(&dev).copied().unwrap_or(0).div_ceil(MIB),
            self.apps,
        )
    }
    fn at(&self, path: &Path) -> Result<Budget> {
        let dev = path.metadata().map_err(failed(path))?.dev();
        Ok(self.on(dev, room(path).map_err(failed(path))?))
    }
}

pub(crate) fn budget_at(state: &Path, path: &Path) -> Result<Budget> {
    Charges::read(state)?.at(path)
}

/// The disk of an app, in either of its two forms.
fn disk(state: &Path, app: &str) -> Result<Option<fs::Metadata>> {
    crate::named(app)?;
    let base = state.join("apps").join(app);
    Ok(match file(&base.join("disk"))? {
        Some(vm) => Some(vm),
        None => file(&base.join("volume.ext4"))?,
    })
}
/// What a file takes by now. One that is copied keeps its holes.
pub(crate) fn filled_mib(path: &Path) -> Result<u64> {
    Ok(file(path)?.map_or(0, |m| allocated(&m).div_ceil(MIB)))
}
/// What a copy of its data takes. In containers that is an archive of the files, so it is what the
/// app has `used`. The archive writer keeps to the remaining budget, as this is an estimate.
pub(crate) fn copy_mib(state: &Path, app: &str, used: Option<u64>) -> Result<u64> {
    crate::named(app)?;
    let base = state.join("apps").join(app);
    match (file(&base.join("disk"))?, used) {
        (None, Some(used)) => Ok(used),
        (None, None) => filled_mib(&base.join("volume.ext4")),
        (Some(vm), _) => Ok(allocated(&vm).div_ceil(MIB)),
    }
}
/// What a disk of that size with the data of a copy takes, before it replaces the present one.
fn staged_mib(copy: &Path, size: u64) -> Result<u64> {
    // For a container the disk is made new, and an empty one has a journal.
    Ok(filled_mib(copy)?.saturating_add((size / 32 + 16).min(1040)))
}
/// What starting this app promises beyond what is promised already. The part of its own disk that an
/// app hasn't used counts as gone for everyone, also for its own next version.
fn growth_mib(state: &Path, manifest: &Manifest) -> Result<u64> {
    let size = u64::from(manifest.disk.mib);
    let own = match disk(state, &manifest.name)? {
        Some(old) => size.saturating_sub(old.len() / MIB),
        None => size + LOG_ALLOWANCE_MIB,
    };
    Ok(own.saturating_add(crate::folders::growth_mib(state, manifest)?))
}

/// Once downloads are complete, leave room to save the present data and to put that back, or the
/// `older` copy in its place. For a moment both disks are there then.
pub fn before_switch(
    state: &Path,
    manifest: &Manifest,
    saves: bool,
    used: Option<u64>,
    older: Option<&str>,
) -> Result {
    let app = &manifest.name;
    let (mut copy, mut stage) = (0, 0);
    if saves {
        copy = copy_mib(state, app, used)?;
        stage = disk(state, app)?.map_or(0, |m| allocated(&m).div_ceil(MIB));
    }
    if let Some(id) = older {
        let from = state.join("copies").join(app).join(id);
        stage = stage.max(staged_mib(&from, manifest.disk.mib.into())?);
    }
    budget(state)?.require(
        copy.saturating_add(stage)
            .saturating_add(growth_mib(state, manifest)?),
        "the copy and staged app disk",
    )
}
/// The same for putting the copy `from` in place alone.
pub(crate) fn before_restore(state: &Path, manifest: &Manifest, from: &Path) -> Result {
    let size = u64::from(manifest.disk.mib);
    let has = disk(state, &manifest.name)?.map_or(0, |m| m.len() / MIB);
    let need = staged_mib(from, size)?.max(size.saturating_sub(has));
    budget(state)?.require(need, "a staged restore")
}

pub(crate) fn admit(state: &Path, manifest: &Manifest) -> Result {
    let need = growth_mib(state, manifest)?;
    // Existing apps must still restart when the host is under pressure.
    if need == 0 {
        return Ok(());
    }
    let left = budget(state)?.available_mib;
    if need > left {
        return Err(too_much(manifest, need, left));
    }
    Ok(())
}
fn too_much(manifest: &Manifest, need: u64, left: u64) -> String {
    // Neither can shrink, so a small one to begin with is never wrong.
    let smaller = if manifest.folders.is_empty() {
        "Give it a smaller `disk`, which can grow later."
    } else {
        "Give it a smaller `disk` or a smaller `size` for its folders, which can grow later, or take the files from a drive."
    };
    format!(
        "Not enough disk: `{}` may take up {need} MiB more. After what other apps may still take and a reserve, {left} MiB are left. {smaller}",
        manifest.name
    )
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
    crate::images::reported_sizes(&image_dir(state))
}
pub fn runtime_available(state: &Path, rt: crate::Runtime) -> Result<u64> {
    Ok(budget_at(state, &crate::images::runtime_root(rt)?)?.available_mib)
}
pub fn log_mib(state: &Path, app: &str) -> Result<u64> {
    crate::named(app)?;
    let log = state.join("logs").join(app);
    let mut bytes = 0u64;
    for path in [&log, &log.with_extension("old")] {
        if let Some(m) = file(path)? {
            bytes = bytes.saturating_add(m.len());
        }
    }
    Ok(bytes.div_ceil(MIB))
}
pub fn copies_mib(state: &Path, app: &str) -> Result<u64> {
    crate::named(app)?;
    let path = state.join("copies").join(app);
    match path.symlink_metadata() {
        Ok(m) if !m.is_dir() => return Err("Expected a local copies directory.".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(failed(&path)(e)),
        _ => (),
    }
    let entries = match fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(failed(&path)(e)),
    };
    let mut bytes = 0u64;
    for (index, entry) in entries.enumerate() {
        if index >= REPORT_ENTRIES {
            return Err("Too many local copies for one readiness report.".into());
        }
        match entry.map_err(failed(&path))?.metadata() {
            Ok(m) if m.is_file() => bytes = bytes.saturating_add(allocated(&m)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(failed(&path)(e)),
            _ => return Err("Expected a regular local copy.".into()),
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

/// What new images of these apps have. `None` when it can't be measured.
pub(crate) fn for_images(state: &Path, apps: &[&Manifest], containers: bool) -> Option<Space> {
    let dir = image_dir(state);
    let inventory = crate::images::inventory(&dir).ok()?;
    #[cfg(target_os = "linux")]
    let (limit, most) = {
        let limit = verify_images(state).ok()?;
        // The disks of the apps come out of the same space as a larger limit.
        let apps = apps.iter().filter_map(|app| growth_mib(state, app).ok());
        let free = budget(state).ok()?.available_mib;
        (limit, limit + free.saturating_sub(apps.sum()))
    };
    #[cfg(not(target_os = "linux"))]
    let (limit, most) = {
        let _ = apps;
        (IMAGE_CACHE_MIB, IMAGE_CACHE_MIB)
    };
    Some(Space {
        left: budget_at(state, &dir).ok()?.available_mib,
        limit,
        taken: inventory.values().sum(),
        most,
        containers,
    })
}

#[derive(Clone, Debug)]
pub struct Readiness {
    pub budget: Option<Budget>,
    pub runtime_available_mib: Option<u64>,
    pub image_quota: serde_json::Value,
}

/// A single report shares measurements. No result survives the request.
pub fn readiness(paths: &Paths, runtime: Option<crate::Runtime>) -> Readiness {
    let charges = Charges::read(&paths.state).ok();
    let budget = charges.as_ref().and_then(|c| c.at(&paths.state).ok());
    let (image_quota, usage) = image_space(&paths.state);
    let runtime_available_mib = (|| {
        let (charges, runtime, usage) = (charges.as_ref()?, runtime?, usage?);
        #[cfg(target_os = "linux")]
        let root = crate::image_runtime::readiness_root(paths, runtime).ok()?;
        #[cfg(not(target_os = "linux"))]
        let root = crate::images::readiness_root(runtime).ok()?;
        let device = graph_device(&paths.state, runtime, &root)?;
        Some(charges.on(device, usage).available_mib)
    })();
    Readiness {
        budget,
        runtime_available_mib,
        image_quota,
    }
}

fn graph_device(state: &Path, runtime: crate::Runtime, root: &Path) -> Option<u64> {
    let store = state.join("image-store");
    if root != store.join(runtime.program()) {
        return None;
    }
    let graph = root.symlink_metadata().ok()?;
    if !graph.is_dir() || graph.dev() != store.symlink_metadata().ok()?.dev() {
        return None;
    }
    Some(graph.dev())
}

/// Report the filesystem ceiling separately from the expanded layer estimate.
pub fn image_quota(state: &Path) -> serde_json::Value {
    image_space(state).0
}

fn image_space(state: &Path) -> (serde_json::Value, Option<Usage>) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(limit) = verify_images(state)
            && let Ok(usage) = room(&state.join("image-store"))
        {
            let remaining = usage.total_mib.saturating_sub(usage.used_mib);
            return (
                serde_json::json!({
                    "enforced":true, "backend":"ext4", "limit_mib":limit, "usable_mib":usage.total_mib,
                    "used_mib":usage.used_mib, "free_mib":remaining, "growth_step_mib":128,
                    "ready":remaining > HOST_RESERVE_MIB, "scope":"VM images or private runtime, layers and staging"
                }),
                Some(usage),
            );
        }
    }
    let _ = state;
    (
        serde_json::json!({"enforced":false,"backend":"admission","ready":!cfg!(target_os="linux")}),
        None,
    )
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
    grow_pending(state, |next| {
        image_store::set_limit(state, next)?;
        image_store::prepare(state, next)
    })
}
#[cfg(target_os = "linux")]
pub(crate) fn grow_pending(state: &Path, grow: impl FnOnce(u64) -> Result) -> Result {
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
        grow(next)?;
        image_store::verify(state, next)
    })();
    fs::remove_file(&request).map_err(failed(&request))?;
    result
}

/// Where a mounted store can't grow, its runtime ends for a moment, which the apps in it would not survive.
#[cfg(target_os = "linux")]
pub fn may_grow_images(paths: &Paths) -> Result {
    if !trine_core::paths::systemd()
        && !crate::quota::grows_mounted()?
        && !crate::image_runtime::is_unused(paths)?
    {
        return Err("Here the space for app images can only grow while no app runs, as Trine is in a container that may not enlarge a disk in use. Stop the apps, raise the limit and start them again.".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn grow_images(paths: &Paths, expected: u64, next: u64) -> Result {
    use std::{
        io::Write,
        time::{Duration, Instant},
    };
    let state = &paths.state;
    let _permit = writer();
    may_grow_images(paths)?;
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
    fn a_readiness_snapshot_charges_each_device_and_counts_logs_on_both() {
        let charges = Charges {
            growth: BTreeMap::from([(11, 12 * MIB + 1), (21, 3 * MIB)]),
            apps: 2,
        };
        let usage = Usage {
            total_mib: 4096,
            used_mib: 1024,
        };
        let host = charges.on(11, usage);
        let runtime = charges.on(21, usage);
        assert_eq!(host.sparse_growth_mib, 13);
        assert_eq!(runtime.sparse_growth_mib, 3);
        assert_eq!(charges.on(31, usage).sparse_growth_mib, 0);
        assert_eq!(host.log_allowance_mib, 2 * LOG_ALLOWANCE_MIB);
        assert_eq!(runtime.log_allowance_mib, host.log_allowance_mib);
        assert_eq!(runtime.available_mib, host.available_mib + 10);
    }
    #[test]
    fn readiness_and_admission_refresh_growth_and_fail_closed_on_unknown_files() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::inside(root.path());
        let dir = paths.state.join("apps/one");
        fs::create_dir_all(&dir).unwrap();
        let disk = fs::File::create(dir.join("volume.ext4")).unwrap();
        let measure = || readiness(&paths, Some(crate::Runtime::Docker));
        disk.set_len(48 * MIB).unwrap();
        let first = measure();
        assert_eq!(first.budget.unwrap().sparse_growth_mib, 48);
        assert_eq!(first.runtime_available_mib, None);
        disk.set_len(96 * MIB).unwrap();
        assert_eq!(budget(&paths.state).unwrap().sparse_growth_mib, 96);
        assert_eq!(measure().budget.unwrap().sparse_growth_mib, 96);
        std::os::unix::fs::symlink(dir.join("volume.ext4"), dir.join("disk")).unwrap();
        assert!(measure().budget.is_none());
        assert!(budget(&paths.state).is_err());
    }
    #[test]
    fn a_download_sets_room_aside_without_keeping_others_waiting() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let promised = || budget(state).unwrap().sparse_growth_mib;
        let running = download(state);
        running.set_aside(state, 70, "layers").unwrap();
        drop(writer());
        assert_eq!(promised(), 70);
        // The next step's need takes the place of the last one's.
        running.set_aside(state, 40, "layers").unwrap();
        assert_eq!(promised(), 40);
        assert!(running.set_aside(state, u64::MAX, "layers").is_err());
        assert_eq!(promised(), 0);
        running.set_aside(state, 40, "layers").unwrap();
        drop(running);
        assert_eq!(promised(), 0);
    }
    #[test]
    fn runtime_space_requires_the_reported_root_on_the_private_device() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let docker = state.join("image-store/docker");
        fs::create_dir_all(&docker).unwrap();
        let graph = |path: &Path| graph_device(state, crate::Runtime::Docker, path);
        assert_eq!(graph(&docker), Some(docker.metadata().unwrap().dev()));
        assert!(graph(state).is_none());
        fs::remove_dir(&docker).unwrap();
        std::os::unix::fs::symlink(state, &docker).unwrap();
        assert!(graph(&docker).is_none());
    }
    #[test]
    fn log_and_copy_measurements_use_current_metadata_and_reject_links() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        assert_eq!(copies_mib(state, "notes").unwrap(), 0);
        let copies = state.join("copies/notes");
        fs::create_dir_all(&copies).unwrap();
        let file = copies.join("1");
        let copy = fs::File::create(&file).unwrap();
        copy.set_len(64 * MIB).unwrap();
        assert_eq!(
            copies_mib(state, "notes").unwrap(),
            allocated(&copy.metadata().unwrap()).div_ceil(MIB)
        );
        std::os::unix::fs::symlink(&file, copies.join("2")).unwrap();
        assert!(copies_mib(state, "notes").is_err());
        let logs = state.join("logs");
        fs::create_dir(&logs).unwrap();
        fs::File::create(logs.join("notes"))
            .unwrap()
            .set_len(MIB)
            .unwrap();
        fs::write(logs.join("notes.old"), "x").unwrap();
        assert_eq!(log_mib(state, "notes").unwrap(), 2);
        fs::remove_file(logs.join("notes.old")).unwrap();
        assert_eq!(log_mib(state, "notes").unwrap(), 1);
    }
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
    fn a_shared_folder_is_promised_once_however_many_apps_have_it() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let app = |size: &str| {
            let text = format!(
                "name = \"player\"\ntitle = \"Player\"\nabout = \"Plays.\"\nmemory = \"64M\"\ndisk = \"64M\"\n[folders]\nmusic = {{ size = \"{size}\" }}\n[services.app]\nimage = \"docker.io/library/player:1\"\nfolders = {{ \"/music\" = \"music\" }}\n"
            );
            Manifest::parse(&text).unwrap()
        };
        let growth = |size| crate::folders::growth_mib(state, &app(size)).unwrap();
        assert_eq!(growth("1G"), 1024);
        let folder = state.join("folders/music");
        fs::create_dir_all(&folder).unwrap();
        // What marks a disk as one of ours needs root, so this stands in for what counts it.
        fs::File::create(folder.join("volume.ext4"))
            .unwrap()
            .set_len(1024 * MIB)
            .unwrap();
        let budget = budget(state).unwrap();
        assert_eq!(budget.sparse_growth_mib, 1024);
        assert_eq!(budget.log_allowance_mib, 0);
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
    fn a_change_needs_room_for_what_an_app_has_and_not_for_all_it_may_have() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let app = |size: &str| {
            let text = format!(
                "name = \"files\"\ntitle = \"Files\"\nabout = \"Keeps.\"\nmemory = \"64M\"\ndisk = \"{size}\"\n[services.app]\nimage = \"docker.io/library/files:1\"\n"
            );
            Manifest::parse(&text).unwrap()
        };
        let free = budget(state).unwrap().available_mib;
        // Nearly all that is free is promised to this app, which has used 4 MiB of it.
        let size = free - LOG_ALLOWANCE_MIB - 256;
        let all = app(&format!("{size}M"));
        admit(state, &all).unwrap();
        for (name, used) in [("volume.ext4", Some(3)), ("disk", None)] {
            let base = state.join("apps/files");
            fs::create_dir_all(&base).unwrap();
            let mut disk = fs::File::create(base.join(name)).unwrap();
            disk.write_all(&vec![1; 4 * MIB as usize]).unwrap();
            disk.set_len(size * MIB).unwrap();
            disk.sync_all().unwrap();
            let copy = copy_mib(state, "files", used).unwrap();
            assert!((3..=5).contains(&copy), "{copy}");
            before_switch(state, &all, true, used, None).unwrap();
            // More than there is, or an older copy that is too big, is refused before the app stops.
            let more = app(&format!("{}M", size + 300));
            let why = before_switch(state, &more, true, used, None).unwrap_err();
            assert!(why.contains("Not enough disk"), "{why}");
            fs::remove_dir_all(&base).unwrap();
        }
    }
    #[test]
    fn an_app_that_asks_for_too_much_is_told_what_to_lower() {
        let refused = |folders: &str, has: &str| {
            let text = format!(
                "name = \"films\"\ntitle = \"Films\"\nabout = \"Plays.\"\nmemory = \"64M\"\ndisk = \"1G\"\n{folders}[services.app]\nimage = \"docker.io/library/films:1\"\n{has}"
            );
            too_much(&Manifest::parse(&text).unwrap(), 90, 20)
        };
        let why = refused("", "");
        assert!(why.ends_with("Give it a smaller `disk`, which can grow later."));
        assert!(why.contains("90 MiB more") && why.contains("20 MiB are left"));
        let folders = "[folders]\nall = { size = \"20G\" }\n";
        let why = refused(folders, "folders = { \"/films\" = \"all\" }\n");
        assert!(why.contains("a smaller `size` for its folders"), "{why}");
    }
    #[test]
    fn an_older_copy_needs_room_beside_the_present_data() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let copies = state.join("copies/files");
        fs::create_dir_all(&copies).unwrap();
        let mut copy = fs::File::create(copies.join("c1")).unwrap();
        copy.write_all(&vec![1; 4 * MIB as usize]).unwrap();
        copy.sync_all().unwrap();
        let need = staged_mib(&copies.join("c1"), 64).unwrap();
        assert!((22..=24).contains(&need), "{need}");
        assert!(staged_mib(&copies.join("c2"), 1 << 20).unwrap() <= 1040);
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

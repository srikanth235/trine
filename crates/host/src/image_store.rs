//! Only the private, locally formatted image store can be mounted. The
//! packaged engine has no mount privileges and rechecks it before writing.
mod disk;
mod mount;

use crate::{
    disks::failed,
    storage::{self, IMAGE_CACHE_MIB, MIB},
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use trine_core::host::Result;

const LIMIT: &str = "image-limit-mib";
const TARGET: &str = "image-store";
const DISK: &str = "image-store.ext4";
const STAGE: &str = "image-store.ext4.new";
const MIN: u64 = 1024;
const MAX: u64 = 1024 * 1024;
// Whole ext4 block groups. A tiny partial last group may otherwise be lost
// at format time, yielding a filesystem smaller than the configured disk.
const STEP: u64 = 128;
const INVALID: &str =
    "Set image-limit-mib to a whole number of MiB between 1024 and 1048576, in steps of 128.";

fn checked(mib: u64) -> Result<u64> {
    if !(MIN..=MAX).contains(&mib) || !mib.is_multiple_of(STEP) {
        return Err(INVALID.into());
    }
    Ok(mib)
}

fn text(path: &Path) -> Result<&str> {
    path.to_str()
        .filter(|s| !s.contains(['\n', '\r']))
        .ok_or_else(|| "Image storage needs a single-line UTF-8 path.".into())
}

fn directory(path: &Path, parent: bool) -> Result<fs::Metadata> {
    let m = path.symlink_metadata().map_err(failed(path))?;
    if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 && !(parent && m.mode() & 0o1000 != 0) {
        return Err(format!(
            "Expected a root-owned directory without other writers at {}.",
            path.display()
        ));
    }
    Ok(m)
}

fn state_dir(state: &Path) -> Result {
    text(state)?;
    if !state.is_absolute()
        || state.parent().is_none()
        || state.canonicalize().map_err(failed(state))? != state
    {
        return Err("Use an absolute, local Trine state path without links.".into());
    }
    for path in state.ancestors() {
        directory(path, path != state)?;
    }
    Ok(())
}

fn private(file: &fs::Metadata, path: &Path) -> Result {
    if !file.is_file() || file.uid() != 0 || file.nlink() != 1 || file.mode() & 0o7177 != 0 {
        return Err(format!(
            "Expected a private, root-owned file at {} without links.",
            path.display()
        ));
    }
    Ok(())
}

fn open(path: &Path, write: bool) -> Result<Option<File>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(path)(e)),
        Ok(m) => private(&m, path)?,
    }
    let file = File::options()
        .read(true)
        .write(write)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(failed(path))?;
    private(&file.metadata().map_err(failed(path))?, path)?;
    Ok(Some(file))
}

fn configured(state: &Path) -> Result<Option<u64>> {
    let path = state.join(LIMIT);
    let Some(file) = open(&path, false)? else {
        return Ok(None);
    };
    let mut raw = String::new();
    file.take(33)
        .read_to_string(&mut raw)
        .map_err(failed(&path))?;
    parse(&raw).map(Some)
}
fn parse(raw: &str) -> Result<u64> {
    if raw.len() > 32 || !raw.trim().bytes().all(|b| b.is_ascii_digit()) {
        return Err(INVALID.into());
    }
    checked(raw.trim().parse().map_err(|_| INVALID)?)
}

fn initial(available: u64) -> u64 {
    if available <= IMAGE_CACHE_MIB {
        (available / 4 / STEP * STEP).max(MIN)
    } else {
        IMAGE_CACHE_MIB
    }
}

/// The override is a private root-owned file. Choose the small-host default
/// only for the first installation, never from a running server's free space.
pub fn limit(state: &Path) -> Result<u64> {
    state_dir(state)?;
    if let Some(mib) = configured(state)? {
        return Ok(mib);
    }
    if let Some(file) = open(&state.join(DISK), false)? {
        // Never infer an approved increase from an altered file length.
        return disk::marked(&file);
    }
    Ok(initial(storage::budget(state)?.available_mib))
}

// Serialize preparation, growth, and release without locking up normal reads.
struct Store<'a> {
    state: &'a Path,
    dir: File,
    target: PathBuf,
    image: PathBuf,
}
impl Drop for Store<'_> {
    fn drop(&mut self) {
        let _ = self.dir.unlock();
    }
}
impl<'a> Store<'a> {
    fn lock(state: &'a Path) -> Result<Self> {
        // SAFETY: geteuid takes no arguments.
        if unsafe { libc::geteuid() } != 0 {
            return Err("Only the root host service can prepare image storage.".into());
        }
        state_dir(state)?;
        let dir = File::open(state).map_err(failed(state))?;
        dir.try_lock()
            .map_err(|e| format!("Image storage is busy. {e}"))?;
        Ok(Self {
            state,
            dir,
            target: state.join(TARGET),
            image: state.join(DISK),
        })
    }
    fn sync(&self) -> Result {
        self.dir.sync_all().map_err(failed(self.state))
    }
    fn write_limit(&self, mib: u64) -> Result {
        let path = self.state.join(LIMIT);
        let mut tmp = tempfile::NamedTempFile::new_in(self.state).map_err(failed(&path))?;
        writeln!(tmp, "{mib}")
            .and_then(|()| tmp.as_file().sync_all())
            .map_err(failed(&path))?;
        tmp.persist(&path).map_err(|e| failed(&path)(e.error))?;
        self.sync()
    }
}

/// Persist the requested capacity before growing the disk, so a restart can
/// safely resume even after set_len has already changed its apparent size.
pub fn set_limit(state: &Path, mib: u64) -> Result {
    checked(mib)?;
    let store = Store::lock(state)?;
    mount::lookup(state)?;
    if let Some(file) = open(&store.image, false)? {
        let previous = disk::size(&file)?;
        if previous > mib || disk::marked(&file)? > mib {
            return Err(disk::NO_SHRINK.into());
        }
        storage::budget(state)?.require(mib - previous, "image store growth")?;
    }
    if configured(state)? != Some(mib) {
        store.write_limit(mib)?;
    }
    Ok(())
}

/// Check live geometry, mount flags and backing identity without opening a
/// block device or requiring access to mount, losetup, or other host tools.
pub fn verify(state: &Path, limit_mib: u64) -> Result {
    checked(limit_mib)?;
    state_dir(state)?;
    let live = mount::mounts(state, true)?
        .ok_or("The image store is not mounted. Run Trine's image preparation service first.")?;
    let image = state.join(DISK);
    let file = open(&image, false)?.ok_or("Missing image store backing file.")?;
    let n = disk::size(&file)?;
    let committed = disk::marked(&file)?;
    if n != limit_mib
        || committed != n
        || disk::formatted(&image)? != n
        || live.inspect(state)? != n
    {
        return Err("The space for app images has not finished growing. Restart Trine to finish it, then try again.".into());
    }
    Ok(())
}

/// Privileged boot helper. Never create a store over existing data or adopt
/// a foreign filesystem. Only growth of a previously marked disk is allowed.
pub fn prepare(state: &Path, limit_mib: u64) -> Result {
    checked(limit_mib)?;
    let store = Store::lock(state)?;
    let live = mount::lookup(state)?;
    let override_mib = configured(state)?;
    if override_mib.is_some_and(|n| n != limit_mib) {
        return Err(
            "The configured image limit changed. Read it again before preparing the store.".into(),
        );
    }
    if live.is_none() {
        match fs::DirBuilder::new().mode(0o700).create(&store.target) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(failed(&store.target)(e)),
        }
        directory(&store.target, false)?;
        if fs::read_dir(&store.target)
            .map_err(failed(&store.target))?
            .next()
            .is_some()
        {
            return Err(
                "The image mount point is not empty. Refusing to hide unbounded data.".into(),
            );
        }
    }
    let file = match open(&store.image, true)? {
        Some(file) => file,
        None if live.is_some() => {
            return Err("A foreign mount occupies the Trine image store.".into());
        }
        None => {
            disk::create(&store, limit_mib)?;
            open(&store.image, true)?.ok_or("Image store creation did not finish.")?
        }
    };
    if let Some(ref mounted) = live {
        mounted.check_loop(&store.image)?;
    }
    if override_mib.is_none() && limit_mib != IMAGE_CACHE_MIB {
        if disk::marked(&file)? != limit_mib {
            return Err("Persist the new image limit before changing an existing disk.".into());
        }
        store.write_limit(limit_mib)?;
    }
    disk::grow(&store, &file, live.as_ref(), limit_mib)?;
    if live.is_none() {
        mount::attach(&store)?;
    }
    verify(state, limit_mib)
}

pub(crate) fn is_mounted(state: &Path) -> Result<bool> {
    Ok(mount::lookup(state)?.is_some())
}
/// Mounted, and whole. Growth that stopped halfway leaves it so too: the filesystem is then smaller than the disk.
pub(crate) fn usable(state: &Path) -> Result {
    let live = mount::lookup(state)?.ok_or("The image store is not mounted.")?;
    disk::whole(&state.join(DISK), live.inspect(state)?)
}
/// Used only after all runtime processes and their mounts have stopped.
pub fn release(state: &Path) -> Result {
    let store = Store::lock(state)?;
    if let Some(live) = mount::lookup(state)? {
        disk::whole(&store.image, live.inspect(state)?)?;
        live.detach(&store)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

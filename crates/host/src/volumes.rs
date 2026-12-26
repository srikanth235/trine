//! Each container app's kept folders, and the copies of them. A copy is a tar file, so a backup
//! still stores one file per app, as it does for a VM's disk.
use crate::disks::{failed, private};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Seek},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use tar::{Archive, Builder};
use trine_core::{host::Result, manifest::Size};

pub struct Volumes {
    apps: PathBuf,
    copies: PathBuf,
}
fn whole(to: &Path, make: impl FnOnce(&Path) -> Result) -> Result {
    let part = to.with_extension("part");
    match fs::remove_file(&part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(&part)(e)),
        _ => {}
    }
    let made = make(&part).and_then(|_| {
        check(&part)?;
        File::open(&part)
            .and_then(|f| f.sync_all())
            .and_then(|_| fs::rename(&part, to))
            .map_err(failed(to))
    });
    if made.is_err() {
        let _ = fs::remove_file(&part);
    }
    made
}
pub(crate) fn pack(from: &Path, to: &Path, limit: u64) -> Result {
    let file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(to)
        .map_err(failed(to))?;
    let mut tar = Builder::new(crate::storage::Limited {
        out: file,
        left: limit,
    });
    // A service may keep symlinks that point outside its volume. Archive the link itself.
    tar.follow_symlinks(false);
    tar.append_dir_all(".", from).map_err(failed(from))?;
    tar.finish().map_err(failed(to))
}
// A VM disk starts with zeroes, which an ordinary tar reader accepts as an empty archive.
// Trine always writes a root directory and two terminating blocks, even for an empty app.
fn checked(file: File, mut bytes: u64) -> io::Result<File> {
    let invalid = || io::Error::other("Expected a complete, valid container volume archive.");
    let mut archive = Archive::new(file);
    let mut entries = archive.entries_with_seek()?;
    let root = entries.next().ok_or_else(invalid)??;
    if !root.header().entry_type().is_dir()
        || root.size() != 0
        || root.path()?.as_ref() != Path::new(".")
    {
        return Err(invalid());
    }
    // Check every path before unpacking anything. Reject aliases between
    // directories and files (including symlinks), in either archive order.
    let mut seen = HashMap::<PathBuf, bool>::new();
    for entry in entries {
        let entry = entry?;
        let kind = entry.header().entry_type();
        if !(kind.is_dir() || kind.is_file() || kind.is_gnu_sparse() || kind.is_symlink())
            || ((kind.is_dir() || kind.is_symlink()) && entry.size() != 0)
            || (kind.is_symlink() && entry.link_name()?.is_none())
        {
            return Err(invalid());
        }
        let mut path = PathBuf::new();
        for part in entry.path()?.components() {
            match part {
                Component::Normal(name) => path.push(name),
                Component::CurDir => (),
                _ => return Err(invalid()),
            }
        }
        if path.as_os_str().is_empty() || seen.insert(path, kind.is_dir()).is_some() {
            return Err(invalid());
        }
        bytes = bytes.checked_sub(entry.size()).ok_or_else(|| {
            io::Error::other("The container copy exceeds the requested disk size.")
        })?;
    }
    for path in seen.keys() {
        if path
            .ancestors()
            .skip(1)
            .any(|parent| seen.get(parent) == Some(&false))
        {
            return Err(invalid());
        }
    }
    let mut file = archive.into_inner();
    // The reader stops after the first zero block. There must be exactly one more.
    let mut end = [0; 512];
    file.read_exact(&mut end)?;
    if end != [0; 512] || file.stream_position()? != file.metadata()?.len() {
        return Err(invalid());
    }
    file.rewind()?;
    Ok(file)
}

pub fn check(path: &Path) -> Result {
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .and_then(|file| checked(file, u64::MAX))
        .map(drop)
        .map_err(failed(path))
}

/// Extract only into a fresh destination. The caller commits the finished
/// tree or drops it. No supplied filesystem image is mounted by the host.
pub(crate) fn unpack_bounded(from: &Path, to: &Path, bytes: u64) -> Result {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(from)
        .and_then(|f| checked(f, bytes))
        .map_err(failed(from))?;
    if !to.symlink_metadata().map_err(failed(to))?.is_dir()
        || fs::read_dir(to).map_err(failed(to))?.next().is_some()
    {
        return Err("Volume extraction requires an empty directory.".into());
    }
    let mut archive = Archive::new(file);
    // Preserve numeric owners for databases but never restore setuid bits.
    archive.set_preserve_permissions(false);
    // SAFETY: geteuid has no preconditions.
    archive.set_preserve_ownerships(unsafe { libc::geteuid() } == 0);
    archive.unpack(to).map_err(failed(to))
}

// macOS imports always specify the target VM's size.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn unpack(from: &Path, to: &Path) -> Result {
    unpack_bounded(from, to, u64::MAX)
}

fn directory(dir: &Path) -> Result {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => Ok(()),
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && dir.symlink_metadata().is_ok_and(|m| m.is_dir()) =>
        {
            Ok(())
        }
        Err(e) => Err(failed(dir)(e)),
    }
}
impl Volumes {
    pub fn new(state: &Path) -> Result<Self> {
        let volumes = Self {
            apps: state.join("apps"),
            copies: state.join("copies"),
        };
        private(&volumes.apps)?;
        private(&volumes.copies)?;
        Ok(volumes)
    }
    pub fn data(&self, app: &str) -> PathBuf {
        self.apps.join(app).join("data")
    }
    /// The kept folder of one path in one service.
    pub fn mount(&self, app: &str, service: &str, path: &str) -> PathBuf {
        let relative = path.trim_start_matches('/');
        self.data(app).join(service).join(relative)
    }
    pub fn copy_of(&self, app: &str, id: &str) -> PathBuf {
        self.copies.join(app).join(id)
    }
    pub fn new_copy(&self, app: &str, id: &str) -> Result<PathBuf> {
        private(&self.copies.join(app))?;
        Ok(self.copy_of(app, id))
    }
    #[cfg(test)]
    pub(crate) fn fixture(&self, app: &str) -> Result {
        let base = self.apps.join(app);
        directory(&base)?;
        directory(&self.data(app))?;
        fs::write(base.join(".test"), b"").map_err(failed(&base))
    }
    pub fn ensure(&self, app: &str, size: Size) -> Result {
        crate::named(app)?;
        let base = self.apps.join(app);
        directory(&base)?;
        #[cfg(target_os = "linux")]
        return crate::quota::ensure(&base, size);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = size;
            Err("Container disks require Linux.".into())
        }
    }
    pub fn release(&self, app: &str) -> Result {
        crate::named(app)?;
        #[cfg(target_os = "linux")]
        crate::quota::release(&self.apps.join(app))?;
        Ok(())
    }
    pub fn copy(&self, app: &str, id: &str) -> Result {
        crate::named(app)?;
        let to = self.new_copy(app, id)?;
        whole(&to, |part| {
            #[cfg(target_os = "linux")]
            return crate::quota::copy(&self.apps.join(app), part);
            #[cfg(not(target_os = "linux"))]
            pack(&self.data(app), part, u64::MAX)
        })
    }
    pub fn restore(&self, app: &str, id: &str, size: Size) -> Result {
        crate::named(app)?;
        if !self.has_copy(app, id) {
            return Err(format!("{app} has no copy {id}."));
        }
        let base = self.apps.join(app);
        directory(&base)?;
        let from = self.copy_of(app, id);
        check(&from)?;
        #[cfg(target_os = "linux")]
        return crate::quota::restore(&base, &from, size);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = size;
            Err("Container disks require Linux.".into())
        }
    }
    pub fn has_copy(&self, app: &str, id: &str) -> bool {
        self.copy_of(app, id).is_file()
    }
    pub fn delete_copy(&self, app: &str, id: &str) -> Result {
        let copy = self.copy_of(app, id);
        match fs::remove_file(&copy) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(&copy)(e)),
            _ => Ok(()),
        }
    }
    pub fn erase(&self, app: &str) -> Result {
        self.release(app)?;
        for dir in [self.apps.join(app), self.copies.join(app)] {
            match fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(&dir)(e)),
                _ => {}
            }
        }
        Ok(())
    }
    /// Makes the folders a service asked to keep, and returns host:container pairs.
    pub fn prepare(
        &self,
        app: &str,
        service: &str,
        paths: &[String],
    ) -> Result<Vec<(PathBuf, String)>> {
        let mut mounts = vec![];
        crate::named(app)?;
        crate::named(service)?;
        #[cfg(target_os = "linux")]
        {
            let base = self.apps.join(app);
            #[cfg(test)]
            let check = base.join("volume.ext4").exists() || !base.join(".test").exists();
            #[cfg(not(test))]
            let check = true;
            if check {
                crate::quota::mounted(&base)?;
            }
        }
        for path in paths {
            let mut host = self.data(app).join(service);
            directory(&host)?;
            // An app update can request a new mount beneath a previously kept folder.
            // Never hand the runtime a host path reached through a service-created link.
            for part in Path::new(path.trim_start_matches('/')).components() {
                let Component::Normal(name) = part else {
                    return Err(format!("Invalid kept path {path}."));
                };
                host.push(name);
                directory(&host)?;
            }
            mounts.push((host, path.clone()));
        }
        Ok(mounts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tar::{EntryType, Header};

    #[test]
    fn conflicting_entries_fail_before_extraction() {
        let dir = std::env::temp_dir().join(format!("trine-archive-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let target = dir.join("target");
        fs::create_dir(&target).unwrap();
        let file = dir.join("input.tar");
        for entries in [
            vec![("db", EntryType::Directory), ("db", EntryType::Regular)],
            vec![("db", EntryType::Symlink), ("db/data", EntryType::Regular)],
            vec![("db/data", EntryType::Regular), ("db", EntryType::Symlink)],
            vec![("db", EntryType::Link)],
            vec![("db", EntryType::Fifo)],
        ] {
            let mut archive = Builder::new(File::create(&file).unwrap());
            archive.append_dir(".", &target).unwrap();
            for (name, kind) in entries {
                let mut entry = Header::new_gnu();
                entry.set_entry_type(kind);
                entry.set_mode(0o644);
                entry.set_size(0);
                if kind.is_symlink() || kind.is_hard_link() {
                    entry.set_link_name("data").unwrap();
                }
                entry.set_cksum();
                archive.append_data(&mut entry, name, io::empty()).unwrap();
            }
            archive.finish().unwrap();
            assert!(check(&file).is_err());
            assert!(unpack(&file, &target).is_err());
            assert!(fs::read_dir(&target).unwrap().next().is_none());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_copy_is_complete_or_absent() {
        let dir = std::env::temp_dir().join(format!("trine-volumes-{}", std::process::id()));
        let volumes = Volumes::new(&dir).unwrap();
        volumes.fixture("app").unwrap();
        let kept = volumes.mount("app", "db", "/var/lib/db");
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("note"), "one").unwrap();
        let external = dir.join("outside");
        fs::write(&external, "outside the app").unwrap();
        std::os::unix::fs::symlink(&external, kept.join("link")).unwrap();
        volumes.copy("app", "1").unwrap();
        fs::write(kept.join("note"), "two").unwrap();
        let copy = volumes.copy_of("app", "1");
        let bytes = fs::read(&copy).unwrap();
        for bad in [
            &[0u8; 4096][..],
            &bytes[..bytes.len() - 512],
            &bytes[..512],
            b"invalid",
        ] {
            fs::write(volumes.copy_of("app", "2"), bad).unwrap();
            assert!(volumes.restore("app", "2", Size { mib: 16 }).is_err());
            assert_eq!(fs::read_to_string(kept.join("note")).unwrap(), "two");
        }
        let staged = volumes.data("app").with_extension("restoring");
        private(&staged).unwrap();
        assert!(unpack_bounded(&copy, &staged, 2).is_err());
        assert!(unpack(&copy, &volumes.data("app")).is_err());
        unpack(&copy, &staged).unwrap();
        let restored = staged.join("db/var/lib/db");
        assert_eq!(fs::read_link(restored.join("link")).unwrap(), external);
        assert_eq!(fs::read_to_string(restored.join("note")).unwrap(), "one");
        std::os::unix::fs::symlink(&dir, kept.join("new")).unwrap();
        assert!(
            volumes
                .prepare("app", "db", &["/var/lib/db/new/nested".into()])
                .is_err()
        );
        assert!(!dir.join("nested").exists());
        assert_eq!(
            fs::read_to_string(volumes.mount("app", "db", "/var/lib/db").join("note")).unwrap(),
            "two"
        );
        assert!(volumes.has_copy("app", "1"));
        volumes.erase("app").unwrap();
        assert!(!volumes.has_copy("app", "1"));
        fs::remove_dir_all(dir).unwrap();
    }
}

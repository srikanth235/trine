//! Each container app's kept folders, and the copies of them. A copy is a tar file, so a backup
//! still stores one file per app, as it does for a VM's disk.
use crate::disks::{failed, private};
use std::{
    ffi::CString,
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
    let made = make(&part).and_then(|_| {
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
fn pack(from: &Path, to: &Path) -> Result {
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(to)
        .map_err(failed(to))?;
    let mut tar = Builder::new(file);
    // A service may keep symlinks that point outside its volume. Archive the link itself.
    tar.follow_symlinks(false);
    tar.append_dir_all(".", from).map_err(failed(from))?;
    tar.finish().map_err(failed(to))
}
// A VM disk starts with zeroes, which an ordinary tar reader accepts as an empty archive.
// Trine always writes a root directory and two terminating blocks, even for an empty app.
fn checked(file: File) -> io::Result<File> {
    let invalid =
        || io::Error::other("Expected a complete container volume copy. A VM needs a VM host.");
    let mut archive = Archive::new(file);
    let mut entries = archive.entries_with_seek()?;
    let root = entries.next().ok_or_else(invalid)??;
    if !root.header().entry_type().is_dir() || root.path()?.as_ref() != Path::new(".") {
        return Err(invalid());
    }
    for entry in entries {
        entry?;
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
    File::open(path)
        .and_then(checked)
        .map(drop)
        .map_err(failed(path))
}

fn replace(stage: &Path, live: &Path) -> io::Result<()> {
    if !live.try_exists()? {
        return fs::rename(stage, live);
    }
    if !live.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("Expected a directory for live app data."));
    }
    let a = CString::new(stage.as_os_str().as_encoded_bytes())?;
    let b = CString::new(live.as_os_str().as_encoded_bytes())?;
    // The two directories have the same parent. An interruption leaves a complete
    // directory at the live path. Refuse a filesystem without atomic exchange.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn unpack(from: &Path, to: &Path) -> Result {
    let file = File::open(from).and_then(checked).map_err(failed(from))?;
    let mut archive = Archive::new(file);
    // Databases such as PostgreSQL refuse data owned by the wrong service uid.
    archive.set_preserve_ownerships(unsafe { libc::geteuid() } == 0);
    let stage = to.with_extension("restoring");
    if stage.try_exists().map_err(failed(&stage))? {
        fs::remove_dir_all(&stage).map_err(failed(&stage))?;
    }
    private(&stage)?;
    let result = archive.unpack(&stage).and_then(|_| replace(&stage, to));
    // This is either an incomplete extraction or the previous data after a successful swap.
    let _ = fs::remove_dir_all(&stage);
    result.map_err(failed(to))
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
    pub fn ensure(&self, app: &str, _size: Size) -> Result {
        directory(&self.apps.join(app))?;
        directory(&self.data(app))
    }
    pub fn copy(&self, app: &str, id: &str) -> Result {
        let data = self.data(app);
        if !data.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(format!("{app} has no data to copy."));
        }
        let to = self.new_copy(app, id)?;
        whole(&to, |part| pack(&data, part))
    }
    pub fn restore(&self, app: &str, id: &str) -> Result {
        if !self.has_copy(app, id) {
            return Err(format!("{app} has no copy {id}."));
        }
        unpack(&self.copy_of(app, id), &self.data(app))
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
        crate::named(service)?;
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

    #[test]
    fn a_copy_is_complete_or_absent() {
        let dir = std::env::temp_dir().join(format!("trine-volumes-{}", std::process::id()));
        let volumes = Volumes::new(&dir).unwrap();
        volumes.ensure("app", Size { mib: 16 }).unwrap();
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
            assert!(volumes.restore("app", "2").is_err());
            assert_eq!(fs::read_to_string(kept.join("note")).unwrap(), "two");
        }
        private(&volumes.data("app").with_extension("restoring")).unwrap();
        volumes.restore("app", "1").unwrap();
        assert_eq!(fs::read_link(kept.join("link")).unwrap(), external);
        std::os::unix::fs::symlink(&dir, kept.join("new")).unwrap();
        assert!(
            volumes
                .prepare("app", "db", &["/var/lib/db/new/nested".into()])
                .is_err()
        );
        assert!(!dir.join("nested").exists());
        assert_eq!(
            fs::read_to_string(volumes.mount("app", "db", "/var/lib/db").join("note")).unwrap(),
            "one"
        );
        assert!(volumes.has_copy("app", "1"));
        volumes.erase("app").unwrap();
        assert!(!volumes.has_copy("app", "1"));
        fs::remove_dir_all(dir).unwrap();
    }
}

//! Each app's disk, and the copies of it. A disk is a file with an ext4 filesystem in it.
use crate::{
    run::{run, run_any},
    system,
};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use trine_core::{host::Result, manifest::Size};

pub struct Disks {
    apps: PathBuf,
    copies: PathBuf,
}
pub fn failed(what: &Path) -> impl Fn(io::Error) -> String {
    move |e| format!("{}: {e}", what.display())
}
/// Makes a folder that only root can enter.
pub fn private(dir: &Path) -> Result {
    let mut builder = fs::DirBuilder::new();
    builder
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(failed(dir))
}
fn text(path: &Path) -> &str {
    path.to_str().expect("our own paths are plain text")
}
/// Reads the size from ext4's own description of itself.
pub(crate) fn filesystem_size(disk: &Path) -> io::Result<u64> {
    let mut file = File::open(disk)?;
    let mut block = [0; 0x154];
    file.seek(SeekFrom::Start(1024))?;
    file.read_exact(&mut block)?;
    let number = |at: usize| u32::from_le_bytes(block[at..at + 4].try_into().unwrap()) as u64;
    if block[0x38..0x3a] != [0x53, 0xef] {
        return Err(io::Error::other("this isn't an ext4 disk"));
    }
    let count = (number(0x150) << 32) | number(4);
    let size = number(0x18);
    if size > 6 || count == 0 {
        return Err(io::Error::other("invalid ext4 block size or count"));
    }
    count
        .checked_mul(1024 << size)
        .ok_or_else(|| io::Error::other("invalid ext4 size"))
}
pub fn check(path: &Path) -> Result {
    let len = fs::metadata(path).map_err(failed(path))?.len();
    if filesystem_size(path).map_err(failed(path))? > len {
        return Err("The VM disk copy is incomplete.".into());
    }
    Ok(())
}
/// Finishes what a VM that ended suddenly was doing. A disk that needs decisions is damaged.
pub(crate) fn repair(disk: &Path) -> Result {
    match run_any("e2fsck", &["-fp", text(disk)])? {
        (Some(0 | 1), ..) => Ok(()),
        (_, said, _) => Err(format!("The disk is damaged: {}", said.trim())),
    }
}
/// Makes a file under another name first, so that it is there completely or not at all.
fn whole(to: &Path, make: impl FnOnce(&Path) -> Result) -> Result {
    let part = to.with_extension("part");
    let made = make(&part).and_then(|_| {
        let synced = File::open(&part).and_then(|f| f.sync_all());
        synced
            .and_then(|_| fs::rename(&part, to))
            .map_err(failed(to))
    });
    if made.is_err() {
        let _ = fs::remove_file(&part);
    }
    made
}
/// The one being copied may not have been unmounted, so the copy is repaired. The original stays
/// as it is: if the repair fails, that is still the best there is.
fn copy(from: &Path, to: &Path) -> Result {
    whole(to, |part| {
        system::copy(from, part)?;
        repair(part)
    })
}
impl Disks {
    pub fn new(state: &Path) -> Result<Self> {
        let disks = Self {
            apps: state.join("apps"),
            copies: state.join("copies"),
        };
        private(&disks.apps)?;
        private(&disks.copies)?;
        Ok(disks)
    }
    pub fn disk(&self, app: &str) -> PathBuf {
        self.apps.join(app).join("disk")
    }
    pub fn copy_of(&self, app: &str, id: &str) -> PathBuf {
        self.copies.join(app).join(id)
    }
    /// Where a copy goes that is still to be made.
    pub fn new_copy(&self, app: &str, id: &str) -> Result<PathBuf> {
        private(&self.copies.join(app))?;
        Ok(self.copy_of(app, id))
    }
    /// Makes the disk, or grows it. It never shrinks.
    pub fn ensure(&self, app: &str, size: Size) -> Result {
        let disk = self.disk(app);
        let size = u64::from(size.mib) << 20;
        if !disk.exists() {
            private(&self.apps.join(app))?;
            return whole(&disk, |part| {
                let file = File::options()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(part);
                file.and_then(|f| f.set_len(size)).map_err(failed(part))?;
                run("mkfs.ext4", &["-q", "-F", "-m", "1", text(part)]).map(drop)
            });
        }
        // The filesystem says how far growing got, not the file.
        if filesystem_size(&disk).map_err(failed(&disk))? < size {
            let file = File::options()
                .write(true)
                .open(&disk)
                .map_err(failed(&disk))?;
            let now = file.metadata().map_err(failed(&disk))?.len();
            file.set_len(now.max(size)).map_err(failed(&disk))?;
            repair(&disk)?;
            run("resize2fs", &[text(&disk)])?;
        }
        Ok(())
    }
    pub fn copy(&self, app: &str, id: &str) -> Result {
        let disk = self.disk(app);
        if !disk.exists() {
            return Err(format!("{app} has no data to copy."));
        }
        copy(&disk, &self.new_copy(app, id)?)
    }
    pub fn restore(&self, app: &str, id: &str) -> Result {
        if !self.has_copy(app, id) {
            return Err(format!("{app} has no copy {id}."));
        }
        private(&self.apps.join(app))?;
        let from = self.copy_of(app, id);
        check(&from)?;
        copy(&from, &self.disk(app))
    }
    pub fn has_copy(&self, app: &str, id: &str) -> bool {
        self.copy_of(app, id).is_file()
    }
    pub fn delete_copy(&self, app: &str, id: &str) -> Result {
        let copy = self.copy_of(app, id);
        match fs::remove_file(&copy) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(&copy)(e)),
            _ => Ok(()),
        }
    }
    pub fn erase(&self, app: &str) -> Result {
        for dir in [self.apps.join(app), self.copies.join(app)] {
            match fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(&dir)(e)),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disks(name: &str) -> (PathBuf, Disks) {
        let dir = std::env::temp_dir().join(format!("trine-{name}-{}", std::process::id()));
        (dir.clone(), Disks::new(&dir).unwrap())
    }
    #[test]
    fn a_disk_grows_and_never_shrinks() {
        let (dir, disks) = disks("grow");
        let disk = disks.disk("app");
        disks.ensure("app", Size { mib: 16 }).unwrap();
        assert_eq!(filesystem_size(&disk).unwrap(), 16 << 20);
        // As if growing was cut off after the first step.
        File::options()
            .write(true)
            .open(&disk)
            .unwrap()
            .set_len(48 << 20)
            .unwrap();
        disks.ensure("app", Size { mib: 48 }).unwrap();
        assert_eq!(filesystem_size(&disk).unwrap(), 48 << 20);
        disks.ensure("app", Size { mib: 20 }).unwrap();
        assert_eq!(filesystem_size(&disk).unwrap(), 48 << 20);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_copy_is_complete_or_absent() {
        let (dir, disks) = disks("copy");
        assert!(disks.copy("app", "1").is_err());
        disks.ensure("app", Size { mib: 16 }).unwrap();
        disks.copy("app", "1").unwrap();
        let disk = disks.disk("app");
        let good = fs::read(&disk).unwrap();
        fs::write(&disk, vec![0; good.len()]).unwrap();
        assert!(disks.copy("app", "2").unwrap_err().contains("damaged"));
        assert!(!disks.has_copy("app", "2"));
        assert_eq!(fs::read_dir(dir.join("copies/app")).unwrap().count(), 1);
        disks.restore("app", "1").unwrap();
        assert!(filesystem_size(&disk).is_ok() && disks.has_copy("app", "1"));
        assert!(disks.restore("app", "3").is_err());
        disks.erase("app").unwrap();
        assert!(!disk.exists() && !disks.has_copy("app", "1"));
        fs::remove_dir_all(dir).unwrap();
    }
}

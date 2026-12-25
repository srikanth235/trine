//! Each container app's kept folders, and the copies of them. A copy is a tar file, so a backup
//! still stores one file per app, as it does for a VM's disk.
use crate::disks::{failed, private};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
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
    let file = File::create(to).map_err(failed(to))?;
    let mut tar = Builder::new(file);
    tar.append_dir_all(".", from).map_err(failed(from))?;
    tar.finish().map_err(failed(to))
}
fn unpack(from: &Path, to: &Path) -> Result {
    if to.exists() {
        fs::remove_dir_all(to).map_err(failed(to))?;
    }
    private(to)?;
    let file = File::open(from).map_err(failed(from))?;
    Archive::new(file).unpack(to).map_err(failed(to))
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
        private(&self.data(app))
    }
    pub fn copy(&self, app: &str, id: &str) -> Result {
        let data = self.data(app);
        if !data.is_dir() {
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
        for path in paths {
            let host = self.mount(app, service, path);
            private(&host)?;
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
        volumes.copy("app", "1").unwrap();
        fs::write(kept.join("note"), "two").unwrap();
        volumes.restore("app", "1").unwrap();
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

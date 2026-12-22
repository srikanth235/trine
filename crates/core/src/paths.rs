//! Where things are on an installed box. `trine dev` puts the same tree in a folder of its own.
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    /// Root only: the database, images, disks and copies.
    pub state: PathBuf,
    pub run: PathBuf,
    pub config: PathBuf,
    /// App files Trine ships, one `*.toml` each.
    pub apps: PathBuf,
}
impl Default for Paths {
    fn default() -> Self {
        Self {
            state: "/var/lib/trine".into(),
            run: "/run/trine".into(),
            config: "/etc/trine/config.toml".into(),
            apps: "/usr/share/trine/apps".into(),
        }
    }
}
impl Paths {
    /// The app files are the repository's when this runs in it.
    pub fn inside(dir: &Path) -> Self {
        let apps = PathBuf::from("apps");
        Self {
            state: dir.join("state"),
            run: dir.join("run"),
            config: dir.join("config.toml"),
            apps: if apps.is_dir() {
                apps
            } else {
                Self::default().apps
            },
        }
    }
    /// Takes one [`Envelope`](crate::api::Envelope) per line and answers each with one line.
    /// Anyone on the box may connect. The token decides what they may do.
    pub fn engine(&self) -> PathBuf {
        self.run.join("engine.sock")
    }
    /// `<app>.sock` in here is the app's web port. The host makes them; the web server uses them.
    pub fn web(&self) -> PathBuf {
        self.run.join("web")
    }
}

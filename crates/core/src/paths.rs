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
    /// The dashboard.
    pub pages: PathBuf,
    /// What only Trine runs: the VM's program, the guest's kernel, restic.
    pub programs: PathBuf,
}
impl Default for Paths {
    fn default() -> Self {
        let (state, run, installed) = if cfg!(target_os = "macos") {
            ("/var/db/trine", "/var/run/trine", "/usr/local")
        } else {
            ("/var/lib/trine", "/run/trine", "/usr")
        };
        let installed = Path::new(installed);
        Self {
            state: state.into(),
            run: run.into(),
            config: "/etc/trine/config.toml".into(),
            apps: installed.join("share/trine/apps"),
            pages: installed.join("share/trine/web"),
            programs: installed.join("lib/trine"),
        }
    }
}
impl Paths {
    /// The app files are the repository's when this runs in it.
    pub fn inside(dir: &Path) -> Self {
        let installed = Self::default();
        let apps = PathBuf::from("apps");
        Self {
            state: dir.join("state"),
            run: dir.join("run"),
            config: dir.join("config.toml"),
            apps: if apps.is_dir() { apps } else { installed.apps },
            pages: installed.pages,
            programs: installed.programs,
        }
    }
    /// Takes one [`Envelope`](crate::api::Envelope) per line and answers each with one line.
    /// Anyone on the box may connect. The token decides what they may do.
    pub fn engine(&self) -> PathBuf {
        self.run.join("engine.sock")
    }
    /// Beside `state`, for what only the door knows: the key that makes this box this box to its
    /// paired devices.
    pub fn door(&self) -> PathBuf {
        let mut name = self.state.file_name().unwrap_or_default().to_owned();
        name.push("-door");
        self.state.with_file_name(name)
    }
    /// `<app>.sock` in here is the app's web port. The host makes them; the web server uses them.
    pub fn web(&self) -> PathBuf {
        self.run.join("web")
    }
}

/// The box's user that `trine door` runs as.
pub const DOOR: &str = if cfg!(target_os = "macos") {
    "_trinedoor"
} else {
    "trine-door"
};

/// The command that shows what a part of Trine said: `engine`, `web`, `proxy`, `door` or `wake`.
pub fn log_of(part: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("sudo tail -n 50 /var/log/trine/{part}.log")
    } else {
        format!("journalctl -u trine-{part} -n 50")
    }
}

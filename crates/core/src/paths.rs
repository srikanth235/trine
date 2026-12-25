//! Where things are on an installed box. `trine dev` puts the same tree in a folder of its own.
//! `TRINE_DATA_DIR` and the other `TRINE_*` variables move the tree, for a box that isn't installed
//! the usual way.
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
fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}
/// Whether this Linux is run by systemd as PID 1, and Trine wasn't asked to stand alone.
pub fn systemd() -> bool {
    cfg!(target_os = "linux")
        && Path::new("/run/systemd/system").is_dir()
        && std::env::var_os("TRINE_STANDALONE").is_none_or(|value| value.is_empty())
}
impl Default for Paths {
    fn default() -> Self {
        let (state, run, installed) = if cfg!(target_os = "macos") {
            ("/var/db/trine", "/var/run/trine", "/usr/local")
        } else {
            ("/var/lib/trine", "/run/trine", "/usr")
        };
        let installed = Path::new(installed);
        let mut paths = Self {
            state: state.into(),
            run: run.into(),
            config: "/etc/trine/config.toml".into(),
            apps: installed.join("share/trine/apps"),
            pages: installed.join("share/trine/web"),
            programs: installed.join("lib/trine"),
        };
        if let Some(dir) = env_path("TRINE_DATA_DIR") {
            paths.state = dir;
            // Without systemd, `/run` may be a tmpfs that nobody prepared. Keep sockets with the data.
            if env_path("TRINE_RUN_DIR").is_none() && !systemd() {
                paths.run = paths.state.join("run");
            }
            if env_path("TRINE_CONFIG").is_none() {
                paths.config = paths.state.join("config.toml");
            }
        }
        if let Some(run) = env_path("TRINE_RUN_DIR") {
            paths.run = run;
        }
        if let Some(config) = env_path("TRINE_CONFIG") {
            paths.config = config;
        }
        if let Some(apps) = env_path("TRINE_APPS") {
            paths.apps = apps;
        }
        if let Some(pages) = env_path("TRINE_PAGES") {
            paths.pages = pages;
        }
        if let Some(programs) = env_path("TRINE_PROGRAMS") {
            paths.programs = programs;
        }
        paths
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
    /// Where a standalone daemon writes what a part of Trine said.
    pub fn logs(&self) -> PathBuf {
        self.state.join("logs")
    }
    pub fn pid(&self) -> PathBuf {
        self.run.join("trine.pid")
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
    } else if systemd() {
        format!("journalctl -u trine-{part} -n 50")
    } else {
        let logs = Paths::default().logs();
        format!("sudo tail -n 50 {}/{part}.log", logs.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_stay_on_an_installed_linux_box() {
        // Other tests may set these. This one only checks the installed names when they are unset.
        if std::env::var_os("TRINE_DATA_DIR").is_some() {
            return;
        }
        let paths = Paths::default();
        if cfg!(target_os = "macos") {
            assert_eq!(paths.state, PathBuf::from("/var/db/trine"));
        } else {
            assert_eq!(paths.state, PathBuf::from("/var/lib/trine"));
            assert_eq!(paths.run, PathBuf::from("/run/trine"));
        }
        assert_eq!(paths.door().file_name().unwrap(), "trine-door");
    }
}

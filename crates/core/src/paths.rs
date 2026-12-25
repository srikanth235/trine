//! Where things are on an installed box. `trine dev` puts the same tree in a folder of its own.
//! `TRINE_DATA_DIR` and the other `TRINE_*` variables move the tree, for a box that isn't installed
//! the usual way.
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    /// Holds the private database, images, disks and copies. A standalone
    /// server can also keep its shared config and sockets under this path.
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
        .or_else(|| {
            if name == "TRINE_DATA_DIR" {
                installed_data()
            } else {
                None
            }
        })
}

/// Standalone installs have no unit file that records the data folder. All
/// local commands, including owner recovery, must find the same server.
#[cfg(target_os = "linux")]
fn installed_data() -> Option<PathBuf> {
    use std::{fs, os::unix::fs::MetadataExt};
    let file = Path::new("/etc/trine/standalone-data");
    let parent = fs::symlink_metadata(file.parent()?).ok()?;
    let meta = fs::symlink_metadata(file).ok()?;
    if !parent.is_dir()
        || !meta.is_file()
        || meta.len() > 4096
        || [parent, meta]
            .iter()
            .any(|m| m.uid() != 0 || m.mode() & 0o022 != 0)
    {
        return None;
    }
    data_line(&fs::read_to_string(file).ok()?)
}
#[cfg(not(target_os = "linux"))]
fn installed_data() -> Option<PathBuf> {
    None
}
#[cfg(any(target_os = "linux", test))]
fn data_line(text: &str) -> Option<PathBuf> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    let path = Path::new(line);
    (path.is_absolute()
        && path.file_name().is_some()
        && !path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        && !line.chars().any(char::is_control))
    .then(|| path.to_owned())
}
/// Whether this Linux is run by systemd as PID 1, and Trine wasn't asked to stand alone.
pub fn systemd() -> bool {
    cfg!(target_os = "linux")
        && Path::new("/run/systemd/system").is_dir()
        && std::fs::read_to_string("/proc/1/comm").map_or(true, |name| name.trim() == "systemd")
        && std::env::var_os("TRINE_STANDALONE").is_none_or(|value| value.is_empty())
        && installed_data().is_none()
}
/// Where a Linux package puts Trine. A standalone install uses `/usr/local`.
fn linux_prefix() -> PathBuf {
    let packaged = Path::new("/usr/lib/trine").exists() || Path::new("/usr/share/trine").exists();
    let local =
        Path::new("/usr/local/lib/trine").exists() || Path::new("/usr/local/share/trine").exists();
    if packaged || !local {
        "/usr".into()
    } else {
        "/usr/local".into()
    }
}
impl Default for Paths {
    fn default() -> Self {
        Self::configured(env_path)
    }
}
impl Paths {
    /// Both serve and serve --stop resolve flags identically, even if PID 1
    /// is systemd. Child services get the resolved paths explicitly.
    pub fn standalone(data: Option<&Path>, run: Option<&Path>) -> Self {
        Self::configured(|name| {
            let flag = match name {
                "TRINE_DATA_DIR" => data,
                "TRINE_RUN_DIR" => run,
                _ => None,
            };
            flag.map(PathBuf::from).or_else(|| env_path(name))
        })
    }

    fn configured(path: impl Fn(&str) -> Option<PathBuf>) -> Self {
        let (state, run, installed) = if cfg!(target_os = "macos") {
            (
                PathBuf::from("/var/db/trine"),
                PathBuf::from("/var/run/trine"),
                PathBuf::from("/usr/local"),
            )
        } else {
            (
                PathBuf::from("/var/lib/trine"),
                PathBuf::from("/run/trine"),
                linux_prefix(),
            )
        };
        let installed = installed.as_path();
        let mut paths = Self {
            state,
            run,
            config: "/etc/trine/config.toml".into(),
            apps: installed.join("share/trine/apps"),
            pages: installed.join("share/trine/web"),
            programs: installed.join("lib/trine"),
        };
        // Selecting a separate data directory must never silently address
        // another installation's running engine or configuration.
        if let Some(dir) = path("TRINE_DATA_DIR") {
            paths.state = dir;
            paths.run = paths.state.join("run");
            paths.config = paths.state.join("config.toml");
        }
        for (name, destination) in [
            ("TRINE_RUN_DIR", &mut paths.run),
            ("TRINE_CONFIG", &mut paths.config),
            ("TRINE_APPS", &mut paths.apps),
            ("TRINE_PAGES", &mut paths.pages),
            ("TRINE_PROGRAMS", &mut paths.programs),
        ] {
            if let Some(value) = path(name) {
                *destination = value;
            }
        }
        paths
    }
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
        self.sibling("-door")
    }
    /// The web service's private TLS keys and MFA replay ledger. Sibling
    /// installations cannot share these files even with a common parent.
    pub fn web_state(&self) -> PathBuf {
        self.sibling("-web")
    }
    fn sibling(&self, suffix: &str) -> PathBuf {
        let mut name = self.state.file_name().unwrap_or_default().to_owned();
        name.push(suffix);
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
    /// True when sockets or the config live in the data folder, so other users must walk it.
    pub fn walkable(&self) -> bool {
        self.run.starts_with(&self.state) || self.config.starts_with(&self.state)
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
        let file = Paths::default().logs().join(format!("{part}.log"));
        let quoted = file.to_string_lossy().replace('\'', "'\\''");
        format!("sudo tail -n 50 -- '{quoted}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_stay_on_an_installed_linux_box() {
        let paths = Paths::configured(|_| None);
        if cfg!(target_os = "macos") {
            assert_eq!(paths.state, PathBuf::from("/var/db/trine"));
        } else {
            assert_eq!(paths.state, PathBuf::from("/var/lib/trine"));
            assert_eq!(paths.run, PathBuf::from("/run/trine"));
        }
        assert_eq!(paths.door().file_name().unwrap(), "trine-door");
        assert_eq!(paths.web_state().file_name().unwrap(), "trine-web");
    }

    #[test]
    fn installed_location_is_one_absolute_folder() {
        assert_eq!(
            data_line("/srv/home server\n"),
            Some("/srv/home server".into())
        );
        for invalid in ["/", "state", "/srv/../etc", "/a\n/b", "/srv/\0data"] {
            assert_eq!(data_line(invalid), None);
        }
    }
    #[test]
    fn selecting_data_moves_config_sockets_and_private_keys_together() {
        let custom =
            |dir: &str| Paths::configured(|key| (key == "TRINE_DATA_DIR").then(|| dir.into()));
        let first = custom("/srv/first");
        let second = custom("/srv/second");
        assert_eq!(first.engine(), Path::new("/srv/first/run/engine.sock"));
        assert_eq!(first.config, Path::new("/srv/first/config.toml"));
        assert_eq!(first.web_state(), Path::new("/srv/first-web"));
        assert_ne!(first.door(), second.door());
        assert_ne!(first.web_state(), second.web_state());
        let explicit = Paths::configured(|key| match key {
            "TRINE_DATA_DIR" => Some("/srv/first".into()),
            "TRINE_RUN_DIR" => Some("/run/first".into()),
            "TRINE_CONFIG" => Some("/etc/first/config.toml".into()),
            _ => None,
        });
        assert_eq!(explicit.pid(), Path::new("/run/first/trine.pid"));
        assert_eq!(explicit.config, Path::new("/etc/first/config.toml"));
        assert!(!explicit.walkable());
    }
    #[test]
    fn a_data_folder_that_holds_sockets_must_be_walkable() {
        let dir = PathBuf::from("/workspace/trine");
        let paths = Paths {
            state: dir.clone(),
            run: dir.join("run"),
            config: dir.join("config.toml"),
            apps: dir.join("apps"),
            pages: dir.join("web"),
            programs: dir.join("lib"),
        };
        assert!(paths.walkable());
        let installed = Paths {
            state: "/var/lib/trine".into(),
            run: "/run/trine".into(),
            config: "/etc/trine/config.toml".into(),
            apps: "/usr/share/trine/apps".into(),
            pages: "/usr/share/trine/web".into(),
            programs: "/usr/lib/trine".into(),
        };
        assert!(!installed.walkable());
    }
}

//! `/etc/trine/config.toml`: the few settings the box's owner makes. All are optional.
use crate::wake::Tool;
use serde::Deserialize;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Where the dashboard and apps are served.
    pub listen: SocketAddr,
    /// How people reach it, without a path. Apps are one name below: `http://miniflux.localhost:7474`.
    pub url: String,
    pub approve: Approve,
    /// A relay of the owner's own, by which paired devices find this box. Otherwise iroh's public ones.
    pub relay: Option<String>,
    /// Without it nothing is backed up elsewhere.
    pub backup: Option<Backup>,
    /// The agent to start when something stays broken. None unless said.
    pub wake: Option<Wake>,
}
/// Where the owner approves changes.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Approve {
    /// In the app they chat with their agent in, or in the dashboard. Trine relies on that app to
    /// ask them. Secrets that they have to type are still for the dashboard.
    #[default]
    Chat,
    /// Only where Trine itself knows them.
    Dashboard,
}
/// `[backup]`. It is the owner's business where this is, so no agent can change it.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    /// A folder on another disk, such as `/mnt/usb/trine`, or an `sftp:`, `s3:`, `rest:` or other
    /// restic address.
    pub to: String,
    /// A file only root can read, with `NAME=value` lines for the address. `backup.env` beside the
    /// config file if unsaid.
    pub credentials: Option<PathBuf>,
    /// Keep all repository snapshots. Give this host append-only credentials at the storage provider too.
    #[serde(default)]
    pub append_only: bool,
    /// Use the quota API of a Trine backup vault configured by the owner.
    #[serde(default)]
    pub vault: bool,
}
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Wake {
    /// The box's user that the agent runs as, signed in to its tool. Never root.
    pub user: String,
    pub run: Option<Tool>,
    /// Instead of `run`: a program and its arguments. The prompt is added as the last one.
    #[serde(default)]
    pub command: Vec<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            listen: ([127, 0, 0, 1], 7474).into(),
            url: "http://localhost:7474".into(),
            approve: Approve::Chat,
            relay: None,
            backup: None,
            wake: None,
        }
    }
}
impl Config {
    /// The defaults when there is no file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let config: Self = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        config.split().map(|_| ()).ok_or(format!(
            "{}: `url` must look like http://localhost:7474.",
            path.display()
        ))?;
        if let Some(backup) = &config.backup
            && !is_address(&backup.to)
        {
            return Err(format!(
                "{}: `to` under [backup] must be a full path such as /mnt/usb/trine, or an address that starts with sftp:, s3:, rest:, b2:, azure:, gs:, swift: or rclone:.",
                path.display()
            ));
        }
        config
            .check()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(config)
    }
    fn check(&self) -> Result<(), &'static str> {
        if let Some(wake) = &self.wake {
            if wake.user.is_empty() || wake.user == "root" {
                return Err("`wake.user` must be an ordinary user, never root.");
            }
            if wake.run.is_some() != wake.command.is_empty() {
                return Err("`wake` needs `run` or `command`, and only one of them.");
            }
        }
        Ok(())
    }
    fn split(&self) -> Option<(&str, &str)> {
        let (scheme, host) = self.url.split_once("://")?;
        (matches!(scheme, "http" | "https") && !host.is_empty() && !host.contains('/'))
            .then_some((scheme, host))
    }
    pub fn app_url(&self, app: &str) -> String {
        let (scheme, host) = self.split().unwrap_or(("http", "localhost:7474"));
        format!("{scheme}://{app}.{host}")
    }
    /// Host and TCP port of [`Self::app_url`].
    pub fn app_host_port(&self, app: &str) -> (String, u16) {
        let (scheme, host) = self.split().unwrap_or(("http", "localhost:7474"));
        let name = format!("{app}.{host}");
        match name.rsplit_once(':') {
            Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => {
                (host.into(), port.parse().unwrap_or(0))
            }
            _ if scheme == "https" => (name, 443),
            _ => (name, 80),
        }
    }
    /// Where the owner decides about a change.
    pub fn change_url(&self, id: u64) -> String {
        format!("{}/changes/{id}", self.url)
    }
}
/// Whether restic would take this as a place for backups.
pub fn is_address(to: &str) -> bool {
    const SCHEMES: [&str; 8] = [
        "sftp:", "s3:", "rest:", "b2:", "azure:", "gs:", "swift:", "rclone:",
    ];
    to.starts_with('/')
        || SCHEMES
            .iter()
            .any(|s| to.len() > s.len() && to.starts_with(s))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waking_is_only_for_an_ordinary_user_and_one_program() {
        let check = |text: &str| toml::from_str::<Config>(text).unwrap().check();
        assert_eq!(check("[wake]\nuser = \"ana\"\nrun = \"pi\""), Ok(()));
        assert!(check("[wake]\nuser = \"root\"\nrun = \"claude\"").is_err());
        assert!(check("[wake]\nuser = \"ana\"").is_err());
        assert!(check("[wake]\nuser = \"ana\"\nrun = \"pi\"\ncommand = [\"x\"]").is_err());
    }
    #[test]
    fn apps_get_a_name_below_the_box() {
        let mut config = Config::default();
        assert_eq!(config.app_url("git"), "http://git.localhost:7474");
        assert_eq!(config.app_host_port("git"), ("git.localhost".into(), 7474));
        config.url = "https://home.example.org".into();
        assert_eq!(config.app_url("git"), "https://git.home.example.org");
        assert_eq!(
            config.app_host_port("git"),
            ("git.home.example.org".into(), 443)
        );
    }
}

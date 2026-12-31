//! `/etc/trine/config.toml`: the few settings the box's owner makes. All are optional.
use crate::{
    manifest::{Manifest, NeedsHttps},
    wake::Tool,
};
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
    /// The page that a paired phone opens. It is a file on a website, which never learns what the
    /// phone and this box say to each other. Whoever can change that file could, so it is Trine's own
    /// unless the owner puts it somewhere else.
    pub phone_page: String,
    /// The website at which that page shows apps, if it was built with one. Whoever else lives here has a
    /// use for their own phone only then.
    pub phone_window: Option<String>,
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
/// Browsers let it call iroh's public relays, and nothing else.
const PHONE_PAGE: &str = "https://srikanth235.github.io/trine/";

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: ([127, 0, 0, 1], 7474).into(),
            url: "http://localhost:7474".into(),
            approve: Approve::Chat,
            phone_page: PHONE_PAGE.into(),
            phone_window: None,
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
        if self.phone_page_parts().is_none() {
            return Err(
                "`phone_page` must be the address of a folder, such as https://example.org/trine/. Browsers only keep a phone's key on an https:// page.",
            );
        }
        if !self.window_is_apart() {
            return Err(
                "`phone_window` must be the address of a website of its own, such as https://apps.example.org, and not the one of `phone_page`: that is what keeps apps away from the phone's key.",
            );
        }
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
    /// Why people can't use the app's page at its address here, and the way out. `None` when they
    /// can, or when its file doesn't say.
    pub fn page_problem(&self, app: &Manifest) -> Option<String> {
        let needs = app.web.as_ref()?.needs_https?;
        let (host, _) = self.app_host_port(&app.name);
        let works = self.url.starts_with("https://")
            || needs == NeedsHttps::ExceptLocalhost && host.ends_with(".localhost");
        (!works).then(|| {
            format!(
                "Its web page won't work at {}, because it needs an https:// address. To use it, set up Trine's built-in HTTPS (docs/https.md) or your own reverse proxy (docs/access.md).",
                self.app_url(&app.name)
            )
        })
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
    /// The same on a paired phone. What comes after # isn't sent to that website.
    pub fn phone_change_url(&self, id: u64) -> String {
        format!("{}#/changes/{id}", self.phone_page)
    }
    /// What a new phone opens to pair.
    pub fn phone_pair_url(&self, code: &str) -> String {
        format!("{}#pair={code}", self.phone_page)
    }
    /// Whether that page can call the relay that this box is found by.
    pub fn phone_page_reaches_box(&self) -> bool {
        self.relay.is_none() || self.phone_page != PHONE_PAGE
    }
    /// The page's origin and host, as a browser on the phone writes them.
    pub fn phone_page_parts(&self) -> Option<(&str, &str)> {
        let (scheme, rest) = self.phone_page.split_once("://")?;
        let (at, path) = rest.split_once('/')?;
        let (host, port) = at.split_once(':').unwrap_or((at, ""));
        let named = !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'));
        let folder = (path.is_empty() || path.ends_with('/')) && !path.contains(['#', '?']);
        let safe = scheme == "https" || scheme == "http" && host == "localhost";
        let port = port.bytes().all(|b| b.is_ascii_digit());
        let origin = &self.phone_page[..scheme.len() + 3 + at.len()];
        (named && folder && safe && port).then_some((origin, host))
    }
    fn window_is_apart(&self) -> bool {
        let Some(window) = &self.phone_window else {
            return true;
        };
        let window = window.strip_suffix('/').unwrap_or(window);
        let here = |host: &&str| host.starts_with("localhost:") || host.starts_with("127.0.0.1:");
        let host = window
            .strip_prefix("https://")
            .or_else(|| window.strip_prefix("http://").filter(here));
        let plain =
            |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b':');
        host.is_some_and(|host| !host.is_empty() && host.bytes().all(plain))
            && self
                .phone_page_parts()
                .is_some_and(|(page, _)| page != window)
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
    fn a_page_that_needs_https_is_told_apart_from_one_that_needs_a_secure_browser_page() {
        let app = |needs: &str| {
            let text = format!(
                "name = \"notes\"\ntitle = \"Notes\"\nabout = \"Notes.\"\nmemory = \"64M\"\ndisk = \"16M\"\n[web]\nport = 80\n{needs}\n[services.app]\nimage = \"docker.io/a/notes:1.0\""
            );
            Manifest::parse(&text).unwrap()
        };
        let silent = app("");
        assert!(!silent.to_toml().contains("needs_https"));
        let always = app("needs_https = \"always\"");
        assert_eq!(Manifest::parse(&always.to_toml()).unwrap(), always);
        let secure = app("needs_https = \"except_localhost\"");
        for (url, refuses, insecure) in [
            ("http://localhost:7474", true, false),
            ("http://home.lan:7474", true, true),
            ("http://localhost.example.org", true, true),
            ("https://home.example.org", false, false),
        ] {
            let config = Config {
                url: url.into(),
                ..Config::default()
            };
            assert_eq!(config.page_problem(&silent), None, "{url}");
            assert_eq!(config.page_problem(&always).is_some(), refuses, "{url}");
            assert_eq!(config.page_problem(&secure).is_some(), insecure, "{url}");
        }
        let said = Config::default().page_problem(&always).unwrap();
        assert!(said.contains("http://notes.localhost:7474"), "{said}");
    }
    #[test]
    fn the_phone_page_is_a_folder_that_a_browser_trusts_with_a_key() {
        let of = |page: &str| Config {
            phone_page: page.into(),
            ..Config::default()
        };
        let config = Config::default();
        assert_eq!(config.check(), Ok(()));
        assert_eq!(
            config.phone_change_url(17),
            "https://srikanth235.github.io/trine/#/changes/17"
        );
        assert_eq!(
            config.phone_page_parts(),
            Some(("https://srikanth235.github.io", "srikanth235.github.io"))
        );
        assert_eq!(
            of("http://localhost:8480/").phone_page_parts(),
            Some(("http://localhost:8480", "localhost"))
        );
        let mut own_relay = config.clone();
        own_relay.relay = Some("https://relay.example.org".into());
        assert!(config.phone_page_reaches_box() && !own_relay.phone_page_reaches_box());
        own_relay.phone_page = "https://phone.example.org/".into();
        assert!(own_relay.phone_page_reaches_box());
        for wrong in [
            "",
            "https://example.org",
            "https://example.org/trine",
            "https://example.org/?a=/",
            "https://example.org/#/",
            "https://Example.org/",
            "https://ana@example.org/",
            "https:///trine/",
            "http://example.org/",
        ] {
            assert!(of(wrong).check().is_err(), "{wrong}");
        }
    }
    #[test]
    fn apps_on_a_phone_have_a_website_apart_from_its_page() {
        let at = |window: &str| Config {
            phone_window: Some(window.into()),
            ..Config::default()
        };
        for right in ["https://apps.example.org", "http://127.0.0.1:7703/"] {
            assert_eq!(at(right).check(), Ok(()), "{right}");
        }
        for wrong in [
            "",
            "https://",
            "https://srikanth235.github.io",
            "https://example.org/apps/",
            "http://example.org",
        ] {
            assert!(at(wrong).check().is_err(), "{wrong}");
        }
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

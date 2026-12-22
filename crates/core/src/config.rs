//! `/etc/trine/config.toml`: the few settings the box's owner makes. All are optional.
use serde::Deserialize;
use std::{net::SocketAddr, path::Path};

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Where the dashboard and apps are served.
    pub listen: SocketAddr,
    /// How people reach it, without a path. Apps are one name below: `http://miniflux.localhost:7474`.
    pub url: String,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            listen: ([127, 0, 0, 1], 7474).into(),
            url: "http://localhost:7474".into(),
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
        Ok(config)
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
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn apps_get_a_name_below_the_box() {
        let mut config = Config::default();
        assert_eq!(config.app_url("git"), "http://git.localhost:7474");
        config.url = "https://home.example.org".into();
        assert_eq!(config.app_url("git"), "https://git.home.example.org");
    }
}

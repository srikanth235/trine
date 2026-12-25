//! The public address is fixed by the owner's configuration. An HTTPS
//! proposal cannot select a different DNS name or a certificate authority.
use crate::{config::Config, manifest::is_name};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct HttpsPolicy {
    pub mode: String,
    pub port: u16,
}

impl Default for HttpsPolicy {
    fn default() -> Self {
        Self {
            mode: "disabled".into(),
            port: 8443,
        }
    }
}

impl HttpsPolicy {
    pub fn validate(&self, config: &Config) -> Result<(), String> {
        self.domains(config, &[]).map(drop)
    }

    /// Inputs are the approved, still-installed web app labels. Never use
    /// names from HTTP headers or a TLS client to create an order.
    pub fn domains(&self, config: &Config, apps: &[String]) -> Result<Vec<String>, String> {
        let public = match self.mode.as_str() {
            "disabled" => return Ok(Vec::new()),
            "local" => false,
            "staging" | "production" => true,
            _ => return Err("Choose disabled, local, staging or production for HTTPS.".into()),
        };
        if self.port < 1024 || self.port == config.listen.port() {
            return Err(
                "Choose an unused HTTPS port from 1024 to 65535, separate from the HTTP port."
                    .into(),
            );
        }
        if !config.listen.ip().is_loopback() {
            return Err(
                "Set the existing HTTP listener to a loopback address before enabling HTTPS."
                    .into(),
            );
        }
        let authority = config
            .url
            .strip_prefix("https://")
            .ok_or("Set the owner's url to an HTTPS DNS name in the server configuration first.")?;
        let host = if let Some((name, port)) = authority.split_once(':') {
            if (public && port != "443") || (!public && port != self.port.to_string()) {
                return Err("Public HTTPS uses external TCP 443. Local HTTPS needs its listener port in the configured url.".into());
            }
            name
        } else if public {
            authority
        } else {
            return Err(
                "For local HTTPS, include the selected listener port in the configured HTTPS url."
                    .into(),
            );
        };

        let valid = |s: &str| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        let tld = host.rsplit('.').next().unwrap_or_default();
        if host.len() > 253
            || !host.split('.').all(valid)
            || !tld.bytes().any(|b| b.is_ascii_lowercase())
        {
            return Err("Use a lower-case ASCII DNS name without an IP address, wildcard, path or credentials.".into());
        }
        if public
            && (!host.contains('.')
                || matches!(
                    tld,
                    "localhost" | "local" | "test" | "invalid" | "internal" | "onion" | "arpa"
                ))
        {
            return Err("Automatic HTTPS needs a public DNS name. Use local mode for a private certificate.".into());
        }
        if apps.len() > 99
            || apps
                .iter()
                .any(|app| !is_name(app) || app.len() + 1 + host.len() > 253)
        {
            return Err("One certificate supports the dashboard and up to 99 valid app names of at most 253 DNS characters each.".into());
        }
        let mut names = vec![host.to_owned()];
        names.extend(apps.iter().map(|app| format!("{app}.{host}")));
        names[1..].sort();
        names.dedup();
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_controls_the_hostname_and_http_stays_local() {
        let mut config = Config::default();
        let mut policy = HttpsPolicy::default();
        assert!(policy.validate(&config).is_ok());
        policy.mode = "production".into();
        for url in [
            "http://home.example.org",
            "https://127.0.0.1",
            "https://[::1]",
            "https://*.example.org",
            "https://foo@home.example.org",
            "https://home.example.org?x",
            "https://home..example.org",
            "https://home.example.org:444",
            "https://foo.local",
        ] {
            config.url = url.into();
            assert!(policy.validate(&config).is_err(), "{url}");
        }
        config.url = "https://home.example.org".into();
        let apps = ["photos".into(), "mail".into()];
        assert_eq!(
            policy.domains(&config, &apps).unwrap(),
            [
                "home.example.org",
                "mail.home.example.org",
                "photos.home.example.org"
            ]
        );
        assert!(policy.domains(&config, &["../../name".into()]).is_err());
        assert!(policy.domains(&config, &vec!["app".into(); 100]).is_err());
        config.listen.set_ip([0, 0, 0, 0].into());
        assert!(policy.validate(&config).is_err());
        policy.mode = "disabled".into();
        assert!(policy.validate(&config).is_ok());
    }

    #[test]
    fn local_https_requires_a_separate_unprivileged_port() {
        let config = Config {
            url: "https://home.test:8443".into(),
            ..Config::default()
        };
        let mut policy = HttpsPolicy {
            mode: "local".into(),
            ..HttpsPolicy::default()
        };
        assert!(policy.validate(&config).is_ok());
        for bad_port in [0, 443, 7474, 9443] {
            policy.port = bad_port;
            assert!(policy.validate(&config).is_err());
        }
    }
}

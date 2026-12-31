//! Which names lead where.
use trine_core::{config::Config, manifest::is_name};

pub struct Site {
    /// Where the owner opens the dashboard.
    pub url: String,
    /// The box's own names, each with its port as a browser sends it.
    names: Vec<Name>,
}
struct Name {
    scheme: &'static str,
    host: String,
}
#[derive(Debug, PartialEq)]
pub enum Place {
    Dashboard {
        /// The only origin that may use `/api` in a browser.
        origin: String,
    },
    App {
        app: String,
        scheme: &'static str,
        dashboard: String,
    },
}
impl Site {
    pub fn new(config: &Config) -> Self {
        let (scheme, host) = match config.url.split_once("://") {
            Some(("https", host)) => ("https", host),
            Some((_, host)) => ("http", host),
            None => ("http", config.url.as_str()),
        };
        let port = config.listen.port();
        let mut names = vec![Name {
            scheme,
            host: plain(scheme, host),
        }];
        for local in ["localhost", "127.0.0.1", "[::1]"] {
            let host = plain("http", &format!("{local}:{port}"));
            if names[0].host != host {
                names.push(Name {
                    scheme: "http",
                    host,
                });
            }
        }
        Self {
            url: config.url.clone(),
            names,
        }
    }
    /// The app's own address, as [`Config::app_url`] has it.
    pub fn app_url(&self, app: &str) -> String {
        let (scheme, host) = self.url.split_once("://").unwrap_or(("http", &self.url));
        format!("{scheme}://{app}.{host}")
    }
    pub fn place(&self, host: &str) -> Option<Place> {
        self.names.iter().find_map(|name| {
            let host = plain(name.scheme, host);
            let origin = format!("{}://{}", name.scheme, name.host);
            if host == name.host {
                return Some(Place::Dashboard { origin });
            }
            let app = host.strip_suffix(&name.host)?.strip_suffix('.')?;
            is_name(app).then(|| Place::App {
                app: app.into(),
                scheme: name.scheme,
                dashboard: origin,
            })
        })
    }
}
/// Lowercase, without the port that goes without saying.
fn plain(scheme: &str, host: &str) -> String {
    let usual = if scheme == "https" { ":443" } else { ":80" };
    let host = host.to_ascii_lowercase();
    host.strip_suffix(usual).unwrap_or(&host).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn site(url: &str) -> Site {
        Site::new(&Config {
            url: url.into(),
            ..Config::default()
        })
    }
    fn is_dashboard(site: &Site, host: &str) -> bool {
        matches!(site.place(host), Some(Place::Dashboard { .. }))
    }
    #[test]
    fn the_box_answers_to_its_own_names_only() {
        let site = site("https://home.example.org");
        for host in [
            "home.example.org",
            "HOME.example.org:443",
            "localhost:7474",
            "127.0.0.1:7474",
            "[::1]:7474",
        ] {
            assert!(is_dashboard(&site, host), "{host}");
        }
        for host in [
            "example.org",
            "evil.example.com",
            "evilhome.example.org",
            "home.example.org.evil.com",
            "home.example.org:80",
            "localhost",
            "localhost:80",
            "192.168.1.5:7474",
            "a.b.home.example.org",
            "Bad_name.home.example.org",
            "",
        ] {
            assert_eq!(site.place(host), None, "{host}");
        }
    }
    #[test]
    fn an_app_is_one_name_below() {
        assert_eq!(
            site("https://home.example.org").place("git.home.example.org"),
            Some(Place::App {
                app: "git".into(),
                scheme: "https",
                dashboard: "https://home.example.org".into()
            })
        );
        assert_eq!(
            site("http://localhost:7474").place("git.localhost:7474"),
            Some(Place::App {
                app: "git".into(),
                scheme: "http",
                dashboard: "http://localhost:7474".into()
            })
        );
    }
}

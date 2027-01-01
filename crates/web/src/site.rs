//! Which names lead where.
use std::sync::{PoisonError, RwLock, RwLockReadGuard};
use trine_core::{address::Address, manifest::is_name};

/// The engine says where the server is, also while it runs.
pub struct Site {
    port: u16,
    now: RwLock<Names>,
}
struct Names {
    /// Where the owner opens the dashboard.
    url: String,
    /// The box's own names, each with its port as a browser sends it.
    all: Vec<Name>,
}
#[derive(PartialEq)]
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
impl Names {
    fn new(url: &str, port: u16, serve: &[Address]) -> Self {
        let here = ["localhost", "127.0.0.1", "[::1]"].map(|host| format!("http://{host}:{port}"));
        let mut all = vec![];
        for url in [url.to_owned()]
            .into_iter()
            .chain(here)
            .chain(serve.iter().map(Address::url))
        {
            let (scheme, host) = match url.split_once("://") {
                Some(("https", host)) => ("https", host),
                Some((_, host)) => ("http", host),
                None => continue,
            };
            let host = plain(scheme, host);
            let name = Name { scheme, host };
            if !all.contains(&name) {
                all.push(name);
            }
        }
        Self {
            url: url.into(),
            all,
        }
    }
}
impl Site {
    /// Only the server itself opens it, until the engine says more.
    pub fn new(port: u16) -> Self {
        let here = Names::new(&format!("http://localhost:{port}"), port, &[]);
        Self {
            port,
            now: RwLock::new(here),
        }
    }
    /// At `url`, and also at the ones that are still to become that.
    pub fn update(&self, url: &str, serve: &[Address]) {
        let new = Names::new(url, self.port, serve);
        *self.now.write().unwrap_or_else(PoisonError::into_inner) = new;
    }
    fn now(&self) -> RwLockReadGuard<'_, Names> {
        self.now.read().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn url(&self) -> String {
        self.now().url.clone()
    }
    /// The app's own address, as `Config::app_url` has it.
    pub fn app_url(&self, app: &str) -> String {
        self.url().replacen("://", &format!("://{app}."), 1)
    }
    pub fn place(&self, host: &str) -> Option<Place> {
        self.now().all.iter().find_map(|name| {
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
        let site = Site::new(7474);
        site.update(url, &[]);
        site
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
    fn it_moves_when_the_engine_says_so_and_answers_at_both_until_then() {
        let coming = Address::read("ana.duckdns.org", false, Some(8443)).unwrap();
        let coming = coming.as_slice();
        let site = Site::new(7474);
        assert!(!is_dashboard(&site, "ana.duckdns.org:8443"));
        site.update("http://localhost:7474", coming);
        assert!(is_dashboard(&site, "ana.duckdns.org:8443"));
        assert!(!is_dashboard(&site, "ana.duckdns.org"));
        assert_eq!(site.app_url("git"), "http://git.localhost:7474");
        site.update("https://ana.duckdns.org:8443", coming);
        assert_eq!(site.app_url("git"), "https://git.ana.duckdns.org:8443");
        assert!(is_dashboard(&site, "localhost:7474"));
        site.update("http://localhost:7474", &[]);
        assert!(!is_dashboard(&site, "ana.duckdns.org:8443"));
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

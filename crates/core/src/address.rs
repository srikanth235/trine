//! The server's own address, where people open the dashboard and the apps. It is a name that the
//! owner chose, and a change gives it to the server like anything else.
use crate::manifest::is_name;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    net::{IpAddr, Ipv4Addr, UdpSocket},
};

/// Names below this one are free. Who has the token says where each of them leads.
pub const FREE: &str = ".duckdns.org";
/// The address without one: only this server opens it.
pub const HERE: &str = "localhost";

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    /// Such as `ana.duckdns.org`. Each app is one name below.
    pub name: String,
    /// The one that browsers ask at.
    pub port: u16,
    /// The owner's own web proxy answers there, and not Trine.
    pub proxy: bool,
    /// What lets Trine say where the name leads. Empty with a proxy.
    pub token: String,
}
impl Address {
    /// `None` is [`HERE`].
    pub fn read(name: &str, proxy: bool, port: Option<u16>) -> Result<Option<Self>, String> {
        if name == HERE {
            return match (proxy, port) {
                (false, None) => Ok(None),
                _ => Err("`localhost` takes no port and no proxy.".into()),
            };
        }
        let label = |s: &str| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        let top = name.rsplit('.').next().unwrap_or_default();
        // An app's name has at most 32 letters, and a dot after it.
        let named = name.contains('.')
            && name.len() <= 220
            && name.split('.').all(label)
            && top.bytes().any(|b| b.is_ascii_lowercase());
        if !named {
            return Err(
                "Use a name such as ana.duckdns.org: lowercase, without https:// or a path.".into(),
            );
        }
        let free = name.strip_suffix(FREE).is_some_and(label);
        if !proxy && !free {
            return Err(format!(
                "Trine can look after a free name such as ana{FREE}. For `{name}`, a web proxy of your own has to answer there and pass it on: say so with `proxy`."
            ));
        }
        if port == Some(0) {
            return Err("Port 0 can't be opened.".into());
        }
        Ok(Some(Self {
            name: name.into(),
            port: port.unwrap_or(443),
            proxy,
            token: String::new(),
        }))
    }
    pub fn url(&self) -> String {
        match self.port {
            443 => format!("https://{}", self.name),
            port => format!("https://{}:{port}", self.name),
        }
    }
    /// The name at DuckDNS.
    pub fn free(&self) -> &str {
        self.name.strip_suffix(FREE).unwrap_or(&self.name)
    }
}

/// How it goes with an address that Trine answers at itself. The web server says this.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Served {
    pub name: String,
    pub port: u16,
    /// It answers there, with a certificate that browsers trust.
    pub ready: bool,
    /// Where the name leads: to this server on the home network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leads_to: Option<Ipv4Addr>,
    /// Whether this server finds itself there. Some routers hide names that lead home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found: Option<bool>,
    /// When the certificate ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
    /// What it waits for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// What only the owner can put right.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Since when it has a problem, or isn't found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
}

/// Whether someone at this address is at home. Nobody else gets an answer. A router that passes
/// strangers on under its own address would let them in, so nothing asks the owner to open a port.
pub fn is_at_home(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}
/// This server's address on the network that leads out. Nothing is sent to ask for it.
pub fn here() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // RFC 5737 keeps this address for documents.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if ip.is_private() => Some(ip),
        _ => None,
    }
}
/// What this program was told about getting out of a network with a proxy, and whom to trust there. For
/// programs that it starts without the rest of its environment.
pub fn way_out() -> impl Iterator<Item = (&'static str, OsString)> {
    let names = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ];
    names
        .into_iter()
        .filter_map(|name| Some((name, std::env::var_os(name)?)))
}
/// All names that it answers to, for apps that look for each other there.
pub fn names<'a>(address: &str, apps: impl Iterator<Item = &'a String>) -> Vec<String> {
    let below = apps.filter(|app| is_name(app));
    let below = below.map(|app| format!("{app}.{address}"));
    std::iter::once(address.to_owned()).chain(below).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trine_serves_free_names_and_a_proxy_serves_any() {
        let read = |name, proxy, port| Address::read(name, proxy, port);
        assert_eq!(read("localhost", false, None), Ok(None));
        assert!(read("localhost", false, Some(443)).is_err());
        let url = |address: Option<Address>| address.unwrap().url();
        let free = read("ana.duckdns.org", false, None).unwrap();
        assert_eq!(free.as_ref().unwrap().free(), "ana");
        assert_eq!(url(free), "https://ana.duckdns.org");
        let other = read("ana.duckdns.org", false, Some(8443)).unwrap();
        assert_eq!(url(other), "https://ana.duckdns.org:8443");
        let own = read("home.example.org", true, None).unwrap();
        assert_eq!(url(own), "https://home.example.org");
        assert!(read("ana.duckdns.org", true, None).is_ok());
        for wrong in [
            "home.example.org",
            "duckdns.org",
            "a.b.duckdns.org",
            "ana",
            "",
            "https://ana.duckdns.org",
            "ana.duckdns.org/x",
            "ana.duckdns.org:443",
            "Ana.duckdns.org",
            "-a.duckdns.org",
            "a_b.duckdns.org",
            "*.duckdns.org",
            "192.168.1.20",
        ] {
            assert!(read(wrong, false, None).is_err(), "{wrong}");
        }
        for wrong in ["192.168.1.20", "home", "home.example.org/", ""] {
            assert!(read(wrong, true, None).is_err(), "{wrong}");
        }
        assert!(read("ana.duckdns.org", false, Some(0)).is_err());
    }
    #[test]
    fn only_addresses_of_a_home_network_are_at_home() {
        let home = |ip: &str| is_at_home(ip.parse().unwrap());
        for ip in [
            "127.0.0.1",
            "192.168.1.20",
            "10.0.0.7",
            "172.17.0.1",
            "169.254.3.4",
            "::1",
            "::ffff:192.168.1.20",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(home(ip), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "0.0.0.0",
            "2001:db8::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!home(ip), "{ip}");
        }
    }
}

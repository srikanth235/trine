//! How the host, the runner and the program inside a VM talk.
//!
//! A guest has no network card. Everything goes through numbered vsock ports, each of which is a
//! Unix socket on the host.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, BufReader, Read, Write},
    net::Ipv4Addr,
    os::unix::net::UnixStream,
    time::Duration,
};

/// Guest to host. The guest connects once at start and reads a JSON [`Guest`] until the end.
pub const CONFIG_PORT: u32 = 1;
/// Guest to host. The guest sends one [`Dial`] line of JSON and reads one [`Dialled`] line.
/// After `ok`, the connection is the stream itself. For UDP it carries [datagrams](crate::packets).
pub const DIAL_PORT: u32 = 2;
/// Host to guest. One [`Ask`] line of JSON in, one JSON line out.
pub const CONTROL_PORT: u32 = 3;
/// Host to guest. Reaches the app's web page.
pub const WEB_PORT: u32 = 4;
/// Host to guest. Port `STREAM_BASE + n` reaches TCP port `n` on the guest's loopback.
pub const STREAM_BASE: u32 = 0x1_0000;
/// Host to guest, for devices at home. Port `HOME_BASE + n` reaches TCP port `n`, after the
/// [device](crate::packets::device) that calls. `HOME_UDP_BASE + n` carries the
/// [datagrams](crate::packets) of all devices to and from UDP port `n`.
pub const HOME_BASE: u32 = 0x2_0000;
pub const HOME_UDP_BASE: u32 = 0x3_0000;

// The sockets in an app's runtime folder. Each of the two folders belongs to the only group that may
// connect to what is in it.
/// The [`WEB_PORT`], for the web server.
pub const WEB_SOCKET: &str = "web/port.sock";
/// The [`CONTROL_PORT`], for root and the runner itself.
pub const CONTROL_SOCKET: &str = "control.sock";
/// A published port, for the outbound proxy.
pub fn shared_socket(port: u16) -> String {
    format!("shared/port-{port}.sock")
}
/// Where the outbound proxy passes on what devices at home send to one of the app's own ports.
pub fn home_socket(inside: u16, udp: bool) -> String {
    let udp = if udp { "-udp" } else { "" };
    format!("shared/home-{inside}{udp}.sock")
}

/// Written by the engine and read by the runner, as JSON. It holds secrets, so what hands it on is
/// only ever root's: systemd, or a Mac's keeper.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub app: String,
    pub cpus: u8,
    pub memory_mib: u32,
    pub kernel: String,
    pub initramfs: String,
    /// Read-only squashfs images, in the order the guest sees them: `/dev/vda`, `/dev/vdb`…
    pub images: Vec<String>,
    /// The writable ext4 disk. It comes after the images.
    pub disk: String,
    /// The outbound proxy's socket on the host. Absent when the app may not reach anything.
    pub dial: Option<String>,
    /// Folders on the host, in the order of their tags: see [`tag`].
    #[serde(default)]
    pub folders: Vec<Shared>,
    pub guest: Guest,
}
/// A folder on the host that the app can open.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    /// Where its files are.
    pub from: String,
    /// Where the program that runs the app finds them.
    pub path: String,
    pub write: bool,
}
/// What the guest calls the shared folder at this index.
pub fn tag(index: usize) -> String {
    format!("folder-{index}")
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Guest {
    pub hostname: String,
    /// The TCP port of the app's web page.
    pub web: Option<u16>,
    /// TCP ports other apps may use.
    pub publish: Vec<u16>,
    /// Started in this order.
    pub services: Vec<Service>,
    /// What the app may reach. The guest uses this to answer names; the host enforces it.
    pub reach: Vec<Reach>,
    /// Where devices at home find it.
    #[serde(default)]
    pub answers: Vec<Answer>,
    /// The files written into each service before it starts, by service name.
    #[serde(default)]
    pub files: Vec<File>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub name: String,
    /// Index into [`Machine::images`].
    pub image: usize,
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    /// As the image spells it: `name`, `uid`, `name:group` or `uid:gid`. Empty means root.
    pub user: String,
    /// Absolute paths kept on the disk. Everything else a service writes is gone at the next start.
    pub data: Vec<String>,
    /// Shared folders, by the absolute path where it finds them.
    #[serde(default)]
    pub folders: BTreeMap<String, Mount>,
    /// The next service waits until this TCP port accepts a connection.
    pub ready: Option<u16>,
    /// The signal that asks it to end.
    pub stop_signal: i32,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    /// Index into [`Machine::folders`].
    pub folder: usize,
    pub write: bool,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub service: String,
    pub path: String,
    pub text: String,
}
/// A provider's public web address. An approved consumer may use it as well as
/// `<service>.trine.internal`. Over plain HTTP both lead to the same shared socket. Over HTTPS this
/// one leads to where a browser goes, since the provider itself has no certificate for the name.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Alias {
    pub host: String,
    pub port: u16,
    /// Whether the address is HTTPS.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tls: bool,
}
/// One thing an app may reach.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[serde(tag = "to", rename_all = "lowercase")]
pub enum Reach {
    /// A public address. `*` is any public host.
    Host { host: String, port: u16 },
    /// Another app's shared port, reached by the name `<service>.trine.internal`.
    App {
        service: String,
        port: u16,
        /// The provider's public web `(host, port)`, when it has a page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alias: Option<Alias>,
    },
    /// A device in the home network.
    Home {
        address: Ipv4Addr,
        port: u16,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        udp: bool,
    },
}
/// A port where devices at home find the app, at the server's own address.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Answer {
    pub port: u16,
    /// The app's own port for it.
    pub inside: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub udp: bool,
}
impl Answer {
    /// The app's own ports, and whether each is a UDP one. Several at home can lead to the same.
    pub fn insides(answers: &[Self]) -> BTreeSet<(u16, bool)> {
        answers.iter().map(|a| (a.inside, a.udp)).collect()
    }
}

impl Reach {
    /// The shared port an approved `uses` link opens, with the provider's web alias if it has one.
    pub fn app(service: impl Into<String>, port: u16, alias: Option<Alias>) -> Self {
        Self::App {
            service: service.into(),
            port,
            alias,
        }
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Dial {
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub udp: bool,
}
impl Dial {
    /// Asks the proxy for this. Afterwards the stream is the connection.
    pub fn through(&self, mut proxy: UnixStream) -> io::Result<UnixStream> {
        // The proxy may have to look for a name, and try several addresses.
        proxy.set_read_timeout(Some(Duration::from_secs(45)))?;
        proxy.set_write_timeout(Some(Duration::from_secs(10)))?;
        writeln!(proxy, "{}", serde_json::to_string(self)?)?;
        let mut line = String::new();
        // Not a byte further than the line, since the connection itself comes next.
        BufReader::with_capacity(1, (&proxy).take(4096)).read_line(&mut line)?;
        let answer: Dialled = serde_json::from_str(&line)?;
        if answer.ok {
            return Ok(proxy);
        }
        let why = answer.error.unwrap_or_default();
        Err(io::Error::other(format!(
            "{}:{}: {why}",
            self.host, self.port
        )))
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Dialled {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "ask", rename_all = "lowercase")]
pub enum Ask {
    /// A guest's clock stands still while its host sleeps, so each question brings the time in
    /// seconds since 1970.
    Status { now: i64 },
    /// Stops the services in reverse order, unmounts the disk and powers off.
    /// The reply comes first.
    Stop,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Vitals {
    pub services: Vec<Vital>,
    pub memory_total_kib: u64,
    pub memory_available_kib: u64,
    pub disk_total_mib: u64,
    pub disk_free_mib: u64,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "manifest", derive(schemars::JsonSchema))]
pub struct Vital {
    pub name: String,
    pub running: bool,
    pub ready: bool,
    /// How often the guest has started it again after it ended by itself.
    pub restarts: u32,
    /// The last exit code, or 128 plus the signal.
    pub exit: Option<i32>,
}

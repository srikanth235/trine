//! What an app shares with the rest of the home: folders that other apps can have too, and the
//! devices in the home network.
use crate::{
    config::DRIVE,
    manifest::{DNS_PORT, Manifest, Size, is_name, is_path},
    vm::{Answer, Reach},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, net::Ipv4Addr};

/// A folder outside the app's own disk. Apps that name the same one share it.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    /// On this server, with room for this much. It only grows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    /// Instead: a folder at the top of a drive, such as `drive:1A2B-3C4D/Films`. `drives` lists
    /// the drives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The app may also add, change and delete what is in there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub write: bool,
    /// Whether the backup has it. One on a drive is never in there.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub backup: bool,
}
fn yes() -> bool {
    true
}
fn is_yes(backup: &bool) -> bool {
    *backup
}
/// A folder on this server goes by this and its name wherever an app's name could stand, such as in
/// the backup. No app has a colon in its name.
const SHARED: &str = "folder:";

pub fn shared(folder: &str) -> String {
    format!("{SHARED}{folder}")
}
/// The folder that it stands for, if it isn't an app.
pub fn is_shared(name: &str) -> Option<&str> {
    name.strip_prefix(SHARED).filter(|name| is_name(name))
}
/// Smaller ones have no room for anything beside their files.
pub fn is_size(size: Size) -> bool {
    (64..=16_777_216).contains(&size.mib)
}
/// Where a folder's files are.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// On this server, by the folder's name.
    Here(String),
    /// At the top of a drive, by the drive's id. An app that may change a folder could put a link in
    /// the place of one further down.
    Drive { id: String, folder: String },
}
impl Folder {
    /// A checked folder is always somewhere.
    pub fn place(&self, name: &str) -> Place {
        match self.from.as_deref().and_then(on_a_drive) {
            Some((id, folder)) => Place::Drive {
                id: id.into(),
                folder: folder.into(),
            },
            None => Place::Here(name.into()),
        }
    }
}
/// What an id looks like: `1A2B-3C4D`, or the longer kind of a Linux filesystem.
pub fn is_drive(id: &str) -> bool {
    (4..=40).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !id.starts_with('-')
}
fn on_a_drive(from: &str) -> Option<(&str, &str)> {
    let (id, folder) = from.strip_prefix(DRIVE)?.split_once('/')?;
    let good = is_drive(id) && !folder.contains('/') && is_path(&format!("/{folder}"));
    good.then_some((id, folder))
}

/// The devices in the home network that it has to do with. Without this it has none.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Home {
    /// Devices it may reach, each with a port: `192.168.1.20:443`, or `192.168.1.20:6668/udp`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reach: Vec<String>,
    /// Ports where devices at home find it, at this server's address. `53:5300/udp` passes what
    /// comes to port 53 on to port 5300 of the app.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answer: Vec<String>,
}
impl Home {
    pub fn is_empty(&self) -> bool {
        self.reach.is_empty() && self.answer.is_empty()
    }
    pub fn devices(&self) -> Result<Vec<Reach>, String> {
        let read = |entry: &String| {
            let (at, udp) = protocol(entry);
            let (address, port) = at.split_once(':')?;
            let address: Ipv4Addr = address.parse().ok()?;
            let port = number(port)?;
            address
                .is_private()
                .then_some(Reach::Home { address, port, udp })
        };
        each(&self.reach, |entry| {
            read(entry).ok_or_else(|| {
                format!(
                    "`home.reach` has \"{entry}\". Write a device's address in the home network with a port, such as 192.168.1.20:443, or 192.168.1.20:6668/udp."
                )
            })
        })
    }
    pub fn answers(&self) -> Result<Vec<Answer>, String> {
        let read = |entry: &String| {
            let (ports, udp) = protocol(entry);
            let (port, inside) = ports.split_once(':').unwrap_or((ports, ports));
            let (port, inside) = (number(port)?, number(inside)?);
            (inside != DNS_PORT).then_some(Answer { port, inside, udp })
        };
        each(&self.answer, |entry| {
            read(entry).ok_or_else(|| {
                format!(
                    "`home.answer` has \"{entry}\". Write the port at home and the app's own, such as 8883, 53:5300 or 53:5300/udp. The app's own can't be 53."
                )
            })
        })
    }
}
fn protocol(entry: &str) -> (&str, bool) {
    entry
        .strip_suffix("/udp")
        .map_or((entry, false), |at| (at, true))
}
/// As people write it, so that each port has one spelling.
fn number(port: &str) -> Option<u16> {
    let number: u16 = port.parse().ok().filter(|n| *n > 0)?;
    (number.to_string() == port).then_some(number)
}
fn each<T>(
    entries: &[String],
    read: impl FnMut(&String) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    entries.iter().map(read).collect()
}

impl Manifest {
    pub(crate) fn check_home(&self) -> Result<(), String> {
        let ensure = |ok: bool, message: String| if ok { Ok(()) } else { Err(message) };
        for (name, folder) in &self.folders {
            ensure(
                is_name(name),
                format!("\"{name}\" can't be the name of a shared folder."),
            )?;
            ensure(
                folder.size.is_some() != folder.from.is_some(),
                format!(
                    "The folder `{name}` needs either `size`, for one on this server, or `from`, for one on a drive."
                ),
            )?;
            ensure(
                folder.size.is_none_or(is_size),
                format!("The folder `{name}` must have between 64M and 16384G."),
            )?;
            ensure(
                folder
                    .from
                    .as_deref()
                    .is_none_or(|f| on_a_drive(f).is_some()),
                format!(
                    "`from` of the folder `{name}` must name a drive and a folder at its top, such as {DRIVE}1A2B-3C4D/Films. `drives` lists them."
                ),
            )?;
            ensure(
                folder.backup || folder.from.is_none(),
                format!(
                    "The folder `{name}` is on a drive, which is never in the backup. Leave out `backup`."
                ),
            )?;
            ensure(
                self.services
                    .values()
                    .any(|s| s.folders.values().any(|n| n == name)),
                format!(
                    "No service uses the folder `{name}`. Add `folders = {{ \"/path\" = \"{name}\" }}` to one."
                ),
            )?;
        }
        for name in self.services.values().flat_map(|s| s.folders.values()) {
            ensure(
                self.folders.contains_key(name),
                format!("A service uses the folder `{name}`, which `[folders]` doesn't have."),
            )?;
        }
        let (devices, answers) = (self.home.devices()?, self.home.answers()?);
        let different: BTreeSet<_> = devices.iter().collect();
        ensure(
            different.len() == devices.len(),
            "`home.reach` has something twice.".into(),
        )?;
        let different: BTreeSet<_> = answers.iter().map(|a| (a.port, a.udp)).collect();
        ensure(
            different.len() == answers.len(),
            "`home.answer` has a port twice.".into(),
        )?;
        // Inside the app, each device's address leads out. Its own programs listen on all of them.
        for device in &devices {
            let Reach::Home { port, udp, .. } = device else {
                continue;
            };
            let own = self.web.iter().map(|web| web.port);
            let own = own
                .chain(self.network.provides.values().copied())
                .chain(self.services.values().filter_map(|s| s.ready))
                .map(|port| (port, false))
                .chain(answers.iter().map(|a| (a.inside, a.udp)));
            ensure(
                !own.into_iter().any(|own| own == (*port, *udp)),
                format!(
                    "It can't reach port {port} of a device, because it uses that port itself. Have the app use another one."
                ),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYER: &str = r#"
name = "player"
title = "Player"
about = "Plays music."
memory = "256M"
disk = "1G"
web = { port = 4533 }

[folders]
music = { size = "20G" }
films = { from = "drive:1A2B-3C4D/Our films", write = true }

[home]
reach = ["192.168.1.20:443", "10.0.0.7:6668/udp"]
answer = ["8883", "53:5300", "53:5300/udp"]

[services.app]
image = "docker.io/library/player:1"
data = ["/data"]
folders = { "/music" = "music", "/films" = "films" }
"#;

    #[test]
    fn an_app_names_shared_folders_and_devices_at_home() {
        let app = Manifest::parse(PLAYER).unwrap();
        assert_eq!(Manifest::parse(&app.to_toml()).unwrap(), app);
        let place = |name: &str| app.folders[name].place(name);
        assert_eq!(place("music"), Place::Here("music".into()));
        assert!(app.folders["music"].backup && !app.folders["music"].write);
        let films = Place::Drive {
            id: "1A2B-3C4D".into(),
            folder: "Our films".into(),
        };
        assert_eq!(place("films"), films);
        let device = |address: [u8; 4], port, udp| Reach::Home {
            address: address.into(),
            port,
            udp,
        };
        let devices = [
            device([192, 168, 1, 20], 443, false),
            device([10, 0, 0, 7], 6668, true),
        ];
        assert_eq!(app.home.devices().unwrap(), devices);
        let answer = |port, inside, udp| Answer { port, inside, udp };
        let answers = [
            answer(8883, 8883, false),
            answer(53, 5300, false),
            answer(53, 5300, true),
        ];
        assert_eq!(app.home.answers().unwrap(), answers);
    }
    #[test]
    fn mistakes_about_folders_and_the_home_network_are_explained() {
        for (from, to, says) in [
            (
                "size = \"20G\"",
                "size = \"20G\", from = \"drive:1A2B-3C4D/Music\"",
                "either `size`",
            ),
            ("{ size = \"20G\" }", "{}", "either `size`"),
            ("{ size = \"20G\" }", "{ size = \"1M\" }", "between 64M"),
            (
                "music = { size",
                "Music = { size",
                "name of a shared folder",
            ),
            ("3C4D/Our films", "3C4D", "a folder at its top"),
            ("3C4D/Our films", "3C4D/", "a folder at its top"),
            ("3C4D/Our films", "3C4D/..", "a folder at its top"),
            (
                "3C4D/Our films",
                "3C4D/Our films/Old",
                "a folder at its top",
            ),
            (
                "drive:1A2B-3C4D/Our films",
                "/mnt/usb/films",
                "a folder at its top",
            ),
            ("write = true", "backup = false", "never in the backup"),
            (
                "\"/films\" = \"films\"",
                "\"/films\" = \"music\"",
                "No service uses",
            ),
            (
                "\"/films\" = \"films\"",
                "\"/films\" = \"films\", \"/x\" = \"books\"",
                "doesn't have",
            ),
            ("\"/films\" = ", "\"films\" = ", "absolute"),
            ("\"/films\" = ", "\"/data/films\" = ", "inside each other"),
            ("\"/films\" = ", "\"/music/films\" = ", "inside each other"),
            ("192.168.1.20:443", "192.168.1.20", "with a port"),
            ("192.168.1.20:443", "8.8.8.8:443", "home network"),
            ("192.168.1.20:443", "127.0.0.1:443", "home network"),
            ("192.168.1.20:443", "192.168.1.20:0443", "home network"),
            ("192.168.1.20:443", "printer.lan:443", "home network"),
            (
                "192.168.1.20:443",
                "192.168.1.20:4533",
                "uses that port itself",
            ),
            (
                "10.0.0.7:6668/udp",
                "10.0.0.7:5300/udp",
                "uses that port itself",
            ),
            ("10.0.0.7:6668/udp", "192.168.1.20:443", "twice"),
            ("\"8883\"", "\"53\"", "can't be 53"),
            ("\"8883\"", "\"53:8883\"", "port twice"),
            ("\"8883\"", "\"0:8883\"", "port at home"),
            ("\"8883\"", "\"8883/tcp\"", "port at home"),
        ] {
            assert!(PLAYER.contains(from), "{from}");
            let error = Manifest::parse(&PLAYER.replacen(from, to, 1)).unwrap_err();
            assert!(error.contains(says), "{to}: {error}");
        }
        // The other protocol is another port.
        assert!(Manifest::parse(&PLAYER.replace("7:6668/udp", "7:8883/udp")).is_ok());
    }
}

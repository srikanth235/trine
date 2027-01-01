//! `app.toml`: everything Trine knows about an app.
use crate::{
    home::{Folder, Home},
    vm::Reach,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Lowercase letters, digits and dashes. It is the app's name everywhere, including its address.
    pub name: String,
    pub title: String,
    /// One sentence for the app list.
    pub about: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    /// Shown to the owner after installing: how to sign in the first time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_use: Option<String>,
    pub memory: Size,
    pub disk: Size,
    #[serde(default = "one")]
    pub cpus: u8,
    /// The web page people open, if the app has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<Web>,
    /// Who opens its page. Without it, whoever reaches the page does, or the app asks by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<SignIn>,
    #[serde(default)]
    pub network: Network,
    #[serde(default, skip_serializing_if = "Home::is_empty")]
    pub home: Home,
    /// Folders that it can share with other apps, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: BTreeMap<String, Folder>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, Secret>,
    pub services: BTreeMap<String, Service>,
}
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Web {
    pub port: u16,
    /// Answers below 400 when the app is healthy.
    #[serde(default = "root", skip_serializing_if = "is_root")]
    pub health: String,
    /// When its page doesn't work at an `http://` address. It informs, and blocks nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_https: Option<NeedsHttps>,
}
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NeedsHttps {
    /// The page itself refuses `http://`, wherever it is opened.
    Always,
    /// The page uses what browsers keep for secure pages. They count `*.localhost` as secure.
    ExceptLocalhost,
}
/// People open the app with the one sign-in they have for this server, which Pocket ID keeps.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    /// For an app that knows OpenID Connect: where on its page people come back to, such as
    /// `/oauth2/callback`. An address of its phone or computer app works too. Its client id is the app's
    /// name, `{{sign_in.url}}` the issuer and `{{secret.sign_in}}` its client secret. An app without that
    /// secret has to use PKCE, which one that signs in from the browser does.
    /// Without any, Trine asks people to sign in before they get to the page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub callbacks: Vec<String>,
    #[serde(default = "household")]
    pub who: Vec<Role>,
    /// The app makes the first person who signs in its administrator. Until an admin has, nobody
    /// else can.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_is_admin: bool,
}
/// What a person is to this server.
#[derive(
    Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Runs things, and is an administrator in the apps that can be told so.
    Admin,
    /// Uses the apps.
    Member,
    /// Only opens the apps that say so.
    Viewer,
}
impl Role {
    pub const ALL: [Self; 3] = [Self::Admin, Self::Member, Self::Viewer];
    /// The group that apps are told.
    pub fn group(self) -> &'static str {
        match self {
            Self::Admin => "admins",
            Self::Member => "members",
            Self::Viewer => "viewers",
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
            Self::Viewer => "viewer",
        }
    }
    pub fn with_article(self) -> &'static str {
        match self {
            Self::Admin => "an admin",
            Self::Member => "a member",
            Self::Viewer => "a viewer",
        }
    }
}
fn household() -> Vec<Role> {
    vec![Role::Admin, Role::Member]
}
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Network {
    /// `https` for any public site, or `host:port` for one place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outbound: Vec<String>,
    /// Ports other apps may use, by name: `smtp = 587`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provides: BTreeMap<String, u16>,
    /// Names other apps provide. Each is reached at `<name>.trine.internal`.
    /// When the provider has a web page, its public URL is reachable too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
}
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    /// Trine makes one of this many characters. Without it, the owner types the value in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generate: Option<u8>,
    /// What the owner is asked for, or what the value is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
}
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// `registry/repository:tag`, optionally with `@sha256:…`.
    pub image: String,
    /// Replaces the image's command, keeping its entrypoint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// `{{secret.name}}`, `{{url}}` and `{{sign_in.url}}` are filled in at each start.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Files written before the service starts, by absolute path. Filled in like `env`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
    /// Folders that are kept, backed up and restored. The rest starts fresh each time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<String>,
    /// Other folders it writes to, for an image that keeps settings or locks outside `/run` and
    /// `/tmp`. They are small and start fresh each time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scratch: Vec<String>,
    /// Where it finds the shared folders, by absolute path: `"/music" = "music"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: BTreeMap<String, String>,
    /// Services that must be ready first. Each is reachable by its name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// The service is ready when this port answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<u16>,
}
fn one() -> u8 {
    1
}
fn root() -> String {
    "/".into()
}
fn is_root(path: &str) -> bool {
    path == "/"
}

/// Written as `512M` or `2G`.
#[derive(JsonSchema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[schemars(with = "String")]
pub struct Size {
    pub mib: u32,
}
impl std::fmt::Display for Size {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.mib.is_multiple_of(1024) {
            write!(f, "{}G", self.mib / 1024)
        } else {
            write!(f, "{}M", self.mib)
        }
    }
}
impl std::str::FromStr for Size {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let mib = match (text.strip_suffix('M'), text.strip_suffix('G')) {
            (Some(n), _) => n.parse().ok(),
            (_, Some(n)) => n.parse::<u32>().ok().and_then(|n| n.checked_mul(1024)),
            _ => None,
        };
        mib.filter(|n| *n > 0)
            .map(|mib| Size { mib })
            .ok_or_else(|| format!("\"{text}\" is not a size. Write it like 512M or 2G."))
    }
}
impl Serialize for Size {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

pub fn is_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
/// Secret names become template words, so they use underscores.
fn is_key(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
pub(crate) fn is_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() > 1
        && path.len() < 256
        && !path.chars().any(char::is_control)
        && path[1..]
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}
fn is_host(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        && !host.bytes().all(|c| c.is_ascii_digit() || c == b'.')
}
/// Addresses the dashboard and Trine itself use.
const RESERVED: [&str; 5] = ["trine", "api", "www", "localhost", "internal"];
/// The guest listens here for names it answers itself.
pub(crate) const DNS_PORT: u16 = 53;

/// The app that knows the people of this server, and what it provides.
pub const PEOPLE: &str = "pocket-id";
/// The secret that an app shows Pocket ID.
pub const SIGN_IN: &str = "sign_in";

impl Network {
    /// Everything the app may reach on the internet. `uses` is resolved by the engine, which knows
    /// the other apps.
    pub fn hosts(&self) -> Result<Vec<Reach>, String> {
        self.outbound
            .iter()
            .map(|entry| {
                if entry == "https" {
                    return Ok(Reach::Host {
                        host: "*".into(),
                        port: 443,
                    });
                }
                entry
                    .rsplit_once(':')
                    .filter(|(host, _)| is_host(host))
                    .and_then(|(host, port)| Some((host, port.parse::<u16>().ok()?)))
                    .filter(|(_, port)| *port > 0)
                    .map(|(host, port)| Reach::Host {
                        host: host.to_ascii_lowercase(),
                        port,
                    })
                    .ok_or_else(|| {
                        format!("Outbound \"{entry}\" must be \"https\" or \"host:port\".")
                    })
            })
            .collect()
    }
}
impl SignIn {
    /// The app talks to Pocket ID itself. Otherwise Trine does, in front of it.
    pub fn is_its_own(&self) -> bool {
        !self.callbacks.is_empty()
    }
    fn check(&self, app: &Manifest) -> Result<(), String> {
        let ensure = |ok: bool, message: &str| if ok { Ok(()) } else { Err(message.into()) };
        ensure(
            app.name != PEOPLE,
            "Pocket ID is what the others sign in with, so it has no `sign_in` itself.",
        )?;
        ensure(
            app.name.len() > 1,
            "Pocket ID needs a longer app name: use at least 2 letters.",
        )?;
        ensure(
            app.web.is_some(),
            "`sign_in` is for an app with a web page: add `[web]`.",
        )?;
        ensure(
            self.callbacks.len() <= 8 && self.callbacks.iter().all(|at| is_callback(at)),
            "`sign_in.callbacks` must list paths such as /oauth2/callback, or addresses of the app's own phone or computer app such as app.example:///callback or http://127.0.0.1.",
        )?;
        let who = |i: usize| self.who[i + 1..].contains(&self.who[i]);
        ensure(
            !self.who.is_empty() && !(0..self.who.len()).any(who),
            "`sign_in.who` must name \"admin\", \"member\" or \"viewer\", each once.",
        )?;
        ensure(
            !self.first_is_admin || self.who.contains(&Role::Admin),
            "`sign_in.first_is_admin` needs \"admin\" in `sign_in.who`.",
        )?;
        let secret = app.secrets.get(SIGN_IN);
        ensure(
            secret.is_none_or(|s| s.generate.is_some_and(|n| n >= 32)),
            "The secret `sign_in` is what the app shows Pocket ID: use `sign_in = { generate = 32 }`.",
        )
    }
}
fn is_callback(at: &str) -> bool {
    let theirs = |(scheme, rest): (&str, &str)| {
        // On the computer where the browser is. Programs there take any port.
        let here = ["127.0.0.1", "localhost"];
        if scheme == "http" {
            return here.contains(&rest.split('/').next().unwrap_or_default());
        }
        // One of the two carries a name that its makers own, which no web page has.
        let host = rest.split('/').next().unwrap_or_default();
        (scheme.contains('.') || host.contains('.'))
            && !["https", "javascript", "data", "file", "blob"].contains(&scheme)
            && scheme.starts_with(|c: char| c.is_ascii_lowercase())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))
    };
    at.len() < 200
        && at
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"*\\?#".contains(&b))
        && (at.starts_with('/') && !at.starts_with("//")
            || at.split_once("://").is_some_and(theirs))
}
impl Manifest {
    /// Everything it uses of other apps.
    pub fn uses(&self) -> impl Iterator<Item = &str> {
        let own = &self.network.uses;
        let implied = self.sign_in.as_ref().is_some_and(SignIn::is_its_own)
            && !own.iter().any(|name| name == PEOPLE);
        own.iter()
            .map(String::as_str)
            .chain(implied.then_some(PEOPLE))
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 65536 {
            return Err("An app file may be at most 64 KiB.".into());
        }
        let manifest: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        manifest.check()?;
        Ok(manifest)
    }
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("a checked manifest is always valid TOML")
    }
    /// Says what is wrong in words an agent or a person can act on.
    pub fn check(&self) -> Result<(), String> {
        let ensure = |ok: bool, message: String| if ok { Ok(()) } else { Err(message) };
        ensure(
            is_name(&self.name) && !RESERVED.contains(&self.name.as_str()),
            format!(
                "\"{}\" can't be an app name. Use up to 32 lowercase letters, digits and dashes, starting with a letter.",
                self.name
            ),
        )?;
        for (what, text, max) in [
            ("title", Some(&self.title), 48),
            ("about", Some(&self.about), 160),
            ("first_use", self.first_use.as_ref(), 400),
            ("website", self.website.as_ref(), 200),
        ] {
            if let Some(text) = text {
                ensure(
                    !text.trim().is_empty()
                        && text.chars().count() <= max
                        && !text.chars().any(char::is_control),
                    format!("`{what}` must be one line of up to {max} characters."),
                )?;
            }
        }
        ensure(
            self.website
                .as_ref()
                .is_none_or(|w| w.starts_with("https://")),
            "`website` must start with https://.".into(),
        )?;
        ensure(
            (64..=65536).contains(&self.memory.mib),
            "`memory` must be between 64M and 64G.".into(),
        )?;
        ensure(
            (16..=2_097_152).contains(&self.disk.mib),
            "`disk` must be between 16M and 2048G.".into(),
        )?;
        ensure(
            (1..=16).contains(&self.cpus),
            "`cpus` must be between 1 and 16.".into(),
        )?;
        ensure(
            (1..=8).contains(&self.services.len()),
            "An app needs between 1 and 8 services.".into(),
        )?;
        if let Some(web) = &self.web {
            ensure(
                web.port > 0 && web.port != DNS_PORT,
                "`web.port` is not a usable port.".into(),
            )?;
            ensure(
                web.health.starts_with('/')
                    && web.health.len() < 200
                    && web.health.bytes().all(|b| b.is_ascii_graphic()),
                "`web.health` must be a path such as /health.".into(),
            )?;
        }
        if let Some(sign_in) = &self.sign_in {
            sign_in.check(self)?;
        }
        self.network.hosts()?;
        for name in self.network.provides.keys().chain(&self.network.uses) {
            ensure(
                is_name(name),
                format!("\"{name}\" can't be the name of a shared port."),
            )?;
        }
        ensure(
            self.name == PEOPLE || !self.network.provides.contains_key(PEOPLE),
            format!("Only the app `{PEOPLE}` can provide `{PEOPLE}`."),
        )?;
        ensure(
            self.network
                .uses
                .iter()
                .all(|u| !self.network.provides.contains_key(u)),
            "An app can't use what it provides itself.".into(),
        )?;
        for (name, secret) in &self.secrets {
            ensure(
                is_key(name),
                format!(
                    "\"{name}\" can't be a secret name. Use lowercase letters, digits and underscores."
                ),
            )?;
            ensure(
                secret.generate.is_none_or(|n| (16..=128).contains(&n)),
                format!("Secret `{name}` must generate between 16 and 128 characters."),
            )?;
            ensure(
                secret.generate.is_some() || secret.about.is_some(),
                format!(
                    "Secret `{name}` needs `generate`, or `about` to tell the owner what to enter."
                ),
            )?;
        }
        for (name, service) in &self.services {
            ensure(
                is_name(name),
                format!("\"{name}\" can't be a service name."),
            )?;
            service.check(name, self)?;
        }
        self.check_home()?;
        self.order().map(|_| ())
    }
    /// Service names, each after the ones it waits for.
    pub fn order(&self) -> Result<Vec<&str>, String> {
        let mut done: Vec<&str> = vec![];
        while done.len() < self.services.len() {
            let next = self.services.iter().find(|(name, service)| {
                !done.contains(&name.as_str())
                    && service.after.iter().all(|a| done.contains(&a.as_str()))
            });
            match next {
                Some((name, _)) => done.push(name),
                None => {
                    return Err("The services wait for each other in a circle.".into());
                }
            }
        }
        Ok(done)
    }
}
impl Manifest {
    /// Whether it is told where people open it, or where they sign in, when it starts.
    pub fn names_its_address(&self) -> bool {
        let texts = |s: &Service| {
            s.env
                .values()
                .chain(s.files.values())
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut texts = self.services.values().flat_map(texts);
        texts.any(|text| words(&text).any(|word| matches!(word, "url" | "sign_in.url")))
    }
    /// The image people think of as the app.
    pub fn main(&self) -> Option<Image> {
        let main = ["app", &self.name]
            .into_iter()
            .find(|name| self.services.contains_key(*name))
            .or_else(|| self.order().ok()?.last().copied())?;
        Image::parse(&self.services[main].image)
    }
}
impl Service {
    fn check(&self, name: &str, app: &Manifest) -> Result<(), String> {
        let ensure = |ok: bool, message: &str| {
            if ok {
                Ok(())
            } else {
                Err(format!("Service `{name}`: {message}"))
            }
        };
        ensure(
            Image::parse(&self.image).is_some(),
            "`image` must look like docker.io/library/postgres:17.",
        )?;
        ensure(
            self.data
                .iter()
                .chain(&self.scratch)
                .chain(self.folders.keys())
                .all(|path| is_path(path)),
            "`data`, `scratch` and `folders` must name absolute folders.",
        )?;
        let folders: Vec<_> = self
            .data
            .iter()
            .chain(&self.scratch)
            .chain(self.folders.keys())
            .collect();
        ensure(
            !folders.iter().enumerate().any(|(i, a)| {
                folders.iter().skip(i + 1).any(|b| {
                    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
                })
            }),
            "The folders in `data`, `scratch` and `folders` can't be inside each other.",
        )?;
        ensure(
            self.files.keys().all(|path| is_path(path)),
            "`files` must use absolute paths.",
        )?;
        ensure(
            !self.files.keys().any(|path| {
                let mut hides = self.scratch.iter().chain(self.folders.keys());
                hides.any(|folder| path.starts_with(&format!("{folder}/")))
            }),
            "`scratch` or `folders` hides a file from `files`. Use another folder for one of them.",
        )?;
        ensure(
            self.env.keys().all(|key| {
                !key.is_empty()
                    && !key.starts_with(|c: char| c.is_ascii_digit())
                    && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }),
            "`env` has a name that isn't letters, digits and underscores.",
        )?;
        ensure(
            self.env
                .values()
                .chain(&self.command)
                .all(|value| !value.contains('\0')),
            "a value contains a zero byte.",
        )?;
        ensure(
            !self.env.values().any(|v| v.contains(['\r', '\n'])),
            "`env` has a value of more than one line. Put it on one line, or in `files`.",
        )?;
        for after in &self.after {
            ensure(
                after != name && app.services.contains_key(after),
                &format!("`after` names \"{after}\", which is not another service."),
            )?;
        }
        ensure(
            !self.ready.is_some_and(|p| p == 0 || p == DNS_PORT),
            "`ready` is not a usable port.",
        )?;
        for text in self.env.values().chain(self.files.values()) {
            for word in words(text) {
                let known = word == "url"
                    || word == "sign_in.url"
                        && app.sign_in.as_ref().is_some_and(SignIn::is_its_own)
                    || word
                        .strip_prefix("secret.")
                        .is_some_and(|s| app.secrets.contains_key(s));
                ensure(
                    known,
                    &format!(
                        "{{{{{word}}}}} is not `url`, a secret this file declares, or `sign_in.url` with `sign_in.callbacks`."
                    ),
                )?;
            }
        }
        Ok(())
    }
}
/// The words between `{{` and `}}`.
pub fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split("{{")
        .skip(1)
        .filter_map(|rest| rest.split_once("}}"))
        .map(|(word, _)| word.trim())
}
/// Replaces each `{{word}}`. Values are not filled in again, so a secret can hold any text.
pub fn fill(text: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut parts = text.split("{{");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        match part
            .split_once("}}")
            .and_then(|(word, rest)| Some((value(word.trim())?, rest)))
        {
            Some((value, rest)) => {
                out.push_str(&value);
                out.push_str(rest);
            }
            None => {
                out.push_str("{{");
                out.push_str(part);
            }
        }
    }
    out
}

/// A container image's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub registry: String,
    pub repository: String,
    pub tag: String,
    pub digest: Option<String>,
}
impl Image {
    pub fn parse(text: &str) -> Option<Self> {
        let (rest, digest) = match text.split_once('@') {
            Some((rest, digest)) => (rest, Some(digest)),
            None => (text, None),
        };
        if digest.is_some_and(|d| {
            d.strip_prefix("sha256:")
                .is_none_or(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
        }) {
            return None;
        }
        let (registry, path) = rest.split_once('/')?;
        let (host, port) = registry.split_once(':').unwrap_or((registry, "443"));
        if !is_host(host) || port.parse::<u16>().is_err() {
            return None;
        }
        let (repository, tag) = path.split_once(':')?;
        let part = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b);
        let ok = repository
            .split('/')
            .all(|p| !p.is_empty() && p.bytes().all(part) && !p.starts_with('.'))
            && (1..=128).contains(&tag.len())
            && tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        ok.then(|| Image {
            registry: registry.into(),
            repository: repository.into(),
            tag: tag.into(),
            digest: digest.map(Into::into),
        })
    }
    /// Without the tag: where the image comes from.
    pub fn source(&self) -> String {
        format!("{}/{}", self.registry, self.repository)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIFLUX: &str = r#"
name = "miniflux"
title = "Miniflux"
about = "A quiet feed reader."
memory = "512M"
disk = "2G"

[web]
port = 8080
health = "/healthcheck"

[network]
outbound = ["https"]

[secrets]
database = { generate = 32 }
admin = { generate = 20, about = "Password for the user admin" }

[services.app]
image = "docker.io/miniflux/miniflux:2.2.5"
after = ["db"]
[services.app.env]
DATABASE_URL = "postgres://miniflux:{{secret.database}}@db/miniflux?sslmode=disable"
BASE_URL = "{{url}}"

[services.db]
image = "docker.io/library/postgres:17"
data = ["/var/lib/postgresql/data"]
ready = 5432
"#;
    #[test]
    fn a_two_service_app() {
        let app = Manifest::parse(MINIFLUX).unwrap();
        assert_eq!(app.order().unwrap(), ["db", "app"]);
        assert_eq!(app.disk.mib, 2048);
        assert_eq!(Manifest::parse(&app.to_toml()).unwrap(), app);
        assert_eq!(
            app.network.hosts().unwrap(),
            [Reach::Host {
                host: "*".into(),
                port: 443
            }]
        );
    }
    #[test]
    fn mistakes_are_explained() {
        for (from, to, says) in [
            ("name = \"miniflux\"", "name = \"trine\"", "app name"),
            ("name = \"miniflux\"", "name = \"../x\"", "app name"),
            ("\"512M\"", "\"512\"", "512M or 2G"),
            ("\"512M\"", "\"5é\"", "512M or 2G"),
            ("\"512M\"", "\"\"", "512M or 2G"),
            ("\"https\"", "\"example.com\"", "host:port"),
            ("\"https\"", "\"10.0.0.1:443\"", "host:port"),
            ("\"db\"]", "\"cache\"]", "not another service"),
            ("ready = 5432", "after = [\"app\"]", "circle"),
            (
                "secret.database",
                "secret.other",
                "a secret this file declares",
            ),
            ("{{url}}", "{{sign_in.url}}", "sign_in.callbacks"),
            ("docker.io/library/postgres:17", "postgres", "`image` must"),
            ("/var/lib/postgresql/data", "/var/../etc", "absolute"),
            (
                "ready = 5432",
                "scratch = [\"/var/lib/postgresql\"]",
                "inside each other",
            ),
            (
                "ready = 5432",
                "scratch = [\"/etc/db\"]\nfiles = { \"/etc/db/a.conf\" = \"\" }",
                "hides a file",
            ),
            ("{{url}}\"", "a\\nb\"", "more than one line"),
            ("ready = 5432", "port = 5432", "unknown field"),
        ] {
            assert!(MINIFLUX.contains(from));
            let error = Manifest::parse(&MINIFLUX.replacen(from, to, 1)).unwrap_err();
            assert!(error.contains(says), "{to}: {error}");
        }
    }
    /// Miniflux, signing people in with Pocket ID.
    fn signing_in(sign_in: &str) -> String {
        MINIFLUX
            .replace("[network]", &format!("[sign_in]\n{sign_in}\n[network]"))
            .replace("[secrets]", "[secrets]\nsign_in = { generate = 32 }")
            .replace("\nBASE_URL", "\nOIDC = \"{{sign_in.url}}\"\nBASE_URL")
    }
    #[test]
    fn an_app_that_signs_people_in_uses_pocket_id_without_saying_so() {
        let app = Manifest::parse(&signing_in("callbacks = [\"/oauth2/callback\"]")).unwrap();
        assert_eq!(app.uses().collect::<Vec<_>>(), [PEOPLE]);
        let sign_in = app.sign_in.as_ref().unwrap();
        assert_eq!(sign_in.who, [Role::Admin, Role::Member]);
        assert_eq!(Manifest::parse(&app.to_toml()).unwrap(), app);
        // Trine signs people in for this one, so the app itself reaches nothing.
        let gated = MINIFLUX.replace("[network]", "[sign_in]\nwho = [\"admin\"]\n[network]");
        assert_eq!(Manifest::parse(&gated).unwrap().uses().count(), 0);
    }
    #[test]
    fn mistakes_in_signing_in_are_explained() {
        let ok = "callbacks = [\"/a\", \"app.immich:///oauth-callback\", \"oc://ios.opencloud.eu\", \"http://127.0.0.1\", \"http://localhost/back\"]";
        assert!(Manifest::parse(&signing_in(ok)).is_ok());
        for (sign_in, says) in [
            ("callbacks = [\"a\"]", "paths such as"),
            ("callbacks = [\"//evil.example/a\"]", "paths such as"),
            ("callbacks = [\"https://evil.example/a\"]", "paths such as"),
            ("callbacks = [\"http://evil.example/a\"]", "paths such as"),
            (
                "callbacks = [\"http://127.0.0.1.evil.example\"]",
                "paths such as",
            ),
            (
                "callbacks = [\"javascript://evil.example\"]",
                "paths such as",
            ),
            ("callbacks = [\"oc://evil\"]", "paths such as"),
            ("callbacks = [\"/*\"]", "paths such as"),
            ("callbacks = [\"/a\"]\nwho = []", "must name"),
            (
                "callbacks = [\"/a\"]\nwho = [\"admin\", \"admin\"]",
                "each once",
            ),
            ("callbacks = [\"/a\"]\nwho = [\"guest\"]", "unknown variant"),
            (
                "callbacks = [\"/a\"]\nwho = [\"member\"]\nfirst_is_admin = true",
                "needs \"admin\"",
            ),
            // The gate gives the app no address to use.
            ("who = [\"admin\"]", "sign_in.url"),
        ] {
            let error = Manifest::parse(&signing_in(sign_in)).unwrap_err();
            assert!(error.contains(says), "{sign_in}: {error}");
        }
        // One that signs in from the browser has no secret, and says nothing of it.
        let bare = signing_in(ok).replace("sign_in = { generate = 32 }", "");
        assert!(Manifest::parse(&bare).is_ok());
        let typed = signing_in(ok).replace("{ generate = 32 }", "{ about = \"Typed in\" }");
        assert!(Manifest::parse(&typed).unwrap_err().contains("generate"));
    }
    #[test]
    fn templates_fill_once() {
        let value = |w: &str| (w == "secret.a").then(|| "{{url}}".to_string());
        assert_eq!(fill("x{{ secret.a }}y{{b}}", value), "x{{url}}y{{b}}");
        assert_eq!(fill("{{", value), "{{");
        assert_eq!(words("{{a}} {{ b }} {{c").collect::<Vec<_>>(), ["a", "b"]);
    }
    #[test]
    fn image_addresses() {
        let image = Image::parse("ghcr.io/a/b:v1@sha256:".to_owned().as_str());
        assert!(image.is_none());
        let image = Image::parse("ghcr.io/mealie-recipes/mealie:v3.1").unwrap();
        assert_eq!(image.source(), "ghcr.io/mealie-recipes/mealie");
        for bad in [
            "mealie",
            "localhost/a:1",
            "docker.io/A:1",
            "docker.io/a",
            "docker.io/../a:1",
            "docker.io/a:1 2",
        ] {
            assert!(Image::parse(bad).is_none(), "{bad}");
        }
    }
}

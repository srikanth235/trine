//! What the owner decides about the server itself, in changes that can be undone: its address, and
//! where backups go. Neither is on record before it works, so a change that fails leaves the old one.
//! Everything else asks [`Engine::config`], which has both.
use crate::{
    backup::Ledger,
    engine::{Engine, Held, Typed, fail, internal, lock},
    now,
    people::signs_in,
    policy::{self, Plan, Target},
    record::App,
    sharing,
    store::Store,
    text::{is_hidden, quoted},
    work::guarded,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, RwLockReadGuard},
    time::{Duration, Instant},
};
use trine_core::{
    address::{self, Address, HERE, Served},
    api::{Action, Actor, AddressState, Change, Code, Failure, Problem, State},
    config::{Backup, Config, DRIVE, NOWHERE, is_address, shown},
    host::{Drive, Repository, Snapshot},
    manifest::PEOPLE,
};

/// Trine's own folder on a drive.
pub(crate) const FOLDER: &str = "trine-backup";
const DRIVES_EVERY: Duration = Duration::from_secs(60);

/// What one of these changes leaves behind, with what the owner typed for it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Setting {
    Address(Option<Address>),
    Backup(Option<Backup>),
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Address,
    Backup,
}
impl Kind {
    pub fn of(action: &Action) -> Option<Self> {
        match action {
            Action::Address { .. } => Some(Self::Address),
            Action::BackupTo { .. } => Some(Self::Backup),
            _ => None,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Address => "address",
            Self::Backup => "backup_to",
        }
    }
}
/// The file's settings together with these, and which change made each.
pub(crate) struct Settings {
    config: Arc<Config>,
    address: u64,
    backup: u64,
}
impl Settings {
    pub fn load(store: &Store, config: &Config) -> Result<Self, String> {
        let mut config = config.clone();
        let mut made = [0, 0];
        for (kind, by) in [Kind::Address, Kind::Backup].into_iter().zip(&mut made) {
            let Some(text) = store.get(kind.key())? else {
                continue;
            };
            let (id, setting) = serde_json::from_str(&text)
                .map_err(|_| format!("Unreadable setting `{}`.", kind.key()))?;
            *by = id;
            put(&mut config, setting);
        }
        Ok(Self {
            config: Arc::new(config),
            address: made[0],
            backup: made[1],
        })
    }
    fn made_by(&self, kind: Kind) -> u64 {
        match kind {
            Kind::Address => self.address,
            Kind::Backup => self.backup,
        }
    }
}
fn put(config: &mut Config, setting: Setting) {
    match setting {
        Setting::Address(address) => config.address = address,
        Setting::Backup(backup) => config.backup = backup,
    }
}

/// Something the owner types for a place, and the name that restic has for it.
struct Key {
    name: &'static str,
    env: &'static str,
    about: &'static str,
}
const fn key(name: &'static str, env: &'static str, about: &'static str) -> Key {
    Key { name, env, about }
}
const NONE: &str = "none";
const S3: [Key; 2] = [
    key(
        "access_key",
        "AWS_ACCESS_KEY_ID",
        "The access key that the storage gave you. Some call it key ID.",
    ),
    key(
        "secret_key",
        "AWS_SECRET_ACCESS_KEY",
        "The secret that belongs to that access key.",
    ),
];
const B2: [Key; 2] = [
    key(
        "key_id",
        "B2_ACCOUNT_ID",
        "The `keyID` of a Backblaze application key.",
    ),
    key(
        "secret_key",
        "B2_ACCOUNT_KEY",
        "The `applicationKey` that belongs to it.",
    ),
];
const AZURE: [Key; 2] = [
    key(
        "account",
        "AZURE_ACCOUNT_NAME",
        "The name of the storage account.",
    ),
    key("key", "AZURE_ACCOUNT_KEY", "One of its access keys."),
];
const REST: [Key; 2] = [
    key(
        "server_user",
        "RESTIC_REST_USERNAME",
        "Who to sign in as at that server. A Trine backup vault calls it trine. Type none if it doesn't ask.",
    ),
    key(
        "server_password",
        "RESTIC_REST_PASSWORD",
        "The password there. Type none if it doesn't ask.",
    ),
];
const VAULT: [Key; 1] = [key(
    "server_password",
    "RESTIC_REST_PASSWORD",
    "The vault's password, which it showed when it was set up.",
)];

fn keys(backup: &Backup) -> &'static [Key] {
    match backup.to.split_once(':').map_or("", |(scheme, _)| scheme) {
        "s3" => &S3,
        "b2" => &B2,
        "azure" => &AZURE,
        "rest" if backup.vault => &VAULT,
        "rest" => &REST,
        _ => &[],
    }
}
/// What the owner still has to type.
fn asks(setting: &Setting) -> BTreeMap<String, String> {
    match setting {
        Setting::Address(Some(new)) if !new.proxy && new.token.is_empty() => {
            let about = format!(
                "The token that duckdns.org shows at the top once you are signed in there. Add `{}` on that page first.",
                new.free()
            );
            [("token".into(), about)].into()
        }
        Setting::Backup(Some(new)) => still_asked(new),
        _ => BTreeMap::new(),
    }
}
pub(crate) fn still_asked(backup: &Backup) -> BTreeMap<String, String> {
    keys(backup)
        .iter()
        .filter(|key| !backup.env.contains_key(key.env))
        .map(|key| (key.name.into(), key.about.into()))
        .collect()
}
/// Puts in what the owner typed.
pub(crate) fn type_in(setting: &mut Setting, name: &str, value: &str) -> Result<(), Failure> {
    match setting {
        Setting::Address(Some(new)) if name == "token" => {
            let token = value.trim();
            let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
            if !(8..=100).contains(&token.len()) || !token.bytes().all(good) {
                return fail(
                    Code::Invalid,
                    "That doesn't look like a token from duckdns.org. It has letters, digits and dashes.",
                );
            }
            new.token = token.into();
            Ok(())
        }
        Setting::Backup(Some(new)) => type_key(new, name, value),
        _ => fail(Code::Invalid, "This change asks for nothing like that."),
    }
}
pub(crate) fn type_key(backup: &mut Backup, name: &str, value: &str) -> Result<(), Failure> {
    let Some(key) = keys(backup).iter().find(|key| key.name == name) else {
        return fail(
            Code::Invalid,
            "That place for backups asks for nothing like that.",
        );
    };
    let value = value.trim();
    if !(1..=1024).contains(&value.len()) || value.chars().any(|c| c.is_control()) {
        return fail(Code::Invalid, format!("`{name}` must be one line."));
    }
    let value = match value {
        NONE if key.env.starts_with("RESTIC_REST") => "",
        value => value,
    };
    backup.env.insert(key.env.into(), value.into());
    Ok(())
}
impl Setting {
    /// What to cut out of anything that is shown. A user name is no secret.
    fn secrets(&self) -> Vec<&str> {
        match self {
            Self::Address(Some(address)) => vec![&address.token],
            Self::Backup(Some(backup)) => secrets(backup),
            _ => vec![],
        }
    }
    /// The change that leads to it.
    fn action(&self) -> Action {
        match self {
            Self::Address(None) => Action::Address {
                name: HERE.into(),
                proxy: false,
                port: None,
            },
            Self::Address(Some(address)) => Action::Address {
                name: address.name.clone(),
                proxy: address.proxy,
                port: (address.port != 443).then_some(address.port),
            },
            Self::Backup(backup) => Action::BackupTo {
                to: backup.as_ref().map_or(NOWHERE, |b| &b.to).into(),
                append_only: backup.as_ref().is_some_and(|b| b.append_only),
                vault: backup.as_ref().is_some_and(|b| b.vault),
            },
        }
    }
}
fn secrets(backup: &Backup) -> Vec<&str> {
    let secret = |name: &&String| name.ends_with("KEY") || name.ends_with("PASSWORD");
    let env = backup.env.iter().filter(|(name, _)| secret(name));
    env.map(|(_, value)| value.as_str())
        .filter(|value| !value.is_empty())
        .collect()
}
fn invalid<T>(why: impl Into<String>) -> Result<T, Failure> {
    fail(Code::Invalid, why)
}

// What a change would do.

impl Engine {
    /// The file's settings, with what changes made of them.
    pub(crate) fn config(&self) -> Arc<Config> {
        self.the_settings().config.clone()
    }
    fn the_settings(&self) -> RwLockReadGuard<'_, Settings> {
        self.settings.read().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn setting_made_by(&self, kind: Kind) -> u64 {
        self.the_settings().made_by(kind)
    }
    fn setting_now(&self, kind: Kind) -> Setting {
        let config = self.config();
        match kind {
            Kind::Address => Setting::Address(config.address.clone()),
            Kind::Backup => Setting::Backup(config.backup.clone()),
        }
    }
    pub(crate) fn plan_setting(
        &self,
        action: &Action,
        by: &Actor,
        given: &Typed,
    ) -> Result<Plan, Failure> {
        let mut new = match action {
            Action::Address { name, proxy, port } => {
                Setting::Address(self.new_address(name, *proxy, *port)?)
            }
            Action::BackupTo { to, .. } if to == NOWHERE => {
                if self.config().backup.is_none() {
                    return invalid("Backups go nowhere already.");
                }
                Setting::Backup(None)
            }
            Action::BackupTo {
                to,
                append_only,
                vault,
            } => Setting::Backup(Some(self.new_backup(to, *append_only, *vault)?)),
            _ => unreachable!("the others aren't about a setting"),
        };
        for (name, value) in given {
            type_in(&mut new, name, value)?;
        }
        self.setting_plan(action, new, by)
    }
    /// Takes the newest change to a setting back.
    pub(crate) fn plan_setting_undo(
        &self,
        id: u64,
        was: Setting,
        by: &Actor,
    ) -> Result<Plan, Failure> {
        let mut plan = self.setting_plan(&was.action(), was, by)?;
        plan.undoes = Some(id);
        Ok(plan)
    }
    fn setting_plan(&self, action: &Action, new: Setting, by: &Actor) -> Result<Plan, Failure> {
        let (effects, need) = match &new {
            Setting::Address(new) => (
                self.address_effects(new.as_ref()).map_err(internal)?,
                match new {
                    Some(_) => "It lets others than this server itself reach it.",
                    None => "It changes where everyone opens this server.",
                },
            ),
            Setting::Backup(new) => (
                self.backup_effects(new.as_ref()),
                match new {
                    Some(_) => "A copy of every app's data goes there, encrypted.",
                    None => "Without a backup, a broken disk takes the data of every app with it.",
                },
            ),
        };
        let asks = asks(&new);
        let mut plan = policy::plain(action, Target::Setting(Box::new(new)), by, "", &[need]);
        plan.preview.effects = effects;
        plan.preview.undoable = true;
        plan.preview.asks = asks;
        Ok(plan)
    }

    fn new_address(
        &self,
        name: &str,
        proxy: bool,
        port: Option<u16>,
    ) -> Result<Option<Address>, Failure> {
        let mut new = Address::read(name, proxy, port).or_else(invalid)?;
        let config = self.config();
        if let Some(new) = &mut new {
            if !new.proxy && new.port == config.listen.port() {
                return invalid(format!(
                    "Trine uses port {} for itself already. Leave `port` out, or choose another.",
                    new.port
                ));
            }
            let apps = self.store.apps().map_err(internal)?;
            if !new.proxy
                && let Some(app) = sharing::answering(&apps, new.port)
            {
                return invalid(format!(
                    "`{app}` answers on port {} in the home network. Choose another `port`, or change that app first.",
                    new.port
                ));
            }
            // The same name again is how to type a new token.
            if let Some(old) = &config.address
                && !new.proxy
                && old.name == new.name
                && old.port != new.port
            {
                new.token.clone_from(&old.token);
            }
        }
        if new == config.address {
            return invalid(format!("This server is at {} already.", config.url()));
        }
        Ok(new)
    }
    fn address_effects(&self, new: Option<&Address>) -> Result<Vec<String>, String> {
        let config = self.config();
        let next = Config {
            address: new.cloned(),
            ..(*config).clone()
        };
        let (was, url) = (config.url(), next.url());
        if let Some(new) = new
            && config.address.as_ref().is_some_and(|old| {
                (&old.name, old.port, old.proxy) == (&new.name, new.port, new.proxy)
            })
        {
            return Ok(vec![format!(
                "Replaces the token for {url}. The address stays."
            )]);
        }
        let apps = self.store.apps()?;
        let pages = || {
            let here = |app: &&App| !app.removed && app.manifest.web.is_some();
            apps.values().filter(here)
        };
        let example = pages().next().map_or_else(String::new, |app| {
            format!(", such as {}", next.app_url(&app.manifest.name))
        });
        let mut out = vec![];
        match new {
            None => out.push(format!(
                "Only this server itself, and a computer that runs `trine connect`, opens the dashboard and the apps, at {url}."
            )),
            Some(new) if new.proxy => {
                out.push(format!(
                    "You open this dashboard at {url}, and each app one name below it{example}."
                ));
                out.push(format!(
                    "Your own web proxy has to pass `{name}` and `*.{name}` on to port {} here. Trine doesn't set that up, and can't tell who the proxy lets in.",
                    config.listen.port(),
                    name = new.name
                ));
            }
            Some(_) => {
                out.push(format!(
                    "Everyone at home can open this dashboard at {url}, which still asks for your password, and each app one name below it{example}."
                ));
                out.push("Nobody away from home gets an answer there, and nothing is opened on your router.".into());
                out.push("DuckDNS learns which address this server has in your home network. Let's Encrypt puts the name on a public list. Approving this accepts its terms, which are at letsencrypt.org/repository.".into());
            }
        }
        if config.address.is_some() && was != url {
            out.push(format!("{was} stops working."));
        }
        if config.address.is_none() {
            let asks = |app: &App| app.manifest.sign_in.is_some() || app.manifest.name == PEOPLE;
            let open = pages().filter(|app| !asks(app));
            let open: Vec<_> = open.map(|app| app.manifest.name.clone()).collect();
            if !open.is_empty() {
                out.push(format!(
                    "Trine doesn't ask who someone is before they open {}. Whoever reaches the address can.",
                    policy::list(&open)
                ));
            }
        }
        let again = self.who_know_it(&apps);
        if !again.is_empty() {
            out.push(format!(
                "Starts {} again, which know the address.",
                policy::list(&again)
            ));
        }
        let host = |config: &Config| config.app_host_port(PEOPLE).0;
        if apps.get(PEOPLE).is_some_and(|app| !app.removed) && host(&config) != host(&next) {
            out.push("A passkey only works at the address it was made at. Everyone without one there needs a new link, with `invite`.".into());
        }
        Ok(out)
    }
    /// Apps that run and were told the address when they started.
    fn who_know_it(&self, apps: &BTreeMap<String, App>) -> Vec<String> {
        let linked = |app: &App| {
            let mut links = app.links.values().filter_map(|link| apps.get(&link.app));
            links.any(|provider| provider.manifest.web.is_some())
        };
        let knows = |app: &App| app.manifest.names_its_address() || linked(app);
        let mut names: Vec<_> = apps
            .iter()
            .filter(|(_, app)| app.wanted && !app.removed && knows(app))
            .map(|(name, _)| name.clone())
            .collect();
        // The others ask it about the address when they start.
        names.sort_by_key(|name| name != PEOPLE);
        names
    }

    fn new_backup(&self, to: &str, append_only: bool, vault: bool) -> Result<Backup, Failure> {
        let new = self.new_place(to, append_only, vault)?;
        // The same place again is how to type new keys.
        if keys(&new).is_empty() && self.config().backup.as_ref() == Some(&new) {
            return invalid("Backups go there already.");
        }
        Ok(new)
    }
    /// A place for backups, without what opens it.
    pub(crate) fn new_place(
        &self,
        to: &str,
        append_only: bool,
        vault: bool,
    ) -> Result<Backup, Failure> {
        let new = Backup {
            to: to.into(),
            called: self.place_called(to)?,
            append_only,
            vault,
            env: match vault {
                true => [("RESTIC_REST_USERNAME".into(), "trine".into())].into(),
                false => BTreeMap::new(),
            },
        };
        if vault {
            trine_host::vault::validate_address(to).or_else(invalid)?;
        }
        Ok(new)
    }
    fn place_called(&self, to: &str) -> Result<String, Failure> {
        if to.len() > 500 || to.chars().any(|c| is_hidden(c) || c.is_control()) {
            return invalid("That isn't a place for backups.");
        }
        if let Some(id) = to.strip_prefix(DRIVE) {
            let drives = self.host.drives().or_else(invalid)?;
            let Some(drive) = drives.into_iter().find(|d| d.id == id && !id.is_empty()) else {
                return invalid(
                    "There is no such drive plugged in. `drives` lists those that are.",
                );
            };
            if let Some(problem) = drive.problem {
                return invalid(problem);
            }
            if drive.same_disk {
                return invalid(
                    "That is part of the disk this server itself runs from, so both would be lost together. Plug in another drive.",
                );
            }
            return Ok(format!("the drive {}", quoted(&drive.name, 60)));
        }
        if !is_address(to) {
            return invalid(
                "Use `drive:` and an id from `drives`, a full path on another disk such as /mnt/usb/trine, or an address such as s3:https://s3.example.org/bucket, b2:bucket:folder or sftp:user@host:/backups.",
            );
        }
        let at = to.split_once("://").map_or("", |(_, rest)| rest);
        let at = at.split('/').next().unwrap_or_default();
        if at
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.contains(':'))
        {
            return invalid(
                "Leave the password out of the address. The owner types it in the private review.",
            );
        }
        if to.starts_with('/') {
            if Path::new(to)
                .components()
                .any(|part| part.as_os_str() == "..")
            {
                return invalid("Give the folder's full path, without `..`.");
            }
            if !self.simulated {
                trine_host::backup::on_another_disk(to, &[&self.paths.state, Path::new("/")])
                    .or_else(invalid)?;
            }
        }
        Ok(quoted(&shown(to), 200))
    }
    fn backup_effects(&self, new: Option<&Backup>) -> Vec<String> {
        let config = self.config();
        let old = config.backup.as_ref();
        let Some(new) = new else {
            let old = old.map_or("the place before", |old| &old.called);
            return vec![
                "Ends the nightly backup of every app.".into(),
                format!("What is in {old} stays there, and undoing this goes on with it."),
            ];
        };
        if old.is_some_and(|old| {
            (&old.to, old.append_only, old.vault) == (&new.to, new.append_only, new.vault)
        }) {
            return vec![format!(
                "Replaces what opens {}. Backups go on there.",
                new.called
            )];
        }
        let mut out = vec![format!(
            "Copies every app to {} each night, encrypted, and the first time right away. Each one is stopped for a moment.",
            new.called
        )];
        out.push(match new.append_only {
            true => "Never deletes a backup there, so it goes on growing. Each new one is read back to check it.".into(),
            false => "Keeps one backup a day for a week, one a week for a month and one a month for half a year.".into(),
        });
        if let Some(old) = old.filter(|old| old.to != new.to) {
            out.push(format!(
                "What is in {} stays there. Nothing new goes there.",
                old.called
            ));
        }
        if ["sftp:", "rclone:"].iter().any(|s| new.to.starts_with(s)) {
            out.push("It goes there as this server's root user, who has to be able to open it without a password.".into());
        }
        out
    }
}

// Carrying one out.

impl Engine {
    pub(crate) fn run_setting(self: &Arc<Self>, held: Held, id: u64, new: &Setting) {
        let done = guarded(|| {
            for secret in new.secrets() {
                // From here on it may turn up in what a program says.
                self.store.remember_secret("", secret)?;
            }
            match new {
                Setting::Address(new) => self.move_to(id, new.as_ref()),
                Setting::Backup(new) => self.back_up_to(id, new.as_ref()),
            }
        });
        lock(&self.traffic).coming = None;
        let (state, text) = match &done {
            Ok(text) => (State::Done, text.clone()),
            Err(why) => (State::Failed, format!("{why} Nothing was changed.")),
        };
        self.end(id, state, &text);
        drop(held);
        if done.is_ok() && matches!(new, Setting::Backup(Some(_))) {
            // Whoever set this up wants to know now whether it works, and not tomorrow.
            let first = self.propose(
                Actor::Trine,
                &Action::Backup,
                "The first backup in the new place.",
                &Typed::new(),
            );
            if let Err(why) = first {
                eprintln!("The first backup waits: {}", why.message);
            }
        }
    }
    /// After Trine was stopped in the middle. It is on record only if it worked.
    pub(crate) fn take_up_setting(self: &Arc<Self>, change: &Change, kind: Kind) {
        if self.setting_made_by(kind) != change.id {
            return self.end(
                change.id,
                State::Failed,
                "Nothing was changed. Ask for it again.",
            );
        }
        let done = guarded(|| match self.setting_now(kind) {
            Setting::Address(_) => self.tell_apps(change.id),
            Setting::Backup(None) => Ok(self.backups_end()?),
            Setting::Backup(Some(backup)) => {
                let to = self.repository_of(&backup, self.backup_password()?)?;
                self.go_on_with(&to, &self.host.backups(&to)?)
            }
        });
        match done {
            Ok(text) => self.end(change.id, State::Done, &text),
            Err(why) => self.end(change.id, State::Done, &format!("It is set. {why}")),
        }
    }
    /// Writes it down and goes by it from now on.
    pub(crate) fn save_setting(&self, id: u64, new: Setting) -> Result<(), String> {
        let kind = match new {
            Setting::Address(_) => Kind::Address,
            Setting::Backup(_) => Kind::Backup,
        };
        let was = self.setting_now(kind);
        self.store
            .edit_change(id, |_, hidden| hidden.was = Some(was))?;
        let text = serde_json::to_string(&(id, &new)).map_err(|e| e.to_string())?;
        self.store.set(kind.key(), Some(&text))?;
        let mut settings = self.settings.write().unwrap_or_else(|e| e.into_inner());
        put(Arc::make_mut(&mut settings.config), new);
        match kind {
            Kind::Address => settings.address = id,
            Kind::Backup => settings.backup = id,
        }
        Ok(())
    }

    fn move_to(self: &Arc<Self>, id: u64, new: Option<&Address>) -> Result<String, String> {
        if let Some(new) = new.filter(|new| !new.proxy && !self.simulated) {
            self.note(id, &format!("Getting {} ready.", new.name));
            self.wait_served(id, new)?;
        }
        self.save_setting(id, Setting::Address(new.cloned()))?;
        self.tell_apps(id)
    }
    /// Has the web server answer at the new address, next to the one from before.
    fn wait_served(&self, id: u64, new: &Address) -> Result<(), String> {
        let asked = {
            let mut traffic = lock(&self.traffic);
            traffic.coming = Some(new.clone());
            traffic.exchanges
        };
        let say = self.progress(id, format!("Getting {} ready", new.name));
        let began = Instant::now();
        loop {
            let seen = {
                let traffic = lock(&self.traffic);
                // It hears of the address in one answer, and says how that goes in the next.
                (traffic.exchanges >= asked + 2)
                    .then(|| traffic.served(new))
                    .flatten()
            };
            let waits = match seen {
                Some(Served {
                    problem: Some(why), ..
                }) => return Err(why),
                Some(served) if served.ready => return Ok(()),
                Some(served) => served.step.unwrap_or_default(),
                None => "Waiting for Trine's web server.".into(),
            };
            if began.elapsed() >= self.timing.served {
                return Err(format!("It took too long. The last step: {waits}"));
            }
            if !waits.is_empty() {
                say(&waits);
            }
            std::thread::sleep(self.timing.look);
        }
    }
    /// Starts those again that know the address. One that doesn't get well is no reason to go back:
    /// Trine keeps trying to start it, as always.
    fn tell_apps(self: &Arc<Self>, id: u64) -> Result<String, String> {
        let apps = self.store.apps()?;
        self.show_listener(&apps);
        let mut unwell = vec![];
        for name in self.who_know_it(&apps) {
            let started = guarded(|| {
                let _held = self.lock_for(&name, id)?;
                let now = self.store.app(&name)?;
                let Some(app) = now.filter(|app| app.wanted && !app.removed) else {
                    return Ok(());
                };
                self.note(id, &format!("Starting {name} again."));
                if signs_in(&app)
                    && let Err(why) = self.register(&app)
                {
                    self.note(id, &format!("Signing in to {name} may not work yet: {why}"));
                }
                self.forget_seen(&name);
                self.host.stop(&name)?;
                self.host.start(&self.launch(&app)?)?;
                self.wait_until_healthy(id, &app, false)
            });
            if let Err(why) = started {
                unwell.push(format!("{name}: {why}"));
            }
        }
        // Also those that didn't have to start again.
        self.people.soon();
        let url = self.config().url();
        Ok(match unwell.is_empty() {
            true => format!("This server is at {url} now."),
            false => format!(
                "This server is at {url} now. Not healthy yet: {}",
                unwell.join(" ")
            ),
        })
    }

    fn back_up_to(&self, id: u64, new: Option<&Backup>) -> Result<String, String> {
        let Some(new) = new else {
            self.save_setting(id, Setting::Backup(None))?;
            return self.backups_end();
        };
        self.note(id, &format!("Opening {}.", new.called));
        let to = self.repository_of(new, self.backup_password()?)?;
        self.host.open_backup(&to)?;
        let found = self.host.backups(&to)?;
        self.save_setting(id, Setting::Backup(Some(new.clone())))?;
        self.go_on_with(&to, &found)
    }
    fn backups_end(&self) -> Result<String, String> {
        self.start_ledger(&[])?;
        self.store.forget_all_remote()?;
        Ok("Nothing is backed up any more.".into())
    }
    /// What Trine knows about backups is about one place.
    fn go_on_with(&self, to: &Repository, found: &[Snapshot]) -> Result<String, String> {
        self.start_ledger(found)?;
        self.store.forget_all_remote()?;
        self.list_backups(to)?;
        Ok(match found.iter().any(|one| one.app.is_some()) {
            true => "It works, and has backups from before. The next one begins now.".into(),
            false => "It works. The first backup begins now.".into(),
        })
    }
    /// One that is there already counts, and is checked before anything is added to it.
    pub(crate) fn start_ledger(&self, found: &[Snapshot]) -> Result<(), String> {
        let newest = found.iter().filter(|one| one.app.is_none());
        self.save_ledger(&Ledger {
            since: now(),
            next: now(),
            last_good: newest.map(|one| one.at).max(),
            owed: self.ledger()?.owed,
            ..Ledger::default()
        })
    }
    /// The place together with what opens it. A drive is opened now if it wasn't.
    pub(crate) fn repository_of(
        &self,
        backup: &Backup,
        password: String,
    ) -> Result<Repository, String> {
        *lock(&self.drive) = None;
        let to = self.where_it_is(&backup.to)?;
        let mut env = backup.env.clone();
        env.retain(|_, value| !value.is_empty());
        let mut repo = Repository { to, password, env };
        if backup.vault {
            repo.env.insert("TRINE_VAULT".into(), "1".into());
            trine_host::vault::validate_repository(&repo)?;
        }
        Ok(repo)
    }

    /// The folder on a drive, or the address as it is. Status asks this too, so it looks at the drives
    /// once a minute at most.
    pub(crate) fn where_it_is(&self, to: &str) -> Result<String, String> {
        let Some(id) = to.strip_prefix(DRIVE) else {
            return Ok(to.into());
        };
        let mut known = lock(&self.drive);
        if let Some((at, of, found)) = &*known
            && of == id
            && at.elapsed() < DRIVES_EVERY
        {
            return found.clone();
        }
        let found = self.host.open_drive(id).and_then(|at| {
            let folder = at.join(FOLDER);
            let folder = folder.to_str().ok_or("The drive has an odd name.")?;
            Ok(folder.to_owned())
        });
        *known = Some((Instant::now(), id.into(), found.clone()));
        found
    }

    // What is said about them.

    pub(crate) fn drives(&self) -> Result<Vec<Drive>, String> {
        let mut drives = self.host.drives()?;
        for drive in &mut drives {
            let usable = drive.problem.is_none() && !drive.same_disk;
            drive.backup_to = usable.then(|| format!("{DRIVE}{}", drive.id));
        }
        Ok(drives)
    }

    /// Says to the apps' proxy where the web server answers itself.
    pub(crate) fn show_listener(&self, apps: &BTreeMap<String, App>) {
        let config = self.config();
        let own = config.address.as_ref().filter(|address| !address.proxy);
        let there = apps
            .iter()
            .filter(|(_, app)| !app.removed && app.manifest.web.is_some());
        let names = own.map_or_else(Vec::new, |own| {
            address::names(&own.name, there.map(|(name, _)| name))
        });
        let port = own.map_or(443, |own| own.port);
        if let Err(e) = trine_host::https_listener(&self.paths, port, names) {
            eprintln!("Apps can't find the address: {e}");
        }
    }
    pub(crate) fn address_state(&self) -> AddressState {
        let config = self.config();
        let own = config.address.as_ref().filter(|address| !address.proxy);
        AddressState {
            url: config.url(),
            proxy: config.address.as_ref().is_some_and(|a| a.proxy),
            served: own.and_then(|own| match self.simulated {
                true => Some(made_up(own)),
                false => lock(&self.traffic).served(own),
            }),
        }
    }
    pub(crate) fn address_problem(&self) -> Option<Problem> {
        let state = self.address_state();
        let served = state.served?;
        let why = match (served.problem, served.found) {
            (Some(why), _) => why,
            (None, Some(false)) => format!(
                "Your home network doesn't find `{}`. Many routers hide a name that leads home. Look in the router's settings for DNS rebind protection, and allow this name there.",
                served.name
            ),
            _ => return None,
        };
        Some(Problem {
            app: None,
            text: format!("{} may not open at home. {why}", state.url),
            since: served.since.unwrap_or_else(now),
        })
    }
}
/// In `trine dev`, where no web server answers at it.
fn made_up(address: &Address) -> Served {
    Served {
        name: address.name.clone(),
        port: address.port,
        ready: true,
        leads_to: Some([192, 168, 1, 20].into()),
        found: Some(true),
        until: Some(now() + 60 * 86400),
        ..Served::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backup(to: &str, vault: bool) -> Backup {
        Backup {
            to: to.into(),
            vault,
            ..Backup::default()
        }
    }
    #[test]
    fn a_place_asks_for_what_opens_it_and_for_nothing_else() {
        let asked = |to: &str, vault| {
            let asks = still_asked(&backup(to, vault));
            asks.into_keys().collect::<Vec<_>>().join(" ")
        };
        assert_eq!(asked("drive:1A2B-3C4D", false), "");
        assert_eq!(asked("/mnt/usb/trine", false), "");
        assert_eq!(asked("sftp:ana@nas:/trine", false), "");
        assert_eq!(
            asked("s3:https://s3.example.org/x", false),
            "access_key secret_key"
        );
        // The owner reads them in this order, and the second one says "that belongs to it".
        assert_eq!(asked("b2:x:trine", false), "key_id secret_key");
        assert_eq!(
            asked("rest:https://nas/", false),
            "server_password server_user"
        );
        assert_eq!(asked("rest:https://nas/", true), "server_password");
    }
    #[test]
    fn what_was_typed_goes_by_the_names_that_restic_knows() {
        let mut nas = backup("rest:https://nas/", false);
        type_key(&mut nas, "server_user", " ana ").unwrap();
        assert!(type_key(&mut nas, "access_key", "x").is_err());
        assert!(type_key(&mut nas, "server_password", "a\nb").is_err());
        type_key(&mut nas, "server_password", "long enough").unwrap();
        assert!(still_asked(&nas).is_empty());
        assert_eq!(nas.env["RESTIC_REST_USERNAME"], "ana");
        // Only what would open something is kept out of logs.
        assert_eq!(secrets(&nas), ["long enough"]);
        type_key(&mut nas, "server_password", "none").unwrap();
        assert!(still_asked(&nas).is_empty() && secrets(&nas).is_empty());
    }
    #[test]
    fn undoing_says_again_what_was_there() {
        let port = Address::read("ana.duckdns.org", false, Some(8443)).unwrap();
        for setting in [
            Setting::Address(None),
            Setting::Address(port),
            Setting::Backup(None),
            Setting::Backup(Some(backup("rest:https://nas/", true))),
        ] {
            let again = match setting.action() {
                Action::Address { name, proxy, port } => {
                    Setting::Address(Address::read(&name, proxy, port).unwrap())
                }
                Action::BackupTo { to, .. } if to == NOWHERE => Setting::Backup(None),
                Action::BackupTo { to, vault, .. } => Setting::Backup(Some(backup(&to, vault))),
                _ => unreachable!(),
            };
            assert_eq!(again, setting);
        }
    }
}

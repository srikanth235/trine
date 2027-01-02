//! What a change would do, and whether the owner has to approve it. This is the safety boundary.
//!
//! It works in two steps. First the action becomes a target: the app's record as it would be
//! afterwards. Then the present record and the target are compared, whatever action led there. So
//! an undo or a restore can't do what an `apply` could not, and nothing that an agent writes is
//! believed: effects come from the comparison.
use crate::{
    people::signs_in,
    record::{App, Held, Link, Saved, copy_id},
    settings::Setting,
    sharing,
    text::{clean, is_hidden, quoted, time},
};
use std::collections::{BTreeMap, BTreeSet};
use trine_core::{
    api::{Action, Actor, Code, Failure, Preview},
    config::{Backup, Config},
    host::Fetched,
    manifest::{Image, Manifest, PEOPLE, Service, SignIn, Size},
    vm::Reach,
};

/// Changes an agent may make to one app in an hour.
const PER_HOUR: u32 = 6;

const UNSEEN: &str = "An agent chose what the app runs, and you haven't approved that yet.";

/// What the box looks like now.
pub struct World<'a> {
    pub config: &'a Config,
    pub apps: &'a BTreeMap<String, App>,
    /// Names that changes in progress will provide, and by which app.
    pub coming: &'a BTreeMap<String, String>,
    /// The copy a `restore` names.
    pub copy: Option<&'a Saved>,
    /// The backup has something of an app with this name.
    pub in_backup: bool,
    /// Changes by agents to this app in the last hour.
    pub recent: u32,
    /// What an app that is linked to this one can expect of its HTTPS address.
    pub pages: &'a BTreeMap<String, String>,
    /// The shared folders on this server, with their room in MiB.
    pub folders: &'a BTreeMap<String, u64>,
    /// What the plugged-in drives are called, by id.
    pub drives: &'a BTreeMap<String, String>,
}
/// A change that is done, for undoing it.
pub struct Past {
    pub id: u64,
    pub by: Actor,
    pub action: Action,
    pub app: String,
    pub before: Option<App>,
    pub data_back: bool,
    pub at: i64,
}
#[derive(Debug, Clone)]
pub struct Plan {
    /// Empty when it is about the box.
    pub app: String,
    /// The undo of a change is written down as the action it amounts to.
    pub action: Action,
    pub target: Target,
    /// The copy that replaces the app's data.
    pub data: Option<String>,
    /// The backup that copy has to be fetched from first.
    pub fetch: Option<String>,
    /// The change that this takes back.
    pub undoes: Option<u64>,
    pub preview: Preview,
}
#[derive(Debug, Clone)]
pub enum Target {
    App(Box<App>),
    Batch(Vec<Preview>, BTreeMap<String, (u64, u64)>),
    Erased,
    /// A shared folder gets back what is missing. This big, if there is none.
    Folder(Size),
    Backup,
    /// Where that backup is, and its password.
    RestoreBox(Box<(Backup, String)>),
    Setting(Box<Setting>),
    /// No app. It is done at once.
    Nothing,
}
type Result<T> = std::result::Result<T, Failure>;

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(Failure {
        code: Code::Invalid,
        message: message.into(),
    })
}

fn no_app<T>(name: &str) -> Result<T> {
    Err(Failure {
        code: Code::NotFound,
        message: format!("There is no app called \"{}\".", clean(name, 40)),
    })
}

/// Plans a change to an app. `given` are secrets that the owner typed along with it.
pub fn plan(
    world: &World,
    action: &Action,
    by: &Actor,
    given: &BTreeMap<String, String>,
) -> Result<Plan> {
    let (name, manifest) = match action {
        Action::Apply { file } => {
            let manifest = read(file)?;
            (manifest.name.clone(), Some(manifest))
        }
        _ => (action.app().unwrap_or_default().to_owned(), None),
    };
    let current = world.apps.get(&name);
    if let Action::Erase { backup, .. } = action {
        return erasing(world, name, current, *backup, by);
    }
    let mut data = None;
    let mut target = match (action, manifest) {
        (Action::Apply { file }, Some(manifest)) => {
            if let Some(previous) = current
                && manifest.disk < previous.manifest.disk
            {
                return invalid(format!(
                    "Disks only grow. Keep disk at {} or larger to protect existing data.",
                    previous.manifest.disk
                ));
            }
            applied(world, current, manifest, file.clone())
        }
        _ => {
            let Some(current) = current else {
                return no_app(&name);
            };
            if current.removed {
                return invalid(format!(
                    "`{name}` was removed. Bring it back first: undo the removal, or apply its file."
                ));
            }
            let mut target = current.clone();
            match action {
                Action::Start { .. } => target.wanted = true,
                Action::Stop { .. } | Action::Quarantine { .. } => target.wanted = false,
                Action::Restart { .. } if !current.wanted => {
                    return invalid(format!("`{name}` is stopped. Start it instead."));
                }
                Action::Remove { .. } => {
                    target.wanted = false;
                    target.removed = true;
                }
                Action::SetSecret { secret, .. } => forget_secret(&mut target, secret)?,
                Action::Restore { .. } => {
                    let Some(copy) = world.copy else {
                        return Err(Failure {
                            code: Code::NotFound,
                            message: format!(
                                "`{name}` has no such copy. Look at the app to see its copies."
                            ),
                        });
                    };
                    target = restored(world, current, copy);
                    data = Some(copy.id.clone());
                }
                _ => {}
            }
            target
        }
    };
    names_are_free(world, &name, &target)?;
    for (secret, value) in given {
        type_in(&mut target, secret, value)?;
    }
    let mut effects = effects(world, action, current, &target);
    if let Some(copy) = world.copy.filter(|_| data.is_some()) {
        effects.extend(data_goes_back(copy.at));
        if copy.from.is_some() {
            effects
                .push("The data is fetched from your backup first, which can take a while.".into());
        }
        let size = |m: &Manifest| (m.memory, m.disk, m.cpus);
        if size(&target.manifest) != size(&copy.app.manifest) {
            let Manifest {
                memory, disk, cpus, ..
            } = &target.manifest;
            effects.push(format!(
                "It had less when the copy was made. It keeps {memory} of memory, {disk} of disk and {cpus} CPUs."
            ));
        }
    }
    let asks = asks(&target);
    let mut needs = needs(world, current, &target, false);
    if by.is_owner() {
        // The owner needs nobody, but should know this.
        effects.extend(needs.into_iter().filter(|need| need == UNSEEN));
        needs = vec![];
    }
    // The owner has seen it when they apply it, or approve it knowing that they haven't yet.
    let rewires = current.is_none_or(|app| !rewired(&app.manifest, &target.manifest).is_empty());
    let agent = !by.is_owner();
    target.unseen = needs.is_empty()
        && (target.unseen && (agent || !matches!(action, Action::Apply { .. }))
            || agent && rewires);
    limit(world, by, &mut needs);
    Ok(Plan {
        app: name,
        target: Target::App(Box::new(target)),
        fetch: world.copy.and_then(|copy| copy.from.clone()),
        data,
        preview: Preview {
            review: None,
            effects,
            needs_approval: needs,
            undoable: undoable(action),
            asks,
            warning: None,
        },
        undoes: None,
        action: action.clone(),
    })
}

/// The caller has checked that `past` is the app's newest change, so the app is as it left it.
pub fn plan_undo(world: &World, past: &Past, by: &Actor) -> Result<Plan> {
    let Some(current) = world.apps.get(&past.app) else {
        return invalid("The app was erased, so this can't be undone.");
    };
    let mut target = match &past.before {
        Some(before) => before.clone(),
        // The app didn't exist. Its data is kept, so that this can be undone too.
        None => App {
            wanted: false,
            removed: true,
            ..current.clone()
        },
    };
    // Undo can roll back the app or its data. Keep capacity that the app
    // may already have used since its disk was enlarged.
    if target.manifest.disk < current.manifest.disk {
        target.manifest.disk = current.manifest.disk;
        target.file = target.manifest.to_toml();
    }
    names_are_free(world, &past.app, &target)?;
    let app = past.app.clone();
    let data = past.data_back.then(|| copy_id(past.id));
    let action = match &past.action {
        _ if target.removed => Action::Remove { app },
        Action::Start { .. } => Action::Stop { app },
        Action::Stop { .. } => Action::Start { app },
        Action::SetSecret { secret, .. } => Action::SetSecret {
            app,
            secret: secret.clone(),
        },
        Action::Restore { .. } => Action::Restore {
            app,
            copy: copy_id(past.id),
        },
        _ => Action::Apply {
            file: target.file.clone(),
        },
    };
    let mut effects = effects(world, &action, Some(current), &target);
    if data.is_some() {
        effects.extend(data_goes_back(past.at));
    }
    let mut needs = vec![];
    if !by.is_owner() {
        // Starting and stopping is free anyway.
        let own = past.by.is_owner()
            && !matches!(past.action, Action::Start { .. } | Action::Stop { .. });
        if own {
            needs.push("You made the change that this undoes.".into());
        }
        needs.extend(self::needs(world, Some(current), &target, !own));
    }
    limit(world, by, &mut needs);
    Ok(Plan {
        app: past.app.clone(),
        action,
        data,
        fetch: None,
        undoes: Some(past.id),
        preview: Preview {
            review: None,
            effects,
            needs_approval: needs,
            undoable: true,
            asks: asks(&target),
            warning: None,
        },
        target: Target::App(Box::new(target)),
    })
}

fn undoable(action: &Action) -> bool {
    !matches!(
        action,
        Action::Restart { .. } | Action::Erase { .. } | Action::Backup | Action::Quarantine { .. }
    )
}
fn limit(world: &World, by: &Actor, needs: &mut Vec<String>) {
    if !by.is_owner() && world.recent >= PER_HOUR {
        needs.push(format!(
            "Agents changed this app {PER_HOUR} times or more in the last hour."
        ));
    }
}

/// Parses an app file and refuses text that could look like something it isn't.
fn read(file: &str) -> Result<Manifest> {
    if let Some(c) = file
        .chars()
        .find(|c| is_hidden(*c) && !matches!(c, '\n' | '\r' | '\t'))
    {
        return invalid(format!(
            "The app file contains a hidden character ({}). Take it out.",
            c.escape_unicode()
        ));
    }
    let manifest = Manifest::parse(file).or_else(invalid)?;
    // The same characters, written as `\u202e`.
    let texts = [&manifest.title, &manifest.about]
        .into_iter()
        .chain(&manifest.website)
        .chain(&manifest.first_use)
        .chain(manifest.secrets.values().filter_map(|s| s.about.as_ref()));
    let paths = manifest
        .services
        .values()
        .flat_map(|s| {
            let own = s.files.keys().chain(&s.data).chain(&s.scratch);
            own.chain(s.folders.keys())
        })
        .chain(manifest.folders.values().filter_map(|f| f.from.as_ref()));
    if manifest
        .network
        .provides
        .values()
        .any(|port| matches!(port, 0 | 53))
    {
        return invalid("`provides` has a port that can't be used.");
    }
    if texts.chain(paths).any(|text| text.chars().any(is_hidden)) {
        return invalid("A title, description or path contains a hidden character. Take it out.");
    }
    if manifest
        .secrets
        .values()
        .filter_map(|s| s.about.as_ref())
        .any(|about| about.trim().is_empty() || about.chars().count() > 160)
    {
        return invalid("A secret's `about` must be one line of up to 160 characters.");
    }
    let network = &manifest.network;
    for (what, count) in [
        ("outbound", network.outbound.len()),
        ("provides", network.provides.len()),
        ("uses", network.uses.len()),
        ("secrets", manifest.secrets.len()),
        ("folders", manifest.folders.len()),
        ("home.reach", manifest.home.reach.len()),
        ("home.answer", manifest.home.answer.len()),
    ] {
        if count > 24 {
            return invalid(format!("`{what}` may have at most 24 entries."));
        }
    }
    Ok(manifest)
}

// From an action to a target.

/// An image whose address stays the same stays exactly the one that is installed, so that a change
/// of memory never brings another version along. Applying the same file again is how to get what
/// its tags mean now.
pub fn pinned(current: Option<&App>, manifest: &Manifest) -> BTreeMap<String, Fetched> {
    let Some(current) = current.filter(|app| app.removed || app.manifest != *manifest) else {
        return BTreeMap::new();
    };
    let image = |m: &Manifest, service: &String| m.services.get(service).map(|s| s.image.clone());
    current
        .images
        .iter()
        .filter(|(service, _)| image(&current.manifest, service) == image(manifest, service))
        .map(|(service, fetched)| (service.clone(), fetched.clone()))
        .collect()
}
fn applied(world: &World, current: Option<&App>, manifest: Manifest, file: String) -> App {
    let secrets = current.map_or_else(BTreeMap::new, |app| app.secrets.clone());
    App {
        links: links(world, current, &manifest),
        images: pinned(current, &manifest),
        secrets: declared(secrets, &manifest),
        unseen: current.is_some_and(|app| app.unseen),
        // A stopped app stays stopped. One that is new or was removed starts.
        wanted: current.is_none_or(|app| app.removed || app.wanted),
        removed: false,
        born: current.map_or(0, |app| app.born),
        last: current.map_or(0, |app| app.last),
        used_mib: current.and_then(|app| app.used_mib),
        file,
        manifest,
    }
}
fn restored(world: &World, current: &App, copy: &Saved) -> App {
    let mut manifest = copy.app.manifest.clone();
    // What it was given since then, it may need by now.
    manifest.memory = manifest.memory.max(current.manifest.memory);
    manifest.disk = manifest.disk.max(current.manifest.disk);
    manifest.cpus = manifest.cpus.max(current.manifest.cpus);
    let mut secrets = copy.app.secrets.clone();
    // Generated values belong to the data, such as a database's password. What someone typed is
    // newer than the copy.
    secrets.retain(|name, held| !held.typed || !current.secrets.contains_key(name));
    for (name, held) in &current.secrets {
        if held.typed {
            secrets.insert(name.clone(), held.clone());
        } else {
            secrets.entry(name.clone()).or_insert(held.clone());
        }
    }
    App {
        file: if manifest == copy.app.manifest {
            copy.app.file.clone()
        } else {
            manifest.to_toml()
        },
        images: copy.app.images.clone(),
        secrets: declared(secrets, &manifest),
        links: links(world, Some(current), &manifest),
        manifest,
        unseen: current.unseen || copy.app.unseen,
        ..current.clone()
    }
}
fn declared(mut secrets: BTreeMap<String, Held>, manifest: &Manifest) -> BTreeMap<String, Held> {
    secrets.retain(|name, _| manifest.secrets.contains_key(name));
    secrets
}
fn is_declared(target: &App, name: &str) -> Result<()> {
    if target.manifest.secrets.contains_key(name) {
        return Ok(());
    }
    invalid(format!(
        "The app's file declares no secret called \"{}\".",
        clean(name, 48)
    ))
}
/// Trine makes it anew, or the owner is asked for it.
fn forget_secret(target: &mut App, name: &str) -> Result<()> {
    is_declared(target, name)?;
    target.secrets.remove(name);
    Ok(())
}
/// A value from the owner.
pub fn type_in(target: &mut App, name: &str, value: &str) -> Result<()> {
    is_declared(target, name)?;
    if value.is_empty() || value.len() > 8192 || value.contains('\0') {
        return invalid("A secret must have between 1 and 8192 characters.");
    }
    let held = Held {
        value: value.into(),
        typed: true,
    };
    target.secrets.insert(name.into(), held);
    Ok(())
}
/// Settles where each name in `uses` leads.
fn links(world: &World, current: Option<&App>, manifest: &Manifest) -> BTreeMap<String, Link> {
    manifest
        .uses()
        .filter_map(|name| {
            let provider = world
                .apps
                .iter()
                .find(|(_, app)| !app.removed && app.manifest.network.provides.contains_key(name))
                .map(|(app, record)| Link {
                    app: app.clone(),
                    born: record.born,
                });
            // A link to an app that is away stays, for when it comes back.
            let link = provider.or_else(|| current?.links.get(name).cloned())?;
            Some((name.to_owned(), link))
        })
        .collect()
}
fn names_are_free(world: &World, name: &str, target: &App) -> Result<()> {
    if target.removed {
        return Ok(());
    }
    for provided in target.manifest.network.provides.keys() {
        let other = world
            .apps
            .iter()
            .find(|(app, record)| {
                *app != name
                    && !record.removed
                    && record.manifest.network.provides.contains_key(provided)
            })
            .map(|(app, _)| app)
            .or_else(|| world.coming.get(provided).filter(|app| *app != name));
        if let Some(other) = other {
            return invalid(format!(
                "`{other}` already provides `{provided}`. Choose another name."
            ));
        }
    }
    sharing::refused(world, target).map_or(Ok(()), invalid)
}

// What the owner decides.

/// Secrets without a value that Trine can't make.
fn asks(target: &App) -> BTreeMap<String, String> {
    if target.removed {
        return BTreeMap::new();
    }
    target
        .manifest
        .secrets
        .iter()
        .filter(|(name, secret)| secret.generate.is_none() && !target.secrets.contains_key(*name))
        .map(|(name, secret)| (name.clone(), secret.about.clone().unwrap_or_default()))
        .collect()
}
fn needs(world: &World, current: Option<&App>, target: &App, returning: bool) -> Vec<String> {
    let mut needs = gains(world, current, target, returning);
    // Otherwise an agent could first change what runs, and then ask for something harmless.
    if !needs.is_empty() && current.is_some_and(|app| app.unseen) {
        needs.push(UNSEEN.into());
    }
    needs
}
/// `returning` is for the undo of an agent's own change. The app was in that state a moment ago,
/// so only more reach and secrets count.
fn gains(world: &World, current: Option<&App>, target: &App, returning: bool) -> Vec<String> {
    if target.removed {
        return vec![];
    }
    let mut needs = vec![];
    // A removed app reaches nothing, so bringing one back is reaching more. Undoing a removal is
    // the way back to what the owner agreed to before.
    let reaching = current.filter(|app| !app.removed || returning);

    let old = reaching.map_or_else(Vec::new, |app| hosts(&app.manifest));
    for host in hosts(&target.manifest) {
        if !old.iter().any(|o| covers(o, &host)) {
            needs.push(format!("It could reach {}.", place(&host)));
        }
    }
    let had = reaching.map(|app| &app.manifest);
    needs.extend(sharing::gains(world, had, &target.manifest));
    for (name, link) in &target.links {
        if reaching.and_then(|app| app.links.get(name)) != Some(link) {
            // That people sign in is no reason to ask the owner. `effects` says so.
            if name != PEOPLE || link.app != PEOPLE {
                needs.push(format!(
                    "It could reach `{name}`, which `{}` provides.",
                    link.app
                ));
            }
            // An agent could have made it one that passes on what it gets.
            if world.apps.get(&link.app).is_some_and(|app| app.unseen) {
                needs.push(format!(
                    "An agent chose what `{}` runs, and you haven't approved that yet.",
                    link.app
                ));
            }
        }
    }
    for (name, port) in &target.manifest.network.provides {
        // It is what this app is for, and no other can provide it.
        if name == PEOPLE {
            continue;
        }
        if reaching.and_then(|app| app.manifest.network.provides.get(name)) != Some(port) {
            needs.push(format!(
                "It would offer port {port} to other apps as `{name}`."
            ));
        }
    }
    for name in asks(target).keys() {
        needs.push(format!("It asks you for the secret `{name}`."));
    }
    let typed = |app: &App| app.secrets.values().any(|held| held.typed);
    if let Some(current) = current {
        for (name, held) in &current.secrets {
            let new = target.secrets.get(name);
            let declared = target.manifest.secrets.contains_key(name);
            if declared && new != Some(held) && (held.typed || new.is_some_and(|n| n.typed)) {
                needs.push(format!("It replaces the value of the secret `{name}`."));
            }
        }
    }
    for (name, held) in &target.secrets {
        if held.typed && current.is_none_or(|app| !app.secrets.contains_key(name)) {
            needs.push(format!("It sets the value of the secret `{name}`."));
        }
    }
    let Some(current) = current else {
        return needs;
    };
    // Another app may have connected since this one last ran like that, so also on the way back.
    let rewires = !rewired(&current.manifest, &target.manifest).is_empty();
    let users = connected(world, current);
    if rewires && !users.is_empty() {
        needs.push(format!(
            "It changes how the app runs, and {} can send it data.",
            list(&users)
        ));
    }
    if !current.removed {
        needs.extend(opened(&current.manifest, &target.manifest));
    }
    if returning {
        return needs;
    }
    for (service, image) in images(&target.manifest) {
        let source = image.source();
        if Image::parse(
            current
                .manifest
                .services
                .get(service)
                .map_or("", |s| &s.image),
        )
        .is_none_or(|old| old.source() != source)
        {
            needs.push(format!("`{service}` would run software from {source}."));
        }
    }
    let networked = |app: &App| !app.manifest.network.outbound.is_empty() || !app.links.is_empty();
    if rewires {
        if networked(current) || networked(target) {
            needs.push("It changes how the app runs, and the app has network access.".into());
        }
        if [current, target]
            .iter()
            .any(|app| sharing::is_connected(&app.manifest))
        {
            needs.push("It changes how the app runs, and the app can reach shared folders or devices at home.".into());
        }
        if typed(current) || typed(target) || !asks(target).is_empty() {
            needs.push("It changes how the app runs, and the app has a secret you typed.".into());
        }
    }
    needs
}
/// Who could get in that couldn't before.
fn opened(old: &Manifest, new: &Manifest) -> Vec<String> {
    let Some(before) = &old.sign_in else {
        return vec![];
    };
    let Some(after) = &new.sign_in else {
        return vec!["People could open it without signing in to this server.".into()];
    };
    let mut found: Vec<_> = after
        .who
        .iter()
        .filter(|role| !before.who.contains(role))
        .map(|role| format!("Every {} could open it.", role.word()))
        .collect();
    if after
        .callbacks
        .iter()
        .any(|at| !before.callbacks.contains(at))
    {
        found.push("It changes where people come back to after signing in.".into());
    }
    found
}
fn hosts(manifest: &Manifest) -> Vec<Reach> {
    let mut all = manifest.network.hosts().unwrap_or_default();
    all.extend(manifest.home.devices().unwrap_or_default());
    all
}
fn covers(old: &Reach, new: &Reach) -> bool {
    old == new
        || matches!((old, new), (Reach::Host { host, port }, Reach::Host { port: wanted, .. })
            if host == "*" && port == wanted)
}
fn place(reach: &Reach) -> String {
    match reach {
        Reach::Host { host, .. } if host == "*" => "any public website".into(),
        Reach::Host { host, port } => format!("{host} on port {port}"),
        Reach::App { service, .. } => format!("`{service}`"),
        Reach::Home { address, port, udp } => {
            let udp = if *udp { " (UDP)" } else { "" };
            format!("the device {address} at home, on port {port}{udp}")
        }
    }
}
pub fn images(manifest: &Manifest) -> impl Iterator<Item = (&String, Image)> {
    manifest
        .services
        .iter()
        .filter_map(|(name, service)| Some((name, Image::parse(&service.image)?)))
}
/// Differences in what runs and with what, each as a sentence. Image tags and sizes don't count.
fn rewired(old: &Manifest, new: &Manifest) -> Vec<String> {
    let mut found = vec![];
    for name in old.services.keys() {
        if !new.services.contains_key(name) {
            found.push(format!("Takes away the service `{name}`."));
        }
    }
    for (name, service) in &new.services {
        let Some(before) = old.services.get(name) else {
            found.push(format!(
                "Adds the service `{name}`, which runs {}.",
                service.image
            ));
            continue;
        };
        let Service {
            image: _,
            command,
            env,
            files,
            data,
            scratch,
            folders,
            after,
            ready,
        } = service;
        if *command != before.command {
            found.push(format!("Changes the command of `{name}`."));
        }
        let differ = |a: &BTreeMap<String, String>, b: &BTreeMap<String, String>| {
            let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
            keys.into_iter()
                .filter(|key| a.get(*key) != b.get(*key))
                .cloned()
                .collect::<Vec<_>>()
        };
        let changed = differ(&before.env, env);
        if !changed.is_empty() {
            found.push(format!(
                "Changes the environment of `{name}`: {}.",
                list(&changed)
            ));
        }
        let changed = differ(&before.files, files);
        if !changed.is_empty() {
            found.push(format!("Changes files of `{name}`: {}.", list(&changed)));
        }
        if data.iter().any(|path| !before.data.contains(path)) || *data != before.data {
            found.push(format!(
                "Changes which folders of `{name}` are kept: {}.",
                if data.is_empty() {
                    "none".into()
                } else {
                    list(data)
                }
            ));
        }
        if *scratch != before.scratch {
            found.push(format!(
                "Changes which other folders `{name}` can write to: {}.",
                if scratch.is_empty() {
                    "none".into()
                } else {
                    list(scratch)
                }
            ));
        }
        if *folders != before.folders {
            let places: Vec<_> = folders.keys().cloned().collect();
            found.push(match places.is_empty() {
                true => format!("`{name}` no longer sees any shared folder."),
                false => format!(
                    "Changes where `{name}` sees shared folders: {}.",
                    list(&places)
                ),
            });
        }
        if *after != before.after || *ready != before.ready {
            found.push(format!("Changes when `{name}` starts and counts as ready."));
        }
    }
    let port = |m: &Manifest| m.web.as_ref().map(|web| web.port);
    if port(old) != port(new) {
        found.push(match port(new) {
            Some(port) => format!("Takes its web page from port {port}."),
            None => "Takes away its web page.".into(),
        });
    }
    found
}
pub fn list(items: &[String]) -> String {
    const SHOWN: usize = 12;
    let mut text = items
        .iter()
        .take(SHOWN)
        .map(|item| quoted(item, 80))
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > SHOWN {
        text.push_str(&format!(" and {} more", items.len() - SHOWN));
    }
    text
}

// What it does, in sentences.

fn erasing(
    world: &World,
    app: String,
    current: Option<&App>,
    backup: bool,
    by: &Actor,
) -> Result<Plan> {
    let forever = match current {
        None if !backup => return no_app(&app),
        None if !world.in_backup => {
            return invalid(format!(
                "The backup has nothing of an app called \"{}\".",
                clean(&app, 40)
            ));
        }
        None => format!("Deletes everything the backup has of `{app}`, for good."),
        Some(current) if !current.removed => {
            return invalid(format!(
                "Remove `{app}` first. Only a removed app can be erased."
            ));
        }
        Some(current) => {
            // Otherwise an app that gets the name later could turn up behind their connection.
            let mut users = connected(world, current);
            users.retain(|user| !world.apps[user].removed);
            if app == PEOPLE {
                let more = world.apps.iter().filter(|(_, app)| signs_in(app));
                users.extend(more.map(|(name, _)| name.clone()));
                users.sort();
                users.dedup();
            }
            if !users.is_empty() {
                return invalid(format!(
                    "{} is still set up to use `{app}`. Take that out of its `uses` first, or remove it.",
                    list(&users)
                ));
            }
            let place = match (backup, world.in_backup) {
                (true, true) => "on this box and in the backup, for good.",
                (false, true) => "on this box, for good. What is in the backup stays there.",
                _ => "on this box, for good.",
            };
            format!("Deletes the data of `{app}` and every copy of it {place}")
        }
    };
    Ok(Plan {
        action: Action::Erase {
            app: app.clone(),
            backup: backup && world.in_backup,
        },
        target: Target::Erased,
        data: None,
        fetch: None,
        undoes: None,
        preview: Preview {
            review: None,
            needs_approval: if by.is_owner() {
                vec![]
            } else {
                vec!["This can't be undone.".into()]
            },
            effects: vec![forever],
            undoable: false,
            asks: BTreeMap::new(),
            warning: None,
        },
        app,
    })
}
/// Something that isn't about one app: what it does, and why the owner decides when an agent asks.
pub fn plain(action: &Action, target: Target, by: &Actor, effect: &str, needs: &[&str]) -> Plan {
    let needs = if by.is_owner() { &[] } else { needs };
    Plan {
        app: String::new(),
        action: action.clone(),
        target,
        data: None,
        fetch: None,
        undoes: None,
        preview: Preview {
            review: None,
            effects: vec![effect.into()],
            needs_approval: needs.iter().map(|need| (*need).into()).collect(),
            undoable: false,
            asks: BTreeMap::new(),
            warning: None,
        },
    }
}
fn data_goes_back(at: i64) -> [String; 2] {
    [
        format!("Puts its data back to how it was on {}.", time(at)),
        "What was added since then is no longer in the app. It stays in a copy that is made first."
            .into(),
    ]
}
fn effects(world: &World, action: &Action, current: Option<&App>, target: &App) -> Vec<String> {
    let name = &target.manifest.name;
    let Some(current) = current else {
        return installing(world, target);
    };
    let mut out = vec![];
    match (current.removed, target.removed) {
        (false, true) => {
            out.push(format!("Stops `{name}` and takes it away."));
            out.push("Its data is kept, so this can be undone.".into());
            out.extend(left_alone(world, current, target));
            return out;
        }
        (true, true) => return vec!["It stays removed.".into()],
        (true, false) => {
            out.push(format!("Brings back `{name}` with the data it had."));
            out.extend(world.config.page_problem(&target.manifest));
        }
        (false, false) => {}
    }
    let (old, new) = (&current.manifest, &target.manifest);
    for (service, image) in images(new) {
        let Some(before) = old
            .services
            .get(service)
            .and_then(|s| Image::parse(&s.image))
        else {
            continue;
        };
        if before.source() != image.source() {
            out.push(format!(
                "Replaces the image of `{service}`: {} instead of {}.",
                new.services[service].image, old.services[service].image
            ));
        } else if before.tag != image.tag {
            out.push(format!(
                "Changes `{service}` from version {} to {}.",
                before.tag, image.tag
            ));
        } else if before.digest != image.digest {
            out.push(format!("Runs another build of `{service}` {}.", image.tag));
        }
    }
    out.extend(rewired(old, new));
    for (service, before) in &old.services {
        let now = new.services.get(service).map_or(&[][..], |s| &s.data);
        let left: Vec<_> = before
            .data
            .iter()
            .filter(|path| !now.contains(path))
            .cloned()
            .collect();
        if !left.is_empty() {
            out.push(format!(
                "`{service}` no longer sees the data in {}. It stays on the disk, unused.",
                list(&left)
            ));
        }
    }
    if old.memory != new.memory {
        out.push(format!(
            "Changes its memory from {} to {}.",
            old.memory, new.memory
        ));
    }
    if old.cpus != new.cpus {
        out.push(format!(
            "Changes its CPUs from {} to {}.",
            old.cpus, new.cpus
        ));
    }
    if new.disk > old.disk {
        out.push(format!("Grows its disk from {} to {}.", old.disk, new.disk));
    }
    out.extend(reach_changes(world, Some(current), target));
    out.extend(sharing::changes(world, Some(current), target));
    if old.sign_in != new.sign_in {
        out.push(match &new.sign_in {
            Some(sign_in) => who_opens(sign_in),
            None => "It no longer has people sign in with Pocket ID.".into(),
        });
    }
    for (secret, held) in &current.secrets {
        if !new.secrets.contains_key(secret) {
            out.push(format!("Forgets the secret `{secret}`."));
        } else if target.secrets.get(secret).is_some_and(|new| new != held) {
            out.push(format!("Changes the value of the secret `{secret}`."));
        }
    }
    for (secret, about) in &new.secrets {
        if target.secrets.contains_key(secret) {
            continue;
        }
        out.push(match about.generate {
            Some(_) => format!("Makes a new value for the secret `{secret}`."),
            None => format!("You type in the secret `{secret}`."),
        });
    }
    let texts = |m: &Manifest| {
        (
            m.title.clone(),
            m.about.clone(),
            m.website.clone(),
            m.first_use.clone(),
        )
    };
    if texts(old) != texts(new) {
        out.push("Changes its title or description.".into());
    }
    if old.web.as_ref().map(|w| &w.health) != new.web.as_ref().map(|w| &w.health) {
        out.push("Changes how its health is checked.".into());
    }
    let needs = |m: &Manifest| m.web.as_ref().and_then(|web| web.needs_https);
    if needs(old) != needs(new) {
        out.push("Changes what its file says about needing an https:// address.".into());
        if !current.removed {
            out.extend(world.config.page_problem(new));
        }
    }

    let refreshed = matches!(action, Action::Apply { .. }) && old == new && !current.removed;
    if refreshed && out.is_empty() {
        out.push("Changes nothing in its file. An image whose tag has moved is updated.".into());
    }
    match (current.wanted, target.wanted) {
        (false, true) => out.push(format!("Starts `{name}`.")),
        (true, false) => out.push(format!("Stops `{name}`. It stays stopped until started.")),
        (true, true) if matches!(action, Action::Restart { .. }) => {
            out.push(format!("Restarts `{name}`."));
        }
        (true, true) if matches!(action, Action::Start { .. }) => {
            out.push("It should already run. Starts it if it doesn't.".into());
        }
        (true, true) if refreshed => {}
        (true, true) if !current.runs_like(target) => out.push(format!(
            "Stops `{name}` for a moment to copy its data, and starts it again."
        )),
        (true, true) if !out.is_empty() => out.push("It keeps running meanwhile.".into()),
        (false, false) if !out.is_empty() => out.push("It stays stopped.".into()),
        _ => {}
    }
    out
}
fn installing(world: &World, target: &App) -> Vec<String> {
    let manifest = &target.manifest;
    let from: Vec<_> = manifest
        .services
        .values()
        .map(|s| s.image.clone())
        .collect();
    let mut out = vec![format!(
        "Installs `{}` from {}.",
        manifest.name,
        from.join(", ")
    )];
    out.extend(world.config.page_problem(manifest));
    out.push(format!(
        "It gets up to {} of memory and {} of disk.",
        manifest.memory, manifest.disk
    ));
    let reach = reach_changes(world, None, target);
    if manifest.network.outbound.is_empty() {
        let only = |name: &String| name == PEOPLE;
        if target.links.is_empty() {
            out.push("It can't reach the internet or other apps.".into());
        } else if target.links.keys().all(only) {
            out.push(
                "It can't reach the internet or other apps, except to ask who signs in.".into(),
            );
        }
    }
    out.extend(reach);
    out.extend(sharing::changes(world, None, target));
    out.extend(manifest.sign_in.as_ref().map(who_opens));
    for (secret, about) in &manifest.secrets {
        if about.generate.is_none() {
            out.push(format!("You type in the secret `{secret}`."));
        }
    }
    out
}
fn who_opens(sign_in: &SignIn) -> String {
    let who: Vec<_> = sign_in.who.iter().map(|role| role.group()).collect();
    let who = match who.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => who.concat(),
    };
    let first = if sign_in.first_is_admin {
        " The app makes the first of them its administrator, so only admins can open it until one has."
    } else {
        ""
    };
    format!("People open it with their sign-in for this server: {who}.{first}")
}
/// Reach that is gained and lost, whoever has to agree to it.
fn reach_changes(world: &World, current: Option<&App>, target: &App) -> Vec<String> {
    let mut out = vec![];
    let old = current.map_or_else(Vec::new, |app| hosts(&app.manifest));
    let new = hosts(&target.manifest);
    for host in new.iter().filter(|h| !old.contains(h)) {
        out.push(format!("It can reach {}.", place(host)));
    }
    for host in old.iter().filter(|h| !new.contains(h)) {
        out.push(format!("It can no longer reach {}.", place(host)));
    }
    for name in target.manifest.uses() {
        let before = current.and_then(|app| app.links.get(name));
        match target.links.get(name) {
            Some(link) if before != Some(link) => {
                if name != PEOPLE {
                    out.push(format!(
                        "It can reach `{name}`, which `{}` provides.",
                        link.app
                    ));
                }
                out.extend(world.pages.get(&link.app).cloned());
            }
            Some(_) => {}
            None => out.push(format!(
                "It asks for `{name}`, which no app provides. It isn't connected, also not when an app provides it later, until its file is applied again."
            )),
        }
    }
    let old_links = current.map_or_else(BTreeMap::new, |app| app.links.clone());
    for name in old_links.keys().filter(|n| !target.links.contains_key(*n)) {
        out.push(format!("It can no longer reach `{name}`."));
    }
    let new = &target.manifest.network.provides;
    let none = BTreeMap::new();
    let old = current.map_or(&none, |app| &app.manifest.network.provides);
    let back = current.is_some_and(|app| app.removed);
    for (name, port) in new {
        if old.get(name) == Some(port) && !back {
            continue;
        }
        out.push(format!("It offers port {port} to other apps as `{name}`."));
        for (user, app) in users(world, name, &target.manifest.name) {
            out.push(if is_linked(app, name, target) {
                format!("`{user}` is allowed to use `{name}`. It connects at its next start.")
            } else {
                format!("`{user}` asks for `{name}`, but isn't connected until its own file is applied again.")
            });
        }
    }
    if let Some(current) = current {
        out.extend(left_alone(world, current, target));
    }
    out
}
fn users<'a>(
    world: &'a World,
    name: &'a str,
    provider: &'a str,
) -> impl Iterator<Item = (&'a String, &'a App)> {
    world.apps.iter().filter(move |(user, app)| {
        *user != provider && !app.removed && app.manifest.uses().any(|u| u == name)
    })
}
fn is_linked(user: &App, name: &str, provider: &App) -> bool {
    user.links
        .get(name)
        .is_some_and(|l| l.app == provider.manifest.name && l.born == provider.born)
}
/// The apps that are connected to this one. Also those that were removed: they keep the
/// connection, and can come back with it.
fn connected(world: &World, provider: &App) -> Vec<String> {
    let used = |user: &App| {
        user.links
            .keys()
            .any(|name| is_linked(user, name, provider))
    };
    let all = world.apps.iter();
    all.filter(|(_, app)| used(app))
        .map(|(name, _)| name.clone())
        .collect()
}
/// Apps that lose something `current` provides.
fn left_alone(world: &World, current: &App, target: &App) -> Vec<String> {
    let kept = &target.manifest.network.provides;
    current
        .manifest
        .network
        .provides
        .keys()
        .filter(|name| !current.removed && (target.removed || !kept.contains_key(*name)))
        .flat_map(|name| {
            users(world, name, &current.manifest.name)
                .filter(|(_, app)| is_linked(app, name, current))
                .map(move |(user, _)| format!("`{user}` can no longer reach `{name}`."))
        })
        .collect()
}

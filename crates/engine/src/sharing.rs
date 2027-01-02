//! What an app gets to see outside itself: folders that it shares, and the home network. Part of the
//! [policy](crate::policy).
use crate::{
    policy::World,
    record::App,
    text::{clean, quoted},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::Ipv4Addr,
};
use trine_core::{
    home::{Folder, Place, shared},
    manifest::Manifest,
    vm::Answer,
};

/// What the app may open, and whether it may also change that.
fn opens(manifest: &Manifest) -> BTreeMap<Place, bool> {
    let mut out = BTreeMap::new();
    for (name, folder) in &manifest.folders {
        *out.entry(folder.place(name)).or_default() |= folder.write;
    }
    out
}
fn answers(manifest: &Manifest) -> Vec<Answer> {
    manifest.home.answers().unwrap_or_default()
}
fn called(world: &World, place: &Place) -> String {
    match place {
        Place::Here(name) => format!("the shared folder `{name}`"),
        Place::Drive { id, folder } => {
            let drive = world.drives.get(id).unwrap_or(id);
            format!("{} on the drive {}", quoted(folder, 120), quoted(drive, 60))
        }
    }
}
fn at(answer: &Answer) -> String {
    let udp = if answer.udp { " (UDP)" } else { "" };
    format!("port {}{udp}", answer.port)
}
/// What to enter in a device that uses it, or in the router. `here` is this server at home.
pub fn at_home(manifest: &Manifest, here: Option<Ipv4Addr>) -> Option<String> {
    let all = answers(manifest);
    let has = |port, udp| all.iter().any(|a| (a.port, a.udp) == (port, udp));
    let ports: BTreeSet<u16> = all.iter().map(|answer| answer.port).collect();
    let ports = ports.into_iter().map(|port| {
        let how = match (has(port, false), has(port, true)) {
            (true, true) => " (TCP and UDP)",
            (false, _) => " (UDP)",
            _ => "",
        };
        format!("port {port}{how}")
    });
    let ports = ports.collect::<Vec<_>>().join(" and ");
    (!ports.is_empty()).then(|| match here {
        Some(here) => format!("at {here}, {ports}"),
        None => format!("on {ports}, once this server is in a home network"),
    })
}
/// Its folders apart from their room.
pub fn without_sizes(manifest: &Manifest) -> BTreeMap<String, Folder> {
    let mut folders = manifest.folders.clone();
    for folder in folders.values_mut() {
        folder.size = None;
    }
    folders
}
/// Whether it has anything to do with files or devices that aren't its own.
pub fn is_connected(manifest: &Manifest) -> bool {
    !manifest.folders.is_empty() || !manifest.home.is_empty()
}

/// What it would get that it doesn't have. The owner agrees to each of these, whoever asks. Devices
/// it may reach are with the other places it reaches.
pub fn gains(world: &World, had: Option<&Manifest>, new: &Manifest) -> Vec<String> {
    let old = had.map(opens).unwrap_or_default();
    let mut needs = vec![];
    for (place, write) in opens(new) {
        let what = called(world, &place);
        match (old.get(&place), write) {
            (Some(true), _) | (Some(false), false) => {}
            (_, true) => needs.push(format!(
                "It could read, change and delete what is in {what}."
            )),
            (None, false) => needs.push(format!("It could read what is in {what}.")),
        }
    }
    let old = had.map(answers).unwrap_or_default();
    for answer in answers(new).iter().filter(|a| !old.contains(a)) {
        needs.push(format!(
            "Every device at home could reach it on {}, without signing in to this server.",
            at(answer)
        ));
    }
    let kept = |m: &Manifest, name: &String| m.folders.get(name).is_none_or(|f| f.backup);
    for (name, folder) in &new.folders {
        if !folder.backup && had.is_none_or(|had| kept(had, name)) {
            needs.push(format!(
                "The backup would leave out the shared folder `{name}`."
            ));
        }
    }
    needs
}

/// The same for whoever reads what a change does, with what is lost.
pub fn changes(world: &World, current: Option<&App>, target: &App) -> Vec<String> {
    let new = &target.manifest;
    let had = current.filter(|app| !app.removed).map(|app| &app.manifest);
    let mut out = vec![];
    let (old, now) = (had.map(opens).unwrap_or_default(), opens(new));
    for (name, folder) in &new.folders {
        let Some(size) = folder.size else {
            continue;
        };
        match world.folders.get(name) {
            None => out.push(format!(
                "Makes the shared folder `{name}` on this server, with room for {size}."
            )),
            Some(has) if *has < u64::from(size.mib) => {
                out.push(format!("Gives the shared folder `{name}` room for {size}."))
            }
            Some(_) => {}
        }
    }
    let mut writes = false;
    for (place, write) in &now {
        let what = called(world, place);
        if old.get(place) == Some(write) {
            continue;
        }
        let others = match place {
            Place::Here(name) => also(world, name, &new.name),
            Place::Drive { .. } => String::new(),
        };
        writes |= write;
        out.push(match write {
            true => format!("It can read, change and delete what is in {what}{others}."),
            false if old.contains_key(place) => {
                format!("It can only read what is in {what} now{others}.")
            }
            false => format!("It can read what is in {what}{others}."),
        });
        if matches!(place, Place::Drive { .. }) && !old.contains_key(place) {
            out.push("What is on a drive isn't in the backup.".into());
        }
    }
    if writes {
        out.push(
            "An undo doesn't bring back files that it changed or deleted in a shared folder."
                .into(),
        );
    }
    for place in old.keys().filter(|place| !now.contains_key(*place)) {
        let what = called(world, place);
        out.push(format!("It no longer sees {what}. The files stay there."));
    }
    let empty = BTreeMap::new();
    let before = had.map_or(&empty, |had| &had.folders);
    for (name, folder) in &new.folders {
        let kept = before.get(name).map(|f: &Folder| f.backup);
        match (kept, folder.backup) {
            (Some(true) | None, false) => {
                out.push(format!("The backup leaves out the shared folder `{name}`."));
            }
            (Some(false), true)
                if folder.size.is_some() && !left_out_by_others(world, name, new) =>
            {
                out.push(format!("The backup has the shared folder `{name}` again."));
            }
            _ => {}
        }
    }
    let (old, now) = (had.map(answers).unwrap_or_default(), answers(new));
    for answer in now.iter().filter(|a| !old.contains(a)) {
        out.push(format!("Devices at home can reach it on {}.", at(answer)));
    }
    for answer in old.iter().filter(|a| !now.contains(a)) {
        let at = at(answer);
        out.push(format!("Devices at home can no longer reach it on {at}."));
    }
    out
}
/// Who else can open a folder of this server.
fn also(world: &World, folder: &str, app: &str) -> String {
    let users = users(world.apps, folder).filter(|user| *user != app);
    let users: Vec<_> = users.map(|user| format!("`{user}`")).collect();
    match users.as_slice() {
        [] => String::new(),
        [one] => format!(", which {one} uses too"),
        [first @ .., last] => format!(", which {} and {last} use too", first.join(", ")),
    }
}
/// Whether the backup leaves it out. One app that says so is enough, because the owner agreed.
pub fn left_out(apps: &BTreeMap<String, App>, folder: &str) -> bool {
    users(apps, folder).any(|user| {
        let app = &apps[user];
        !app.removed && !app.manifest.folders[folder].backup
    })
}
fn left_out_by_others(world: &World, folder: &str, app: &Manifest) -> bool {
    let mut others = world.apps.clone();
    others.remove(&app.name);
    left_out(&others, folder)
}
/// The apps whose files name this folder, with those that were removed and can come back.
pub fn users<'a>(
    apps: &'a BTreeMap<String, App>,
    folder: &'a str,
) -> impl Iterator<Item = &'a str> {
    let uses = move |app: &App| {
        app.manifest
            .folders
            .get(folder)
            .is_some_and(|f| f.size.is_some())
    };
    let all = apps.iter();
    all.filter(move |(_, app)| uses(app))
        .map(|(name, _)| name.as_str())
}

/// The ports it answers on and its folders on this server, by names that no app can provide.
pub fn has(manifest: &Manifest) -> impl Iterator<Item = String> {
    let ports = answers(manifest).into_iter().map(|answer| at(&answer));
    let here = |folder: &(&String, &Folder)| folder.1.size.is_some();
    let folders = manifest.folders.iter().filter(here);
    ports.chain(folders.map(|(name, _)| shared(name)))
}
/// Which app answers at home on a port that Trine wants for itself.
pub fn answering(apps: &BTreeMap<String, App>, port: u16) -> Option<&str> {
    let on = |app: &App| {
        let all = answers(&app.manifest);
        !app.removed && all.iter().any(|a| a.port == port && !a.udp)
    };
    let mut all = apps.iter();
    all.find(|(_, app)| on(app)).map(|(name, _)| name.as_str())
}
/// What can't be, whoever asks.
pub fn refused(world: &World, target: &App) -> Option<String> {
    let app = &target.manifest;
    for place in opens(app).into_keys() {
        if let Place::Drive { folder, .. } = place
            && folder.eq_ignore_ascii_case(crate::settings::FOLDER)
        {
            return Some(format!(
                "`{}` on a drive is where Trine keeps backups. Use another folder.",
                crate::settings::FOLDER
            ));
        }
    }
    // While it is erased or brought back, it is said to be needed by itself.
    let held = app.folders.keys().find(|name| {
        let key = shared(name);
        target.wanted && world.coming.get(&key) == Some(&key)
    });
    if let Some(name) = held {
        return Some(format!(
            "The shared folder `{name}` is being erased or brought back. Wait until that is finished."
        ));
    }
    let own = world.config.address.as_ref().filter(|a| !a.proxy);
    for answer in answers(app) {
        if !answer.udp && own.is_some_and(|own| own.port == answer.port) {
            return Some(format!(
                "Trine answers on port {} itself. Use another one in `home.answer`.",
                answer.port
            ));
        }
        let other = world.apps.iter().find(|(name, other)| {
            **name != app.name
                && !other.removed
                && answers(&other.manifest)
                    .iter()
                    .any(|a| (a.port, a.udp) == (answer.port, answer.udp))
        });
        let coming = world.coming.get(&at(&answer)).filter(|by| **by != app.name);
        if let Some(other) = other.map(|(name, _)| name).or(coming) {
            return Some(format!(
                "`{}` already answers on {}. Use another port in `home.answer`.",
                clean(other, 40),
                at(&answer)
            ));
        }
    }
    None
}

//! Shared folders that outlive the apps which have them: what status says about them, and how they
//! get into the backup, back out of it, and away.
use crate::{
    engine::{Engine, fail, internal},
    now,
    policy::{self, Plan, Target},
    record::App,
    sharing,
    text::{is_hidden, quoted, time},
    work::guarded,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use trine_core::{
    api::{Action, Actor, Code, Failure, FolderCopy, SharedFolder, State},
    home::{Place, is_size, shared},
    host::{Repository, Room, Snapshot},
    manifest::Size,
};

/// What goes into the backup with the files.
#[derive(Serialize, Deserialize)]
struct Record {
    folder: String,
    size: Size,
}
/// From a backup, if it is one that Trine could have written for that folder.
pub(crate) fn size_in(folder: &str, record: &str) -> Result<Size, String> {
    let wrong = || format!("the record of the shared folder `{folder}` isn't right");
    let record: Record = serde_json::from_str(record).map_err(|_| wrong())?;
    match record.folder == folder && is_size(record.size) {
        true => Ok(record.size),
        false => Err(wrong()),
    }
}

fn size_of(room: &Room) -> Size {
    Size {
        mib: u32::try_from(room.size_mib).unwrap_or(u32::MAX),
    }
}

impl Engine {
    pub(crate) fn shared_folders(
        &self,
        apps: &BTreeMap<String, App>,
    ) -> Result<Vec<SharedFolder>, String> {
        let mut out = vec![];
        for (name, room) in self.host.folders()? {
            let users = sharing::users(apps, &name).filter(|user| !apps[*user].removed);
            let has = |user: &str| apps[user].manifest.folders[&name].write;
            let copies = self.store.remotes(&shared(&name))?.into_iter();
            out.push(SharedFolder {
                size_mib: room.size_mib,
                used_mib: room.used_mib,
                apps: users.map(|user| (user.to_owned(), has(user))).collect(),
                left_out: sharing::left_out(apps, &name),
                copies: copies.map(|c| FolderCopy { id: c.id, at: c.at }).collect(),
                name: shared(&name),
            });
        }
        Ok(out)
    }

    /// What a `restore` or `erase` does that names a folder in the place of an app.
    pub(crate) fn plan_folder(
        &self,
        action: &Action,
        folder: &str,
        coming: &BTreeMap<String, String>,
        by: &Actor,
    ) -> Result<Plan, Failure> {
        let has = self.host.folders().map_err(internal)?.remove(folder);
        let key = shared(folder);
        match action {
            Action::Restore { copy, .. } => {
                let (id, part) = copy.split_once('/').unwrap_or((copy, ""));
                let copies = self.store.remotes(&key).map_err(internal)?;
                let Some(found) = copies.into_iter().find(|copy| copy.id == id) else {
                    return fail(
                        Code::NotFound,
                        format!(
                            "The backup has no copy {} of the shared folder `{folder}`. `status` lists them.",
                            quoted(id, 40)
                        ),
                    );
                };
                if part.len() > 1000 || part.contains(is_hidden) {
                    return fail(Code::Invalid, "That isn't the name of a file or folder.");
                }
                let was = size_in(folder, &found.record).map_err(internal)?;
                let size = has.as_ref().map_or(was, size_of);
                let what = match part.is_empty() {
                    true => "every file".into(),
                    false => quoted(part, 200),
                };
                let mut effects = vec![
                    format!(
                        "Brings back {what} that is missing in the shared folder `{folder}`, as it was on {}.",
                        time(found.at)
                    ),
                    "What is in there now stays as it is.".into(),
                ];
                if has.is_none() {
                    effects.push(format!("Makes the folder again, with room for {size}."));
                }
                let mut plan = policy::plain(action, Target::Folder(size), by, "", &[]);
                plan.preview.effects = effects;
                plan.fetch = Some(found.snapshot);
                plan.app = key;
                Ok(plan)
            }
            Action::Erase { backup, .. } => {
                let apps = self.store.apps().map_err(internal)?;
                let users: Vec<_> = sharing::users(&apps, folder).collect();
                let user = users.first().copied();
                if let Some(user) = user.or(coming.get(&key).map(String::as_str)) {
                    let how = match apps.get(user).is_some_and(|app| app.removed) {
                        true => "It was removed and can come back. Erase it first.",
                        false => "Take the folder out of its file first.",
                    };
                    return fail(
                        Code::Invalid,
                        format!("`{user}` has the shared folder `{folder}`. {how}"),
                    );
                }
                let copies = self.store.remotes(&key).map_err(internal)?;
                let in_backup = self.config().backup.is_some() && !copies.is_empty();
                let place = match (has.is_some(), *backup && in_backup) {
                    (true, true) => "on this box and in the backup, for good.",
                    (true, false) if in_backup => {
                        "on this box, for good. What is in the backup stays there."
                    }
                    (true, false) => "on this box, for good.",
                    (false, true) => "in the backup, for good.",
                    (false, false) => {
                        return fail(
                            Code::NotFound,
                            format!("There is no shared folder `{folder}`."),
                        );
                    }
                };
                let action = Action::Erase {
                    app: key.clone(),
                    backup: *backup && in_backup,
                };
                let effect =
                    format!("Deletes the shared folder `{folder}` and every file in it {place}");
                let needs = ["This can't be undone."];
                let mut plan = policy::plain(&action, Target::Erased, by, &effect, &needs);
                plan.app = key;
                Ok(plan)
            }
            _ => fail(
                Code::Invalid,
                format!(
                    "A shared folder can only be restored or erased. The files of the apps that have `{folder}` say the rest."
                ),
            ),
        }
    }

    /// Carries out a `restore` of a folder.
    pub(crate) fn run_restore_folder(
        &self,
        id: u64,
        folder: &str,
        snapshot: &str,
        size: Size,
        copy: &str,
    ) {
        let part = copy.split_once('/').map_or("", |(_, part)| part);
        let done = guarded(|| {
            let to = self.repository()?.ok_or("Backups aren't set up.")?;
            self.note(id, "Fetching the files from the backup.");
            self.host.open_backup(&to)?;
            self.host.fetch_folder(&to, snapshot, folder, size, part)
        });
        match done {
            Ok(true) => self.end(id, State::Done, "What was missing is back."),
            Ok(false) => self.end(id, State::Done, "Nothing was missing."),
            Err(why) => self.end(id, State::Failed, &why),
        }
    }

    /// Sends it to the backup as it is. Its apps go on.
    pub(crate) fn back_up_folder(
        self: &std::sync::Arc<Self>,
        id: u64,
        to: &Repository,
        folder: &str,
    ) -> Result<(), String> {
        let key = shared(folder);
        let _held = self.lock_for(&key, id)?;
        let Some(room) = self.host.folders()?.remove(folder) else {
            return Ok(());
        };
        let record = Record {
            folder: folder.into(),
            size: size_of(&room),
        };
        let record = serde_json::to_string(&record).map_err(|e| e.to_string())?;
        let what = format!("Sending the shared folder {folder} to the backup");
        self.note(id, &format!("{what}."));
        let progress = self.progress(id, what);
        let snapshot = self.host.back_up_folder(to, folder, &record, &progress)?;
        self.store.put_remote(&snapshot, &key, now(), &record)
    }

    /// Brings one back onto a new box. What is there already stays.
    pub(crate) fn fetch_newest_folder(
        &self,
        id: u64,
        to: &Repository,
        newest_first: &[Snapshot],
        folder: &str,
    ) -> Result<(), String> {
        let key = shared(folder);
        for snapshot in newest_first
            .iter()
            .filter(|s| s.app.as_deref() == Some(&key))
        {
            if let Ok(size) = size_in(folder, &self.host.backup_record(to, &snapshot.id)?) {
                self.note(id, &format!("Fetching the shared folder {folder}."));
                let fetched = self.host.fetch_folder(to, &snapshot.id, folder, size, "");
                return fetched.map(drop);
            }
        }
        Err("there is no backup of it".into())
    }
}
/// Its folders on this server.
pub(crate) fn here(app: &App) -> impl Iterator<Item = &String> {
    let all = app.manifest.folders.iter();
    all.filter(|(name, folder)| matches!(folder.place(name), Place::Here(_)))
        .map(|(name, _)| name)
}

//! What the engine needs from the machine it runs on. `trine-host` does it with microVMs
//! that systemd or launchd starts. `trine dev` does it with a simulation.
//!
//! Calls block. An error is a sentence that an agent or a person can act on.
use crate::{
    api::{Fault, LogLine, Usage},
    manifest::{Image, Manifest, Size},
    vm::{Alias, Vitals},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub type Result<T = ()> = std::result::Result<T, String>;

/// Limits for one keeper log or standalone service log. Linux VM output
/// goes to the volatile journal shared by Trine apps in a dedicated namespace.
pub const APP_LOG_FILES: u64 = 2;
pub const APP_LOG_FILE_BYTES: u64 = 4 << 20;
pub const APP_LOG_RECORD_BYTES: u64 = 16 << 10;
pub const APP_LOG_BURST_BYTES: u64 = 1 << 20;
pub const APP_LOG_BYTES_PER_SECOND: u64 = 32 << 10;

pub trait Host: Send + Sync + 'static {
    fn facts(&self) -> Result<Facts>;

    /// Downloads an image and makes it ready to run. Returns quickly when it is already here.
    /// Without a digest the registry says what the tag means now.
    fn fetch(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched>;
    /// Account for all distinct images in one deployment together, including shared services.
    fn fetch_for(
        &self,
        image: &Image,
        _charged: &mut BTreeMap<String, u64>,
        progress: &dyn Fn(&str),
    ) -> Result<Fetched> {
        self.fetch(image, progress)
    }
    /// A real host checks the space still promised to other apps before changing anything.
    fn admit(&self, _manifest: &Manifest) -> Result {
        Ok(())
    }
    /// Asks registries how large these images are, for `image_shortage`. It waits a few seconds at most,
    /// and one that doesn't answer is no error.
    fn look_up(&self, _images: &[Image]) {}
    /// What is missing to set up these images, which those apps need. It asks nobody. `None` also when
    /// nothing is known about them.
    fn image_shortage(&self, _images: &[Image], _apps: &[&Manifest]) -> Option<ImageShortage> {
        None
    }
    /// Deletes every image that isn't in `keep`, by digest.
    fn keep_images(&self, keep: &[String]) -> Result;

    /// Makes the app's disk if there is none, grows it if it is too small, and starts the VM.
    /// Returns when the VM's process runs, before its services are ready.
    fn start(&self, launch: &Launch) -> Result;
    /// Stops the services in order. Fine when it isn't running.
    fn stop(&self, app: &str) -> Result;
    fn state(&self, app: &str) -> Result<Running>;
    /// Whether a GET of `path` on the app's web port answers below 400.
    fn answers(&self, app: &str, port: u16, path: &str) -> bool;
    /// Why devices at home can't get to a running app on one of its ports. It can lose one later, such
    /// as when the server's address changes.
    fn closed_at_home(&self, _app: &str) -> Option<String> {
        None
    }
    /// Where the app's web server listens, for as long as the app runs.
    fn web_socket(&self, app: &str) -> PathBuf;
    /// Oldest first. Only the last `lines`.
    fn logs(&self, app: &str, lines: u32) -> Result<Vec<LogLine>>;

    /// Copies the disk of a stopped app. A copy is complete or absent.
    fn copy(&self, app: &str, id: &str) -> Result;
    /// Replaces the disk of a stopped app by a copy. The copy stays. Makes the disk if there is
    /// none.
    fn restore(&self, manifest: &Manifest, id: &str) -> Result;
    /// Whether this copy is still here.
    fn has_copy(&self, app: &str, id: &str) -> bool;
    fn delete_copy(&self, app: &str, id: &str) -> Result;
    /// Deletes the app's disk and copies.
    fn erase(&self, app: &str) -> Result;

    /// The drives of the box that files can be kept on, besides its own system.
    fn drives(&self) -> Result<Vec<Drive>> {
        Ok(vec![])
    }
    /// Where that drive's files are. One that is plugged in but not in use yet is opened first.
    fn open_drive(&self, id: &str) -> Result<PathBuf> {
        Err(format!("There is no drive {id}."))
    }

    /// The shared folders on this server.
    fn folders(&self) -> Result<BTreeMap<String, Room>> {
        Ok(BTreeMap::new())
    }
    /// Deletes a shared folder. The caller knows that no app has it.
    fn erase_folder(&self, name: &str) -> Result {
        Err(format!("There is no shared folder {name}."))
    }

    // The backup, kept elsewhere. Only one of these runs at a time.

    /// Gets the repository ready: makes it if there is none and removes stale locks. A folder that
    /// isn't on another disk, such as an unplugged one, is an error.
    fn open_backup(&self, to: &Repository) -> Result;
    /// Stores one record, with the copy of an app's disk that goes with it. Gives its id.
    fn back_up(
        &self,
        to: &Repository,
        disk: Option<(&str, &str)>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String>;
    /// The same for a shared folder, as it is while apps use it.
    fn back_up_folder(
        &self,
        _to: &Repository,
        name: &str,
        _record: &str,
        _progress: &dyn Fn(&str),
    ) -> Result<String> {
        Err(format!("There is no shared folder {name}."))
    }
    fn backups(&self, to: &Repository) -> Result<Vec<Snapshot>>;
    /// The record that was stored with a backup.
    fn backup_record(&self, to: &Repository, id: &str) -> Result<String>;
    /// Fetches into an isolated copy, converting kept folders to the host format if needed.
    /// Returns true when a format conversion took place. Never modifies the repository.
    fn fetch_back(
        &self,
        to: &Repository,
        id: &str,
        manifest: &Manifest,
        copy: &str,
    ) -> Result<bool>;
    /// Brings back what is missing in a shared folder, or in the `part` of it, and makes the folder if
    /// there is none. What is there stays as it is. Says whether anything was missing.
    fn fetch_folder(
        &self,
        _to: &Repository,
        _id: &str,
        name: &str,
        _size: Size,
        _part: &str,
    ) -> Result<bool> {
        Err(format!("There is no shared folder {name}."))
    }
    /// Keeps 7 daily, 4 weekly and 6 monthly backups of each of these apps and folders, and `None` the
    /// box's own record. Those of others stay as they are.
    fn prune_backups(&self, to: &Repository, apps: &[Option<String>]) -> Result;
    /// Deletes every backup of an app or folder of that name. That there is none is fine.
    fn forget_backups(&self, to: &Repository, app: &str) -> Result;
    /// Reads part of the backup back, to know that it is sound.
    fn check_backup(&self, to: &Repository) -> Result;

    /// Only the simulation can.
    fn fault(&self, _app: &str, _fault: Fault) -> Result {
        Err("Only `trine dev` can make things go wrong.".into())
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub name: String,
    pub memory: Usage,
    /// Where apps are kept.
    pub disk: Usage,
}
/// The space for images is too small, surely or probably. All in MiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageShortage {
    /// They can't do with less. More than is `left` means that they don't fit.
    pub least: u64,
    /// An estimate, as nobody knows yet how large they are unpacked.
    pub likely: u64,
    pub left: u64,
    /// The limit now, and one to raise it to. `None` when this server has no room for one that helps.
    pub grow: Option<(u64, u64)>,
}
/// What a shared folder has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub size_mib: u64,
    /// Only known while it is open, and not on every system.
    pub used_mib: Option<u64>,
}
/// A filesystem on a disk of the box, which keeps its id wherever it is plugged in.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Drive {
    pub id: String,
    /// What people call it: its label, or its maker's name for it.
    pub name: String,
    pub size_mib: u64,
    /// Only known once it is in use.
    pub free_mib: Option<u64>,
    /// How its files are kept, such as `ext4` or `exfat`. Empty on a new drive.
    pub format: String,
    /// Why it can't be used, and the way out.
    pub problem: Option<String>,
    /// Where its files are, if it is in use.
    pub at: Option<PathBuf>,
    /// It is part of the disk that the server itself runs from, so both would be lost together.
    pub same_disk: bool,
    /// What `backup_to` takes for it, unless it can't be used for that. The engine fills this in.
    #[serde(default)]
    pub backup_to: Option<String>,
}
/// An image that is ready to run. The engine stores this, so that a start never depends on the
/// registry and an undo gets exactly the image that worked.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Fetched {
    /// `sha256:…` of the manifest for this machine's architecture.
    pub digest: String,
    pub entrypoint: Vec<String>,
    pub command: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    pub user: String,
    /// Folders the image says hold data.
    pub volumes: Vec<String>,
}
/// Where the backup is and what opens it. None of it goes on a command line.
#[derive(Clone, PartialEq)]
pub struct Repository {
    /// A folder, or any other restic address.
    pub to: String,
    pub password: String,
    /// Credentials for the address, as environment variables.
    pub env: BTreeMap<String, String>,
}
impl std::fmt::Debug for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Repository")
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub id: String,
    /// An app, or a [shared folder](crate::home::shared). `None` for the box's own record.
    pub app: Option<String>,
    pub at: i64,
}
impl Launch {
    /// What `{{word}}` in the app's file stands for.
    pub fn value(&self, word: &str) -> Option<String> {
        match word {
            "url" => Some(self.url.clone()),
            "sign_in.url" => Some(self.sign_in.clone()),
            _ => self.secrets.get(word.strip_prefix("secret.")?).cloned(),
        }
    }
}
/// All it takes to start an app.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub manifest: Manifest,
    /// By service.
    pub images: BTreeMap<String, Fetched>,
    pub secrets: BTreeMap<String, String>,
    /// For `{{url}}`.
    pub url: String,
    /// For `{{sign_in.url}}`.
    pub sign_in: String,
    /// Where each name in `uses` leads. Names that no app provides are left out.
    pub uses: BTreeMap<String, Provided>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provided {
    pub app: String,
    pub port: u16,
    /// Public web address of the provider, when that app has a page.
    pub alias: Option<Alias>,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Running {
    /// The VM's process runs.
    pub up: bool,
    /// It ended by itself, and starting it again a few times didn't help.
    pub crashed: bool,
    /// What the VM says. Absent while it boots.
    pub vitals: Option<Vitals>,
}

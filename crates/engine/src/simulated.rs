//! A pretend machine for `trine dev` and tests. No app really runs, but everything the engine can
//! see behaves as if one did: images take a moment, services become ready one after the other, each
//! app with a web page has a real socket, and data and copies can be told apart.
mod people;

use crate::{now, text::clean};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::Duration,
};
#[cfg(test)]
use trine_core::host::ImageShortage;
use trine_core::{
    api::{Fault, LogLine, Usage},
    home::{Place, shared},
    host::{Drive, Facts, Fetched, Host, Launch, Repository, Result, Room, Running, Snapshot},
    manifest::{Image, Manifest, PEOPLE, Size},
    paths::Paths,
    vm::{Vital, Vitals},
};
use trine_host::backup::{Kept, Restic};

const LOG_LINES: usize = 400;
/// The drive that is plugged into it.
pub const DRIVE: &str = "1A2B-3C4D";

#[derive(Clone)]
pub struct Simulated {
    inner: Arc<Inner>,
}
struct Inner {
    /// Everything is written here after each change, so that it survives a restart.
    file: PathBuf,
    web: PathBuf,
    /// Restic's working folder.
    work: PathBuf,
    /// Where the one drive that is plugged in gets opened.
    drives: PathBuf,
    folders: PathBuf,
    /// 1 is believable, 0 is as fast as possible.
    pace: Mutex<f64>,
    world: Mutex<World>,
    pages: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    #[cfg(test)]
    store: Mutex<Option<ImageStore>>,
}
/// The space for images and how large they are in MiB, for tests. Elsewhere nothing is known about either.
#[cfg(test)]
pub struct ImageStore {
    pub space: trine_host::Space,
    pub sizes: BTreeMap<String, u64>,
    /// Each time a registry was asked, and for what.
    pub asked: Vec<String>,
}
#[derive(Serialize, Deserialize, Default)]
struct World {
    images: BTreeSet<String>,
    apps: BTreeMap<String, Machine>,
    /// The shared folders, with their room in MiB. Their files are real.
    #[serde(default)]
    folders: BTreeMap<String, u64>,
}
#[derive(Serialize, Deserialize, Default)]
struct Machine {
    manifest: Option<Manifest>,
    up: bool,
    crashed: bool,
    /// Milliseconds since 1970.
    started: i64,
    data: Data,
    copies: BTreeMap<String, Data>,
    logs: Vec<LogLine>,
    trouble: Trouble,
    /// What Pocket ID takes from Trine alone.
    #[serde(default)]
    key: String,
}
/// What stands for an app's data. Each visit to its page adds one entry.
#[derive(Serialize, Deserialize, Default, Clone)]
struct Data {
    created: i64,
    entries: u64,
    damaged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    people: Option<people::Household>,
}
#[derive(Serialize, Deserialize, Default)]
struct Trouble {
    unwell: bool,
    /// It needs more memory than this.
    memory_over: Option<u32>,
    /// Images newer than these don't start, by service.
    good: Option<BTreeMap<String, String>>,
}
/// Why a service doesn't stay up.
enum Broken {
    Memory,
    Update { service: String, tag: String },
    Data,
}

impl Inner {
    fn pace(&self) -> f64 {
        *guard(&self.pace)
    }
}
fn millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
/// In bytes, with everything in it.
fn size_of(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let size = |entry: fs::DirEntry| match entry.metadata() {
        Ok(meta) if meta.is_dir() => size_of(&entry.path()),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    };
    entries.map(size).sum()
}
fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn address(image: &Image) -> String {
    format!("{}:{}", image.source(), image.tag)
}
impl Simulated {
    #[cfg(test)]
    pub fn image_store(&self) -> MutexGuard<'_, Option<ImageStore>> {
        guard(&self.inner.store)
    }
    /// With a pace of 0 nothing takes any time.
    pub fn with_pace(paths: &Paths, pace: f64) -> Self {
        let file = paths.state.join("simulated.json");
        let world = fs::read(&file)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        let inner = Arc::new(Inner {
            file,
            web: paths.web(),
            work: paths.state.join("backup-work"),
            drives: paths.state.join("drives"),
            folders: paths.state.join("folders"),
            pace: Mutex::new(pace),
            world: Mutex::new(world),
            pages: Mutex::default(),
            #[cfg(test)]
            store: Mutex::default(),
        });
        let up: Vec<_> = guard(&inner.world)
            .apps
            .iter()
            .filter(|(_, app)| app.up)
            .filter_map(|(name, app)| Some((name.clone(), app.manifest.clone()?)))
            .collect();
        for (name, manifest) in up {
            if manifest.web.is_some()
                && let Err(e) = open_page(&inner, &name)
            {
                eprintln!("{e}");
            }
        }
        Self { inner }
    }
    pub fn set_pace(&self, pace: f64) {
        *guard(&self.inner.pace) = pace;
    }
    fn restic<'a>(&'a self, to: &'a Repository) -> Restic<'a> {
        Restic {
            to,
            work: &self.inner.work,
            gentle: false,
        }
    }
    /// Where the files of a shared folder are.
    fn files(&self, folder: &str) -> PathBuf {
        self.inner.folders.join(folder).join("data/files")
    }
    /// Makes a folder on this server, or gives it more room.
    fn make(&self, world: &mut World, folder: &str, size: Size) -> Result {
        fs::create_dir_all(self.files(folder)).map_err(|e| e.to_string())?;
        let room = world.folders.entry(folder.into()).or_default();
        *room = (*room).max(size.mib.into());
        Ok(())
    }
    /// The file that stands for a disk on its way to or from the backup.
    fn disk_file(&self) -> Result<PathBuf> {
        fs::create_dir_all(&self.inner.work).map_err(|e| e.to_string())?;
        Ok(self.inner.work.join("disk"))
    }
    fn wait(&self, milliseconds: u64) {
        sleep(Duration::from_millis(milliseconds).mul_f64(self.inner.pace()));
    }
    /// Looks at or alters one app that has a disk.
    fn with<T>(&self, app: &str, work: impl FnOnce(&mut Machine) -> Result<T>) -> Result<T> {
        let mut world = guard(&self.inner.world);
        let machine = world
            .apps
            .get_mut(app)
            .ok_or_else(|| format!("`{app}` has no disk here."))?;
        let result = work(machine)?;
        self.inner.save(&world)?;
        Ok(result)
    }
}
impl Inner {
    fn save(&self, world: &World) -> Result {
        let new = self.file.with_extension("new");
        let text = serde_json::to_vec(world).map_err(|e| e.to_string())?;
        fs::create_dir_all(self.file.parent().unwrap_or(&self.file))
            .and_then(|()| fs::write(&new, text))
            .and_then(|()| fs::rename(&new, &self.file))
            .map_err(|e| format!("{}: {e}", self.file.display()))
    }
}

impl Host for Simulated {
    fn facts(&self) -> Result<Facts> {
        let world = guard(&self.inner.world);
        let (mut memory, mut disk) = (1900, 21_000 + 180 * world.images.len() as u64);
        for app in world.apps.values() {
            if let (true, Some(manifest)) = (app.up, &app.manifest) {
                memory += memory_used(manifest);
            }
            let size = |data: &Data| 40 + data.entries / 50;
            disk += size(&app.data) + app.copies.values().map(size).sum::<u64>();
        }
        Ok(Facts {
            name: "homebox".into(),
            memory: Usage {
                total_mib: 15_900,
                used_mib: memory,
            },
            disk: Usage {
                total_mib: 476_000,
                used_mib: disk,
            },
        })
    }

    fn fetch(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched> {
        let address = address(image);
        if image.repository.rsplit('/').next() == Some("missing") {
            self.wait(300);
            return Err(format!(
                "{address} doesn't exist. Check the name and the tag."
            ));
        }
        let digest = image
            .digest
            .clone()
            .unwrap_or_else(|| format!("sha256:{}", hex(&Sha256::digest(&address))));
        if !guard(&self.inner.world).images.contains(&digest) {
            let size = 20 + u64::from(digest.as_bytes()[8]) * 2;
            for part in 1..=4 {
                self.wait(350);
                progress(&format!("{} of {size} MiB", size * part / 4));
            }
            let mut world = guard(&self.inner.world);
            world.images.insert(digest.clone());
            self.inner.save(&world)?;
        }
        let known = image.repository.rsplit('/').next().unwrap_or_default();
        Ok(Fetched {
            digest,
            entrypoint: vec![],
            command: vec![format!("/usr/bin/{known}")],
            env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
            cwd: "/".into(),
            user: String::new(),
            volumes: match known {
                "postgres" => vec!["/var/lib/postgresql/data".into()],
                "mariadb" => vec!["/var/lib/mysql".into()],
                _ => vec![],
            },
        })
    }
    #[cfg(test)]
    fn look_up(&self, images: &[Image]) {
        if let Some(store) = &mut *self.image_store() {
            store.asked.extend(images.iter().map(address));
        }
    }
    #[cfg(test)]
    fn image_shortage(&self, images: &[Image], _apps: &[&Manifest]) -> Option<ImageShortage> {
        let store = self.image_store();
        let store = store.as_ref()?;
        let layers = images
            .iter()
            .map(address)
            .filter(|name| store.asked.contains(name))
            .filter_map(|name| {
                let size = store.sizes.get(&name)? << 20;
                Some([(name, size)].into())
            });
        trine_host::shortage(&layers.collect::<Vec<_>>(), &store.space)
    }
    fn keep_images(&self, keep: &[String]) -> Result {
        let mut world = guard(&self.inner.world);
        world.images.retain(|digest| keep.contains(digest));
        self.inner.save(&world)
    }

    fn admit(&self, manifest: &Manifest) -> Result {
        for (name, shared) in &manifest.folders {
            if let Place::Drive { id, folder } = shared.place(name)
                && !self.open_drive(&id)?.join(&folder).is_dir()
                && !shared.write
            {
                let top = fs::read_dir(self.open_drive(&id)?).map_err(|e| e.to_string())?;
                let names = top.flatten().filter(|entry| entry.path().is_dir());
                let names = names.map(|entry| entry.file_name().to_string_lossy().into_owned());
                let names: Vec<_> = names.filter(|name| !name.starts_with('.')).collect();
                return Err(format!(
                    "There is no folder \"{folder}\" on that drive. At its top it has: {}.",
                    names.join(", ")
                ));
            }
        }
        Ok(())
    }
    fn start(&self, launch: &Launch) -> Result {
        let name = launch.manifest.name.clone();
        self.wait(400);
        let mut world = guard(&self.inner.world);
        for service in launch.manifest.services.keys() {
            let image = launch.images.get(service);
            if image.is_none_or(|image| !world.images.contains(&image.digest)) {
                return Err(format!("The image of `{service}` isn't on this box."));
            }
        }
        if world.apps.get(&name).is_some_and(|app| app.up) {
            return Err(format!("`{name}` runs already."));
        }
        for (folder, shared) in &launch.manifest.folders {
            match (shared.place(folder), shared.size) {
                (Place::Drive { id, folder }, _) => {
                    let at = self.open_drive(&id)?.join(folder);
                    fs::create_dir_all(at).map_err(|e| e.to_string())?;
                }
                (Place::Here(folder), size) => {
                    self.make(&mut world, &folder, size.unwrap_or(Size { mib: 0 }))?;
                }
            }
        }
        let app = world.apps.entry(name.clone()).or_default();
        if app.data.created == 0 {
            app.data.created = now();
        }
        app.manifest = Some(launch.manifest.clone());
        app.key = launch.value("secret.api").unwrap_or_default();
        app.up = true;
        app.crashed = false;
        app.started = millis();
        app.trouble.unwell = false;
        app.write_start(self.inner.pace());
        self.inner.save(&world)?;
        drop(world);
        if launch.manifest.web.is_some() {
            open_page(&self.inner, &name)?;
        }
        Ok(())
    }
    fn stop(&self, app: &str) -> Result {
        close_page(&self.inner, app);
        let mut world = guard(&self.inner.world);
        let Some(machine) = world.apps.get_mut(app) else {
            return Ok(());
        };
        machine.end_if_broken(self.inner.pace());
        machine.crashed = false;
        if !machine.up {
            return Ok(());
        }
        machine.up = false;
        machine.log(None, "Stopping. Disk unmounted.");
        self.inner.save(&world)?;
        drop(world);
        self.wait(500);
        Ok(())
    }
    fn state(&self, app: &str) -> Result<Running> {
        let mut world = guard(&self.inner.world);
        let Some(machine) = world.apps.get_mut(app) else {
            return Ok(Running::default());
        };
        if machine.end_if_broken(self.inner.pace()) {
            self.inner.save(&world)?;
            drop(world);
            close_page(&self.inner, app);
            return Ok(Running {
                crashed: true,
                ..Running::default()
            });
        }
        Ok(Running {
            up: machine.up,
            crashed: machine.crashed,
            vitals: machine
                .up
                .then(|| machine.vitals(self.inner.pace()))
                .flatten(),
        })
    }
    fn answers(&self, app: &str, port: u16, _path: &str) -> bool {
        let world = guard(&self.inner.world);
        world.apps.get(app).is_some_and(|machine| {
            let web = machine.manifest.as_ref().and_then(|m| m.web.as_ref());
            web.is_some_and(|web| web.port == port) && machine.works(self.inner.pace())
        })
    }
    fn web_socket(&self, app: &str) -> PathBuf {
        self.inner.web.join(format!("{app}.sock"))
    }
    fn logs(&self, app: &str, lines: u32) -> Result<Vec<LogLine>> {
        let world = guard(&self.inner.world);
        let now = now();
        let logs: Vec<_> = world.apps.get(app).map_or_else(Vec::new, |machine| {
            let written = machine.logs.iter().filter(|line| line.at <= now);
            written.cloned().collect()
        });
        Ok(logs[logs.len().saturating_sub(lines as usize)..].to_vec())
    }

    fn copy(&self, app: &str, id: &str) -> Result {
        self.wait(500);
        self.with(app, |machine| {
            if machine.up {
                return Err(format!("`{app}` has to be stopped to copy its data."));
            }
            machine.copies.insert(id.into(), machine.data.clone());
            Ok(())
        })
    }
    fn restore(&self, manifest: &Manifest, id: &str) -> Result {
        let app = manifest.name.as_str();
        self.wait(500);
        self.with(app, |machine| {
            if machine.up {
                return Err(format!("`{app}` has to be stopped to replace its data."));
            }
            machine.data = machine
                .copies
                .get(id)
                .cloned()
                .ok_or_else(|| format!("`{app}` has no copy {id}."))?;
            Ok(())
        })
    }
    fn has_copy(&self, app: &str, id: &str) -> bool {
        let world = guard(&self.inner.world);
        world
            .apps
            .get(app)
            .is_some_and(|machine| machine.copies.contains_key(id))
    }
    fn delete_copy(&self, app: &str, id: &str) -> Result {
        self.with(app, |machine| {
            machine.copies.remove(id);
            Ok(())
        })
    }
    fn erase(&self, app: &str) -> Result {
        close_page(&self.inner, app);
        let mut world = guard(&self.inner.world);
        world.apps.remove(app);
        self.inner.save(&world)
    }

    fn drives(&self) -> Result<Vec<Drive>> {
        let at = self.inner.drives.join(DRIVE);
        Ok(vec![Drive {
            id: DRIVE.into(),
            name: "Seagate Expansion".into(),
            size_mib: 1_907_000,
            free_mib: at.exists().then_some(1_860_000),
            format: "exfat".into(),
            at: at.exists().then_some(at),
            ..Drive::default()
        }])
    }
    fn open_drive(&self, id: &str) -> Result<PathBuf> {
        if id != DRIVE {
            return Err("That drive isn't plugged in.".into());
        }
        let at = self.inner.drives.join(id);
        fs::create_dir_all(&at).map_err(|e| e.to_string())?;
        Ok(at)
    }

    fn folders(&self) -> Result<BTreeMap<String, Room>> {
        let world = guard(&self.inner.world);
        let room = |(name, size): (&String, &u64)| {
            let used_mib = Some(size_of(&self.files(name)).div_ceil(1 << 20));
            let size_mib = *size;
            (name.clone(), Room { size_mib, used_mib })
        };
        Ok(world.folders.iter().map(room).collect())
    }
    fn erase_folder(&self, name: &str) -> Result {
        let mut world = guard(&self.inner.world);
        if world.folders.remove(name).is_some() {
            fs::remove_dir_all(self.inner.folders.join(name)).map_err(|e| e.to_string())?;
        }
        self.inner.save(&world)
    }

    // The disks are pretended. The backup is a real restic repository.

    fn open_backup(&self, to: &Repository) -> Result {
        // In `trine dev` it may well be on the same disk.
        self.restic(to).open(None)
    }
    fn back_up(
        &self,
        to: &Repository,
        disk: Option<(&str, &str)>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        let mut file = None;
        if let Some((app, copy)) = disk {
            let data = self.with(app, |machine| {
                let copy = machine.copies.get(copy);
                copy.cloned()
                    .ok_or_else(|| format!("`{app}` has no such copy."))
            })?;
            let path = self.disk_file()?;
            fs::write(&path, serde_json::to_vec(&data).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            file = Some(path);
        }
        let saved = self.restic(to).save(
            disk.map(|(app, _)| app),
            now(),
            file.as_deref().map(Kept::Disk),
            record,
            progress,
        );
        if let Some(file) = file {
            let _ = fs::remove_file(file);
        }
        saved
    }
    fn backups(&self, to: &Repository) -> Result<Vec<Snapshot>> {
        self.restic(to).list()
    }
    fn backup_record(&self, to: &Repository, id: &str) -> Result<String> {
        self.restic(to).record(id)
    }
    fn fetch_back(
        &self,
        to: &Repository,
        id: &str,
        manifest: &Manifest,
        copy: &str,
    ) -> Result<bool> {
        let app = manifest.name.as_str();
        let file = self.disk_file()?;
        self.restic(to).fetch(id, &file, manifest.disk.mib)?;
        let data = fs::read(&file)
            .map_err(|e| e.to_string())
            .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()));
        let _ = fs::remove_file(&file);
        let mut world = guard(&self.inner.world);
        let machine = world.apps.entry(app.into()).or_default();
        machine.copies.insert(copy.into(), data?);
        self.inner.save(&world)?;
        Ok(false)
    }
    fn back_up_folder(
        &self,
        to: &Repository,
        name: &str,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        let files = self.files(name);
        let kept = Some(Kept::Folder(&files, size_of(&files).div_ceil(1 << 20)));
        let what = shared(name);
        self.restic(to)
            .save(Some(&what), now(), kept, record, progress)
    }
    fn fetch_folder(
        &self,
        to: &Repository,
        id: &str,
        name: &str,
        size: Size,
        part: &str,
    ) -> Result<bool> {
        {
            let mut world = guard(&self.inner.world);
            self.make(&mut world, name, size)?;
            self.inner.save(&world)?;
        }
        trine_host::fill_folder(&self.files(name), |coming| {
            self.restic(to).fetch_folder(id, part, coming)
        })
    }
    fn prune_backups(&self, to: &Repository, apps: &[Option<String>]) -> Result {
        self.restic(to).prune(apps)
    }
    fn forget_backups(&self, to: &Repository, app: &str) -> Result {
        self.restic(to).forget_app(app)
    }
    fn check_backup(&self, to: &Repository) -> Result {
        self.restic(to).check()
    }

    fn fault(&self, app: &str, fault: Fault) -> Result {
        let pace = self.inner.pace();
        self.with(app, |machine| {
            let manifest = machine.manifest.clone().ok_or("It never ran.")?;
            if !machine.up && matches!(fault, Fault::Crash | Fault::Unwell) {
                return Err(format!("`{app}` isn't running, so it can't do that."));
            }
            let main = main_service(&manifest);
            match fault {
                Fault::Crash => {
                    machine.log(Some(&main), "fatal error: unexpected signal SIGSEGV");
                    machine.log(
                        None,
                        &format!("{main} ended with exit code 139. Powering off."),
                    );
                    machine.up = false;
                    machine.crashed = true;
                }
                Fault::Unwell => {
                    machine.trouble.unwell = true;
                    machine.log(
                        Some(&main),
                        "ERROR worker pool exhausted, 0 of 16 workers idle",
                    );
                    machine.log(Some(&main), "GET / 503 30001ms");
                }
                Fault::OutOfMemory => {
                    machine.trouble.memory_over = Some(manifest.memory.mib);
                }
                Fault::BadUpdate => {
                    let tags = manifest.services.iter().filter_map(|(name, service)| {
                        Some((name.clone(), Image::parse(&service.image)?.tag))
                    });
                    machine.trouble.good = Some(tags.collect());
                }
                Fault::DamagedData => {
                    machine.data.damaged = true;
                    machine.write_trouble(&manifest);
                }
            }
            machine.end_if_broken(pace);
            Ok(())
        })?;
        if fault == Fault::Crash {
            close_page(&self.inner, app);
        }
        Ok(())
    }
}

impl Machine {
    fn log(&mut self, service: Option<&str>, text: &str) {
        self.log_at(now(), service, text);
    }
    fn log_at(&mut self, at: i64, service: Option<&str>, text: &str) {
        self.logs.push(LogLine {
            at,
            service: service.map(Into::into),
            text: text.into(),
        });
        let extra = self.logs.len().saturating_sub(LOG_LINES);
        self.logs.drain(..extra);
    }
    fn elapsed(&self) -> i64 {
        millis() - self.started
    }
    fn broken(&self) -> Option<Broken> {
        let manifest = self.manifest.as_ref()?;
        if self.data.damaged {
            return Some(Broken::Data);
        }
        if self
            .trouble
            .memory_over
            .is_some_and(|mib| manifest.memory.mib <= mib)
        {
            return Some(Broken::Memory);
        }
        let good = self.trouble.good.as_ref()?;
        manifest.services.iter().find_map(|(name, service)| {
            let tag = Image::parse(&service.image)?.tag;
            is_newer(&tag, good.get(name)?).then(|| Broken::Update {
                service: name.clone(),
                tag,
            })
        })
    }
    /// The logs of a start, some of them a little in the future.
    fn write_start(&mut self, pace: f64) {
        let Some(manifest) = self.manifest.clone() else {
            return;
        };
        let begin = now();
        self.log(None, "Booting. Disk mounted, 0 errors.");
        for (n, name) in manifest.order().unwrap_or_default().into_iter().enumerate() {
            let at = begin + (ready_after(n, pace) / 1000);
            let service = &manifest.services[name];
            let version = Image::parse(&service.image).map_or_else(String::new, |i| i.tag);
            self.log(Some(name), &format!("starting version {version}"));
            if self.broken().is_some() {
                continue;
            }
            let entries = self.data.entries;
            if !service.data.is_empty() {
                self.log_at(
                    at,
                    Some(name),
                    &format!("opened the data, {entries} entries"),
                );
            }
            let port = service.ready.or(manifest.web.as_ref().map(|web| web.port));
            if let Some(port) = port {
                self.log_at(at, Some(name), &format!("listening on 0.0.0.0:{port}"));
            }
        }
        self.write_trouble(&manifest);
    }
    fn write_trouble(&mut self, manifest: &Manifest) {
        if let Some(broken) = self.broken() {
            let main = main_service(manifest);
            let (service, lines): (&str, Vec<String>) = match &broken {
                Broken::Memory => (
                    &main,
                    vec![format!("loading, {} MiB in use", manifest.memory.mib)],
                ),
                Broken::Update { service, tag } => (
                    service,
                    vec![
                        format!("version {tag}: running migrations"),
                        "panic: migration 118 failed: column \"position\" does not exist".into(),
                    ],
                ),
                Broken::Data => (
                    data_service(manifest).unwrap_or(&main),
                    vec![
                        "ERROR: invalid page in block 1187 of relation base/16384/2619".into(),
                        "PANIC: could not read the data: checksum mismatch".into(),
                    ],
                ),
            };
            for line in lines {
                self.log(Some(service), &line);
            }
        }
    }
    /// The kernel ends an app that runs out of memory. Says whether it did just now.
    fn end_if_broken(&mut self, pace: f64) -> bool {
        let due = self.elapsed() >= (900.0 * pace) as i64;
        if !self.up || !due || !matches!(self.broken(), Some(Broken::Memory)) {
            return false;
        }
        let manifest = self.manifest.clone().expect("a broken app has a file");
        let main = main_service(&manifest);
        let kib = u64::from(manifest.memory.mib) * 1000;
        self.log(
            None,
            &format!(
                "Out of memory: Killed process 71 ({main}) total-vm:{kib}kB, anon-rss:{}kB",
                kib * 9 / 10
            ),
        );
        self.log(
            None,
            &format!("{main} ended with exit code 137. Powering off."),
        );
        self.up = false;
        self.crashed = true;
        true
    }
    fn vitals(&self, pace: f64) -> Option<Vitals> {
        let manifest = self.manifest.as_ref()?;
        let elapsed = self.elapsed();
        if elapsed < (300.0 * pace) as i64 {
            return None;
        }
        let broken = match self.broken() {
            Some(Broken::Update { service, .. }) => Some(service),
            Some(Broken::Data) => {
                Some(data_service(manifest).map_or_else(|| main_service(manifest), Into::into))
            }
            _ => None,
        };
        let mut services = vec![];
        for (n, name) in manifest.order().ok()?.into_iter().enumerate() {
            let fails = broken.as_deref() == Some(name);
            services.push(Vital {
                name: name.into(),
                running: !fails,
                ready: !fails && elapsed >= ready_after(n, pace),
                restarts: if fails {
                    (elapsed as f64 / (2000.0 * pace).max(1.0)).min(12.0) as u32
                } else {
                    0
                },
                exit: fails.then_some(1),
            });
            // Those that wait for it haven't started.
            if fails {
                break;
            }
        }
        let memory = u64::from(manifest.memory.mib);
        let disk = u64::from(manifest.disk.mib);
        let used = (40 + self.data.entries / 50).min(disk);
        Some(Vitals {
            services,
            memory_total_kib: memory * 1024,
            memory_available_kib: (memory - memory_used(manifest)) * 1024,
            disk_total_mib: disk,
            disk_free_mib: disk - used,
        })
    }
    fn works(&self, pace: f64) -> bool {
        let services = self.vitals(pace).map_or_else(Vec::new, |v| v.services);
        self.up
            && !self.trouble.unwell
            && self.broken().is_none()
            && !services.is_empty()
            && services.iter().all(|s| s.running && s.ready)
    }
}
fn ready_after(n: usize, pace: f64) -> i64 {
    (900.0 * (n + 1) as f64 * pace) as i64
}
/// The same for the same app, and between a third and two thirds.
fn memory_used(manifest: &Manifest) -> u64 {
    let part = 33 + u64::from(Sha256::digest(&manifest.name)[0]) / 8;
    u64::from(manifest.memory.mib) * part / 100
}
fn main_service(manifest: &Manifest) -> String {
    let order = manifest.order().unwrap_or_default();
    order.last().map_or_else(String::new, |s| (*s).into())
}
fn data_service(manifest: &Manifest) -> Option<&str> {
    let mut services = manifest.services.iter();
    services
        .find(|(_, service)| !service.data.is_empty())
        .map(|(name, _)| name.as_str())
}
/// Compares the numbers in two tags. Tags without numbers count as newer when they differ.
fn is_newer(tag: &str, than: &str) -> bool {
    let numbers = |tag: &str| -> Vec<u64> {
        tag.split(|c: char| !c.is_ascii_digit())
            .filter_map(|part| part.parse().ok())
            .collect()
    };
    let (new, old) = (numbers(tag), numbers(than));
    if new.is_empty() || old.is_empty() {
        tag != than
    } else {
        new > old
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// The page of each running app.

fn open_page(inner: &Arc<Inner>, app: &str) -> Result {
    close_page(inner, app);
    let socket = inner.web.join(format!("{app}.sock"));
    let at = |e: std::io::Error| format!("{}: {e}", socket.display());
    fs::create_dir_all(&inner.web).map_err(at)?;
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).map_err(at)?;
    let ended = Arc::new(AtomicBool::new(false));
    guard(&inner.pages).insert(app.into(), ended.clone());
    let (inner, app) = (inner.clone(), app.to_owned());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if ended.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else { continue };
            let (inner, app) = (inner.clone(), app.clone());
            std::thread::spawn(move || {
                let _ = serve(&inner, &app, stream);
            });
        }
    });
    Ok(())
}
fn close_page(inner: &Inner, app: &str) {
    let Some(ended) = guard(&inner.pages).remove(app) else {
        return;
    };
    ended.store(true, Ordering::SeqCst);
    let socket = inner.web.join(format!("{app}.sock"));
    // One last connection, so that the listener notices.
    let _ = UnixStream::connect(&socket);
    let _ = fs::remove_file(&socket);
}
fn serve(inner: &Inner, app: &str, stream: UnixStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut lines = BufReader::new(&stream);
    let mut first = String::new();
    lines.read_line(&mut first)?;
    let (mut line, mut headers) = (String::new(), BTreeMap::new());
    while lines.read_line(&mut line)? > 2 {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
        line.clear();
    }
    let header = |name: &str| headers.get(name).map(String::as_str);
    let length = header("content-length").and_then(|length| length.parse().ok());
    let mut body = vec![];
    (&mut lines)
        .take(length.unwrap_or(0))
        .read_to_end(&mut body)?;
    let mut asked = first.split(' ');
    let method = asked.next().unwrap_or("GET");
    let target = asked.next().unwrap_or("/");
    let path = clean(target, 200);
    let (status, page) = {
        let mut world = guard(&inner.world);
        let Some(machine) = world.apps.get_mut(app) else {
            return Ok(());
        };
        let Some(manifest) = machine.manifest.clone() else {
            return Ok(());
        };
        let main = main_service(&manifest);
        if app == PEOPLE && machine.works(inner.pace()) {
            let trusted = header("x-api-key").is_some_and(|key| key == machine.key);
            let household = machine.data.people.get_or_insert_default();
            let said = household.answer(&people::Asked {
                method,
                target,
                cookie: header("cookie"),
                trusted,
                body: &body,
            });
            let _ = inner.save(&world);
            drop(world);
            return write!(
                &stream,
                "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                said.status,
                said.headers,
                said.body.len(),
                said.body
            );
        }
        if machine.works(inner.pace()) {
            let health = manifest.web.as_ref().is_some_and(|w| w.health == path);
            if path == "/" || !health {
                machine.data.entries += u64::from(path == "/");
                machine.log(Some(&main), &format!("GET {path} 200 3ms"));
            }
            let page = page(&manifest, &machine.data);
            let _ = inner.save(&world);
            ("200 OK", page)
        } else {
            machine.log(Some(&main), &format!("GET {path} 503"));
            let text = "Service unavailable. The app doesn't work at the moment.";
            ("503 Service Unavailable", text.to_owned())
        }
    };
    write!(
        &stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
        page.len()
    )
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn page(manifest: &Manifest, data: &Data) -> String {
    let title = escape(&manifest.title);
    let about = escape(&manifest.about);
    let version = Image::parse(&manifest.services[&main_service(manifest)].image)
        .map_or_else(String::new, |image| escape(&image.tag));
    let hue = u32::from(Sha256::digest(&manifest.name)[1]) * 360 / 256;
    let since = crate::text::time(data.created);
    let entries = data.entries;
    format!(
        r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>{title}</title>
<style>
:root {{ color-scheme: light dark; --accent: hsl({hue} 55% 45%); }}
body {{ margin: 0; min-height: 100vh; display: grid; place-items: center; font: 16px/1.5 system-ui, sans-serif; }}
main {{ max-width: 26rem; padding: 2rem; border-top: 4px solid var(--accent); }}
h1 {{ margin: 0; font-size: 1.6rem; }}
p {{ margin: .5rem 0; }}
dl {{ display: grid; grid-template-columns: auto 1fr; gap: .25rem 1rem; margin: 1.5rem 0; }}
dt, small {{ opacity: .65; }}
dd {{ margin: 0; }}
</style>
<main>
<h1>{title}</h1>
<p>{about}</p>
<dl>
<dt>Version</dt><dd>{version}</dd>
<dt>Entries</dt><dd>{entries}</dd>
<dt>Data since</dt><dd>{since}</dd>
</dl>
<small>This page stands in for {title}. In <code>trine dev</code> no app really runs. Each visit adds an entry, so you can see data come and go.</small>
</main>
</html>
"#
    )
}

//! Runs apps as microVMs, or as containers when the box has no virtualisation.
//!
//! What differs between systems is in `linux.rs` and `mac.rs`, and in `unit`, which keeps an app
//! running: with systemd, with launchd and a keeper (`launchd.rs`, `keeper.rs`), or with a keeper
//! alone on Linux without systemd. Both know the same places as [`Paths::default`].
pub mod backup;
mod container_net;
mod containers;
mod disks;
mod drives;
mod folders;
pub use folders::fill as fill_folder;
#[cfg(target_os = "linux")]
pub use folders::{close_all as close_disks, prepare as prepare_folder};
mod home;
#[cfg(target_os = "linux")]
pub mod image_runtime;
#[cfg(target_os = "linux")]
pub mod image_store;
mod images;
mod isolation;
#[cfg(target_os = "linux")]
mod keep_linux;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
mod keeper;
mod layers;
pub mod logging;
pub mod storage;
pub use storage::HOST_RESERVE_MIB;
mod machine;
mod outbound;
mod portable;
#[cfg(target_os = "linux")]
mod quota;
#[cfg(target_os = "linux")]
pub use quota::ready as quota_ready;
mod registry;
mod run;
mod sizes;
pub use sizes::{Layers, Space, shortage};
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod system;
mod trust;
#[cfg(target_os = "macos")]
#[path = "launchd.rs"]
mod unit;
#[cfg(target_os = "linux")]
mod unit;
pub mod vault;
mod volumes;

use backup::Restic;
use disks::{Disks, failed, private};
// Test and packaging hosts can prepare VM images without a local hypervisor.
pub use images::Images as VmImages;
use isolation::Isolation;
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, symlink},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use trine_core::{
    api::{LogLine, Usage},
    home::shared,
    host::{
        Drive, Facts, Fetched, Host, ImageShortage, Launch, Repository, Result, Room, Running,
        Snapshot,
    },
    manifest::{Image, Manifest, Size, is_name},
    paths::Paths,
    relay,
    vm::{Ask, CONTROL_SOCKET, Machine, Vitals, WEB_SOCKET},
};
use volumes::Volumes;

pub use container_net::serve as container_net;
pub use containers::{RUNTIME_LOG_MIB, SCRATCH_MIB, SHM_MIB, keep as container};
pub use isolation::{
    Isolation as IsolationKind, Runtime, can_run as isolation_ready, choose as isolation,
    standalone as standalone_isolation,
};
#[cfg(target_os = "linux")]
pub use keep_linux::keep;
pub use outbound::{https_listener, network_activity, proxy, proxy_with, public};
pub use registry::{check_image, inspect_image};
pub use trust::tls;
#[cfg(target_os = "macos")]
pub use unit::keep;

/// What a VM needs besides its own memory.
const OVERHEAD_MIB: u32 = 128;
const PATIENCE: Duration = Duration::from_secs(5);

pub struct Machines {
    paths: Paths,
    images: VmImages,
    sizes: sizes::Sizes,
    disks: Disks,
    volumes: Volumes,
    isolation: Isolation,
    /// Where restic keeps what it needs. On the disk of the copies, so that it can link them.
    backup: PathBuf,
}
/// Names become parts of paths and unit names, so they are checked here again.
fn named(app: &str) -> Result {
    if is_name(app) {
        Ok(())
    } else {
        Err(format!(
            "\"{}\" isn't the name of an app.",
            app.escape_debug()
        ))
    }
}
fn numbered(id: &str) -> Result {
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if (1..=64).contains(&id.len()) && id.bytes().all(good) {
        Ok(())
    } else {
        Err(format!(
            "\"{}\" isn't the name of a copy.",
            id.escape_debug()
        ))
    }
}
/// The number of a user and its group, which the package makes.
fn user(name: &str) -> Result<(u32, u32)> {
    let c_name = CString::new(name).expect("a plain name");
    let mut buffer = vec![0; 16384];
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    // Each lookup has its own storage, including during concurrent app starts.
    let status = unsafe {
        libc::getpwnam_r(
            c_name.as_ptr(),
            account.as_mut_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() {
        return Err(format!(
            "Cannot look up service account {name}. Check the installation."
        ));
    }
    // SAFETY: a successful lookup with a non-null result initialized account.
    let account = unsafe { account.assume_init() };
    if account.pw_uid == 0 || account.pw_gid == 0 {
        return Err(format!(
            "Service account {name} must have its own unprivileged user and group."
        ));
    }
    Ok((account.pw_uid, account.pw_gid))
}
/// Whether the users exist that parts of Trine run as.
pub fn users() -> Result {
    [system::WEB, system::PROXY, trine_core::paths::DOOR]
        .iter()
        .try_for_each(|name| user(name).map(drop))
}
#[cfg(target_os = "linux")]
pub use system::kvm_permissions;
pub use system::{WEB as WEB_USER, can_run, memory};
/// The disk that `path` is on.
#[allow(clippy::unnecessary_cast)] // The numbers are shorter on some systems.
pub fn room(path: &Path) -> std::io::Result<Usage> {
    let path = CString::new(path.as_os_str().as_encoded_bytes())?;
    let mut disk: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut disk) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mib = |blocks: u64| (blocks * disk.f_frsize as u64) >> 20;
    let used = disk.f_blocks as u64 - disk.f_bfree as u64;
    Ok(Usage {
        // What only root may use counts as neither.
        total_mib: mib(used + disk.f_bavail as u64),
        used_mib: mib(used),
    })
}
fn hostname() -> String {
    let mut name = [0u8; 256];
    // One less, so that it always ends.
    unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
    let name = String::from_utf8_lossy(&name);
    let name = name.split('\0').next().unwrap_or_default();
    // A Mac adds this for its neighbours.
    name.trim_end_matches(".local").into()
}
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_secs() as i64)
}
/// How an app's VM is doing.
#[derive(Debug, PartialEq, Default)]
pub struct State {
    /// The VM's process runs.
    pub up: bool,
    /// Something of it is running, or is about to.
    pub active: bool,
    /// It ended, and will be started again in a moment.
    pub waits: bool,
    /// It ended by itself too often, so nobody starts it again.
    pub crashed: bool,
}
/// What a guest wrote to its console. It puts `[service] ` before each line of a service.
fn log_line(at: i64, text: String) -> LogLine {
    let labelled = text
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "));
    let (service, text) = match labelled.filter(|(name, _)| is_name(name)) {
        Some((name, text)) => (Some(name.into()), text.to_string()),
        None => (None, text),
    };
    LogLine { at, service, text }
}
/// Reads one line from a guest, which may send anything at any speed.
fn line(stream: &UnixStream) -> Option<String> {
    let until = Instant::now() + PATIENCE;
    let mut from = BufReader::new(stream).take(1 << 16);
    let mut line = vec![];
    while line.last() != Some(&b'\n') {
        let left = until.checked_duration_since(Instant::now())?;
        let left = left.max(Duration::from_millis(1));
        relay::limited(stream.set_read_timeout(Some(left))).ok()?;
        let some = from.fill_buf().ok()?;
        let n = some
            .iter()
            .position(|b| *b == b'\n')
            .map_or(some.len(), |at| at + 1);
        if n == 0 {
            return None;
        }
        line.extend_from_slice(&some[..n]);
        from.consume(n);
    }
    String::from_utf8(line).ok()
}
impl Machines {
    pub fn new(paths: &Paths) -> Result<Self> {
        let isolation = isolation::choose()?;
        #[cfg(target_os = "linux")]
        {
            storage::verify_images(&paths.state)?;
            if let Isolation::Container(rt) = isolation {
                image_runtime::verify(paths, rt)?;
            }
        }
        Self::with_isolation(paths, isolation)
    }
    fn with_isolation(paths: &Paths, isolation: Isolation) -> Result<Self> {
        // The supervisor and store set traversal permissions after validating ownership.
        // In particular, do not chmod a symlink when invoked directly as `trine engine`.
        private(&paths.state)?;
        let state = paths
            .state
            .symlink_metadata()
            .map_err(failed(&paths.state))?;
        if !state.is_dir()
            || state.uid() != unsafe { libc::geteuid() }
            || state.mode() & 0o022 != 0
            || paths.state.file_name().is_none()
        {
            return Err(format!(
                "{} must be an owned directory without other writers.",
                paths.state.display()
            ));
        }
        for dir in ["web", "proxy"] {
            let dir = paths.run.join(dir);
            fs::create_dir_all(&dir).map_err(failed(&dir))?;
        }
        private(&paths.run.join("machines"))?;
        Ok(Self {
            images: VmImages::installed(&paths.state, isolation == Isolation::Kvm)?,
            sizes: sizes::Sizes::default(),
            disks: Disks::new(&paths.state)?,
            volumes: Volumes::new(&paths.state)?,
            isolation,
            backup: paths.state.join("backup"),
            paths: paths.clone(),
        })
    }
    fn runtime(&self) -> Option<Runtime> {
        match self.isolation {
            Isolation::Kvm => None,
            Isolation::Container(runtime) => Some(runtime),
        }
    }
    fn restic<'a>(&'a self, to: &'a Repository) -> Restic<'a> {
        Restic {
            to,
            work: &self.backup,
            gentle: true,
        }
    }
    /// Where the app's sockets are while it runs.
    fn sockets(&self, app: &str) -> PathBuf {
        self.paths.run.join("apps").join(app)
    }
    fn vitals(&self, app: &str) -> Option<Vitals> {
        let mut guest = UnixStream::connect(self.sockets(app).join(CONTROL_SOCKET)).ok()?;
        guest.set_write_timeout(Some(PATIENCE)).ok()?;
        writeln!(
            guest,
            "{}",
            serde_json::to_string(&Ask::Status { now: now() }).ok()?
        )
        .ok()?;
        serde_json::from_str(&line(&guest)?).ok()
    }
    fn compatible(&self, app: &str) -> Result {
        let (other, required) = match self.isolation {
            Isolation::Kvm => (self.volumes.data(app), "a container runtime"),
            Isolation::Container(_) => (self.disks.disk(app), "a VM host"),
        };
        let quota = self.paths.state.join("apps").join(app).join("volume.ext4");
        if other.try_exists().map_err(failed(&other))?
            || self.isolation == Isolation::Kvm && quota.try_exists().map_err(failed(&quota))?
        {
            return Err(format!(
                "{app} has existing data that requires {required}. Use its original isolation mode."
            ));
        }
        Ok(())
    }
    fn stopped(&self, app: &str) -> Result {
        named(app)?;
        let state = unit::state(app)?;
        if state.waits {
            // It is about to be started again. Whoever asks wants something else.
            return self.stop(app);
        }
        if state.active {
            return Err(format!("{app} is running. Stop it first."));
        }
        Ok(())
    }
}
impl Host for Machines {
    fn facts(&self) -> Result<Facts> {
        Ok(Facts {
            name: hostname(),
            memory: memory()?,
            disk: room(&self.paths.state).map_err(failed(&self.paths.state))?,
        })
    }
    fn fetch(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched> {
        self.fetch_for(image, &mut Default::default(), progress)
    }
    fn fetch_for(
        &self,
        image: &Image,
        charged: &mut std::collections::BTreeMap<String, u64>,
        progress: &dyn Fn(&str),
    ) -> Result<Fetched> {
        self.images
            .provision(image, self.runtime(), charged, progress)
    }
    fn keep_images(&self, keep: &[String]) -> Result {
        self.images.retain(keep, self.runtime())
    }
    fn look_up(&self, images: &[Image]) {
        let is_here = |image: &Image| self.images.is_here(image, self.runtime());
        self.sizes.look_up(images, is_here);
    }
    fn image_shortage(&self, images: &[Image], apps: &[&Manifest]) -> Option<ImageShortage> {
        let is_here = |image: &Image| self.images.is_here(image, self.runtime());
        let coming = self.sizes.of(images, is_here);
        if coming.is_empty() {
            return None;
        }
        let containers = self.runtime().is_some();
        shortage(
            &coming,
            &storage::for_images(&self.paths.state, apps, containers)?,
        )
    }

    fn admit(&self, manifest: &Manifest) -> Result {
        folders::check(&self.paths.state, manifest)?;
        storage::admit(&self.paths.state, manifest)
    }
    fn start(&self, launch: &Launch) -> Result {
        let app = launch.manifest.name.as_str();
        if self.lost_a_folder(app) {
            self.stop(app)?;
        }
        self.stopped(app)?;
        self.compatible(app)?;
        system::can_run()?;
        if let Isolation::Container(runtime) = self.isolation {
            // A wake after a reboot or upgrade bypasses the change worker.
            // Ensure the private runtime has the exact approved images before
            // touching any kept folders. The runner itself never pulls.
            self.images.ensure_container(launch, runtime)?;
            let result = self.start_container(launch, runtime);
            if let Err(error) = result {
                // A partially started service may still hold a bind mount. Stop it
                // and verify removal before releasing the filesystem.
                self.stop(app)
                    .map_err(|cleanup| format!("{error} Cleanup failed: {cleanup}"))?;
                return Err(error);
            }
            return Ok(());
        }
        {
            let _permit = storage::writer();
            self.admit(&launch.manifest)?;
            self.disks.ensure(app, launch.manifest.disk)?;
            folders::make(&self.paths.state, &launch.manifest)?;
        }
        let mut folders = folders::open(&self.paths.state, &launch.manifest)?;
        unit::place(&mut folders);
        let dial = outbound::socket(&self.paths, app);
        let (mut machine, list) = machine::plan(
            launch,
            &folders,
            &self.images,
            &self.disks.disk(app),
            &self.paths.programs,
        )?;
        if list.is_empty() {
            outbound::close(&self.paths, app)?;
        } else {
            outbound::open(&self.paths, app, &list, user(system::PROXY)?)?;
            machine.dial = Some(dial.display().to_string());
        }

        // For root alone, who hands it to the VM's program, also when that is started again.
        let file = self.machine_file(app);
        let text = serde_json::to_vec(&machine).expect("plain data is always valid JSON");
        let _ = fs::remove_file(&file);
        fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
            .and_then(|mut f| f.write_all(&text))
            .map_err(failed(&file))?;
        // The web server's own group is what lets it follow this.
        let link = self.web_link(app);
        let _ = fs::remove_file(&link);
        if launch.manifest.web.is_some() {
            symlink(self.sockets(app).join(WEB_SOCKET), &link).map_err(failed(&link))?;
        }
        let memory = launch.manifest.memory.mib + OVERHEAD_MIB;
        unit::start(app, memory, &machine.folders)
    }
    fn stop(&self, app: &str) -> Result {
        named(app)?;
        unit::stop(app)?;
        if matches!(self.isolation, Isolation::Container(_)) {
            self.volumes.release(app)?;
        }
        outbound::close(&self.paths, app)?;
        for file in [self.machine_file(app), self.web_link(app)] {
            let _ = fs::remove_file(file);
        }
        Ok(())
    }
    fn state(&self, app: &str) -> Result<Running> {
        named(app)?;
        let state = unit::state(app)?;
        // Then it can't do its work, and needs a new start once the drive is back.
        let up = state.up && !self.lost_a_folder(app);
        Ok(Running {
            up,
            crashed: state.crashed,
            vitals: if up { self.vitals(app) } else { None },
        })
    }
    fn closed_at_home(&self, app: &str) -> Option<String> {
        named(app).ok()?;
        outbound::trouble(&self.paths, app)
    }
    fn answers(&self, app: &str, _port: u16, path: &str) -> bool {
        if named(app).is_err() || path.bytes().any(|b| !b.is_ascii_graphic()) {
            return false;
        }
        let ask = || -> Option<String> {
            let mut web = UnixStream::connect(self.web_socket(app)).ok()?;
            web.set_write_timeout(Some(PATIENCE)).ok()?;
            write!(
                web,
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nUser-Agent: trine\r\nAccept: */*\r\nConnection: close\r\n\r\n"
            )
            .ok()?;
            line(&web)
        };
        let status = ask().and_then(|l| l.strip_prefix("HTTP/1.")?.split(' ').nth(1)?.parse().ok());
        status.is_some_and(|s: u16| (200..400).contains(&s))
    }
    fn web_socket(&self, app: &str) -> PathBuf {
        self.sockets(app).join(WEB_SOCKET)
    }
    fn logs(&self, app: &str, lines: u32) -> Result<Vec<LogLine>> {
        named(app)?;
        unit::logs(app, lines)
    }

    fn copy(&self, app: &str, id: &str) -> Result {
        numbered(id)?;
        self.stopped(app)?;
        self.compatible(app)?;
        let _permit = storage::writer();
        match self.isolation {
            Isolation::Kvm => {
                let size = storage::filled_mib(&self.disks.disk(app))?;
                storage::budget(&self.paths.state)?.require(size, "a VM copy")?;
                self.disks.copy(app, id)
            }
            Isolation::Container(_) => self.volumes.copy(app, id),
        }
    }
    fn restore(&self, manifest: &Manifest, id: &str) -> Result {
        let app = manifest.name.as_str();
        numbered(id)?;
        self.stopped(app)?;
        self.compatible(app)?;
        let _permit = storage::writer();
        // Both kinds of copies have the same place.
        let from = self.disks.copy_of(app, id);
        storage::before_restore(&self.paths.state, manifest, &from)?;
        match self.isolation {
            Isolation::Kvm => self.disks.restore(app, id),
            Isolation::Container(_) => self.volumes.restore(app, id, manifest.disk),
        }
    }
    fn has_copy(&self, app: &str, id: &str) -> bool {
        named(app).is_ok()
            && numbered(id).is_ok()
            && match self.isolation {
                Isolation::Kvm => self.disks.has_copy(app, id),
                Isolation::Container(_) => self.volumes.has_copy(app, id),
            }
    }
    fn delete_copy(&self, app: &str, id: &str) -> Result {
        named(app)?;
        numbered(id)?;
        match self.isolation {
            Isolation::Kvm => self.disks.delete_copy(app, id),
            Isolation::Container(_) => self.volumes.delete_copy(app, id),
        }
    }
    fn erase(&self, app: &str) -> Result {
        named(app)?;
        self.compatible(app)?;
        self.stop(app)?;
        unit::forget(app);
        match self.isolation {
            Isolation::Kvm => self.disks.erase(app),
            Isolation::Container(_) => self.volumes.erase(app),
        }
    }

    fn drives(&self) -> Result<Vec<Drive>> {
        drives::list(&self.paths.state)
    }
    fn open_drive(&self, id: &str) -> Result<PathBuf> {
        drives::open(&self.paths.state, id)
    }
    fn folders(&self) -> Result<BTreeMap<String, Room>> {
        folders::list(&self.paths.state)
    }
    fn erase_folder(&self, name: &str) -> Result {
        folders::erase(&self.paths.state, name)
    }

    fn open_backup(&self, to: &Repository) -> Result {
        self.restic(to).open(Some(&self.paths.state))
    }
    fn back_up(
        &self,
        to: &Repository,
        disk: Option<(&str, &str)>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        let _permit = storage::writer();
        let copy = match disk {
            Some((app, id)) => {
                named(app)?;
                numbered(id)?;
                Some(match self.isolation {
                    Isolation::Kvm => self.disks.copy_of(app, id),
                    Isolation::Container(_) => self.volumes.copy_of(app, id),
                })
            }
            None => None,
        };
        let app = disk.map(|(app, _)| app);
        self.restic(to).save(
            app,
            now(),
            copy.as_deref().map(backup::Kept::Disk),
            record,
            progress,
        )
    }
    fn back_up_folder(
        &self,
        to: &Repository,
        name: &str,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        let (files, used_mib) = folders::for_backup(&self.paths.state, name)?;
        let kept = Some(backup::Kept::Folder(&files, used_mib));
        self.restic(to)
            .save(Some(&shared(name)), now(), kept, record, progress)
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
        named(app)?;
        numbered(copy)?;
        let _permit = storage::writer();
        let size = u64::from(manifest.disk.mib);
        let dest = match self.isolation {
            Isolation::Kvm => self.disks.new_copy(app, copy)?,
            Isolation::Container(_) => self.volumes.new_copy(app, copy)?,
        };
        self.restic(to).fetch(id, &dest, manifest.disk.mib)?;
        let result = (|| {
            let source_vm = disks::check(&dest).is_ok();
            if source_vm != matches!(self.isolation, Isolation::Kvm) {
                storage::budget(&self.paths.state)?.require(2 * size + 1, "converting a backup")?;
            }
            portable::normalize(&dest, manifest, self.isolation)
        })();
        if result.is_err() {
            let _ = fs::remove_file(dest);
        }
        result
    }
    fn fetch_folder(
        &self,
        to: &Repository,
        id: &str,
        name: &str,
        size: Size,
        part: &str,
    ) -> Result<bool> {
        folders::bring_back(&self.paths.state, name, size, |coming| {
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
}
impl Machines {
    fn machine_file(&self, app: &str) -> PathBuf {
        self.paths.run.join("machines").join(app)
    }
    /// Whether a drive that it uses was unplugged since it started.
    fn lost_a_folder(&self, app: &str) -> bool {
        let text = fs::read(self.machine_file(app)).unwrap_or_default();
        let used = match self.isolation {
            Isolation::Kvm => serde_json::from_slice(&text).map(|machine: Machine| machine.folders),
            Isolation::Container(_) => containers::folders(&text),
        };
        let mut used = used.into_iter().flatten();
        used.any(|folder| folders::is_gone(Path::new(&folder.from)))
    }
    fn web_link(&self, app: &str) -> PathBuf {
        self.paths.web().join(format!("{app}.sock"))
    }
    fn start_container(&self, launch: &Launch, runtime: isolation::Runtime) -> Result {
        let app = launch.manifest.name.as_str();
        let dial = outbound::socket(&self.paths, app);
        {
            let _permit = storage::writer();
            self.admit(&launch.manifest)?;
            self.volumes.ensure(app, launch.manifest.disk)?;
            folders::make(&self.paths.state, &launch.manifest)?;
        }
        let folders = folders::open(&self.paths.state, &launch.manifest)?;
        let mut plan = containers::plan(launch, &folders, &self.volumes, runtime)?;
        if plan.reach.is_empty() && plan.answers.is_empty() {
            outbound::close(&self.paths, app)?;
        } else {
            let list = outbound::List {
                reach: plan.reach.clone(),
                answers: plan.answers.clone(),
                uses: launch
                    .uses
                    .iter()
                    .map(|(service, provided)| {
                        (
                            service.clone(),
                            outbound::Place {
                                app: provided.app.clone(),
                                port: provided.port,
                            },
                        )
                    })
                    .collect(),
            };
            let proxy = user(system::PROXY)?;
            outbound::open(&self.paths, app, &list, proxy)?;
            plan.dial = Some(dial.display().to_string());
        }
        containers::save(&self.paths, &plan)?;
        let link = self.web_link(app);
        let _ = fs::remove_file(&link);
        if launch.manifest.web.is_some() {
            fs::create_dir_all(self.sockets(app).join("web"))
                .map_err(failed(&self.sockets(app)))?;
            symlink(self.sockets(app).join(trine_core::vm::WEB_SOCKET), &link)
                .map_err(failed(&link))?;
        }
        unit::start(app, launch.manifest.memory.mib + OVERHEAD_MIB, &[])
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked_before_they_are_used() {
        let dir = std::env::temp_dir().join(format!("trine-names-{}", std::process::id()));
        let host = Machines::with_isolation(&Paths::inside(&dir), Isolation::Kvm).unwrap();
        assert!(host.compatible("app").is_ok());
        private(&host.volumes.data("app")).unwrap();
        assert!(host.compatible("app").is_err());
        let containers =
            Machines::with_isolation(&Paths::inside(&dir), Isolation::Container(Runtime::Podman))
                .unwrap();
        assert!(containers.compatible("app").is_ok());
        fs::write(host.disks.disk("app"), b"vm").unwrap();
        assert!(containers.compatible("app").is_err());
        for app in ["../x", "a/b", "", "A", "x.service", "x\n"] {
            assert!(
                host.erase(app).is_err() && host.logs(app, 1).is_err(),
                "{app}"
            );
            assert!(host.state(app).is_err() && host.stop(app).is_err(), "{app}");
            assert!(!host.has_copy(app, "1") && !host.answers(app, 80, "/"));
        }
        for id in ["..", "a/b", "", ".part", "1.part"] {
            assert!(host.copy("app", id).is_err() && host.delete_copy("app", id).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_guest_that_says_too_much_is_ignored() {
        let say = |bytes: Vec<u8>| {
            let (mut guest, host) = UnixStream::pair().unwrap();
            std::thread::spawn(move || guest.write_all(&bytes));
            line(&host)
        };
        assert_eq!(say(b"{}\nmore".into()).unwrap(), "{}\n");
        assert_eq!(say(b"{}".into()), None);
        assert_eq!(say(vec![b'x'; 1 << 20]), None);
        assert_eq!(say(b"\xff\n".into()), None);
    }
}

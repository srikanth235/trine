//! A container app's kept directories share one fixed-size ext4 filesystem.
//! Only files formatted and marked here may become host mounts. Backups and
//! imported VM disks are always read as data, never mounted.
use crate::{
    disks::{failed, filesystem_size, private, repair},
    run::{run, run_any},
    storage::{MIB, archive_mib, budget},
    volumes::{pack, unpack},
};
use std::{
    env,
    fs::{self, File},
    io,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use trine_core::{host::Result, manifest::Size};

const DATA: &str = "data";
const STAGE: &str = "volume.staging";
const PREVIOUS: &str = "volume.previous";
const IMAGE: &str = "volume.ext4";
const NEW: &str = "volume.new";
const ARCHIVE: &str = "volume.adopting.tar";

const CAP_SYS_ADMIN: u32 = 21;
const CAP_SYS_RESOURCE: u32 = 24;
fn may(capability: u32) -> Result<bool> {
    let status =
        fs::read_to_string("/proc/self/status").map_err(|e| format!("Linux capabilities: {e}"))?;
    let caps = status
        .lines()
        .find_map(|s| s.strip_prefix("CapEff:"))
        .and_then(|s| u64::from_str_radix(s.trim(), 16).ok())
        .unwrap_or(0);
    Ok(caps & (1 << capability) != 0)
}
/// Whether a filesystem can grow while it is mounted. Some containers, such as sessions in the cloud, may mount
/// one and not do that.
pub(crate) fn grows_mounted() -> Result<bool> {
    may(CAP_SYS_RESOURCE)
}

/// Check prerequisites without mounting anything or changing app data.
pub fn ready() -> Result {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 || !may(CAP_SYS_ADMIN)? {
        return Err(
            "Container disks require a root Trine service with CAP_SYS_ADMIN on the host.".into(),
        );
    }
    let path = env::var_os("PATH").unwrap_or_default();
    for (program, package) in [
        ("mount", "mount"),
        ("umount", "mount"),
        ("losetup", "util-linux"),
        ("mkfs.ext4", "e2fsprogs"),
        ("resize2fs", "e2fsprogs"),
        ("e2fsck", "e2fsprogs"),
    ] {
        if !env::split_paths(&path).any(|dir| {
            fs::metadata(dir.join(program))
                .is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
        }) {
            return Err(format!(
                "Container disks need {program}. Install {package} on the host."
            ));
        }
    }
    crate::run::readiness_probe("losetup", &["--find"]).map_err(|e| {
        format!("Container disks need a free Linux loop device. Check /dev/loop-control. {e}")
    })?;
    Ok(())
}

fn text(p: &Path) -> Result<&str> {
    p.to_str()
        .filter(|p| p.starts_with('/'))
        .ok_or_else(|| "Container storage requires absolute UTF-8 paths.".into())
}
fn present(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(m) if m.is_symlink() => Err(format!(
            "Expected a local file or directory at {}.",
            p.display()
        )),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(failed(p)(e)),
    }
}
fn empty(p: &Path) -> Result<bool> {
    Ok(fs::read_dir(p).map_err(failed(p))?.next().is_none())
}
fn owner(file: &File, app: &[u8], create: bool) -> io::Result<()> {
    let name = c"user.trine.volume.v1";
    // The mark is attached to the inode, so a rename publishes the complete
    // formatted volume and its provenance in the same atomic operation.
    if create {
        // SAFETY: both buffers remain valid for fsetxattr's entire call.
        let written = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                name.as_ptr(),
                app.as_ptr().cast(),
                app.len(),
                libc::XATTR_CREATE,
            )
        };
        if written != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let mut value = vec![0; app.len()];
    // SAFETY: value has space for exactly the advertised number of bytes.
    let read = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    if read < 0 {
        return Err(io::Error::last_os_error());
    }
    if read as usize != app.len() || value != app {
        return Err(io::Error::other("not this app's private container disk"));
    }
    Ok(())
}

fn image_file(image: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(image)
        .map_err(failed(image))?;
    let m = file.metadata().map_err(failed(image))?;
    if !m.is_file() || m.uid() != 0 || m.nlink() != 1 || m.mode() & 0o077 != 0 {
        return Err(format!(
            "Expected a private, root-owned container disk at {}.",
            image.display()
        ));
    }
    let app = image
        .parent()
        .and_then(Path::file_name)
        .ok_or("Missing app name.")?;
    owner(&file, app.as_encoded_bytes(), false).map_err(|e| {
        format!(
            "Cannot verify the host-created volume at {}. Check its extended attributes. {e}",
            image.display()
        )
    })?;
    Ok(file)
}

fn escape(name: &str) -> String {
    name.replace('\\', "\\134")
        .replace(' ', "\\040")
        .replace('\t', "\\011")
        .replace('\n', "\\012")
}
fn device(info: &str, base: &str, target: &str) -> Result<Option<String>> {
    let base = escape(base);
    let prefix = format!("{base}/");
    let mut mounted = None;
    for line in info.lines() {
        let mut fields = line.split_ascii_whitespace();
        let id = fields.nth(2).ok_or("Invalid Linux mount information.")?;
        let root = fields.next();
        let dest = fields.next().ok_or("Invalid Linux mount target.")?;
        if dest == base {
            return Err("An app folder cannot itself be a mount point.".into());
        }
        let Some(relative) = dest.strip_prefix(&prefix) else {
            continue;
        };
        if !matches!(relative, DATA | STAGE) {
            return Err(
                "Unexpected nested mount under container storage. Unmount it before retrying."
                    .into(),
            );
        }
        if relative != target {
            continue;
        }
        let options = fields.next().unwrap_or("");
        if mounted.is_some()
            || root != Some("/")
            || fields.find(|&s| s == "-").is_none()
            || fields.next() != Some("ext4")
            || !["rw", "nosuid", "nodev"]
                .iter()
                .all(|flag| options.split(',').any(|s| s == *flag))
        {
            return Err("Unexpected mount at the container data directory.".into());
        }
        mounted = Some(id.to_owned());
    }
    Ok(mounted)
}

struct Disk {
    image: PathBuf,
    root: PathBuf,
}
impl Disk {
    fn new(base: &Path, staged: bool) -> Self {
        Self {
            image: base.join(if staged { NEW } else { IMAGE }),
            root: base.join(if staged { STAGE } else { DATA }),
        }
    }
    fn mount_device(&self) -> Result<Option<String>> {
        let info =
            fs::read_to_string("/proc/self/mountinfo").map_err(|e| format!("Linux mounts: {e}"))?;
        device(
            &info,
            text(self.root.parent().expect("app directory"))?,
            text_name(&self.root)?,
        )
    }
    fn loop_device(&self) -> Result<String> {
        // losetup -j compares both the backing device and inode. Comparing
        // names alone misses stale loops after a disk has been replaced.
        let out = run(
            "losetup",
            &[
                "--associated",
                text(&self.image)?,
                "--list",
                "--raw",
                "--noheadings",
                "--output",
                "MAJ:MIN",
            ],
        )?;
        Ok(out.trim().to_owned())
    }
    fn active(&self) -> Result<bool> {
        let found = self.mount_device()?;
        if !present(&self.image)? && found.is_none() {
            return Ok(false);
        }
        image_file(&self.image)?;
        let bound = self.loop_device()?;
        match found {
            Some(device) if bound == device => Ok(true),
            None if bound.is_empty() => Ok(false),
            _ => Err(format!(
                "The mount and loop device do not match {}. Stop the app and check its disk.",
                self.image.display()
            )),
        }
    }
    fn attach(&self) -> Result {
        if self.active()? {
            return Ok(());
        }
        let file = image_file(&self.image)?;
        let m = file.metadata().map_err(failed(&self.image))?;
        if filesystem_size(&self.image).map_err(failed(&self.image))? > m.len() {
            return Err("The container disk is incomplete.".into());
        }
        if !present(&self.root)? {
            private(&self.root)?;
        }
        if !empty(&self.root)? {
            return Err(
                "The mount point holds unbounded data. Resolve it before starting the app.".into(),
            );
        }
        run(
            "mount",
            &[
                "-n",
                "-t",
                "ext4",
                "-o",
                "loop,nosuid,nodev",
                text(&self.image)?,
                text(&self.root)?,
            ],
        )?;
        if !self.active()? {
            return Err("The container disk did not mount.".into());
        }
        Ok(())
    }
    fn detach(&self) -> Result {
        if !self.active()? {
            return Ok(());
        }
        run("umount", &["-n", text(&self.root)?])?;
        // A mount-created loop has autoclear set, but a short-lived udev
        // reference can outlast umount. Never resize or unlink a busy file.
        let until = Instant::now() + Duration::from_secs(3);
        while !self.loop_device()?.is_empty() {
            if Instant::now() >= until {
                return Err("The app's disk is still in use.".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        if self.mount_device()?.is_some() {
            return Err("The app's disk is still mounted.".into());
        }
        Ok(())
    }
    fn create(&self, size: Size) -> Result {
        let path = &self.image;
        let file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(failed(path))?;
        file.set_len(u64::from(size.mib) << 20)
            .map_err(failed(path))?;
        run("mkfs.ext4", &["-q", "-F", "-m", "0", text(path)?])?;
        let app = path
            .parent()
            .and_then(Path::file_name)
            .ok_or("Missing app name.")?;
        owner(&file, app.as_encoded_bytes(), true)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("The volume needs extended attribute support. {e}"))?;
        Ok(())
    }
    fn grow(&self, size: Size) -> Result {
        let file = image_file(&self.image)?;
        self.resize(&file, size)
    }
    fn resize(&self, file: &File, size: Size) -> Result {
        let wanted = u64::from(size.mib) << 20;
        let length = file.metadata().map_err(failed(&self.image))?.len();
        let current = filesystem_size(&self.image).map_err(failed(&self.image))?;
        if current > length {
            return Err("The container disk is incomplete.".into());
        }
        if wanted < length {
            return Err("A container disk cannot be shrunk in place.".into());
        }
        if current < wanted {
            // A crash can leave the file grown but the filesystem unchanged.
            file.set_len(wanted).map_err(failed(&self.image))?;
            repair(&self.image)?;
            run("resize2fs", &[text(&self.image)?])?;
            file.sync_all().map_err(failed(&self.image))?;
        }
        Ok(())
    }
}
fn text_name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Missing container mount name.".into())
}

// Hold one lock throughout recovery and publication. A keeper only reads
// mount identity, and the host stops all container writers before detaching.
struct App {
    base: PathBuf,
    lock: File,
    live: Disk,
    stage: Disk,
}
impl Drop for App {
    fn drop(&mut self) {
        // A concurrent fork may retain the descriptor until exec. Release
        // the lock now so the next operation can acquire it immediately.
        let _ = self.lock.unlock();
    }
}
impl App {
    fn open(base: &Path) -> Result<Self> {
        if !present(base)? {
            return Err("No container storage for this app.".into());
        }
        let base = base.canonicalize().map_err(failed(base))?;
        let lock = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&base)
            .map_err(failed(&base))?;
        lock.try_lock()
            .map_err(|e| format!("Container storage is busy. {e}"))?;
        Ok(Self {
            live: Disk::new(&base, false),
            stage: Disk::new(&base, true),
            base,
            lock,
        })
    }
    fn sync(&self) -> Result {
        self.lock.sync_all().map_err(failed(&self.base))
    }
    fn discard_stage(&self) -> Result {
        if self.stage.mount_device()?.is_some() {
            self.stage.detach()?;
        }
        if present(&self.stage.image)? {
            // A power loss during mkfs may have left an unmarked staging file.
            if !self.stage.loop_device()?.is_empty() {
                return Err("A staging disk is still busy.".into());
            }
            fs::remove_file(&self.stage.image).map_err(failed(&self.stage.image))?;
        }
        if present(&self.stage.root)? {
            fs::remove_dir(&self.stage.root).map_err(failed(&self.stage.root))?;
        }
        let archive = self.base.join(ARCHIVE);
        if present(&archive)? {
            fs::remove_file(&archive).map_err(failed(&archive))?;
        }
        Ok(())
    }
    fn recover(&self) -> Result {
        self.discard_stage()?;
        self.live.detach()?;
        // During conversion the old directory is renamed only after a
        // complete new disk has been written, unmounted and synced. The
        // presence of the published disk decides which side committed.
        let previous = self.base.join(PREVIOUS);
        if present(&previous)? {
            if present(&self.live.image)? {
                // Keep the original unbounded directory until the replacement
                // has also been verified at the final mount point.
                self.live.attach()?;
                self.live.detach()?;
                fs::remove_dir_all(&previous).map_err(failed(&previous))?;
            } else {
                if present(&self.live.root)? {
                    fs::remove_dir(&self.live.root).map_err(failed(&self.live.root))?;
                }
                fs::rename(&previous, &self.live.root).map_err(failed(&previous))?;
            }
            self.sync()?;
        }
        if present(&self.live.image)? && present(&self.live.root)? && !empty(&self.live.root)? {
            return Err(
                "Unexpected data outside this app's disk. No files were overwritten.".into(),
            );
        }
        Ok(())
    }
    fn stage(&self, size: Size, source: Option<&Path>) -> Result {
        self.stage.create(size)?;
        self.stage.attach()?;
        let dir = &self.stage.root;
        let lost = dir.join("lost+found");
        if present(&lost)? {
            fs::remove_dir(&lost).map_err(failed(&lost))?;
        }
        if let Some(source) = source {
            unpack(source, dir)?;
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(failed(dir))?;
        // Flush outstanding writes (including deferred ENOSPC) before
        // replacing the previous disk.
        let root = File::open(dir).map_err(failed(dir))?;
        // SAFETY: root is a live descriptor on the staged filesystem.
        if unsafe { libc::syncfs(root.as_raw_fd()) } != 0 {
            return Err(failed(dir)(io::Error::last_os_error()));
        }
        drop(root);
        self.stage.detach()?;
        image_file(&self.stage.image)?
            .sync_all()
            .map_err(failed(&self.stage.image))?;
        if present(&self.live.root)? && !empty(&self.live.root)? {
            fs::rename(&self.live.root, self.base.join(PREVIOUS))
                .map_err(failed(&self.live.root))?;
            self.sync()?;
        }
        private(&self.live.root)?;
        fs::rename(&self.stage.image, &self.live.image).map_err(failed(&self.live.image))?;
        self.sync()
    }
    fn install(&self, size: Size, from: Option<&Path>) -> Result {
        let result = (|| {
            let adoption = self.base.join(ARCHIVE);
            let source = if from.is_none() && present(&self.live.root)? && !empty(&self.live.root)?
            {
                // The old layout was an ordinary directory. Reuse the backup
                // path so links, permissions and numeric owners round-trip.
                let size = u64::from(size.mib);
                let available = budget(&self.base.join("../.."))?.available_mib;
                let limit = archive_mib(size).min(available.saturating_sub(size));
                pack(&self.live.root, &adoption, limit * MIB)?;
                Some(adoption.as_path())
            } else {
                from
            };
            self.stage(size, source)
        })();
        let cleanup = self.recover();
        result.and(cleanup)
    }
}

/// Every service launch (including automatic keeper restarts) must use
/// this app's expected filesystem, never an empty host fallback folder.
pub(crate) fn mounted(base: &Path) -> Result {
    if !present(base)? || !Disk::new(&base.canonicalize().map_err(failed(base))?, false).active()? {
        return Err("The app's bounded container disk is not mounted.".into());
    }
    Ok(())
}
pub(crate) fn ensure(base: &Path, size: Size) -> Result {
    let app = App::open(base)?;
    app.recover()?;
    ready()?;
    if present(&app.live.image)? {
        app.live.grow(size)?;
    } else {
        app.install(size, None)?;
    }
    app.live.attach()
}
/// A shared folder has the same kind of disk. Its name is the one in the mark. Apps use it while
/// others start, so it only ever grows, and in place.
pub(crate) mod shared {
    use super::*;

    fn disk(base: &Path) -> Result<Disk> {
        Ok(Disk::new(
            &base.canonicalize().map_err(failed(base))?,
            false,
        ))
    }
    /// Makes the disk or its file longer. That needs no more rights than writing files does.
    pub(crate) fn make(base: &Path, size: Size) -> Result {
        private(base)?;
        let (live, new) = (disk(base)?, base.join(NEW));
        if !present(&live.image)? {
            // What a power cut left unfinished.
            if present(&new)? {
                fs::remove_file(&new).map_err(failed(&new))?;
            }
            Disk::new(base, true).create(size)?;
            fs::rename(&new, &live.image).map_err(failed(&new))?;
            return File::open(base)
                .and_then(|dir| dir.sync_all())
                .map_err(failed(base));
        }
        let file = image_file(&live.image)?;
        let (has, wanted) = (length(&file, &live.image)?, u64::from(size.mib) * MIB);
        if has < wanted {
            file.set_len(wanted)
                .and_then(|()| file.sync_all())
                .map_err(failed(&live.image))?;
        }
        Ok(())
    }
    fn length(file: &File, path: &Path) -> Result<u64> {
        Ok(file.metadata().map_err(failed(path))?.len())
    }
    /// Mounts it, or gives a mounted one the room that its file has by now.
    pub(crate) fn open(base: &Path) -> Result {
        let disk = disk(base)?;
        let file = image_file(&disk.image)?;
        let wanted = length(&file, &disk.image)?;
        let small = |on: &Path| Ok::<_, String>(filesystem_size(on).map_err(failed(on))? < wanted);
        if disk.active()? {
            let image = text(&disk.image)?;
            let found = ["--associated", image, "--noheadings", "--output", "NAME"];
            let device = run("losetup", &found)?;
            // What is in the file may be older while it is mounted.
            let device = Path::new(device.trim());
            return match small(device)? {
                true => grow(device).map_err(|e| {
                    let kept = shorten(&file, &disk.image, device);
                    let kept = kept.map_or_else(|e| format!(" {e}"), |()| String::new());
                    format!("It couldn't get more room, so it stays as it was. {e}{kept}")
                }),
                false => Ok(()),
            };
        }
        ready()?;
        if small(&disk.image)? {
            repair(&disk.image)?;
            run("resize2fs", &[text(&disk.image)?])?;
        } else {
            check(&disk.image)?;
        }
        disk.attach()
    }
    fn grow(device: &Path) -> Result {
        run("losetup", &["--set-capacity", text(device)?])?;
        run("resize2fs", &[text(device)?]).map(drop)
    }
    /// Takes back what [`make`] added, or nothing could open it again until the server restarts.
    fn shorten(file: &File, path: &Path, device: &Path) -> Result {
        let size = filesystem_size(device).map_err(failed(device))?;
        file.set_len(size).map_err(failed(path))?;
        run("losetup", &["--set-capacity", text(device)?]).map(drop)
    }
    /// Only looks closer after a sudden end, because this one can be as big as all the others.
    fn check(disk: &Path) -> Result {
        match run_any("e2fsck", &["-p", text(disk)?])? {
            (Some(0 | 1), ..) => Ok(()),
            (_, said, _) => Err(format!("The disk is damaged: {}", said.trim())),
        }
    }
    pub(crate) fn close(base: &Path) -> Result {
        match present(base)? {
            true => disk(base)?.detach(),
            false => Ok(()),
        }
    }
    pub(crate) fn size(base: &Path) -> Result<Option<u64>> {
        let image = base.join(IMAGE);
        match present(&image)? {
            true => Ok(Some(length(&image_file(&image)?, &image)? / MIB)),
            false => Ok(None),
        }
    }
    /// Of a closed one.
    pub(crate) fn delete(base: &Path) -> Result {
        // Fails when it is open after all, instead of emptying it.
        for (path, folder) in [(DATA, true), (IMAGE, false), (NEW, false)] {
            let path = base.join(path);
            if present(&path)? {
                let gone = match folder {
                    true => fs::remove_dir(&path),
                    false => fs::remove_file(&path),
                };
                gone.map_err(failed(&path))?;
            }
        }
        fs::remove_dir(base).map_err(failed(base))
    }
}
pub(crate) fn release(base: &Path) -> Result {
    if !present(base)? {
        return Ok(());
    }
    App::open(base)?.recover()
}
pub(crate) fn copy(base: &Path, to: &Path) -> Result {
    let app = App::open(base)?;
    app.recover()?;
    if !present(&app.live.image)? {
        if !present(&app.live.root)? {
            return Err("No kept data to copy.".into());
        }
        return pack(
            &app.live.root,
            to,
            budget(&app.base.join("../.."))?.available_mib * MIB,
        );
    }
    app.live.attach()?;
    let result = (|| {
        let size = image_file(&app.live.image)?
            .metadata()
            .map_err(failed(&app.live.image))?
            .len()
            / MIB;
        let limit = budget(&app.base.join("../.."))?
            .available_mib
            .min(archive_mib(size));
        pack(&app.live.root, to, limit * MIB)
    })();
    app.live.detach()?;
    result
}
pub(crate) fn restore(base: &Path, from: &Path, size: Size) -> Result {
    let app = App::open(base)?;
    app.recover()?;
    ready()?;
    app.install(size, Some(from))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Place(PathBuf);
    impl Place {
        fn new(name: &str) -> Self {
            let path = env::temp_dir().join(format!("trine-q-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_an_exact_ext4_mount_with_safe_flags_is_eligible() {
        let base = "/srv/my apps/notes";
        let good = r"50 20 7:9 / /srv/my\040apps/notes/data rw,nosuid,nodev,relatime shared:5 - ext4 /dev/loop9 rw";
        assert_eq!(device(good, base, DATA).unwrap().as_deref(), Some("7:9"));
        assert_eq!(device(good, base, STAGE).unwrap(), None);
        assert_eq!(
            device(&good.replace("notes/", "notes-old/"), base, DATA).unwrap(),
            None
        );
        for other in [
            good.replace("7:9 / ", "7:9 /other "),
            good.replace("nodev", "dev"),
            good.replace("nosuid", "suid"),
            good.replace("ext4", "xfs"),
            good.replace("data ", "data/files "),
            format!("{good}\n{good}"),
        ] {
            assert!(device(&other, base, DATA).is_err());
        }
    }

    #[test]
    fn the_format_mark_follows_the_inode_through_growth_and_publication() {
        let place = Place::new("owner");
        let fresh = place.0.join(NEW);
        let live = place.0.join(IMAGE);
        let image = File::create_new(&fresh).unwrap();
        assert!(owner(&image, b"notes", false).is_err());
        owner(&image, b"notes", true).unwrap();
        image.set_len(32 << 20).unwrap();
        fs::rename(&fresh, &live).unwrap();
        let again = File::open(&live).unwrap();
        owner(&again, b"notes", false).unwrap();
        assert!(owner(&again, b"other", false).is_err());
    }

    #[test]
    fn growth_resumes_from_the_superblock_and_never_truncates() {
        let place = Place::new("grow");
        let disk = Disk::new(&place.0, true);
        disk.create(Size { mib: 16 }).unwrap();
        let file = File::options()
            .read(true)
            .write(true)
            .open(&disk.image)
            .unwrap();
        // A host stopped between extending the sparse file and resize2fs.
        file.set_len(48 << 20).unwrap();
        assert_eq!(filesystem_size(&disk.image).unwrap(), 16 << 20);
        disk.resize(&file, Size { mib: 48 }).unwrap();
        assert!(disk.resize(&file, Size { mib: 16 }).is_err());
        assert_eq!(file.metadata().unwrap().len(), 48 << 20);
        assert_eq!(filesystem_size(&disk.image).unwrap(), 48 << 20);
        owner(
            &file,
            place.0.file_name().unwrap().as_encoded_bytes(),
            false,
        )
        .unwrap();
    }

    #[test]
    fn incomplete_adoption_recovers_the_original_without_a_mount() {
        let place = Place::new("adopt");
        let previous = place.0.join(PREVIOUS);
        let data = place.0.join(DATA);
        fs::create_dir(&previous).unwrap();
        fs::write(previous.join("kept"), "safe").unwrap();
        fs::create_dir(&data).unwrap();
        fs::create_dir(place.0.join(STAGE)).unwrap();
        fs::write(place.0.join(ARCHIVE), "partial").unwrap();
        release(&place.0).unwrap();
        assert_eq!(fs::read_to_string(data.join("kept")).unwrap(), "safe");
        assert!(!place.0.join(STAGE).exists());
        assert!(!place.0.join(ARCHIVE).exists());
        assert!(mounted(&place.0).is_err());
        let guard = App::open(&place.0).unwrap();
        assert!(release(&place.0).is_err());
        let inherited = guard.lock.try_clone().unwrap();
        drop(guard);
        release(&place.0).unwrap();
        drop(inherited);
    }

    #[test]
    fn a_foreign_image_cannot_replace_or_hide_the_original() {
        let place = Place::new("foreign");
        let data = place.0.join(PREVIOUS);
        fs::create_dir(&data).unwrap();
        fs::write(data.join("kept"), "safe").unwrap();
        let image = place.0.join(IMAGE);
        fs::write(&image, [0; 4096]).unwrap();
        fs::set_permissions(&image, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(release(&place.0).is_err());
        assert!(mounted(&place.0).is_err());
        assert_eq!(fs::read_to_string(data.join("kept")).unwrap(), "safe");
        fs::remove_file(&image).unwrap();
        std::os::unix::fs::symlink(data.join("kept"), &image).unwrap();
        assert!(release(&place.0).is_err());
        assert_eq!(fs::read_to_string(data.join("kept")).unwrap(), "safe");
    }
}

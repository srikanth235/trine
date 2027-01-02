//! Convert only a downloaded restore copy. The native disk or archive remains the
//! source of truth until a complete, checked replacement exists beside it.
use crate::{IsolationKind, disks, volumes};
use ext4_view::{DirEntry, Ext4, IncompatibleFeatures, Metadata};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tar::{Builder, EntryType, Header};
use trine_core::{host::Result, manifest::Manifest};

struct Layout {
    // A path relative to the volume archive and its counterpart in the VM's /disk.
    folders: BTreeMap<PathBuf, PathBuf>,
    parents: BTreeSet<PathBuf>,
    bytes: u64,
}

impl Layout {
    fn new(manifest: &Manifest) -> Result<Self> {
        manifest
            .check()
            .map_err(|_| "Cannot convert an invalid app file.")?;
        let mut folders = BTreeMap::new();
        let mut parents = BTreeSet::new();
        for (service, config) in &manifest.services {
            for folder in &config.data {
                // Keep in sync with guest::service::kept. The guest mounts the
                // filesystem at /disk, so its internal path starts at /data.
                let relative = &folder[1..];
                let encoded = relative.replace('%', "\u{1}").replace('/', "%");
                let archive = Path::new(service).join(relative);
                let guest = Path::new("/data").join(service).join(encoded);
                parents.extend(
                    archive
                        .ancestors()
                        .skip(1)
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(Path::to_owned),
                );
                folders.insert(archive, guest);
            }
        }
        Ok(Self {
            folders,
            parents,
            bytes: u64::from(manifest.disk.mib) << 20,
        })
    }
}

pub(crate) fn normalize(path: &Path, manifest: &Manifest, target: IsolationKind) -> Result<bool> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Expected a regular backup file.".into());
    }
    let vm = match (disks::check(path), volumes::check(path)) {
        (Ok(()), Err(_)) => true,
        (Err(_), Ok(())) => false,
        _ => return Err("Expected a complete VM disk or container data archive.".into()),
    };
    if vm
        && path.metadata().map_err(disks::failed(path))?.len()
            > (u64::from(manifest.disk.mib) << 20)
    {
        return Err("The VM backup exceeds the app's declared disk limit.".into());
    }
    if vm == matches!(target, IsolationKind::Kvm) {
        return Ok(false);
    }
    let layout = Layout::new(manifest)?;
    let scratch = tempfile::Builder::new()
        .prefix(".convert-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(path.parent().ok_or("Missing backup directory.")?)
        .map_err(disks::failed(path))?;
    let out = scratch.path().join("copy");
    let file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&out)
        .map_err(disks::failed(&out))?;
    if vm {
        to_archive(path, file, &layout).map_err(|e| format!("Cannot convert VM data: {e}"))?;
        volumes::check(&out)?;
    } else {
        file.set_len(layout.bytes).map_err(disks::failed(&out))?;
        drop(file);
        to_disk(path, scratch.path(), &out, &layout)?;
        disks::check(&out)?;
    }
    File::open(&out)
        .and_then(|file| file.sync_all())
        .and_then(|()| fs::rename(out, path))
        .map_err(disks::failed(path))?;
    Ok(true)
}

fn mismatch() -> io::Error {
    io::Error::other(
        "The backup's kept folders do not match the app file. Restore on the original type of host and check the data.",
    )
}

fn children(
    fs: &Ext4,
    path: &Path,
) -> io::Result<impl Iterator<Item = io::Result<DirEntry>> + use<>> {
    let entries = fs.read_dir(path)?.filter(|entry| {
        !matches!(entry, Ok(entry) if entry.file_name() == "." || entry.file_name() == "..")
    });
    Ok(entries.map(|entry| entry.map_err(io::Error::from)))
}

// Trine checks a VM copy with e2fsck before saving it. A portable export
// must not make recovery decisions or try to use another journal device.
fn clean_disk(path: &Path) -> io::Result<Ext4> {
    let file = File::open(path)?;
    // ext4 superblock s_state (0x3a) and s_feature_incompat (0x60).
    let mut state = [0; 2];
    let mut flags = [0; 4];
    file.read_exact_at(&mut state, 1024 + 0x3a)?;
    file.read_exact_at(&mut flags, 1024 + 0x60)?;
    let flags = IncompatibleFeatures::from_bits_retain(u32::from_le_bytes(flags));
    if u16::from_le_bytes(state) != 1 || flags.contains(IncompatibleFeatures::RECOVERY) {
        return Err(io::Error::other(
            "The VM copy needs filesystem recovery. Check it on a VM host before converting.",
        ));
    }
    if flags.intersects(
        IncompatibleFeatures::SEPARATE_JOURNAL_DEVICE | IncompatibleFeatures::ENCRYPTED_INODES,
    ) {
        return Err(io::Error::other(
            "A VM disk with an external journal or filesystem encryption needs a VM host.",
        ));
    }
    Ok(Ext4::load(Box::new(file))?)
}

/// Walk one level at a time before opening any kept path. Even a symlink
/// pointing to a valid folder elsewhere on the disk is not a mount root.
fn checked_disk(path: &Path, layout: &Layout) -> io::Result<Ext4> {
    let disk = clean_disk(path)?;
    let mut missing: BTreeSet<_> = layout.folders.values().map(PathBuf::as_path).collect();
    for root in children(&disk, Path::new("/"))? {
        let root = root?;
        if !root.metadata()?.is_dir() {
            return Err(mismatch());
        }
        let path = PathBuf::from(root.path());
        match root.file_name().as_ref() {
            // Overlay upper and work directories are cleared on every guest boot.
            b"scratch" => continue,
            b"lost+found" if children(&disk, &path)?.next().is_none() => continue,
            b"lost+found" => {
                return Err(io::Error::other(
                    "The VM disk has recovered files in lost+found. Review them on a VM host before converting.",
                ));
            }
            b"data" => (),
            _ => return Err(mismatch()),
        }
        for service in children(&disk, &path)? {
            let service = service?;
            if !service.metadata()?.is_dir() {
                return Err(mismatch());
            }
            let service_path = PathBuf::from(service.path());
            for mount in children(&disk, &service_path)? {
                let mount = mount?;
                if !mount.metadata()?.is_dir()
                    || !missing.remove(PathBuf::from(mount.path()).as_path())
                {
                    return Err(mismatch());
                }
            }
        }
    }
    if !missing.is_empty() {
        return Err(mismatch());
    }
    Ok(disk)
}

fn header(meta: Option<&Metadata>) -> Header {
    let mut h = Header::new_gnu();
    h.set_uid(meta.map_or(0, |m| m.uid().into()));
    h.set_gid(meta.map_or(0, |m| m.gid().into()));
    h.set_mode(meta.map_or(0o700, |m| u32::from(m.mode()) & 0o777));
    h.set_mtime(meta.map_or(0, |m| m.modified().seconds().try_into().unwrap_or(0)));
    h.set_size(0);
    h.set_entry_type(EntryType::Directory);
    h
}

fn to_archive(path: &Path, file: File, layout: &Layout) -> io::Result<()> {
    let disk = checked_disk(path, layout)?;
    let mut archive = Builder::new(crate::storage::Limited {
        out: file,
        left: crate::storage::archive_mib(layout.bytes >> 20) << 20,
    });
    archive.append_data(&mut header(None), ".", io::empty())?;
    for parent in &layout.parents {
        archive.append_data(&mut header(None), parent, io::empty())?;
    }
    let mut budget = layout.bytes;
    for (volume, root) in &layout.folders {
        let meta = disk.symlink_metadata(root.as_path())?;
        archive.append_data(&mut header(Some(&meta)), volume, io::empty())?;
        // Explicit stack so directory depth cannot exhaust the process stack.
        let mut pending = vec![children(&disk, root)?];
        while let Some(dir) = pending.last_mut() {
            let Some(entry) = dir.next() else {
                pending.pop();
                continue;
            };
            let entry = entry?;
            let source = PathBuf::from(entry.path());
            let destination = volume.join(source.strip_prefix(root).map_err(|_| mismatch())?);
            let meta = entry.metadata()?;
            let mut h = header(Some(&meta));
            if meta.is_dir() {
                archive.append_data(&mut h, destination, io::empty())?;
                pending.push(children(&disk, &source)?);
            } else if meta.is_symlink() {
                h.set_entry_type(EntryType::Symlink);
                let target = disk.read_link(source.as_path())?;
                if target.as_ref().len() <= h.as_old().linkname.len() {
                    h.set_link_name_literal(target)?;
                    archive.append_data(&mut h, destination, io::empty())?;
                } else {
                    archive.append_link(&mut h, destination, PathBuf::from(target))?;
                }
            } else if meta.file_type().is_regular_file() {
                // Sparse files and repeated hard links can expand in a tar archive.
                budget = budget
                    .checked_sub(meta.len())
                    .ok_or_else(|| io::Error::other("Kept data exceeds the app's disk limit."))?;
                h.set_entry_type(EntryType::Regular);
                h.set_size(meta.len());
                let mut reader = disk.open(source.as_path())?.take(meta.len());
                archive.append_data(&mut h, destination, &mut reader)?;
                if reader.limit() != 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            } else {
                return Err(io::Error::other(
                    "The kept data contains an unsupported special file.",
                ));
            }
        }
    }
    archive.finish()
}

fn to_disk(from: &Path, scratch: &Path, out: &Path, layout: &Layout) -> Result {
    let volumes = scratch.join("volumes");
    let tree = scratch.join("tree");
    disks::private(&volumes)?;
    disks::private(&tree)?;
    volumes::unpack_bounded(from, &volumes, layout.bytes)?;
    // Parents sort before children. Reject links in any path we will traverse.
    for relative in layout.parents.iter().chain(layout.folders.keys()) {
        if !volumes
            .join(relative)
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
        {
            return Err(mismatch().to_string());
        }
    }
    for (relative, guest) in &layout.folders {
        let dest = tree.join(
            guest
                .strip_prefix("/")
                .map_err(|_| mismatch().to_string())?,
        );
        disks::private(dest.parent().ok_or_else(|| mismatch().to_string())?)?;
        fs::rename(volumes.join(relative), &dest).map_err(disks::failed(&dest))?;
    }
    // Removing only empty infrastructure directories detects any undeclared
    // files or old mounts without following them or discarding their contents.
    for parent in layout.parents.iter().rev() {
        fs::remove_dir(volumes.join(parent)).map_err(|_| mismatch().to_string())?;
    }
    fs::remove_dir(volumes).map_err(|_| mismatch().to_string())?;

    // Populate the file directly. No loop device, host mount or elevated
    // namespace privileges are needed in the systemd engine sandbox.
    let status = Command::new("mkfs.ext4")
        .args(["-q", "-F", "-m", "1", "-d"])
        .arg(&tree)
        .arg(out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| crate::run::missing("mkfs.ext4", e))?;
    if !status.success() {
        return Err("Could not populate the VM disk. Check free space and that the app's disk can hold all kept folders.".into());
    }
    verify_import(from, out, layout)
        .map_err(|e| format!("Cannot verify the converted VM disk: {e}"))
}

/// Compare with the original archive, not the extracted tree. For example,
/// a case-insensitive host filesystem could have merged two distinct names.
fn verify_import(from: &Path, out: &Path, layout: &Layout) -> io::Result<()> {
    let disk = checked_disk(out, layout)?;
    let mut archive = tar::Archive::new(File::open(from)?);
    let mut original = [0u8; 16 * 1024];
    let mut converted = [0u8; 16 * 1024];
    let changed = || {
        io::Error::other(
            "A kept file's data, type, owner or permissions changed during conversion.",
        )
    };
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?;
        let name = name.strip_prefix(".").unwrap_or(&name);
        if name.as_os_str().is_empty() || layout.parents.contains(name) {
            continue;
        }
        let dest = name
            .ancestors()
            .find_map(|parent| {
                let guest = layout.folders.get(parent)?;
                Some(guest.join(name.strip_prefix(parent).ok()?))
            })
            .ok_or_else(mismatch)?;
        let meta = disk.symlink_metadata(dest.as_path())?;
        let h = entry.header();
        let kind = h.entry_type();
        if h.uid()? != u64::from(meta.uid()) || h.gid()? != u64::from(meta.gid()) {
            return Err(changed());
        }
        if kind.is_symlink() {
            if !meta.is_symlink()
                || entry.link_name_bytes().as_deref()
                    != Some(disk.read_link(dest.as_path())?.as_ref())
            {
                return Err(changed());
            }
            continue;
        }
        if h.mode()? & 0o777 != u32::from(meta.mode()) || kind.is_dir() != meta.is_dir() {
            return Err(changed());
        }
        if meta.is_dir() {
            continue;
        }
        if !meta.file_type().is_regular_file() || meta.len() != entry.size() {
            return Err(changed());
        }
        let mut image = disk.open(dest.as_path())?;
        loop {
            let n = entry.read(&mut original)?;
            if n == 0 {
                break;
            }
            image.read_exact(&mut converted[..n])?;
            if original[..n] != converted[..n] {
                return Err(changed());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};

    const CONTAINER: IsolationKind = IsolationKind::Container(crate::Runtime::Podman);
    const VM: IsolationKind = IsolationKind::Kvm;

    fn app() -> Manifest {
        Manifest::parse(
            r#"
name = "notes"
title = "Notes"
about = "A private notebook."
memory = "256M"
disk = "32M"

[services.db]
image = "docker.io/library/postgres:17"
data = ["/var/lib/db", "/var/lib/empty", "/var%lib"]

[services.app]
image = "docker.io/library/nginx:1"
data = ["/var/lib/db"]
"#,
        )
        .unwrap()
    }

    fn pack(from: &Path, to: &Path) {
        let mut tar = Builder::new(File::create(to).unwrap());
        tar.follow_symlinks(false);
        tar.append_dir_all(".", from).unwrap();
        tar.finish().unwrap();
        volumes::check(to).unwrap();
    }

    fn inputs(root: &Path) -> PathBuf {
        let volumes = root.join("data");
        for dir in [
            "db/var/lib/db",
            "db/var/lib/empty",
            "db/var%lib",
            "app/var/lib/db",
        ] {
            fs::create_dir_all(volumes.join(dir)).unwrap();
        }
        volumes
    }

    #[test]
    fn kept_data_survives_a_real_ext4_round_trip_without_a_mount() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let data = inputs(dir);
        let db = data.join("db/var/lib/db");
        let page = db.join("page");
        let contents = vec![0x35; 1_048_579];
        fs::write(&page, &contents).unwrap();
        fs::set_permissions(&db, fs::Permissions::from_mode(0o750)).unwrap();
        fs::set_permissions(&page, fs::Permissions::from_mode(0o640)).unwrap();
        let owner = page.metadata().unwrap();
        fs::write(data.join("db/var%lib/version"), "one").unwrap();
        fs::write(data.join("app/var/lib/db/note"), "two").unwrap();
        symlink("page", db.join("current")).unwrap();
        let outside = dir.join("outside");
        fs::write(&outside, "local only").unwrap();
        symlink(&outside, db.join("link")).unwrap();

        let copy = dir.join("copy");
        pack(&data, &copy);
        assert!(!normalize(&copy, &app(), CONTAINER).unwrap());
        assert!(normalize(&copy, &app(), VM).unwrap());
        assert!(!normalize(&copy, &app(), VM).unwrap());
        {
            let disk = Ext4::load_from_path(&copy).unwrap();
            let kept = "/data/db/var%lib%db";
            assert_eq!(disk.metadata(kept).unwrap().mode(), 0o750);
            let metadata = disk.metadata("/data/db/var%lib%db/page").unwrap();
            assert_eq!(
                (metadata.uid(), metadata.gid(), metadata.mode()),
                (owner.uid(), owner.gid(), 0o640)
            );
            assert_eq!(disk.read("/data/db/var%lib%db/page").unwrap(), contents);
            assert_eq!(disk.read("/data/db/var\u{1}lib/version").unwrap(), b"one");
            assert_eq!(disk.read("/data/app/var%lib%db/note").unwrap(), b"two");
            assert!(disk.metadata("/data/db/var%lib%empty").unwrap().is_dir());
            assert_eq!(
                PathBuf::from(disk.read_link("/data/db/var%lib%db/link").unwrap()),
                outside
            );
        }
        // A later manifest cannot drop an old folder during conversion.
        let mut changed = app();
        changed.services.get_mut("db").unwrap().data.pop();
        assert!(normalize(&copy, &changed, CONTAINER).is_err());
        disks::check(&copy).unwrap();

        assert!(normalize(&copy, &app(), CONTAINER).unwrap());
        assert_eq!(copy.metadata().unwrap().mode() & 0o777, 0o600);
        let dest = dir.join("restored");
        fs::create_dir(&dest).unwrap();
        volumes::unpack_bounded(&copy, &dest, 32 << 20).unwrap();
        let restored = dest.join("db/var/lib/db");
        assert_eq!(fs::read(restored.join("page")).unwrap(), contents);
        let mode = restored.join("page").metadata().unwrap();
        assert_eq!(
            (mode.uid(), mode.gid(), mode.mode() & 0o777),
            (owner.uid(), owner.gid(), 0o640)
        );
        assert_eq!(
            fs::read_link(restored.join("current")).unwrap(),
            Path::new("page")
        );
        assert_eq!(fs::read_link(restored.join("link")).unwrap(), outside);
        assert_eq!(fs::read(dest.join("db/var%lib/version")).unwrap(), b"one");
        assert_eq!(fs::read(dest.join("app/var/lib/db/note")).unwrap(), b"two");
        assert!(dest.join("db/var/lib/empty").is_dir());
        assert_eq!(fs::read(&outside).unwrap(), b"local only");
    }

    #[test]
    fn stateless_apps_can_move_between_hosts() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app();
        for service in app.services.values_mut() {
            service.data.clear();
        }
        let empty = temp.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let copy = temp.path().join("copy");
        pack(&empty, &copy);
        assert!(normalize(&copy, &app, VM).unwrap());
        assert!(normalize(&copy, &app, CONTAINER).unwrap());
        volumes::check(&copy).unwrap();
    }

    #[test]
    fn converted_files_are_verified_even_when_the_size_is_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let data = inputs(dir);
        let page = data.join("db/var/lib/db/content");
        fs::write(&page, b"one").unwrap();
        let copy = dir.join("copy");
        pack(&data, &copy);
        assert!(normalize(&copy, &app(), VM).unwrap());
        fs::write(&page, b"two").unwrap();
        let different = dir.join("archive");
        pack(&data, &different);
        assert!(verify_import(&different, &copy, &Layout::new(&app()).unwrap()).is_err());
    }

    #[test]
    fn a_sparse_volume_cannot_expand_beyond_the_requested_disk_size() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let data = inputs(dir);
        File::create(data.join("db/var/lib/db/content"))
            .unwrap()
            .set_len(17 << 20)
            .unwrap();
        let copy = dir.join("copy");
        pack(&data, &copy);
        let mut small = app();
        small.disk.mib = 16;
        assert!(normalize(&copy, &small, VM).is_err());
        volumes::check(&copy).unwrap();
        assert!(normalize(&copy, &app(), VM).unwrap());
        assert!(normalize(&copy, &small, CONTAINER).is_err());
        disks::check(&copy).unwrap();
    }

    #[test]
    fn missing_extra_or_linked_mounts_leave_the_source_archive_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let copy = dir.join("copy");
        let data = inputs(dir);
        let refuse = || {
            pack(&data, &copy);
            let original = fs::read(&copy).unwrap();
            assert!(normalize(&copy, &app(), VM).is_err());
            assert_eq!(fs::read(&copy).unwrap(), original);
            assert!(fs::read_dir(dir).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".convert-")
            }));
        };
        let extra = data.join("db/var/lib/orphan");
        fs::write(&extra, "preserve me").unwrap();
        refuse();
        fs::remove_file(extra).unwrap();
        let mount = data.join("db/var/lib/db");
        fs::remove_dir(&mount).unwrap();
        refuse();
        symlink("../empty", &mount).unwrap();
        refuse();
        let mut invalid = app();
        invalid.services.get_mut("db").unwrap().data[0] = "/var/../db".into();
        assert!(normalize(&copy, &invalid, VM).is_err());
    }

    fn image(tree: &Path, copy: &Path) {
        File::create(copy).unwrap().set_len(32 << 20).unwrap();
        assert!(
            Command::new("mkfs.ext4")
                .args(["-q", "-F", "-d"])
                .arg(tree)
                .arg(copy)
                .status()
                .unwrap()
                .success()
        );
    }

    fn guest_tree(dir: &Path) -> PathBuf {
        let tree = dir.join("tree");
        for name in ["var%lib%db", "var%lib%empty", "var\u{1}lib"] {
            fs::create_dir_all(tree.join("data/db").join(name)).unwrap();
        }
        fs::create_dir_all(tree.join("data/app/var%lib%db")).unwrap();
        fs::create_dir_all(tree.join("scratch/db/upper")).unwrap();
        fs::write(tree.join("scratch/db/upper/temporary"), "temporary").unwrap();
        tree
    }

    #[test]
    fn a_vm_mount_cannot_be_a_symlink_even_if_the_target_is_on_the_disk() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let tree = guest_tree(dir);
        fs::rename(tree.join("data/db"), tree.join("scratch/kept")).unwrap();
        symlink("../scratch/kept", tree.join("data/db")).unwrap();
        let copy = dir.join("image");
        image(&tree, &copy);
        assert!(normalize(&copy, &app(), CONTAINER).is_err());
        disks::check(&copy).unwrap();
    }

    #[test]
    fn only_disposable_guest_scratch_can_be_left_behind() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let tree = guest_tree(dir);
        let copy = dir.join("copy");
        for extra in ["lost+found", "unrecognized", "data/db/old"] {
            let path = tree.join(extra);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("important"), "preserve me").unwrap();
            image(&tree, &copy);
            assert!(normalize(&copy, &app(), CONTAINER).is_err(), "{extra}");
            disks::check(&copy).unwrap();
            fs::remove_dir_all(path).unwrap();
        }
        symlink("./target", tree.join("data/db/var%lib%db/current")).unwrap();
        image(&tree, &copy);
        assert!(normalize(&copy, &app(), CONTAINER).unwrap());
        let extracted = dir.join("restored");
        fs::create_dir(&extracted).unwrap();
        volumes::unpack_bounded(&copy, &extracted, 32 << 20).unwrap();
        assert!(!extracted.join("scratch").exists());
        assert_eq!(
            fs::read_link(extracted.join("db/var/lib/db/current"))
                .unwrap()
                .as_os_str(),
            "./target"
        );
    }

    #[test]
    fn dirty_or_encrypted_metadata_is_never_exported() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let tree = guest_tree(dir);
        let copy = dir.join("copy");
        image(&tree, &copy);
        let file = File::options().read(true).write(true).open(&copy).unwrap();
        let mut flags = [0; 4];
        file.read_exact_at(&mut flags, 1024 + 0x60).unwrap();
        for (flag, reason) in [
            (IncompatibleFeatures::RECOVERY, "recovery"),
            (IncompatibleFeatures::SEPARATE_JOURNAL_DEVICE, "journal"),
            (IncompatibleFeatures::ENCRYPTED_INODES, "encryption"),
        ] {
            let value = u32::from_le_bytes(flags) | flag.bits();
            file.write_all_at(&value.to_le_bytes(), 1024 + 0x60)
                .unwrap();
            let error = normalize(&copy, &app(), CONTAINER).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        file.write_all_at(&flags, 1024 + 0x60).unwrap();
        file.write_all_at(&2u16.to_le_bytes(), 1024 + 0x3a).unwrap();
        assert!(
            normalize(&copy, &app(), CONTAINER)
                .unwrap_err()
                .contains("recovery")
        );
    }

    #[test]
    fn malformed_copies_and_traversal_entries_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let copy = temp.path().join("copy");
        fs::write(&copy, [0; 4096]).unwrap();
        for target in [VM, CONTAINER] {
            assert!(normalize(&copy, &app(), target).is_err());
        }
        let mut archive = Builder::new(File::create(&copy).unwrap());
        archive
            .append_data(&mut header(None), ".", io::empty())
            .unwrap();
        let mut bad = header(None);
        let name = b"../unexpected";
        bad.as_mut_bytes()[..name.len()].copy_from_slice(name);
        bad.set_cksum();
        archive.append(&bad, io::empty()).unwrap();
        archive.finish().unwrap();
        assert!(normalize(&copy, &app(), VM).is_err());
        assert!(!temp.path().join("unexpected").exists());
    }
}

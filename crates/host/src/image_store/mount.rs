//! Compare the mounted filesystem with the kernel's live loop mapping.
//! In the sandbox the engine can read mountinfo and sysfs, never the device.
use super::{DISK, LIMIT, STAGE, Store, TARGET, directory, disk, text};
use crate::{disks::failed, run::run};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use trine_core::host::Result;

const WRONG: &str =
    "Unexpected image store mount or loop device. Check the private ext4 disk and its mount.";
pub(super) struct Live {
    id: String,
    pub source: String,
    device: u64,
    nested: bool,
    binds: Vec<String>,
}

// Only the private runtime's merged container filesystems and shared
// memory may use another device. A separate image or layer cache would
// silently escape the limit.
fn runtime_mount(child: &str, kind: &str) -> bool {
    let parts: Vec<_> = child.split('/').collect();
    match parts.as_slice() {
        ["docker", "overlay2", _, "merged", tail @ ..]
        | ["podman", "overlay", _, "merged", tail @ ..] => !tail.is_empty() || kind == "overlay",
        ["docker", "containers", _, "mounts", "shm"]
        | ["podman", "overlay-containers", _, "userdata", "shm"] => kind == "tmpfs",
        _ => false,
    }
}

fn parse(info: &str, state: &str, inspecting: bool) -> Result<Option<Live>> {
    let prefix = format!(
        "{}/",
        state
            .replace('\\', "\\134")
            .replace(' ', "\\040")
            .replace('\t', "\\011")
    );
    let mut mounted: Option<Live> = None;
    let mut nested = false;
    let mut binds = Vec::new();
    let mut subtree_binds = Vec::new();
    for line in info.lines() {
        let mut fields = line.split_ascii_whitespace();
        let id = fields.nth(2).ok_or(WRONG)?;
        let root = fields.next().ok_or(WRONG)?;
        let Some(name) = fields.next().ok_or(WRONG)?.strip_prefix(&prefix) else {
            continue;
        };
        if matches!(name, DISK | LIMIT | STAGE) {
            return Err(format!("Unexpected bind mount on {name}."));
        }
        if let Some(child) = name.strip_prefix(TARGET).and_then(|s| s.strip_prefix('/')) {
            // Runtimes self-bind their own graph roots and mount overlay
            // layers below them. Never allow a separate disk as the root.
            match child {
                "docker" | "podman" if root.strip_prefix('/') == Some(child) => {
                    if binds.iter().any(|(_, saved)| *saved == child) {
                        return Err(WRONG.into());
                    }
                    binds.push((id, child));
                }
                _ if child.starts_with("docker/") || child.starts_with("podman/") => {
                    fields.find(|&s| s == "-").ok_or(WRONG)?;
                    let kind = fields.next().ok_or(WRONG)?;
                    if root.strip_prefix('/') == Some(child) && kind == "ext4" {
                        subtree_binds.push(id);
                    } else if !runtime_mount(child, kind) {
                        return Err(WRONG.into());
                    }
                    nested = true;
                }
                _ => return Err("Unexpected mount below the image store.".into()),
            }
            continue;
        }
        if name != TARGET {
            continue;
        }
        let opts = fields.next().ok_or(WRONG)?;
        let minor = id
            .strip_prefix("7:")
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or("The image store mount is not a Linux loop device.")?;
        let source = format!("/dev/loop{minor}");
        if root != "/" {
            return Err("The image store must use the root of its ext4 filesystem.".into());
        }
        if !["rw", "nosuid", "nodev"]
            .iter()
            .all(|flag| opts.split(',').any(|s| s == *flag))
            || opts
                .split(',')
                .any(|s| matches!(s, "suid" | "dev" | "ro" | "noexec"))
        {
            return Err(format!(
                "Image store {id} needs rw,nosuid,nodev,exec. Found {opts}."
            ));
        }
        if fields.find(|&s| s == "-").is_none() || fields.next() != Some("ext4") {
            return Err("The image store mount must use ext4.".into());
        }
        if fields.next() != Some(&source) {
            return Err(format!(
                "Expected {source} as the mount source for image store {id}."
            ));
        }
        if !fields
            .next()
            .is_some_and(|s| s.split(',').any(|o| o == "rw"))
        {
            return Err("The image store superblock is read only.".into());
        }
        if let Some(first) = &mounted {
            // A systemd sandbox may repeat a mount when recursively binding
            // its StateDirectory. Never act on a stacked mount from the host.
            if !inspecting || first.id != id {
                return Err(format!(
                    "Conflicting image store mounts ({} and {id}).",
                    first.id
                ));
            }
            continue;
        }
        mounted = Some(Live {
            id: id.into(),
            source,
            device: libc::makedev(7, minor),
            nested: false,
            binds: Vec::new(),
        });
    }
    if nested || !binds.is_empty() {
        let live = mounted.as_mut().ok_or(WRONG)?;
        for (id, child) in binds {
            if id != live.id {
                return Err(WRONG.into());
            }
            live.binds.push(child.to_owned());
        }
        if subtree_binds.iter().any(|&d| d != live.id) {
            return Err(WRONG.into());
        }
        live.nested = nested;
    }
    Ok(mounted)
}

pub(super) fn lookup(state: &Path) -> Result<Option<Live>> {
    mounts(state, false)
}
pub(super) fn mounts(state: &Path, inspecting: bool) -> Result<Option<Live>> {
    let info = fs::read("/proc/self/mountinfo").map_err(|e| format!("Linux mounts: {e}"))?;
    parse(
        &String::from_utf8_lossy(&info),
        text(state)?.trim_end_matches('/'),
        inspecting,
    )
}

fn associated(image: &Path) -> Result<String> {
    let raw = run(
        "losetup",
        &[
            "--associated",
            text(image)?,
            "--list",
            "--raw",
            "--noheadings",
            "--output",
            "MAJ:MIN",
        ],
    )?;
    Ok(raw.trim().into())
}
pub(super) fn unused(image: &Path) -> Result {
    if associated(image)?.is_empty() {
        Ok(())
    } else {
        Err("The image store is already attached to a loop device.".into())
    }
}

impl Live {
    pub fn check_loop(&self, image: &Path) -> Result {
        // losetup compares both the inode and backing device and also
        // catches multiple attachments of one file before a privileged act.
        let dev =
            fs::symlink_metadata(&self.source).map_err(|e| format!("{}: {e}", self.source))?;
        if !dev.file_type().is_block_device()
            || dev.rdev() != self.device
            || associated(image)? != self.id
        {
            return Err(WRONG.into());
        }
        Ok(())
    }
    pub fn inspect(&self, state: &Path) -> Result<u64> {
        let target = state.join(TARGET);
        let meta = directory(&target, false)?;
        if meta.dev() != self.device {
            return Err(format!(
                "The visible image directory is not mounted on {}.",
                self.id
            ));
        }
        if meta.mode() & 0o7777 != 0o700 {
            return Err("The image filesystem root must have mode 0700.".into());
        }
        let sys = Path::new("/sys/dev/block").join(&self.id);
        self.geometry(&sys, &state.join(DISK))
    }
    fn geometry(&self, sys: &Path, image: &Path) -> Result<u64> {
        let attr = |k: &str| {
            let path = sys.join(k);
            fs::read_to_string(&path).map_err(failed(&path))
        };
        if attr("loop/backing_file")?.strip_suffix('\n') != Some(text(image)?) {
            return Err(format!(
                "The loop backing path for {} does not match the Trine image file.",
                self.id
            ));
        }
        for (name, expected) in [
            ("loop/offset", "0"),
            ("loop/sizelimit", "0"),
            ("loop/autoclear", "1"),
            ("ro", "0"),
        ] {
            if attr(name)?.trim() != expected {
                return Err(format!(
                    "Unexpected {name} on image store {}. Expected {expected}.",
                    self.id
                ));
            }
        }
        let sectors = attr("size")?.trim().parse::<u64>().map_err(|_| WRONG)?;
        disk::mib(sectors.checked_mul(512).ok_or(WRONG)?)
    }
    pub fn detach(&self, store: &Store<'_>) -> Result {
        if self.nested {
            return Err(
                "Stop the private container runtime before releasing the image store.".into(),
            );
        }
        self.check_loop(&store.image)?;
        // A stopped private daemon can leave an exact self-bind behind.
        // No recursive unmount: only those verified names on our own disk.
        for child in &self.binds {
            let path = store.target.join(child);
            if directory(&path, false)?.dev() != self.device {
                return Err(WRONG.into());
            }
            run("umount", &["-n", "-i", text(&path)?])?;
        }
        let last = lookup(store.state)?.ok_or(WRONG)?;
        if last.id != self.id || last.nested || !last.binds.is_empty() {
            return Err(WRONG.into());
        }
        run("umount", &["-n", "-i", text(&store.target)?])?;
        let until = Instant::now() + Duration::from_secs(3);
        while !associated(&store.image)?.is_empty() {
            if Instant::now() >= until {
                return Err("The image store is still in use.".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        if lookup(store.state)?.is_some() {
            return Err(WRONG.into());
        }
        Ok(())
    }
}

pub(super) fn attach(store: &Store<'_>) -> Result {
    run(
        "mount",
        &[
            "-n",
            "-i",
            "-t",
            "ext4",
            "-o",
            "loop,rw,nosuid,nodev,exec",
            text(&store.image)?,
            text(&store.target)?,
        ],
    )?;
    let live = lookup(store.state)?.ok_or(WRONG)?;
    live.check_loop(&store.image)?;
    let meta = directory(&store.target, false)?;
    if meta.dev() != live.device {
        return Err(WRONG.into());
    }
    fs::set_permissions(&store.target, fs::Permissions::from_mode(0o700))
        .map_err(failed(&store.target))
}

#[cfg(test)]
mod tests {
    use super::*;
    const GOOD: &str = r"35 1 7:9 / /srv/trine\040box/image-store rw,nosuid,nodev,relatime shared:6 - ext4 /dev/loop9 rw";
    const BASE: &str = "/srv/trine box";

    #[test]
    fn only_the_exact_read_write_loop_mount_is_eligible() {
        let live = parse(GOOD, BASE, false).unwrap().unwrap();
        assert_eq!(live.id, "7:9");
        assert!(
            parse(&GOOD.replace("box/", "box2/"), BASE, false)
                .unwrap()
                .is_none()
        );
        for bad in [
            GOOD.replace("7:9 / ", "7:9 /dir "),
            GOOD.replace("7:9", "8:9"),
            GOOD.replace("nodev", "dev"),
            GOOD.replace("nosuid", "suid"),
            GOOD.replace("relatime", "noexec"),
            GOOD.replace(" rw", " ro"),
            GOOD.replace("ext4", "xfs"),
            GOOD.replace("loop9", "loop7"),
            GOOD.replace("image-store ", "image-store.ext4 "),
            GOOD.replace("image-store ", "image-store/images "),
            format!("{GOOD}\n{GOOD}"),
        ] {
            assert!(parse(&bad, BASE, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn sandbox_inspection_tolerates_only_identical_verified_mounts() {
        let view = |second: &str| parse(&format!("{GOOD}\n{second}"), BASE, true);
        assert!(view(&GOOD.replacen("35 1", "56 35", 1)).unwrap().is_some());
        assert!(view(&GOOD.replace("7:9", "7:8").replace("loop9", "loop8")).is_err());
        assert!(view(&GOOD.replace("nodev", "dev")).is_err());
        assert!(view(&GOOD.replace("7:9 / ", "7:9 /old ")).is_err());
    }

    #[test]
    fn only_a_verified_runtime_self_bind_can_be_released() {
        let bind = r"36 35 7:9 /docker /srv/trine\040box/image-store/docker rw,nosuid,nodev - ext4 /dev/loop9 rw";
        let layer = r"37 36 0:11 / /srv/trine\040box/image-store/docker/overlay2/id/merged rw - overlay overlay rw";
        let info = format!("{GOOD}\n{bind}");
        let live = parse(&info, BASE, false).unwrap().unwrap();
        assert_eq!(live.binds, ["docker"]);
        assert!(!live.nested);
        assert!(
            parse(&format!("{info}\n{layer}"), BASE, false)
                .unwrap()
                .unwrap()
                .nested
        );
        for bad in [
            layer.replace("overlay2/id/merged", "image"),
            layer.replace(" - overlay ", " - ext4 "),
            bind.replace("7:9", "7:8"),
            bind.replace("/docker ", "/other "),
            format!("{bind}\n{bind}"),
        ] {
            assert!(parse(&format!("{GOOD}\n{bad}"), BASE, false).is_err());
        }
    }

    #[test]
    fn a_stale_partial_or_foreign_loop_is_never_valid() {
        let temp = tempfile::tempdir().unwrap();
        let sys = temp.path();
        fs::create_dir(sys.join("loop")).unwrap();
        for (path, value) in [
            ("loop/backing_file", "/srv/box/image-store.ext4"),
            ("loop/autoclear", "1"),
            ("loop/offset", "0"),
            ("loop/sizelimit", "0"),
            ("ro", "0"),
            ("size", "2097152"),
        ] {
            fs::write(sys.join(path), format!("{value}\n")).unwrap();
        }
        let image = Path::new("/srv/box/image-store.ext4");
        let live = parse(GOOD, BASE, false).unwrap().unwrap();
        assert_eq!(live.geometry(sys, image).unwrap(), 1024);
        for (name, bad) in [
            ("loop/backing_file", "/srv/box/image-store.ext4 (deleted)"),
            ("loop/offset", "512"),
            ("loop/sizelimit", "2097152"),
            ("loop/autoclear", "0"),
            ("ro", "1"),
            ("size", "2097151"),
            ("size", "18446744073709551615"),
        ] {
            let path = sys.join(name);
            let value = fs::read(&path).unwrap();
            fs::write(&path, format!("{bad}\n")).unwrap();
            assert!(live.geometry(sys, image).is_err());
            fs::write(path, value).unwrap();
        }
    }
}

//! The drives that someone plugged in, known by the id of their filesystem. That stays the same
//! wherever the drive is plugged in, and however many others there are.
//!
//! macOS opens a drive by itself. On Linux nobody may be signed in to do so, so Trine does it when it
//! needs the drive. It never formats one.
use crate::{room, run::probe};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};
use trine_core::host::{Drive, Result};

/// What an id looks like: `1A2B-3C4D`, or the longer kind of a Linux filesystem.
fn checked(id: &str) -> Result {
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    match (4..=40).contains(&id.len()) && id.bytes().all(good) && !id.starts_with('-') {
        true => Ok(()),
        false => Err("That isn't the id of a drive. `drives` lists them.".into()),
    }
}
fn with_room(mut drives: Vec<Drive>) -> Vec<Drive> {
    for drive in &mut drives {
        let usage = drive.at.as_deref().and_then(|at| room(at).ok());
        drive.free_mib = usage.map(|u| u.total_mib.saturating_sub(u.used_mib));
    }
    // The ones to choose from first, and among them the biggest.
    drives.sort_by_key(|d| {
        (
            d.problem.is_some(),
            d.same_disk,
            std::cmp::Reverse(d.size_mib),
        )
    });
    drives
}
fn find(drives: Vec<Drive>, id: &str) -> Result<Drive> {
    let drive = drives.into_iter().find(|drive| drive.id == id);
    let drive = drive.ok_or("That drive isn't plugged in.")?;
    match drive.problem {
        Some(problem) => Err(problem),
        None => Ok(drive),
    }
}

#[cfg(target_os = "linux")]
pub use linux::{close, list, open};
#[cfg(target_os = "macos")]
pub use mac::{list, open};

#[cfg(any(target_os = "linux", test))]
mod linux {
    use super::*;
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::MetadataExt;

    #[cfg(target_os = "linux")]
    const COLUMNS: &str =
        "UUID,LABEL,FSTYPE,SIZE,MOUNTPOINTS,MODEL,VENDOR,TYPE,RO,NAME,MAJ:MIN,PARTTYPE";
    /// What Linux can write to without anything more installed.
    const WRITES: [&str; 9] = [
        "ext2", "ext3", "ext4", "xfs", "btrfs", "f2fs", "exfat", "vfat", "ntfs",
    ];
    /// Parts of something else, which shows up by itself once it is put together.
    const PARTS: [&str; 6] = [
        "swap",
        "LVM2_member",
        "linux_raid_member",
        "squashfs",
        "iso9660",
        "erofs",
    ];
    /// Partitions that a computer starts from, and those that Windows keeps for itself.
    const NOT_FOR_FILES: [&str; 3] = [
        "c12a7328-f81f-11d2-ba4b-00a0c93ec93b",
        "e3c9e316-0b5c-4db8-817d-f92df00215ae",
        "de94bba4-06d1-4d40-a16a-bfd50179d6ac",
    ];

    #[cfg(target_os = "linux")]
    pub fn list(state: &Path) -> Result<Vec<Drive>> {
        let said = probe("lsblk", &["-J", "-b", "-o", COLUMNS])?;
        let dev = fs::metadata(state).map_or(0, |meta| meta.dev());
        let dev = format!("{}:{}", libc::major(dev), libc::minor(dev));
        Ok(with_room(read(&said, &dev)?))
    }
    /// `own` is the device that holds Trine's files.
    pub(super) fn read(said: &str, own: &str) -> Result<Vec<Drive>> {
        let all: Value = serde_json::from_str(said).map_err(|e| format!("`lsblk`: {e}"))?;
        let disks = || all["blockdevices"].as_array().into_iter().flatten();
        // A used drive would pass for a new one then. Only udev knows, which a container may lack.
        if !disks().any(has_format) {
            return Err("This computer doesn't say what is on its drives. Open the drive on it yourself, then use a folder there.".into());
        }
        let mut out = vec![];
        for disk in disks() {
            let same = runs_the_system(disk, own);
            gather(disk, disk, same, &mut out);
        }
        // With a mirror of two disks, lsblk tells about the same filesystem twice.
        let mut seen = vec![];
        out.retain(|drive: &Drive| {
            let new = drive.id.is_empty() || !seen.contains(&drive.id);
            seen.push(drive.id.clone());
            new
        });
        Ok(out)
    }
    fn text<'a>(device: &'a Value, key: &str) -> &'a str {
        device[key].as_str().unwrap_or_default().trim()
    }
    fn has_format(device: &Value) -> bool {
        !text(device, "fstype").is_empty() || parts(device).any(has_format)
    }
    fn parts(device: &Value) -> impl Iterator<Item = &Value> {
        device["children"].as_array().into_iter().flatten()
    }
    fn places(device: &Value) -> impl Iterator<Item = &str> {
        let all = device["mountpoints"].as_array().into_iter().flatten();
        all.filter_map(Value::as_str)
    }
    /// Where `open` put it doesn't count, although that is below /var.
    fn is_system(device: &Value) -> bool {
        let ours = format!("/drives/{}", text(device, "uuid"));
        let system = |place: &str| {
            let first = place.trim_start_matches('/').split('/').next();
            place == "/" || matches!(first, Some("boot" | "efi" | "usr" | "var" | "etc" | "snap"))
        };
        places(device).any(|at| system(at) && !at.ends_with(&ours))
    }
    fn runs_the_system(device: &Value, own: &str) -> bool {
        text(device, "maj:min") == own
            || is_system(device)
            || parts(device).any(|part| runs_the_system(part, own))
    }
    fn gather(device: &Value, disk: &Value, same_disk: bool, out: &mut Vec<Drive>) {
        for part in parts(device) {
            gather(part, disk, same_disk, out);
        }
        let format = text(device, "fstype");
        let size_mib = device["size"].as_u64().unwrap_or(0) >> 20;
        let kind = text(device, "type");
        let new = format.is_empty()
            && kind == "disk"
            && !text(device, "name").starts_with("zram")
            && places(device).next().is_none()
            && parts(device).next().is_none();
        if size_mib < 64
            || matches!(kind, "loop" | "rom")
            || format.is_empty() && !new
            || PARTS.contains(&format)
            || NOT_FOR_FILES.contains(&text(device, "parttype"))
            || is_system(device)
            || new && same_disk
        {
            return;
        }
        let maker = [text(disk, "vendor"), text(disk, "model")].join(" ");
        let names = [text(device, "label"), maker.trim(), text(device, "name")];
        let name = names.into_iter().find(|name| !name.is_empty());
        let erases = "That erases what is on it.";
        let problem = if new {
            Some(format!(
                "It is new, without a format yet. On another computer, format it as exFAT. {erases}"
            ))
        } else if format == "crypto_LUKS" {
            Some("It is encrypted, so Trine can't open it. Unlock it on this server first, or use another drive.".into())
        } else if !WRITES.contains(&format) {
            Some(format!(
                "It is formatted as {format}, which this server can't write to. On another computer, format it as exFAT. {erases}"
            ))
        } else if device["ro"].as_bool() == Some(true) {
            Some("It can only be read. Look for a small switch on it that locks it.".into())
        } else if checked(text(device, "uuid")).is_err() {
            Some("It has no id, so Trine couldn't tell it from others. On another computer, format it as exFAT. That erases what is on it.".into())
        } else {
            None
        };
        out.push(Drive {
            id: text(device, "uuid").into(),
            name: crate::drives::plain(name.unwrap_or("Drive")),
            size_mib,
            free_mib: None,
            format: format.into(),
            problem,
            at: places(device).next().map(PathBuf::from),
            same_disk,
            ..Drive::default()
        });
    }

    #[cfg(target_os = "linux")]
    pub fn open(state: &Path, id: &str) -> Result<PathBuf> {
        use crate::run::run;
        checked(id)?;
        let drive = find(list(state)?, id)?;
        // What an unplugged drive leaves behind still says that it is there.
        if let Some(at) = drive.at.filter(|at| fs::read_dir(at).is_ok()) {
            return Ok(at);
        }
        let drives = state.join("drives");
        crate::disks::private(&drives)?;
        let at = drives.join(id);
        if trine_core::paths::systemd() {
            // The engine may not do this itself. That unit may do nothing else.
            run(
                "systemctl",
                &["restart", &format!("trine-drive@{id}.service")],
            )
        } else {
            fs::create_dir_all(&at).map_err(crate::disks::failed(&at))?;
            let _ = run("umount", &["-l", &at.to_string_lossy()]);
            let (from, to) = (format!("UUID={id}"), at.to_string_lossy());
            // On one without permissions of its own, files are open to what is left of 777. Only
            // root gets this far, and apps to what they are given.
            let mount = "umask 0; exec mount -o nosuid,nodev,noexec \"$@\"";
            run("/bin/sh", &["-c", mount, "mount", &from, &to])
        }
        .map_err(|e| format!("The drive {} couldn't be opened. {e}", drive.name))?;
        let dev = |path: &Path| fs::metadata(path).map(|meta| meta.dev()).ok();
        if dev(&at).is_none() || dev(&at) == dev(state) {
            return Err(format!(
                "The drive {} was opened, but its files can't be seen from here.",
                drive.name
            ));
        }
        Ok(at)
    }

    /// Fails while something still uses it, so what was written is on it afterwards.
    #[cfg(target_os = "linux")]
    pub fn close(state: &Path, id: &str) -> Result {
        checked(id)?;
        let at = state.join("drives").join(id);
        let dev = |path: &Path| fs::metadata(path).map(|meta| meta.dev()).ok();
        if dev(&at).is_none() || dev(&at) == dev(state) {
            return Ok(());
        }
        crate::run::run("umount", &[&at.to_string_lossy()]).map(drop)
    }
}

/// A label is whatever someone typed on another computer.
pub(crate) fn plain(name: &str) -> String {
    let good = |c: &char| c.is_alphanumeric() || " -_.()+'".contains(*c);
    let name: String = name.chars().filter(good).take(40).collect();
    match name.trim() {
        "" => "Drive".into(),
        name => name.into(),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;

    /// What macOS can write to.
    const WRITES: [&str; 4] = ["apfs", "hfs", "exfat", "msdos"];

    fn about(at: &Path) -> Result<Value> {
        let script = "diskutil info -plist \"$1\" | plutil -convert json -o - -";
        let said = probe("/bin/sh", &["-c", script, "sh", &at.to_string_lossy()])?;
        serde_json::from_str(&said).map_err(|e| format!("`diskutil`: {e}"))
    }
    pub fn list(_state: &Path) -> Result<Vec<Drive>> {
        let text = |about: &Value, key: &str| about[key].as_str().unwrap_or_default().to_owned();
        let disk = |about: &Value| match text(about, "APFSContainerReference") {
            container if container.is_empty() => text(about, "ParentWholeDisk"),
            container => container,
        };
        let own = about(Path::new("/"))?;
        let mut out = vec![];
        let volumes = fs::read_dir("/Volumes").map_err(|e| format!("/Volumes: {e}"))?;
        for entry in volumes.flatten() {
            // The system's own is a link there.
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let Ok(said) = about(&entry.path()) else {
                continue;
            };
            let format = text(&said, "FilesystemType");
            let writes = said["WritableVolume"].as_bool() != Some(false);
            let problem = if !WRITES.contains(&format.as_str()) || !writes {
                Some("This Mac can't write to it. Look for a small switch on it that locks it, or format it as APFS in Disk Utility. That erases what is on it.".into())
            } else {
                None
            };
            out.push(Drive {
                id: text(&said, "VolumeUUID"),
                name: plain(&text(&said, "VolumeName")),
                size_mib: said["TotalSize"].as_u64().unwrap_or(0) >> 20,
                free_mib: None,
                format,
                problem,
                at: Some(entry.path()),
                same_disk: disk(&said) == disk(&own),
                ..Drive::default()
            });
        }
        out.retain(|drive| checked(&drive.id).is_ok());
        Ok(with_room(out))
    }
    pub fn open(state: &Path, id: &str) -> Result<PathBuf> {
        checked(id)?;
        let drive = find(list(state)?, id)?;
        drive
            .at
            .ok_or_else(|| "That drive isn't plugged in.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: &str = r#"{"blockdevices": [
      {"name":"zram0","type":"disk","size":4294967296,"fstype":null,"mountpoints":["[SWAP]"]},
      {"name":"loop0","type":"loop","size":4294967296,"fstype":"squashfs","uuid":"ab12-cd34","mountpoints":["/snap/x"]},
      {"name":"nvme0n1","type":"disk","size":500107862016,"model":"Samsung SSD","maj:min":"259:0","mountpoints":[null],"children":[
        {"name":"nvme0n1p1","type":"part","size":536870912,"fstype":"vfat","uuid":"AAAA-BBBB","mountpoints":["/boot/efi"],
         "parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b"},
        {"name":"nvme0n1p2","type":"part","size":400000000000,"fstype":"ext4","uuid":"1111-2222","maj:min":"259:2","mountpoints":["/"]},
        {"name":"nvme0n1p3","type":"part","size":90000000000,"fstype":"ext4","uuid":"3333-4444","label":"spare","mountpoints":["/mnt/spare"]}]},
      {"name":"sda","type":"disk","size":2000398934016,"vendor":"Seagate ","model":"Expansion","mountpoints":[null],"children":[
        {"name":"sda1","type":"part","size":209715200,"fstype":"vfat","uuid":"5555-6666","mountpoints":[null],
         "parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b"},
        {"name":"sda2","type":"part","size":2000188135936,"fstype":"exfat","uuid":"7777-8888","ro":false,"mountpoints":[null]}]},
      {"name":"sdb","type":"disk","size":64000000000,"fstype":"apfs","uuid":"9999-0000","label":"Ana's \u202estick","mountpoints":[null]},
      {"name":"vdb","type":"disk","size":64000000000,"fstype":null,"mountpoints":["/opt/tools"]},
      {"name":"sde","type":"disk","size":32000000000,"model":"Opened","mountpoints":[null],"children":[
        {"name":"sde1","type":"part","size":32000000000,"fstype":"exfat","uuid":"eeee-ffff","mountpoints":["/var/lib/trine/drives/eeee-ffff"]}]},
      {"name":"sdc","type":"disk","size":8000000000000,"fstype":null,"model":"Fresh","mountpoints":[null]},
      {"name":"sdd","type":"disk","size":1000000000000,"fstype":"crypto_LUKS","uuid":"cccc-dddd","mountpoints":[null]}]}"#;

    #[test]
    fn a_drive_is_listed_with_what_keeps_it_from_being_used() {
        let drives = linux::read(SAID, "259:2").unwrap();
        let brief: Vec<_> = drives
            .iter()
            .map(|d| {
                let can = d.problem.is_none();
                (d.id.as_str(), d.name.as_str(), d.same_disk, can)
            })
            .collect();
        assert_eq!(
            brief,
            [
                ("3333-4444", "spare", true, true),
                ("7777-8888", "Seagate Expansion", false, true),
                ("9999-0000", "Ana's stick", false, false),
                ("eeee-ffff", "Opened", false, true),
                ("", "Fresh", false, false),
                ("cccc-dddd", "sdd", false, false),
            ]
        );
        assert_eq!(drives[0].at.as_deref(), Some(Path::new("/mnt/spare")));
        assert!(drives[2].problem.as_ref().unwrap().contains("apfs"));
    }
    #[test]
    fn a_used_drive_never_passes_for_a_new_one() {
        let silent = SAID.replace("\"fstype\"", "\"unsaid\"");
        assert!(linux::read(&silent, "259:2").is_err());
    }
    #[test]
    fn only_a_drive_that_is_there_and_works_can_be_opened() {
        let open = |id| find(linux::read(SAID, "259:2").unwrap(), id);
        assert_eq!(open("7777-8888").unwrap().name, "Seagate Expansion");
        assert!(open("9999-0000").unwrap_err().contains("exFAT"));
        assert!(open("dead-beef").unwrap_err().contains("plugged in"));
        for wrong in ["", "-o-exec", "a/../b", "x y z 1"] {
            assert!(checked(wrong).is_err(), "{wrong}");
        }
    }
}

//! A file is usable only after this host has formatted and marked it. A
//! growth marker changes last, after the backing file, loop and filesystem.
use super::{MIB, STAGE, Store, checked, mount, open, text};
use crate::{
    disks::{failed, filesystem_size, repair},
    run::run,
    storage::budget,
};
use std::{
    fs::{self, File},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
use trine_core::host::Result;

pub(super) const NO_SHRINK: &str =
    "An image store cannot be shrunk. Use its current limit or a larger one.";
const MARK: &std::ffi::CStr = c"user.trine.image-store.v1";

pub(super) fn size(file: &File) -> Result<u64> {
    mib(file.metadata().map_err(|e| e.to_string())?.len())
}
pub(super) fn mib(bytes: u64) -> Result<u64> {
    if !bytes.is_multiple_of(MIB) {
        return Err("The image store size is incomplete.".into());
    }
    checked(bytes / MIB)
}
pub(super) fn formatted(path: &Path) -> Result<u64> {
    mib(filesystem_size(path).map_err(failed(path))?)
}

fn marker(file: &File, limit: u64) -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(
        &file
            .metadata()
            .map_err(|e| e.to_string())?
            .ino()
            .to_le_bytes(),
    );
    bytes[8..].copy_from_slice(&limit.to_le_bytes());
    Ok(bytes)
}

fn mark(file: &File, n: u64, flags: i32) -> Result {
    let bytes = marker(file, n)?;
    // SAFETY: this descriptor and the whole attribute are live for the call.
    if unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            MARK.as_ptr(),
            bytes.as_ptr().cast(),
            bytes.len(),
            flags,
        )
    } != 0
    {
        return Err(format!(
            "Image storage needs extended attributes. {}",
            io::Error::last_os_error()
        ));
    }
    file.sync_all().map_err(|e| e.to_string())
}

pub(super) fn marked(file: &File) -> Result<u64> {
    let mut bytes = [0; 16];
    // SAFETY: the destination is writable for the advertised length.
    let n = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            MARK.as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    let mib = u64::from_le_bytes(bytes[8..].try_into().unwrap());
    if n != 16 || marker(file, mib)? != bytes {
        return Err(
            "Unrecognized image store. Only a Trine-formatted disk is safe to mount.".into(),
        );
    }
    checked(mib)
}

pub(super) fn create(store: &Store<'_>, limit: u64) -> Result {
    let path = store.state.join(STAGE);
    if let Some(file) = open(&path, false)? {
        // A crash before publication leaves only a named scratch file. A
        // foreign or unmarked file must never be silently discarded.
        marked(&file)?;
        mount::unused(&path)?;
        fs::remove_file(&path).map_err(failed(&path))?;
    }
    budget(store.state)?.require(limit, "the bounded image store")?;
    let file = format_disk(&path, limit)?;
    file.sync_all()
        .and_then(|()| fs::rename(&path, &store.image))
        .map_err(failed(&path))?;
    store.sync()
}

fn format_disk(path: &Path, limit: u64) -> Result<File> {
    let file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(failed(path))?;
    mark(&file, limit, libc::XATTR_CREATE)?;
    file.set_len(limit * MIB).map_err(failed(path))?;
    run(
        "mkfs.ext4",
        &["-q", "-F", "-m", "0", "-b", "4096", text(path)?],
    )?;
    if formatted(path)? != limit || marked(&file)? != limit {
        return Err("Could not format the image store to its exact size.".into());
    }
    Ok(file)
}
fn progress(old: u64, backing: u64, device: u64, fs: u64, wanted: u64) -> Result {
    if wanted < backing || wanted < old {
        return Err(NO_SHRINK.into());
    }
    // A restart can see the old or the requested size at each layer, in
    // publication order. Never accept unrelated intermediate geometries.
    if !(old <= fs && fs <= device && device <= backing && backing <= wanted)
        || [backing, device, fs]
            .iter()
            .any(|n| *n != old && *n != wanted)
    {
        return Err("Inconsistent image store geometry. Finish the interrupted growth or check the original disk.".into());
    }
    Ok(())
}

/// `device` is the size of the loop device that it is mounted from.
pub(super) fn whole(image: &Path, device: u64) -> Result {
    let file = open(image, false)?.ok_or("Missing image store backing file.")?;
    let length = size(&file)?;
    progress(marked(&file)?, length, device, formatted(image)?, length)
}

pub(super) fn grow(
    store: &Store<'_>,
    file: &File,
    live: Option<&mount::Live>,
    wanted: u64,
) -> Result {
    let image = &store.image;
    let old = marked(file)?;
    let length = size(file)?;
    let fs = formatted(image)?;
    let device = match live {
        Some(live) => live.inspect(store.state)?,
        None => {
            mount::unused(image)?;
            length
        }
    };
    progress(old, length, device, fs, wanted)?;
    if old == wanted {
        return Ok(());
    }
    if length < wanted {
        budget(store.state)?.require(wanted - length, "image store growth")?;
        file.set_len(wanted * MIB)
            .and_then(|()| file.sync_all())
            .map_err(failed(image))?;
    }
    if let Some(live) = live {
        if device < wanted {
            run("losetup", &["--set-capacity", &live.source])?;
            if live.inspect(store.state)? != wanted {
                return Err("The image loop did not grow.".into());
            }
        }
        if fs < wanted {
            run("resize2fs", &[&live.source])?;
            let target = File::open(&store.target).map_err(failed(&store.target))?;
            // SAFETY: target is a live fd on the verified filesystem.
            if unsafe { libc::syncfs(target.as_raw_fd()) } != 0 {
                return Err(failed(&store.target)(io::Error::last_os_error()));
            }
        }
    } else if fs < wanted {
        repair(image)?;
        run("resize2fs", &[text(image)?])?;
    }
    if formatted(image)? != wanted {
        return Err("The image filesystem did not grow to its requested size.".into());
    }
    mark(file, wanted, libc::XATTR_REPLACE)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn growth_can_only_resume_in_publication_order() {
        for (a, b, c) in [(1, 1, 1), (2, 1, 1), (2, 2, 1), (2, 2, 2)] {
            progress(1, a, b, c, 2).unwrap();
        }
        for (a, b, c) in [(1, 2, 1), (2, 1, 2), (3, 3, 3), (2, 1, 0)] {
            assert!(progress(1, a, b, c, 2).is_err());
        }
        assert!(progress(1, 2, 2, 1, 3).is_err());
    }

    #[test]
    fn the_format_mark_survives_growth_but_cannot_follow_a_copied_attribute() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("image-store.ext4.new");
        let store = Store {
            state: dir.path(),
            dir: File::open(dir.path()).unwrap(),
            target: dir.path().join("image-store"),
            image: dir.path().join("image-store.ext4"),
        };
        store.dir.try_lock().unwrap();
        let file = format_disk(&old, 1024).unwrap();
        fs::rename(&old, &store.image).unwrap();
        let foreign = File::create_new(&old).unwrap();
        let copied = marker(&file, 1024).unwrap();
        // SAFETY: the temporary file and copied bytes outlive fsetxattr.
        assert_eq!(
            unsafe {
                libc::fsetxattr(
                    foreign.as_raw_fd(),
                    MARK.as_ptr(),
                    copied.as_ptr().cast(),
                    copied.len(),
                    libc::XATTR_CREATE,
                )
            },
            0
        );
        assert!(marked(&foreign).is_err());
        // Simulate an interruption after extending the sparse file.
        file.set_len(1152 * MIB).unwrap();
        assert_eq!(marked(&file).unwrap(), 1024);
        assert_eq!(formatted(&store.image).unwrap(), 1024);
        grow(&store, &file, None, 1152).unwrap();
        assert_eq!(marked(&file).unwrap(), 1152);
        assert_eq!(formatted(&store.image).unwrap(), 1152);
        assert!(grow(&store, &file, None, 1024).is_err());
        assert_eq!(size(&file).unwrap(), 1152);
    }
}

//! The folders that apps share. One on this server is a disk of its own, so that it can't fill the
//! others. One on a drive is a folder at the drive's top, with whatever is in there already.
//!
//! Each app runs as another user, so what is in a shared folder is open to all of them. What one of
//! them may do there depends on how it gets the folder.
use crate::{
    disks::{failed, private},
    drives, named, storage,
};
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString},
    fs,
    io::{self, ErrorKind},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    thread,
};
use trine_core::{
    home::Place,
    host::{Result, Room},
    manifest::{Manifest, Size},
    vm::Shared,
};

#[cfg(target_os = "linux")]
use crate::quota::shared as disk;
#[cfg(not(target_os = "linux"))]
use counted as disk;

/// Apps see this folder on the disk, and nothing else of it.
const FILES: &str = "files";
/// Beside it: what comes from the backup, until all of it is here.
const COMING: &str = "coming";

fn base(state: &Path, name: &str) -> PathBuf {
    state.join("folders").join(name)
}
/// Those of this app that are on this server, with the room that it asks for.
fn here(app: &Manifest) -> impl Iterator<Item = (&String, Size)> {
    let all = app.folders.iter();
    all.filter_map(|(name, folder)| Some((name, folder.size?)))
}

/// What starting this app would add to what is promised already.
pub(crate) fn growth_mib(state: &Path, app: &Manifest) -> Result<u64> {
    here(app).try_fold(
        0,
        |sum, (name, size)| Ok(sum + more_mib(state, name, size)?),
    )
}
fn more_mib(state: &Path, name: &str, size: Size) -> Result<u64> {
    named(name)?;
    let has = disk::size(&base(state, name))?.unwrap_or(0);
    Ok(u64::from(size.mib).saturating_sub(has))
}
/// Whether the folders that it has on drives are there, or can be made.
pub(crate) fn check(state: &Path, app: &Manifest) -> Result {
    for (name, folder) in &app.folders {
        if let Place::Drive { id, folder: on } = folder.place(name) {
            on_a_drive(state, &id, &on, folder.write, false)?;
        }
    }
    Ok(())
}
/// Makes those on this server, or gives them more room. The caller has looked whether there is any.
pub(crate) fn make(state: &Path, app: &Manifest) -> Result {
    here(app).try_for_each(|(name, size)| {
        named(name)?;
        disk::make(&base(state, name), size)
    })
}
/// Opens what [`make`] made, and the drives, and says where the files are.
pub(crate) fn open(state: &Path, app: &Manifest) -> Result<BTreeMap<String, Shared>> {
    let mut out = BTreeMap::new();
    for (name, folder) in &app.folders {
        let from = match folder.place(name) {
            Place::Here(name) => {
                named(&name)?;
                let _permit = storage::writer();
                open_here(state, &name)
                    .map_err(|e| format!("The shared folder `{name}` can't be opened. {e}"))?
            }
            Place::Drive { id, folder: on } => on_a_drive(state, &id, &on, folder.write, true)?,
        };
        let text = from
            .to_str()
            .ok_or("That folder's path isn't plain text.")?;
        for_all(&from, folder.write)
            .map_err(|e| format!("Apps can't be let into the folder `{name}`. {e}"))?;
        let shared = Shared {
            from: text.into(),
            path: text.into(),
            write: folder.write,
        };
        out.insert(name.clone(), shared);
    }
    Ok(out)
}
fn open_here(state: &Path, name: &str) -> Result<PathBuf> {
    let base = base(state, name);
    // The engine may not do this itself. That unit may do nothing else.
    if cfg!(target_os = "linux") && trine_core::paths::systemd() {
        let unit = format!("trine-folder@{name}.service");
        crate::run::run("systemctl", &["reload-or-restart", &unit])?;
    } else {
        disk::open(&base)?;
    }
    let data = base.join("data");
    if cfg!(target_os = "linux") && device(&data)? == device(&base)? {
        return Err("Its disk was opened, but can't be seen from here.".into());
    }
    let files = data.join(FILES);
    private(&files)?;
    Ok(files)
}
/// Opens the one of that name for a backup, and says where its files are and about how many MiB.
pub(crate) fn for_backup(state: &Path, name: &str) -> Result<(PathBuf, u64)> {
    named(name)?;
    let size = disk::size(&base(state, name))?;
    let size = size.ok_or_else(|| format!("There is no shared folder `{name}`."))?;
    let _permit = storage::writer();
    let files = open_here(state, name)?;
    let used = crate::room(&files).map_or(size, |usage| usage.used_mib);
    Ok((files, used.min(size)))
}
/// Brings back what is missing in it, and makes it if there is none. `get` puts the files of a backup into an empty folder that no app can see.
pub(crate) fn bring_back(
    state: &Path,
    name: &str,
    size: Size,
    get: impl FnOnce(&Path) -> Result,
) -> Result<bool> {
    let files = {
        let _permit = storage::writer();
        let more = more_mib(state, name, size)?;
        storage::budget(state)?.require(more, &format!("the shared folder `{name}`"))?;
        disk::make(&base(state, name), size)?;
        open_here(state, name)?
    };
    fill(&files, get)
}
/// The same for any folder. What `get` fetches is beside it, on the same disk, for a moment.
pub fn fill(files: &Path, get: impl FnOnce(&Path) -> Result) -> Result<bool> {
    let coming = files.with_file_name(COMING);
    let clear = || match fs::remove_dir_all(&coming) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(failed(&coming)(e)),
        _ => Ok(()),
    };
    clear()?;
    private(&coming)?;
    let done = get(&coming).and_then(|()| {
        let (from, to) = (top(&coming), top(files));
        let moved = from.and_then(|(from, device)| {
            inside(&from, device, true, DEPTH)?;
            add(&from, &to?.0, DEPTH)
        });
        moved.map_err(failed(files))
    });
    clear()?;
    done
}
/// Moves what isn't there yet, in one step each, so that nothing is ever there in part. An app may
/// move things around at the same time, so nothing goes by a path.
fn add(from: &OwnedFd, to: &OwnedFd, depth: u32) -> io::Result<bool> {
    let mut any = false;
    for name in entries(from)? {
        match move_new(from, to, &name) {
            Ok(()) => any = true,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                // A folder is there twice. Anything else that is there stays as it is.
                if let (Ok(from), Ok(to)) = (folder_in(from, &name), folder_in(to, &name))
                    && depth > 0
                {
                    any |= add(&from, &to, depth - 1)?;
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(any)
}
/// Never in place of something.
fn move_new(from: &OwnedFd, to: &OwnedFd, name: &CStr) -> io::Result<()> {
    let (from, to, name) = (from.as_raw_fd(), to.as_raw_fd(), name.as_ptr());
    // SAFETY: the name ends with a zero, and both folders are open.
    #[cfg(target_os = "linux")]
    let moved = unsafe { libc::renameat2(from, name, to, name, libc::RENAME_NOREPLACE) };
    #[cfg(not(target_os = "linux"))]
    let moved = unsafe { libc::renameatx_np(from, name, to, name, libc::RENAME_EXCL) };
    match moved {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}
fn device(path: &Path) -> Result<u64> {
    Ok(fs::metadata(path).map_err(failed(path))?.dev())
}
/// Only ever one at the top, because nothing in an app's reach can turn that into a link.
fn on_a_drive(state: &Path, id: &str, name: &str, write: bool, make: bool) -> Result<PathBuf> {
    let top = drives::open(state, id)?;
    let folder = top.join(name);
    match fs::symlink_metadata(&folder) {
        Ok(meta) if meta.is_dir() => return Ok(folder),
        Ok(_) => return Err(format!("\"{name}\" on that drive isn't a folder.")),
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(failed(&folder)(e)),
        Err(_) if write && make => {
            fs::create_dir(&folder).map_err(failed(&folder))?;
            return Ok(folder);
        }
        Err(_) if write => return Ok(folder),
        Err(_) => {}
    }
    let all = fs::read_dir(&top).map_err(failed(&top))?.flatten();
    let all = all.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    let names = all.map(|entry| drives::plain(&entry.file_name().to_string_lossy()));
    let mut names: Vec<_> = names
        .filter(|name| !name.starts_with('.'))
        .take(20)
        .collect();
    names.sort();
    Err(match names.is_empty() {
        true => format!("There is no folder \"{name}\" on that drive, nor any other."),
        false => format!(
            "There is no folder \"{name}\" on that drive. At its top it has: {}.",
            names.join(", ")
        ),
    })
}
/// Whether the drive with this folder was unplugged. What is left of it still looks like a folder.
pub(crate) fn is_gone(folder: &Path) -> bool {
    let Ok(meta) = fs::metadata(folder) else {
        return true;
    };
    #[cfg(target_os = "linux")]
    {
        // Some filesystems have a made-up number, which begins with 0.
        let (major, minor) = (libc::major(meta.dev()), libc::minor(meta.dev()));
        let device = format!("/sys/dev/block/{major}:{minor}");
        major != 0 && !Path::new(&device).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = meta;
        false
    }
}

/// Those on this server.
pub(crate) fn list(state: &Path) -> Result<BTreeMap<String, Room>> {
    let mut out = BTreeMap::new();
    for name in names(state)? {
        let base = base(state, &name);
        let Some(size_mib) = disk::size(&base)? else {
            continue;
        };
        let data = base.join("data");
        let open = cfg!(target_os = "linux") && device(&data).ok() != device(&base).ok();
        let used = open.then(|| crate::room(&data).ok()).flatten();
        let used_mib = used.map(|usage| usage.used_mib);
        out.insert(name, Room { size_mib, used_mib });
    }
    Ok(out)
}
fn names(state: &Path) -> Result<Vec<String>> {
    let names = within(&state.join("folders"))?.into_iter();
    Ok(names.filter(|name| named(name).is_ok()).collect())
}
fn within(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        entries => entries.map_err(failed(dir))?,
    };
    let names = entries.flatten().map(|entry| entry.file_name());
    Ok(names.filter_map(|name| name.into_string().ok()).collect())
}
/// Closes every disk and drive that Trine opened below its own folder, once no app runs. What stays
/// mounted there outlives deleting that folder, and keeps its space.
#[cfg(target_os = "linux")]
pub fn close_all(state: &Path) -> Result {
    let apps = state.join("apps");
    for app in within(&apps)?.iter().filter(|app| named(app).is_ok()) {
        crate::quota::release(&apps.join(app))?;
    }
    for name in names(state)? {
        disk::close(&base(state, &name))?;
    }
    let drives = within(&state.join("drives"))?;
    drives.iter().try_for_each(|id| drives::close(state, id))
}
/// The caller knows that no app has it. Fine when there is none.
pub(crate) fn erase(state: &Path, name: &str) -> Result {
    named(name)?;
    let base = base(state, name);
    if !base.try_exists().map_err(failed(&base))? {
        return Ok(());
    }
    let _permit = storage::writer();
    if cfg!(target_os = "linux") && trine_core::paths::systemd() {
        let unit = format!("trine-folder@{name}.service");
        crate::run::run("systemctl", &["stop", &unit])?;
    } else {
        disk::close(&base)?;
    }
    disk::delete(&base)
}
/// `trine prepare-folder NAME`, which systemd runs for the engine.
#[cfg(target_os = "linux")]
pub fn prepare(state: &Path, name: &str, release: bool) -> Result {
    named(name)?;
    match release {
        true => disk::close(&base(state, name)),
        false => disk::open(&base(state, name)),
    }
}

/// Takes too long for a start when there is much in it. So the folder itself comes last, and while
/// that one is open the rest was too. Then this only looks for what was added since.
fn for_all(folder: &Path, write: bool) -> io::Result<()> {
    let want = if write { 0o777 } else { 0o555 };
    let is_open = || Ok::<_, io::Error>(fs::metadata(folder)?.mode() & want == want);
    if is_open()? {
        let folder = folder.to_owned();
        thread::spawn(move || {
            if let Err(e) = open_up(&folder, write) {
                eprintln!("{}: {e}", folder.display());
            }
        });
        return Ok(());
    }
    open_up(folder, write)?;
    match is_open()? {
        true => Ok(()),
        false => Err(io::Error::other(
            "This computer opened the drive for one user alone. Eject it there. Trine opens it by itself.",
        )),
    }
}
/// How far down it looks. Each level holds a file open.
const DEPTH: u32 = 100;

/// With the disk that it is on.
fn top(folder: &Path) -> io::Result<(OwnedFd, u64)> {
    let top = fs::File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(folder)?;
    let device = top.metadata()?.dev();
    Ok((OwnedFd::from(top), device))
}
fn folder_in(dir: &OwnedFd, name: &CStr) -> io::Result<OwnedFd> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: the name ends with a zero. What was just opened belongs to nothing else.
    unsafe {
        match libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) {
            -1 => Err(io::Error::last_os_error()),
            opened => Ok(OwnedFd::from_raw_fd(opened)),
        }
    }
}
fn open_up(folder: &Path, write: bool) -> io::Result<()> {
    let (dir, device) = top(folder)?;
    let before = fs::metadata(folder)?.mode();
    inside(&dir, device, write, DEPTH)?;
    let mode = opened(before, true, write);
    if mode != before & 0o7777 {
        // A drive that can't keep permissions refuses. It is open or closed as a whole.
        let _ = fs::File::from(dir).set_permissions(fs::Permissions::from_mode(mode));
    }
    Ok(())
}
/// What it has, and what all others need. Nothing in there ever runs as someone else.
fn opened(mode: u32, folder: bool, write: bool) -> u32 {
    let runs = folder || mode & 0o111 != 0;
    let want = 0o444 | if write { 0o222 } else { 0 } | if runs { 0o111 } else { 0 };
    mode & 0o777 | want
}
/// Names are looked up in an open folder and links are never followed, because apps may move things
/// around at the same time.
#[allow(clippy::unnecessary_cast)] // The numbers are shorter on some systems.
fn inside(dir: &OwnedFd, device: u64, write: bool, depth: u32) -> io::Result<()> {
    if write {
        inherit(dir);
    }
    for name in entries(dir)? {
        let mut meta: libc::stat = unsafe { std::mem::zeroed() };
        let at = (dir.as_raw_fd(), name.as_ptr());
        let found = unsafe { libc::fstatat(at.0, at.1, &mut meta, libc::AT_SYMLINK_NOFOLLOW) };
        let mode = meta.st_mode as u32;
        let kind = mode & libc::S_IFMT as u32;
        let folder = kind == libc::S_IFDIR as u32;
        if found != 0 || meta.st_dev as u64 != device || !folder && kind != libc::S_IFREG as u32 {
            continue;
        }
        let new = opened(mode, folder, write);
        if new != mode & 0o7777 {
            let no_link = libc::AT_SYMLINK_NOFOLLOW;
            unsafe { libc::fchmodat(at.0, at.1, new as libc::mode_t, no_link) };
        }
        if folder
            && depth > 0
            && let Ok(next) = folder_in(dir, &name)
        {
            let _ = inside(&next, device, write, depth - 1);
        }
    }
    Ok(())
}
fn entries(dir: &OwnedFd) -> io::Result<Vec<CString>> {
    let copy = dir.try_clone()?;
    // SAFETY: the stream takes the descriptor, and is closed once. An entry is copied before the
    // next one is read.
    unsafe {
        let stream = libc::fdopendir(copy.as_raw_fd());
        if stream.is_null() {
            return Err(io::Error::last_os_error());
        }
        std::mem::forget(copy);
        // Both share a place in the folder, which may have been read before.
        libc::rewinddir(stream);
        let mut out = vec![];
        loop {
            let entry = libc::readdir(stream);
            if entry.is_null() {
                break;
            }
            let name = CStr::from_ptr((*entry).d_name.as_ptr());
            if !matches!(name.to_bytes(), b"." | b"..") {
                out.push(name.to_owned());
            }
        }
        libc::closedir(stream);
        Ok(out)
    }
}
/// What is made in there later is open to all as well, whatever the program that makes it is used to.
/// A filesystem that can't do this has no permissions either.
fn inherit(dir: &OwnedFd) {
    #[cfg(target_os = "linux")]
    {
        // Version 2, then everything for the owner, the group and others.
        let mut all: Vec<u8> = vec![2, 0, 0, 0];
        for who in [0x01, 0x04, 0x20] {
            all.extend([who, 0, 7, 0, 0xff, 0xff, 0xff, 0xff]);
        }
        let name = c"system.posix_acl_default";
        // SAFETY: both are as long as they say.
        unsafe {
            libc::fsetxattr(
                dir.as_raw_fd(),
                name.as_ptr(),
                all.as_ptr().cast(),
                all.len(),
                0,
            )
        };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = dir;
}

/// Elsewhere it is a folder like any other. Whether there is room is looked at once, when it is
/// made or gets more. Nothing keeps to it later.
#[cfg(any(not(target_os = "linux"), test))]
#[cfg_attr(target_os = "linux", allow(dead_code))]
mod counted {
    use super::*;

    pub(crate) fn make(base: &Path, size: Size) -> Result {
        let data = base.join("data");
        private(&data)?;
        if self::size(base)?.is_none_or(|has| has < size.mib.into()) {
            let (file, part) = (base.join("size"), base.join("size.part"));
            fs::write(&part, size.mib.to_string())
                .and_then(|()| fs::rename(&part, &file))
                .map_err(failed(&file))?;
        }
        Ok(())
    }
    pub(crate) fn open(_base: &Path) -> Result {
        Ok(())
    }
    pub(crate) fn close(_base: &Path) -> Result {
        Ok(())
    }
    pub(crate) fn size(base: &Path) -> Result<Option<u64>> {
        let file = base.join("size");
        match fs::read_to_string(&file) {
            Ok(said) => Ok(said.trim().parse().ok()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(&file)(e)),
        }
    }
    pub(crate) fn delete(base: &Path) -> Result {
        fs::remove_dir_all(base).map_err(failed(base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }
    fn set(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn what_is_in_a_shared_folder_is_open_to_all_and_nothing_else_is() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, secret) = (dir.path().join("music"), dir.path().join("secret"));
        fs::write(&secret, "x").unwrap();
        set(&secret, 0o600);
        let (album, song, tool) = (
            folder.join("album"),
            folder.join("album/song.mp3"),
            folder.join("tool"),
        );
        fs::create_dir_all(&album).unwrap();
        for file in [&song, &tool] {
            fs::write(file, "x").unwrap();
        }
        symlink(&secret, folder.join("link")).unwrap();
        symlink(dir.path(), folder.join("up")).unwrap();
        for (path, bits) in [
            (&song, 0o600),
            (&tool, 0o4700),
            (&album, 0o700),
            (&folder, 0o700),
        ] {
            set(path, bits);
        }

        for_all(&folder, false).unwrap();
        let modes = [&folder, &album, &song, &tool].map(|path| mode(path));
        assert_eq!(modes, [0o755, 0o755, 0o644, 0o755]);
        for_all(&folder, true).unwrap();
        let modes = [&folder, &album, &song, &tool].map(|path| mode(path));
        assert_eq!(modes, [0o777, 0o777, 0o666, 0o777]);
        assert_eq!(mode(&secret), 0o600);

        // What is added later is opened too, without a start having to wait for it.
        let late = album.join("late.mp3");
        fs::write(&late, "x").unwrap();
        set(&late, 0o600);
        for_all(&folder, true).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while mode(&late) != 0o666 {
            assert!(std::time::Instant::now() < until);
            thread::yield_now();
        }
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn what_a_program_makes_in_there_is_open_whatever_it_is_used_to() {
        // `/tmp` may be one that can't do this.
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        for_all(dir.path(), true).unwrap();
        let made = dir.path().join("made");
        let script = "umask 077; mkdir \"$1\"; echo x >\"$1/file\"";
        crate::run::run("/bin/sh", &["-c", script, "sh", made.to_str().unwrap()]).unwrap();
        assert_eq!((mode(&made), mode(&made.join("file"))), (0o777, 0o666));
    }
    #[test]
    #[ignore = "needs root and a loop device"]
    #[cfg(target_os = "linux")]
    fn a_folder_of_this_server_grows_and_keeps_its_files() {
        let state = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let state = state.path().canonicalize().unwrap();
        let (at, size) = (base(&state, "music"), |mib| Size { mib });
        let room = || list(&state).unwrap()["music"];
        disk::make(&at, size(64)).unwrap();
        assert_eq!(room().used_mib, None);
        let data = open_here(&state, "music").unwrap();
        for_all(&data, true).unwrap();
        assert_eq!(fs::read_dir(&data).unwrap().count(), 0);
        let free = || crate::room(&data).unwrap().total_mib;
        assert!((40..64).contains(&free()), "{}", free());

        fs::write(data.join("song"), "la").unwrap();
        let held = fs::File::open(data.join("song")).unwrap();
        assert!(room().used_mib.is_some());
        // It never shrinks, and one that is in use isn't deleted.
        disk::make(&at, size(16)).unwrap();
        open_here(&state, "music").unwrap();
        assert_eq!(room().size_mib, 64);
        assert!(erase(&state, "music").is_err());
        drop(held);

        disk::close(&at).unwrap();
        assert!(!data.join("song").exists());
        disk::make(&at, size(512)).unwrap();
        open_here(&state, "music").unwrap();
        assert!(free() > 400, "{}", free());
        assert_eq!(fs::read_to_string(data.join("song")).unwrap(), "la");
        erase(&state, "music").unwrap();
        assert!(!at.exists());
    }
    #[test]
    fn a_folder_that_is_there_is_not_gone() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_gone(dir.path()));
        assert!(is_gone(&dir.path().join("unplugged")));
    }
    #[test]
    fn a_counted_folder_only_grows() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("folders/music");
        assert_eq!(counted::size(&base).unwrap(), None);
        for (asked, has) in [(64, 64), (32, 64), (128, 128)] {
            counted::make(&base, Size { mib: asked }).unwrap();
            assert_eq!(counted::size(&base).unwrap(), Some(has));
        }
        counted::delete(&base).unwrap();
        assert!(!base.exists());
    }
}

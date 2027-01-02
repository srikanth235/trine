//! Files inside a service's image. Paths and links in it mean what they mean to the service, so an
//! image can't lead us anywhere else.
use crate::sys::{During, check, text};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    marker::PhantomData,
    ops::Deref,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, chown, lchown, symlink},
    },
    path::{Path, PathBuf},
};

pub struct Root(OwnedFd);

/// Where the kernel shows an open file, for calls that only take a path. It is there only while the
/// file is open, so this can't outlive it.
pub struct Shown<'a>(PathBuf, PhantomData<&'a OwnedFd>);

pub fn path(fd: &OwnedFd) -> Shown<'_> {
    let at = format!("/proc/self/fd/{}", fd.as_raw_fd());
    Shown(at.into(), PhantomData)
}
impl Deref for Shown<'_> {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl AsRef<Path> for Shown<'_> {
    fn as_ref(&self) -> &Path {
        self
    }
}
impl Root {
    pub fn new(at: &str) -> io::Result<Self> {
        Ok(Self(
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
                .open(at)?
                .into(),
        ))
    }
    fn open(&self, at: &str, flags: i32) -> io::Result<OwnedFd> {
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = (flags | libc::O_CLOEXEC) as u64;
        how.resolve = libc::RESOLVE_IN_ROOT;
        let at = text(at)?;
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                self.0.as_raw_fd(),
                at.as_ptr(),
                &how,
                size_of_val(&how),
            )
        };
        Ok(unsafe { OwnedFd::from_raw_fd(check(fd as i32)?) })
    }
    pub fn find(&self, at: &str) -> io::Result<OwnedFd> {
        self.open(at, libc::O_PATH)
    }
    /// Makes the folder, and those above it, when they aren't there.
    pub fn folder(&self, at: &str) -> io::Result<OwnedFd> {
        let mut made = String::from("/");
        let mut last = self.open("/", libc::O_PATH | libc::O_DIRECTORY)?;
        for part in at.split('/').filter(|p| !p.is_empty()) {
            made = format!("{made}{part}/");
            last = match self.open(&made, libc::O_PATH | libc::O_DIRECTORY) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let name = text(part)?;
                    check(unsafe { libc::mkdirat(last.as_raw_fd(), name.as_ptr(), 0o755) })
                        .during(format_args!("making {made}"))?;
                    self.open(&made, libc::O_PATH | libc::O_DIRECTORY)
                }
                found => found,
            }
            .during(&made)?;
        }
        Ok(last)
    }
    pub fn read(&self, at: &str) -> io::Result<String> {
        let mut file = File::from(self.open(at, libc::O_RDONLY)?);
        let mut content = vec![];
        Read::by_ref(&mut file)
            .take(4 << 20)
            .read_to_end(&mut content)?;
        Ok(String::from_utf8_lossy(&content).into_owned())
    }
    /// Replaces what is there, also when it is a link.
    pub fn write(&self, at: &str, content: &str, (uid, gid): (u32, u32)) -> io::Result<()> {
        let (folder, name) = at.rsplit_once('/').unwrap_or(("", at));
        let folder = self.folder(folder)?;
        let to = path(&folder).join(name);
        match fs::remove_file(&to) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
        .during(format_args!("replacing {at}"))?;
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&to)
            .during(format_args!("writing {at}"))?;
        file.write_all(content.as_bytes())?;
        chown(&to, Some(uid), Some(gid))
    }
}

/// Copies a folder with its owners and permissions. `to` must not be there yet.
pub fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let about = fs::metadata(from)?;
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy(&from, &to)?;
        } else if kind.is_symlink() {
            let about = fs::symlink_metadata(&from)?;
            symlink(fs::read_link(&from)?, &to)?;
            lchown(&to, Some(about.uid()), Some(about.gid()))?;
        } else if kind.is_file() {
            fs::copy(&from, &to)?;
            own(&to, &fs::metadata(&from)?)?;
        }
    }
    own(to, &about)
}
/// Changing the owner clears some permissions, so those come second.
fn own(path: &Path, like: &fs::Metadata) -> io::Result<()> {
    chown(path, Some(like.uid()), Some(like.gid()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(like.mode() & 0o7777))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_stay_inside_the_image() {
        let dir = std::env::temp_dir().join(format!("trine-root-{}", std::process::id()));
        fs::create_dir_all(dir.join("image/etc")).unwrap();
        fs::write(dir.join("secret"), "outside").unwrap();
        symlink("../../secret", dir.join("image/etc/up")).unwrap();
        symlink("/data", dir.join("image/etc/away")).unwrap();
        symlink(dir.join("secret"), dir.join("image/etc/hosts")).unwrap();
        let root = Root::new(dir.join("image").to_str().unwrap()).unwrap();
        let me = unsafe { (libc::getuid(), libc::getgid()) };

        assert!(root.read("/etc/up").is_err());
        root.write("/etc/hosts", "inside", me).unwrap();
        assert_eq!(root.read("/etc/hosts").unwrap(), "inside");
        assert_eq!(fs::read_to_string(dir.join("secret")).unwrap(), "outside");
        // A dangling link to a folder is an error, not a folder somewhere else.
        assert!(root.folder("/etc/away/x").is_err());
        fs::create_dir(dir.join("image/data")).unwrap();
        root.write("/etc/away/x/y", "deep", me).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("image/data/x/y")).unwrap(),
            "deep"
        );

        copy(&dir.join("image"), &dir.join("copy")).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("copy/etc/hosts")).unwrap(),
            "inside"
        );
        assert_eq!(
            fs::read_link(dir.join("copy/etc/away")).unwrap(),
            Path::new("/data")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

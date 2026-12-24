//! What Trine does in Linux's own way. `mac.rs` has the same for a Mac.
use crate::{disks::failed, run::run};
use std::{
    ffi::CString,
    fs,
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
};
use trine_core::{api::Usage, host::Result};

// The users that parts of Trine run as. The package makes them.
pub const PROXY: &str = "trine-proxy";
pub const WEB: &str = "trine-web";

pub fn memory() -> Result<Usage> {
    let path = Path::new("/proc/meminfo");
    let text = fs::read_to_string(path).map_err(failed(path))?;
    let mib = |name: &str| {
        let line = text.lines().find_map(|l| l.strip_prefix(name));
        let kib = line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok());
        kib.map(|kib| kib / 1024)
            .ok_or("/proc/meminfo is not as expected.")
    };
    let total = mib("MemTotal:")?;
    Ok(Usage {
        total_mib: total,
        used_mib: total.saturating_sub(mib("MemAvailable:")?),
    })
}
/// The engine's systemd unit cannot open KVM. Only the app runners need that
/// access, through SupplementaryGroups=kvm and their own DeviceAllow rule.
pub fn kvm_permissions() -> io::Result<bool> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let device = fs::metadata("/dev/kvm")?;
    let groups = fs::read_to_string("/etc/group")?;
    Ok(device.file_type().is_char_device() && runner_access(device.mode(), device.gid(), &groups))
}

fn runner_access(mode: u32, gid: u32, groups: &str) -> bool {
    let kvm = groups.lines().find_map(|line| {
        line.strip_prefix("kvm:")?
            .split(':')
            .nth(1)?
            .parse::<u32>()
            .ok()
    });
    // systemd must resolve SupplementaryGroups even on a world-writable device.
    let Some(kvm) = kvm else { return false };
    if kvm == gid {
        mode & 0o060 == 0o060
    } else {
        mode & 0o006 == 0o006
    }
}

#[test]
fn test_the_runner_group_instead_of_the_engine_user() {
    let groups = "video:x:44:\nkvm:x:108:alice\n";
    assert!(runner_access(0o660, 108, groups));
    assert!(runner_access(0o666, 100, groups));
    assert!(!runner_access(0o660, 100, groups));
    assert!(!runner_access(0o640, 108, groups));
    assert!(!runner_access(0o606, 108, groups));
    assert!(!runner_access(0o660, 108, ""));
    assert!(!runner_access(0o666, 108, ""));
}

/// Whether apps can run here at all.
pub fn can_run() -> Result {
    if Path::new("/dev/kvm").exists() {
        return Ok(());
    }
    Err(
        "This box can't run apps, because /dev/kvm is missing. `trine doctor` says what to do."
            .into(),
    )
}
/// Copies a file. Where the filesystem can, both share what is the same in them.
pub fn copy(from: &Path, to: &Path) -> Result {
    let text = |path: &Path| path.display().to_string();
    let args = ["--reflink=auto", "--sparse=always", &text(from), &text(to)];
    run("cp", &args).map(drop)
}
/// Lets everything else use the disk first, and ends this program with the one that started it. For
/// between fork and exec, so it only makes system calls.
pub fn give_way(gentle: bool) {
    unsafe {
        if gentle {
            // The idle class of disk use.
            libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
        }
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    }
}

/// Tells when something is added to a folder or goes away.
pub struct Changes(fs::File);
impl Changes {
    pub fn of(dir: &Path) -> io::Result<Self> {
        let path = CString::new(dir.as_os_str().as_bytes())?;
        let mask = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE;
        unsafe {
            let fd = libc::inotify_init1(libc::IN_CLOEXEC);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            if libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(fd.into()))
        }
    }
    /// Waits for the next change since the last time. What it was isn't told.
    pub fn wait(&mut self) -> io::Result<()> {
        self.0.read(&mut [0; 4096]).map(drop)
    }
}

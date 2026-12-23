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
/// Whether apps can run here at all.
pub fn can_run() -> Result {
    if Path::new("/dev/kvm").exists() {
        return Ok(());
    }
    Err(
        "This box can't run apps, because /dev/kvm is missing. Turn on \
         virtualization (VT-x or AMD-V) in its BIOS settings."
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

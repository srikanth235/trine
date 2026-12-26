//! What Trine does in a Mac's own way. `linux.rs` has the same for Linux.
use crate::disks::failed;
use std::{
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
};
use trine_core::{api::Usage, host::Result};

// The users that parts of Trine run as. The installer makes them.
pub const PROXY: &str = "_trineproxy";
pub const WEB: &str = "_trineweb";

/// A number that the system knows under this name.
fn number(name: &std::ffi::CStr) -> io::Result<u64> {
    // Some are half as long, and then the rest stays zero.
    let mut value = 0u64;
    let mut size = size_of::<u64>();
    let into = (&raw mut value).cast();
    let none = std::ptr::null_mut();
    match unsafe { libc::sysctlbyname(name.as_ptr(), into, &mut size, none, 0) } {
        0 => Ok(value),
        _ => Err(io::Error::last_os_error()),
    }
}
#[allow(deprecated)] // libc would rather have another crate do this.
pub fn memory() -> Result<Usage> {
    let total = number(c"hw.memsize").map_err(|e| format!("The size of the memory: {e}"))?;
    let mut now: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut size = (size_of_val(&now) / size_of::<libc::integer_t>()) as u32;
    let failed = unsafe {
        let into = (&raw mut now).cast();
        libc::host_statistics64(
            libc::mach_host_self(),
            libc::HOST_VM_INFO64,
            into,
            &mut size,
        )
    };
    if failed != 0 {
        return Err("The system doesn't say how much memory is in use.".into());
    }
    // What isn't in use can be taken from what it still holds.
    let free = u64::from(now.free_count) + u64::from(now.inactive_count);
    let free = free * unsafe { libc::vm_page_size } as u64;
    Ok(Usage {
        total_mib: total >> 20,
        used_mib: total.saturating_sub(free) >> 20,
    })
}
/// Whether apps can run here at all.
pub fn can_run() -> Result {
    if number(c"kern.hv_support").is_ok_and(|yes| yes == 1) {
        return Ok(());
    }
    Err("This Mac can't run apps, because it can't run virtual machines. If it is one itself, use the Mac it runs on.".into())
}
/// Copies a file. On APFS that takes no time, and both share what is the same in them.
pub fn copy(from: &Path, to: &Path) -> Result {
    fs::copy(from, to).map(drop).map_err(failed(to))
}
/// Lets everything else use the disk first. For between fork and exec, so it only makes system
/// calls. launchd ends what an engine that ended has started, so that needs nothing here.
pub fn give_way(gentle: bool) {
    unsafe extern "C" {
        fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
    }
    const DISK: i32 = 0;
    const PROCESS: i32 = 0;
    const THROTTLE: i32 = 3;
    if gentle {
        unsafe { setiopolicy_np(DISK, PROCESS, THROTTLE) };
    }
}

/// Tells when something is added to a folder or goes away.
pub struct Changes {
    queue: OwnedFd,
    _folder: fs::File,
}
impl Changes {
    pub fn of(dir: &Path) -> io::Result<Self> {
        let folder = fs::File::open(dir)?;
        let queue = unsafe {
            let fd = libc::kqueue();
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        let mut wanted: libc::kevent = unsafe { std::mem::zeroed() };
        wanted.ident = folder.as_raw_fd() as usize;
        wanted.filter = libc::EVFILT_VNODE;
        // Cleared once it was told, so that the next wait is for the next change.
        wanted.flags = libc::EV_ADD | libc::EV_CLEAR;
        wanted.fflags = libc::NOTE_WRITE;
        let none = std::ptr::null_mut();
        let at_once = std::ptr::null();
        if unsafe { libc::kevent(queue.as_raw_fd(), &wanted, 1, none, 0, at_once) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            queue,
            _folder: folder,
        })
    }
    /// Waits for the next change since the last time. What it was isn't told.
    pub fn wait(&mut self) -> io::Result<()> {
        let mut told: libc::kevent = unsafe { std::mem::zeroed() };
        let (none, for_ever) = (std::ptr::null(), std::ptr::null());
        match unsafe { libc::kevent(self.queue.as_raw_fd(), none, 0, &mut told, 1, for_ever) } {
            ..0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }
}

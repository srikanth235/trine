//! The few system calls the standard library doesn't offer, with errors that name what failed.
use std::{
    ffi::CString,
    fs, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::Path,
};

pub fn check(result: i32) -> io::Result<i32> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}
/// Adds what was being done to an error.
pub trait During<T> {
    fn during(self, what: impl std::fmt::Display) -> io::Result<T>;
}
impl<T> During<T> for io::Result<T> {
    fn during(self, what: impl std::fmt::Display) -> io::Result<T> {
        self.map_err(|e| io::Error::new(e.kind(), format!("{what}: {e}")))
    }
}
pub fn text(value: impl AsRef<std::ffi::OsStr>) -> io::Result<CString> {
    Ok(CString::new(value.as_ref().as_bytes())?)
}
pub fn mount(
    source: impl AsRef<Path>,
    at: impl AsRef<Path>,
    kind: &str,
    flags: libc::c_ulong,
    options: &str,
) -> io::Result<()> {
    let at = at.as_ref();
    let (from, to) = (text(source.as_ref())?, text(at)?);
    let (kind, options) = (text(kind)?, text(options)?);
    check(unsafe {
        libc::mount(
            from.as_ptr(),
            to.as_ptr(),
            kind.as_ptr(),
            flags,
            options.as_ptr().cast(),
        )
    })
    .during(format_args!("mounting {}", at.display()))?;
    Ok(())
}
pub fn unmount(at: &str, flags: i32) -> io::Result<()> {
    check(unsafe { libc::umount2(text(at)?.as_ptr(), flags) })
        .during(format_args!("unmounting {at}"))?;
    Ok(())
}
/// The kernel opens no console for a program in an initramfs, so take it here. Raw, so that a line
/// arrives as it was written.
pub fn console() -> io::Result<()> {
    let fd = check(unsafe {
        libc::open(
            c"/dev/hvc0".as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    })?;
    unsafe {
        let mut settings: libc::termios = std::mem::zeroed();
        libc::tcgetattr(fd, &mut settings);
        libc::cfmakeraw(&mut settings);
        libc::tcsetattr(fd, libc::TCSANOW, &settings);
    }
    for to in 0..3 {
        check(unsafe { libc::dup2(fd, to) })?;
    }
    Ok(())
}
/// Moves from the first filesystem, which can't be left, to an ordinary one that services can be
/// cut off from.
pub fn leave_initramfs() -> io::Result<()> {
    fs::create_dir_all("/new")?;
    mount("trine", "/new", "tmpfs", 0, "mode=700")?;
    for dir in ["dev", "proc", "disk", "images", "root"] {
        fs::create_dir(format!("/new/{dir}"))?;
    }
    for dir in ["dev", "proc"] {
        mount(
            format!("/{dir}"),
            format!("/new/{dir}"),
            "",
            libc::MS_MOVE,
            "",
        )?;
    }
    std::env::set_current_dir("/new")?;
    mount(".", "/", "", libc::MS_MOVE, "")?;
    check(unsafe { libc::chroot(c".".as_ptr()) })?;
    std::env::set_current_dir("/")
}

fn address(cid: u32, port: u32) -> libc::sockaddr_vm {
    let mut addr: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
    addr.svm_family = libc::AF_VSOCK as _;
    addr.svm_cid = cid;
    addr.svm_port = port;
    addr
}
const ADDRESS_LEN: u32 = size_of::<libc::sockaddr_vm>() as u32;
fn socket(family: i32, kind: i32) -> io::Result<OwnedFd> {
    let fd = check(unsafe { libc::socket(family, kind | libc::SOCK_CLOEXEC, 0) })?;
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
/// Connects to a port of the host. Vsock streams behave like Unix ones for everything the standard
/// library does with them.
pub fn host(port: u32) -> io::Result<UnixStream> {
    let socket = socket(libc::AF_VSOCK, libc::SOCK_STREAM)?;
    let addr = address(libc::VMADDR_CID_HOST, port);
    check(unsafe { libc::connect(socket.as_raw_fd(), (&raw const addr).cast(), ADDRESS_LEN) })?;
    Ok(socket.into())
}
/// Hands each connection from the host to `answer`, in a thread of its own.
pub fn serve(port: u32, answer: impl Fn(UnixStream) + Clone + Send + 'static) -> io::Result<()> {
    let listener = socket(libc::AF_VSOCK, libc::SOCK_STREAM)?;
    let addr = address(libc::VMADDR_CID_ANY, port);
    check(unsafe { libc::bind(listener.as_raw_fd(), (&raw const addr).cast(), ADDRESS_LEN) })?;
    // One that finds the queue full is turned away, so there is room for as many as may come at once.
    check(unsafe { libc::listen(listener.as_raw_fd(), 1024) })?;
    std::thread::spawn(move || {
        loop {
            let none = std::ptr::null_mut();
            let fd = listener.as_raw_fd();
            match check(unsafe { libc::accept4(fd, none, none.cast(), libc::SOCK_CLOEXEC) }) {
                Ok(fd) => {
                    let stream = unsafe { UnixStream::from_raw_fd(fd) };
                    let answer = answer.clone();
                    // Without a thread to spare, the connection closes.
                    let _ = std::thread::Builder::new().spawn(move || answer(stream));
                }
                Err(e) => {
                    eprintln!("trine: a connection from the host failed: {e}");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
    });
    Ok(())
}

/// Brings up loopback, with `extra` as a second range of addresses on it. Programs that look around
/// with multicast find no network to do that in, and some then give up. So they get to ask each other.
pub fn loopback(extra: [u8; 4], mask: [u8; 4]) -> io::Result<()> {
    let socket = socket(libc::AF_INET, libc::SOCK_DGRAM)?;
    let set = |name: &str, call: libc::c_ulong, fill: &dyn Fn(&mut libc::ifreq)| {
        let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
        for (to, from) in request.ifr_name.iter_mut().zip(name.bytes()) {
            *to = from as _;
        }
        fill(&mut request);
        check(unsafe { libc::ioctl(socket.as_raw_fd(), call as _, &request) }).during("loopback")
    };
    let inet = |bytes: [u8; 4]| {
        let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        addr.sin_family = libc::AF_INET as _;
        addr.sin_addr.s_addr = u32::from_ne_bytes(bytes);
        unsafe { std::mem::transmute::<libc::sockaddr_in, libc::sockaddr>(addr) }
    };
    set("lo", libc::SIOCSIFFLAGS as _, &|r| {
        r.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_MULTICAST) as _
    })?;
    set("lo:1", libc::SIOCSIFADDR as _, &|r| {
        r.ifr_ifru.ifru_addr = inet(extra)
    })?;
    set("lo:1", libc::SIOCSIFNETMASK as _, &|r| {
        r.ifr_ifru.ifru_netmask = inet(mask)
    })?;
    let mut route: libc::rtentry = unsafe { std::mem::zeroed() };
    route.rt_dst = inet([224, 0, 0, 0]);
    route.rt_genmask = inet([240, 0, 0, 0]);
    route.rt_flags = libc::RTF_UP as _;
    route.rt_dev = c"lo".as_ptr().cast_mut();
    check(unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCADDRT as _, &route) })
        .during("loopback")
        .map(drop)
}
/// Sets the clock when it is off by more than a question takes to get here.
pub fn set_clock(now: i64) {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut time) };
    if (time.tv_sec - now).abs() > 2 {
        println!("trine: the clock was {} seconds off", now - time.tv_sec);
        time.tv_sec = now;
        unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &time) };
    }
}

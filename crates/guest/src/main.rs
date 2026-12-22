//! The first program in every Trine VM.
use std::{
    ffi::CStr,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::{fd::FromRawFd, unix::net::UnixStream},
};
use trine_core::vm::{Ask, CONFIG_PORT, CONTROL_PORT, Guest, Vital, Vitals};

fn check(result: i32) -> io::Result<i32> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}
fn mount(kind: &CStr, at: &CStr) -> io::Result<()> {
    fs::create_dir_all(at.to_str().unwrap())?;
    check(unsafe {
        libc::mount(
            kind.as_ptr(),
            at.as_ptr(),
            kind.as_ptr(),
            0,
            std::ptr::null(),
        )
    })?;
    Ok(())
}
/// The kernel opens no console for a program in an initramfs, so take it here.
fn console() -> io::Result<()> {
    let fd = check(unsafe { libc::open(c"/dev/hvc0".as_ptr(), libc::O_RDWR) })?;
    for to in 0..3 {
        check(unsafe { libc::dup2(fd, to) })?;
    }
    Ok(())
}
fn address(cid: u32, port: u32) -> libc::sockaddr_vm {
    let mut addr: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
    addr.svm_family = libc::AF_VSOCK as _;
    addr.svm_cid = cid;
    addr.svm_port = port;
    addr
}
const ADDRESS_LEN: u32 = size_of::<libc::sockaddr_vm>() as u32;
/// Vsock streams behave like Unix ones for everything the standard library does with them.
fn vsock() -> io::Result<UnixStream> {
    let kind = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
    let fd = check(unsafe { libc::socket(libc::AF_VSOCK, kind, 0) })?;
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}
fn host(port: u32) -> io::Result<UnixStream> {
    use std::os::fd::AsRawFd;
    let stream = vsock()?;
    let addr = address(libc::VMADDR_CID_HOST, port);
    check(unsafe { libc::connect(stream.as_raw_fd(), (&raw const addr).cast(), ADDRESS_LEN) })?;
    Ok(stream)
}
fn serve(port: u32, mut answer: impl FnMut(UnixStream) -> io::Result<()>) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let listener = vsock()?;
    let fd = listener.as_raw_fd();
    let addr = address(libc::VMADDR_CID_ANY, port);
    check(unsafe { libc::bind(fd, (&raw const addr).cast(), ADDRESS_LEN) })?;
    check(unsafe { libc::listen(fd, 64) })?;
    loop {
        let none = std::ptr::null_mut();
        let fd = check(unsafe { libc::accept4(fd, none, none.cast(), libc::SOCK_CLOEXEC) })?;
        if let Err(e) = answer(unsafe { UnixStream::from_raw_fd(fd) }) {
            eprintln!("trine: {e}");
        }
    }
}
fn power_off() -> ! {
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_AUTOBOOT);
    }
    unreachable!()
}
fn main() -> io::Result<()> {
    mount(c"devtmpfs", c"/dev")?;
    console()?;
    mount(c"proc", c"/proc")?;
    mount(c"sysfs", c"/sys")?;
    let mut text = String::new();
    host(CONFIG_PORT)?.read_to_string(&mut text)?;
    let guest: Guest = serde_json::from_str(&text)?;
    println!("trine: started {}", guest.hostname);
    serve(CONTROL_PORT, |mut stream| {
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        match serde_json::from_str(&line)? {
            Ask::Status => {
                let services = guest.services.iter().map(|s| Vital {
                    name: s.name.clone(),
                    running: false,
                    ready: false,
                    restarts: 0,
                    exit: None,
                });
                let vitals = Vitals {
                    services: services.collect(),
                    ..Default::default()
                };
                writeln!(stream, "{}", serde_json::to_string(&vitals)?)
            }
            Ask::Stop => {
                writeln!(stream, "{{}}")?;
                drop(stream.shutdown(std::net::Shutdown::Write));
                std::thread::sleep(std::time::Duration::from_millis(50));
                power_off()
            }
        }
    })
}

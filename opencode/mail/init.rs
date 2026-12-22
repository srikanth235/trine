#[path = "../environment.rs"]
mod environment;
mod link;
use std::ffi::{CStr, c_void};
use std::{
    fs,
    io::{self, Read, Write},
    os::{fd::FromRawFd, unix::process::CommandExt},
    process::Command,
    thread,
    time::Duration,
};

#[repr(C)]
struct VmAddr {
    family: u16,
    reserved: u16,
    port: u32,
    cid: u32,
    flags: u8,
    pad: [u8; 3],
}
unsafe extern "C" {
    fn mount(
        src: *const i8,
        dst: *const i8,
        kind: *const i8,
        flags: usize,
        data: *const c_void,
    ) -> i32;
    fn umount(target: *const i8) -> i32;
    fn setgroups(n: usize, groups: *const u32) -> i32;
    fn chown(path: *const i8, uid: u32, gid: u32) -> i32;
    fn socket(family: i32, kind: i32, proto: i32) -> i32;
    fn bind(fd: i32, addr: *const VmAddr, len: u32) -> i32;
    fn listen(fd: i32, n: i32) -> i32;
    fn accept(fd: i32, addr: *mut c_void, len: *mut u32) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
    fn sync();
    fn reboot(code: i32) -> i32;
}
fn checked(ret: i32) -> i32 {
    assert!(ret >= 0, "{}", io::Error::last_os_error());
    ret
}
fn mount_at(src: &CStr, target: &CStr, kind: &CStr, flags: usize) {
    checked(unsafe {
        mount(
            src.as_ptr().cast(),
            target.as_ptr().cast(),
            kind.as_ptr().cast(),
            flags,
            std::ptr::null(),
        )
    });
}

use std::{
    net::{Shutdown, TcpStream},
    os::unix::net::UnixStream,
    sync::atomic::{AtomicUsize, Ordering},
};
static OPEN: AtomicUsize = AtomicUsize::new(0);

fn server(port: u32) -> i32 {
    let fd = checked(unsafe { socket(40, 1 | 0x80000, 0) });
    let a = VmAddr {
        family: 40,
        reserved: 0,
        port,
        cid: u32::MAX,
        flags: 0,
        pad: [0; 3],
    };
    checked(unsafe { bind(fd, &a, size_of::<VmAddr>() as u32) });
    checked(unsafe { listen(fd, 32) });
    fd
}
fn client(fd: i32) -> UnixStream {
    loop {
        let socket = unsafe { accept(fd, std::ptr::null_mut(), std::ptr::null_mut()) };
        if socket >= 0 {
            return unsafe { UnixStream::from_raw_fd(socket) };
        }
        thread::sleep(Duration::from_millis(50))
    }
}
fn tcp(port: u16) -> io::Result<TcpStream> {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300))
}
fn forward(mut s: UnixStream, port: u16) -> io::Result<()> {
    let mut tcp = tcp(port)?;
    tcp.set_nodelay(true)?;
    let timeout = Some(Duration::from_secs(300));
    s.set_read_timeout(timeout)?;
    tcp.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    tcp.set_write_timeout(timeout)?;
    let mut inp = s.try_clone()?;
    let mut out = tcp.try_clone()?;
    let upload = thread::spawn(move || {
        let _ = io::copy(&mut inp, &mut out);
        let _ = out.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut tcp, &mut s);
    let _ = s.shutdown(Shutdown::Both);
    let _ = upload.join();
    Ok(())
}
fn relay(port: u32, to: u16) {
    let fd = server(port);
    thread::spawn(move || {
        loop {
            let s = client(fd);
            if OPEN.load(Ordering::Relaxed) >= 36 {
                continue;
            }
            OPEN.fetch_add(1, Ordering::Relaxed);
            thread::spawn(move || {
                let _ = forward(s, to);
                OPEN.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
}
fn as_user(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.env_clear()
        .env("HOME", "/data")
        .env("PATH", "/usr/bin:/bin")
        .env("USER", "trine")
        .env("TMPDIR", "/tmp")
        .env("GOMAXPROCS", "2")
        .env("RAYON_NUM_THREADS", "2")
        .env("TOKIO_WORKER_THREADS", "2")
        .uid(1000)
        .gid(1000)
        .current_dir("/data");
    cmd
}
fn forge() -> Command {
    let mut cmd = as_user("/usr/bin/forgejo");
    cmd.args(["--work-path", "/data", "--config", "/data/app.ini"]);
    cmd
}
fn app() {
    let git = std::path::Path::new("/usr/bin/forgejo").exists();
    let main_port = if git { 3000 } else { 8080 };
    let fd = server(8080);
    relay(8081, main_port);
    if !git {
        relay(8082, 1143);
        relay(8083, 1587);
    }
    let mut cmd = if git {
        if std::path::Path::new("/data/bootstrap").exists() {
            let key = fs::read_to_string("/data/bootstrap").unwrap();
            assert!(forge().arg("migrate").status().unwrap().success());
            let create = forge()
                .args([
                    "admin",
                    "user",
                    "create",
                    "--username",
                    "owner",
                    "--password",
                    key.trim(),
                    "--email",
                    "owner@trine.home.arpa",
                    "--admin",
                    "--must-change-password=false",
                ])
                .output()
                .unwrap();
            if !create.status.success() {
                eprintln!(
                    "Admin creation failed: {}",
                    String::from_utf8_lossy(&create.stderr).replace(key.trim(), "[redacted]")
                );
                panic!("Forgejo setup failed")
            }
            fs::remove_file("/data/bootstrap").unwrap();
        }
        let mut c = forge();
        link::configure(&mut c);
        c.arg("web");
        c
    } else {
        let mut c = as_user("/usr/bin/stalwart");
        c.args(["--config", "/data/config.json"]);
        if let Ok(key) = std::env::var("TRINE_SETUP") {
            c.env("STALWART_RECOVERY_MODE_BIND", "127.0.0.1");
            c.env("STALWART_RECOVERY_MODE", "1")
                .env("STALWART_RECOVERY_ADMIN", format!("admin:{}", key.trim()));
        }
        c
    };
    let count = environment::apply(&mut cmd).expect("environment unavailable");
    eprintln!("Configured variables: {count}");
    let log = fs::File::create("/data/last-start.log").unwrap();
    cmd.stderr(log.try_clone().unwrap()).stdout(log);
    let mut child = cmd.spawn().unwrap();
    let pid = child.id() as i32;
    thread::spawn(move || {
        loop {
            let mut s = client(fd);
            s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let mut b = [0; 128];
            let n = s.read(&mut b).unwrap_or_default();
            if b[..n].starts_with(b"TRINE LINK\n") {
                let _ = s.write_all(link::check().as_bytes());
                continue;
            }
            if b[..n].starts_with(b"TRINE EXIT\n") {
                let _ = s.write_all(b"stopping\n");
                unsafe {
                    kill(pid, 15);
                }
                return;
            }
            if b[..n].starts_with(b"GET / ") && tcp(main_port).is_ok() {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            } else {
                let _ = s.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n");
            }
        }
    });
    let status = child.wait().unwrap();
    eprintln!("App ended {status}");
    assert!(status.success() || std::os::unix::process::ExitStatusExt::signal(&status) == Some(15));
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("app") {
        app();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("network") {
        link::start();
        return;
    }
    assert_eq!(std::process::id(), 1);
    mount_at(c"proc", c"/proc", c"proc", 14);
    if !std::path::Path::new("/dev/vda").exists() {
        mount_at(c"devtmpfs", c"/dev", c"devtmpfs", 2)
    }
    mount_at(c"tmpfs", c"/tmp", c"tmpfs", 6);
    fs::set_permissions("/tmp", std::os::unix::fs::PermissionsExt::from_mode(0o1777)).unwrap();
    mount_at(c"/dev/vdb", c"/data", c"ext4", 6);
    checked(unsafe { chown(c"/data".as_ptr().cast(), 1000, 1000) });
    checked(unsafe { setgroups(0, std::ptr::null()) });
    assert!(
        Command::new("/bin/ip")
            .args(["link", "set", "lo", "up"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        fs::read_to_string("/proc/net/dev")
            .unwrap()
            .lines()
            .skip(2)
            .all(|l| l.trim_start().starts_with("lo:"))
    );
    let mut bridge = Command::new("/init").arg("network").spawn().unwrap();
    let mut child = as_user("/init");
    if std::path::Path::new("/dev/vdc").exists()
        && !std::path::Path::new("/usr/bin/forgejo").exists()
    {
        let mut bytes = [0; 48];
        fs::File::open("/dev/vdc")
            .unwrap()
            .read_exact(&mut bytes)
            .unwrap();
        assert!(bytes.iter().all(u8::is_ascii_hexdigit));
        child.env("TRINE_SETUP", std::str::from_utf8(&bytes).unwrap());
    }
    let status = child.arg("app").status().unwrap();
    let _ = bridge.kill();
    let _ = bridge.wait();
    unsafe {
        sync();
    }
    eprintln!("Service wrapper ended {status}");
    checked(unsafe { umount(c"/data".as_ptr().cast()) });
    thread::sleep(Duration::from_millis(100));
    unsafe {
        reboot(0x4321fedc);
    }
    loop {
        thread::park()
    }
}

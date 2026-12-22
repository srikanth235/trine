#[path = "../environment.rs"]
mod environment;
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
    fn socket(family: i32, kind: i32, proto: i32) -> i32;
    fn bind(fd: i32, addr: *const VmAddr, len: u32) -> i32;
    fn listen(fd: i32, n: i32) -> i32;
    fn accept4(fd: i32, addr: *mut c_void, len: *mut u32, flags: i32) -> i32;
    fn connect(fd: i32, addr: *const VmAddr, len: u32) -> i32;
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
        let socket = unsafe { accept4(fd, std::ptr::null_mut(), std::ptr::null_mut(), 0x80000) };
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

use std::{net::TcpListener, sync::atomic::AtomicBool};
static STOP: AtomicBool = AtomicBool::new(false);
fn private_proxy(mut input: TcpStream) -> io::Result<()> {
    let fd = unsafe { socket(40, 1 | 0x80000, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut route = unsafe { UnixStream::from_raw_fd(fd) };
    let addr = VmAddr {
        family: 40,
        reserved: 0,
        port: 8591,
        cid: 2,
        flags: 0,
        pad: [0; 3],
    };
    if unsafe { connect(fd, &addr, size_of::<VmAddr>() as u32) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let timeout = Some(Duration::from_secs(50));
    input.set_read_timeout(timeout)?;
    route.set_read_timeout(timeout)?;
    route.set_write_timeout(timeout)?;
    input.set_write_timeout(timeout)?;
    let mut a = input.try_clone()?;
    let mut b = route.try_clone()?;
    let send = thread::spawn(move || {
        let _ = io::copy(&mut a, &mut b);
        let _ = b.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut route, &mut input);
    let _ = input.shutdown(Shutdown::Both);
    let _ = route.shutdown(Shutdown::Both);
    let _ = send.join();
    Ok(())
}
fn online() -> bool {
    let Ok(mut c) = tcp(8080) else { return false };
    let mut buf = [0; 12];
    let _ = c.set_read_timeout(Some(Duration::from_millis(250)));
    c.write_all(b"GET /healthcheck HTTP/1.0\r\nHost: 127.0.0.1:18086\r\n\r\n")
        .is_ok()
        && c.read_exact(&mut buf).is_ok()
        && &buf == b"HTTP/1.1 200"
        || &buf == b"HTTP/1.0 200"
}
fn control() {
    let fd = server(8080);
    thread::spawn(move || {
        loop {
            let mut s = client(fd);
            let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
            let mut b = [0; 128];
            let n = s.read(&mut b).unwrap_or_default();
            if b[..n].starts_with(b"TRINE EXIT\n") {
                let _ = s.write_all(b"stopping\n");
                STOP.store(true, Ordering::Release);
                return;
            }
            if b[..n].starts_with(b"GET / ") && online() {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            } else {
                let _ = s.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n");
            }
        }
    });
    relay(8081, 8080);
    let proxy = TcpListener::bind("127.0.0.1:3128").unwrap();
    thread::spawn(move || {
        for input in proxy.incoming().flatten() {
            if OPEN.load(Ordering::Relaxed) >= 24 {
                continue;
            }
            OPEN.fetch_add(1, Ordering::Relaxed);
            thread::spawn(move || {
                let _ = private_proxy(input);
                OPEN.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
}
fn cmd(bin: &str, uid: u32) -> Command {
    let mut c = Command::new(bin);
    c.current_dir("/tmp")
        .uid(uid)
        .gid(uid)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", "/tmp")
        .env("LANG", "C.UTF-8");
    c
}
fn tool(args: &[&str]) {
    assert!(
        Command::new("/bin/busybox")
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}
fn main() {
    assert_eq!(std::process::id(), 1);
    mount_at(c"proc", c"/proc", c"proc", 14);
    if !std::path::Path::new("/dev/vdb").exists() {
        mount_at(c"devtmpfs", c"/dev", c"devtmpfs", 2)
    }
    let _ = fs::create_dir("/dev/shm");
    mount_at(c"tmpfs", c"/dev/shm", c"tmpfs", 6);
    mount_at(c"tmpfs", c"/tmp", c"tmpfs", 6);
    mount_at(c"/dev/vdb", c"/data", c"ext4", 6);
    checked(unsafe { setgroups(0, std::ptr::null()) });
    tool(&["ip", "link", "set", "lo", "up"]);
    tool(&["chmod", "1777", "/tmp", "/dev/shm"]);
    tool(&["chmod", "711", "/data"]);
    if !std::path::Path::new("/data/.owned").exists() {
        tool(&["chown", "-R", "70:70", "/data/pgdata"]);
        tool(&["chmod", "700", "/data/pgdata"]);
        fs::write("/data/.owned", b"1").unwrap();
    }
    tool(&["chmod", "600", "/data/dbpass"]);
    tool(&["mkdir", "-m", "700", "/tmp/pg"]);
    tool(&["chown", "70:70", "/tmp/pg"]);
    let pass = fs::read_to_string("/data/dbpass").unwrap();
    assert!(pass.len() == 48 && pass.bytes().all(|b| b.is_ascii_hexdigit()));
    control();
    let mut pg = cmd("/usr/local/bin/postgres", 70)
        .args([
            "-D",
            "/data/pgdata",
            "-h",
            "127.0.0.1",
            "-k",
            "/tmp/pg",
            "-c",
            "hba_file=/etc/trine-hba",
            "-c",
            "shared_buffers=32MB",
            "-c",
            "max_connections=24",
            "-c",
            "work_mem=2MB",
            "-c",
            "log_min_error_statement=panic",
        ])
        .spawn()
        .unwrap();
    for _ in 0..400 {
        if tcp(5432).is_ok() {
            break;
        }
        assert!(pg.try_wait().unwrap().is_none(), "database exited");
        thread::sleep(Duration::from_millis(50));
    }
    let mut launch = cmd("/usr/bin/miniflux", 65534);
    launch
        .env("GOMAXPROCS", "1")
        .env(
            "DATABASE_URL",
            format!("postgres://miniflux:{pass}@127.0.0.1:5432/miniflux?sslmode=disable"),
        )
        .env("DATABASE_MAX_CONNS", "8")
        .env("LISTEN_ADDR", "127.0.0.1:8080")
        .env("RUN_MIGRATIONS", "1")
        .env("BASE_URL", "http://127.0.0.1:18086/")
        .env("HTTPS_PROXY", "http://127.0.0.1:3128")
        .env("NO_PROXY", "localhost,127.0.0.1")
        .env("FETCHER_ALLOW_PRIVATE_NETWORKS", "0")
        .env("HTTP_CLIENT_TIMEOUT", "25")
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    let count = environment::apply(&mut launch).expect("environment unavailable");
    eprintln!("Configured variables: {count}");
    let mut app = launch.spawn().unwrap();
    while !STOP.load(Ordering::Acquire) {
        if app.try_wait().unwrap().is_some() || pg.try_wait().unwrap().is_some() {
            eprintln!("native service terminated");
            break;
        }
        thread::sleep(Duration::from_millis(150))
    }
    if app.try_wait().unwrap().is_none() {
        unsafe {
            kill(app.id() as i32, 15);
        }
    }
    for _ in 0..50 {
        if app.try_wait().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if app.try_wait().unwrap().is_none() {
        let _ = app.kill();
    }
    let _ = app.wait();
    if pg.try_wait().unwrap().is_none() {
        unsafe {
            kill(pg.id() as i32, 2);
        }
    }
    let _ = pg.wait();
    unsafe {
        sync();
    }
    checked(unsafe { umount(c"/data".as_ptr().cast()) });
    unsafe {
        reboot(0x4321fedc);
    }
    loop {
        thread::park()
    }
}

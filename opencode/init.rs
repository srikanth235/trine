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
    let timeout = Some(Duration::from_secs(180));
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
static REGISTERED: AtomicBool = AtomicBool::new(false);
fn registered(data: &[u8], names: &[String]) -> bool {
    let Ok(response) = serde_json::from_slice::<serde_json::Value>(data) else {
        return false;
    };
    let Some(commands) = response["data"].as_array() else {
        return false;
    };
    names.iter().all(|name| {
        commands
            .iter()
            .any(|c| c["name"].as_str() == Some(name.as_str()))
    })
}
fn check_registry(password: &str, names: &[String]) -> io::Result<bool> {
    use std::process::Stdio;
    let mut child = cmd("/usr/bin/curl", 1000)
        .args([
            "-qfs",
            "--max-time",
            "4",
            "--max-filesize",
            "524288",
            "--noproxy",
            "*",
            "--config",
            "-",
            "http://127.0.0.1:4096/api/command?location%5Bdirectory%5D=%2Fdata%2Fworkspace",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = writeln!(
        child.stdin.take().unwrap(),
        "user = \"opencode:{password}\""
    );
    let output = child.wait_with_output()?;
    sent?;
    Ok(output.status.success() && registered(&output.stdout, names))
}
fn warm_up(password: String) -> io::Result<()> {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir("/etc/opencode/commands") {
        for item in entries {
            let item = item?;
            let name = item.file_name();
            if let Some(s) = name.to_str().and_then(|s| s.strip_suffix(".md")) {
                names.push(s.to_owned());
            }
        }
    }
    thread::spawn(move || {
        while !names.is_empty() {
            if STOP.load(Ordering::Acquire) {
                return;
            }
            if online() && check_registry(password.trim(), &names).unwrap_or(false) {
                break;
            }
            thread::sleep(Duration::from_millis(500));
        }
        REGISTERED.store(true, Ordering::Release);
        relay(8081, 4096);
    });
    Ok(())
}

#[test]
fn command_readiness() {
    let names = ["check-tests".to_owned(), "doc".to_owned()];
    for body in [
        r#"{}"#,
        r#"{"data":[]}"#,
        r#"{"data":[{"name":"doc"},{"name":"check-tests-more","description":"check-tests"}]}"#,
    ] {
        assert!(!registered(body.as_bytes(), &names));
    }
    assert!(registered(
        br#"{"data":[{"name":"doc"},{"name":"check-tests"}]}"#,
        &names
    ));
}
fn online() -> bool {
    let Ok(mut c) = tcp(4096) else { return false };
    let mut buf = [0; 12];
    let _ = c.set_read_timeout(Some(Duration::from_millis(250)));
    c.write_all(b"GET /api/info HTTP/1.1\r\nHost: 127.0.0.1:14096\r\nConnection: close\r\n\r\n")
        .is_ok()
        && c.read_exact(&mut buf).is_ok()
        && matches!(&buf, b"HTTP/1.1 401" | b"HTTP/1.1 200")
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
            if b[..n].starts_with(b"GET / ") && REGISTERED.load(Ordering::Acquire) && online() {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            } else {
                let _ = s.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n");
            }
        }
    });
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
mod environment;

fn install_files() -> io::Result<()> {
    use std::{os::unix::fs::OpenOptionsExt, path::Path};
    let data = environment::fetch(b"CFG1")?;
    if data.is_empty() {
        return Ok(());
    }
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let root = Path::new("/etc/opencode");
    mount_at(c"tmpfs", c"/etc/opencode", c"tmpfs", 14);
    fs::create_dir(root.join("commands"))?;
    let text = std::str::from_utf8(&data).map_err(|_| invalid())?;
    let mut parts = text.strip_suffix('\0').ok_or_else(invalid)?.split('\0');
    while let Some(path) = parts.next() {
        if path != "opencode.json" {
            let stem = path
                .strip_prefix("commands/")
                .and_then(|s| s.strip_suffix(".md"))
                .ok_or_else(invalid)?;
            if !(1..=48).contains(&stem.len())
                || !stem
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            {
                return Err(invalid());
            }
        }
        let body = parts.next().ok_or_else(invalid)?;
        let destination = root.join(path);
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o444)
            .open(&destination)?
            .write_all(body.as_bytes())?;
        tool(&["chmod", "444", destination.to_str().ok_or_else(invalid)?]);
    }
    tool(&["chmod", "555", "/etc/opencode", "/etc/opencode/commands"]);
    Ok(())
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
    fs::create_dir_all("/dev/pts").expect("guest terminal directory");
    mount_at(c"devpts", c"/dev/pts", c"devpts", 10);
    let _ = fs::create_dir("/dev/shm");
    mount_at(c"tmpfs", c"/dev/shm", c"tmpfs", 6);
    mount_at(c"tmpfs", c"/tmp", c"tmpfs", 6);
    mount_at(c"/dev/vdb", c"/data", c"ext4", 6);
    checked(unsafe { setgroups(0, std::ptr::null()) });
    tool(&["ip", "link", "set", "lo", "up"]);
    tool(&["chmod", "1777", "/tmp", "/dev/shm"]);
    tool(&["chmod", "711", "/data"]);
    for path in ["/data/home", "/data/workspace"] {
        fs::create_dir_all(path).unwrap();
        tool(&["chown", "1000:1000", path]);
        tool(&["chmod", "700", path]);
    }
    tool(&["chmod", "600", "/data/auth"]);
    let pass = fs::read_to_string("/data/auth").unwrap();
    assert!(pass.trim().len() == 48 && pass.trim().bytes().all(|c| c.is_ascii_hexdigit()));
    install_files().expect("configuration unavailable");
    control();
    let mut c = cmd("/usr/bin/opencode", 1000);
    c.current_dir("/data/workspace")
        .args(["serve", "--hostname", "127.0.0.1", "--port", "4096"])
        .env("HOME", "/data/home")
        .env("USER", "coder")
        .env("SHELL", "/bin/bash")
        .env("OPENCODE_PASSWORD", pass.trim())
        .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
        .env("HTTPS_PROXY", "http://127.0.0.1:3128")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("NODE_EXTRA_CA_CERTS", "/etc/ssl/certs/ca-certificates.crt")
        .env("SSL_CERT_FILE", "/etc/ssl/certs/ca-certificates.crt")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let count = environment::apply(&mut c).expect("environment unavailable");
    eprintln!("OpenCode configured variables: {count}");
    let mut app = c.spawn().expect("could not start OpenCode");
    drop(c);
    warm_up(pass).expect("command registration");
    while !STOP.load(Ordering::Acquire) && app.try_wait().unwrap().is_none() {
        thread::sleep(Duration::from_millis(120))
    }
    unsafe {
        kill(-1, 15);
    }
    for _ in 0..60 {
        if app.try_wait().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    unsafe {
        kill(-1, 9);
    }
    let status = app.wait().unwrap();
    eprintln!("OpenCode stopped ({status})");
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

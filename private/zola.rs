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
    fn setsockopt(fd: i32, level: i32, option: i32, value: *const c_void, len: u32) -> i32;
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
fn read(s: &str) -> String {
    fs::read_to_string(s).unwrap_or_else(|e| panic!("{s} {e}"))
}
fn store(path: &str, s: &str) {
    let mut f = fs::File::create("/data/.next").unwrap();
    f.write_all(s.as_bytes()).unwrap();
    f.sync_all().unwrap();
    fs::rename("/data/.next", path).unwrap();
    fs::File::open("/data").unwrap().sync_all().unwrap();
}
fn web() {
    let proc = read("/proc/self/status");
    for (key, val) in [
        ("Uid:", "65534"),
        ("Gid:", "65534"),
        ("CapEff:", "0000000000000000"),
    ] {
        let record = proc.lines().find(|l| l.starts_with(key)).unwrap();
        assert!(record.split_whitespace().skip(1).all(|x| x == val));
    }
    let mounts = read("/proc/mounts");
    assert!(mounts.lines().any(|l| l.contains(" / ext4 ro,")) && !mounts.contains("virtiofs"));
    assert!(mounts.contains("/dev/vdb /data ext4 rw,"));
    assert!(
        !read("/proc/partitions")
            .split_whitespace()
            .any(|f| f == "vdc")
    );
    assert!(
        read("/proc/net/dev")
            .lines()
            .skip(2)
            .all(|l| l.trim_start().starts_with("lo:"))
    );
    let id = read("/proc/sys/kernel/random/boot_id").trim().to_string();
    if !std::path::Path::new("/data/owner").try_exists().unwrap() {
        store("/data/owner", &id);
    }
    let owner = read("/data/owner");
    let seen = match fs::read_to_string("/data/boots") {
        Ok(v) => v.parse::<u32>().unwrap(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
        Err(e) => panic!("{e}"),
    } + 1;
    store("/data/boots", &seen.to_string());
    let mut page = fs::read_to_string("/data/index.html")
        .unwrap_or_else(|_| include_str!("site/public/index.html").to_string());
    let fd = checked(unsafe { socket(40, 1, 0) });
    let a = VmAddr {
        family: 40,
        reserved: 0,
        port: 8080,
        cid: u32::MAX,
        flags: 0,
        pad: [0; 3],
    };
    checked(unsafe { bind(fd, &a, size_of::<VmAddr>() as u32) });
    checked(unsafe { listen(fd, 12) });
    let mut payload = Vec::<u8>::new();
    println!("TRINE ready {owner} {seen} boot={id}");
    loop {
        let client = checked(unsafe { accept(fd, std::ptr::null_mut(), std::ptr::null_mut()) });
        let mut f = unsafe { fs::File::from_raw_fd(client) };
        let tv = [3i64, 0];
        for opt in [20, 21] {
            unsafe {
                setsockopt(client, 1, opt, tv.as_ptr().cast(), 16);
            }
        }
        let mut buf = [0u8; 2048];
        let mut len = 0;
        while len < buf.len() && !buf[..len].contains(&b'\n') {
            match f.read(&mut buf[len..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => len += n,
            }
        }
        let req = buf[..len].split(|&x| x == b'\n').next().unwrap();
        if req == b"TRINE PUBLISH" {
            let rest = &buf[req.len() + 1..len];
            let mut stream = rest.chain(&mut f);
            let mut header = [0u8; 4];
            if stream.read_exact(&mut header).is_err() {
                continue;
            }
            let count = u32::from_be_bytes(header) as usize;
            if !(1..=32768).contains(&count) {
                continue;
            }
            let mut data = vec![0; count];
            if stream.read_exact(&mut data).is_err() {
                continue;
            }
            if let Ok(content) = String::from_utf8(data) && content.to_ascii_lowercase().starts_with("<!doctype html>") {
                store("/data/index.html", &content);
                page = content;
                let _ = f.write_all(b"published\n");
            }
            continue;
        }
        let (code, content) = match req {
            b"GET /health HTTP/1.0\r" | b"GET /health HTTP/1.1\r" => ("200 OK","ready"),
            b"GET / HTTP/1.1\r" | b"GET / HTTP/1.0\r" => ("200 OK", page.as_str()),
            b"TRINE TOUCH" => {
                payload.resize(32 * 1024 * 1024, 0x5a);
                std::hint::black_box(&payload);
                ("200 OK", "touched")
            }
            b"TRINE EXIT" => {
                let _ = f.write_all(b"stopping\n");
                return;
            }
            _ => ("404 Not Found", "Unknown request"),
        };
        let _ = write!(
            f,
            "HTTP/1.1 {code}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nX-Trine-Owner: {owner}\r\nX-Trine-Boot: {id}\r\nX-Trine-Count: {seen}\r\nX-Trine-Touched: {}\r\nConnection: close\r\n\r\n{content}",
            content.len(),
            payload.len()
        );
    }
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("web") {
        web();
        return;
    }
    assert_eq!(std::process::id(), 1);
    assert_eq!(read("/guest-id").trim(), "trine-native-lab");
    mount_at(c"proc", c"/proc", c"proc", 14);
    if !std::path::Path::new("/dev/vda").exists() {
        mount_at(c"devtmpfs", c"/dev", c"devtmpfs", 2);
    }
    mount_at(c"/dev/vdb", c"/data", c"ext4", 14);
    checked(unsafe { chown(c"/data".as_ptr().cast(), 65534, 65534) });
    checked(unsafe { setgroups(0, std::ptr::null()) });
    println!(
        "TRINE {} {}",
        read("/proc/sys/kernel/osrelease").trim(),
        read("/proc/meminfo").lines().next().unwrap()
    );
    let ok = Command::new("/init")
        .arg("web")
        .env_clear()
        .uid(65534)
        .gid(65534)
        .status()
        .unwrap()
        .success();
    checked(unsafe { umount(c"/data".as_ptr().cast()) });
    println!("TRINE exit={ok}");
    thread::sleep(Duration::from_millis(120));
    unsafe {
        reboot(0x4321fedc);
    }
    loop {
        thread::park();
    }
}

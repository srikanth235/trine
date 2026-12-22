use super::*;
use std::net::{Ipv4Addr, TcpListener, ToSocketAddrs, UdpSocket};
const MAIL: &str = "mail.trine.home.arpa";
const IP: [u8; 4] = [127, 77, 0, 4];
unsafe extern "C" {
    fn connect(fd: i32, addr: *const VmAddr, len: u32) -> i32;
}

fn host(request: u8) -> io::Result<UnixStream> {
    let fd = unsafe { socket(40, 1 | 0x80000, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut stream = unsafe { UnixStream::from_raw_fd(fd) };
    let addr = VmAddr {
        family: 40,
        reserved: 0,
        port: 8590,
        cid: 2,
        flags: 0,
        pad: [0; 3],
    };
    if unsafe { connect(fd, &addr, size_of::<VmAddr>() as u32) } != 0 {
        return Err(io::Error::last_os_error());
    }
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(&[request])?;
    let mut result = [0];
    stream.read_exact(&mut result)?;
    if result != [1] {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(stream)
}
fn dns(q: &[u8]) -> Option<Vec<u8>> {
    if q.len() < 17 || q[2] & 0xf8 != 0 || q[4..6] != [0, 1] {
        return None;
    }
    let mut offset = 12;
    let mut labels = vec![];
    loop {
        let n = *q.get(offset)? as usize;
        offset += 1;
        if n == 0 {
            break;
        }
        if n > 63 || offset + n > 267 {
            return None;
        }
        labels.push(std::str::from_utf8(q.get(offset..offset + n)?).ok()?);
        offset += n;
    }
    let end = offset + 4;
    let question = q.get(offset..end)?;
    if question[2..] != [0, 1] {
        return None;
    }
    let known = labels.join(".").eq_ignore_ascii_case(MAIL) && host(b'D').is_ok();
    let found = known && question[..2] == [0, 1];
    let mut reply = q[..end].to_vec();
    reply[2] = 0x85;
    reply[3] = if known { 0 } else { 3 };
    reply[6..12].fill(0);
    if found {
        reply[7] = 1;
        reply.extend([192, 12, 0, 1, 0, 1, 0, 0, 0, 0, 0, 4]);
        reply.extend(IP);
    }
    Some(reply)
}
pub fn start() {
    let dns_sock = UdpSocket::bind((Ipv4Addr::new(127, 0, 0, 53), 53)).unwrap();
    let server = TcpListener::bind((Ipv4Addr::from(IP), 587)).unwrap();
    checked(unsafe { setgid(1000) });
    checked(unsafe { setuid(1000) });
    thread::spawn(move || {
        let mut buf = [0; 512];
        while let Ok((n, peer)) = dns_sock.recv_from(&mut buf) {
            if let Some(reply) = dns(&buf[..n]) {
                let _ = dns_sock.send_to(&reply, peer);
            }
        }
    });
    for incoming in server.incoming().flatten() {
        if OPEN.load(Ordering::Relaxed) >= 8 {
            continue;
        }
        if let Ok(mut route) = host(b'S') {
            OPEN.fetch_add(1, Ordering::Relaxed);
            thread::spawn(move || {
                let _ = route.set_read_timeout(Some(Duration::from_secs(90)));
                let _ = incoming.set_read_timeout(Some(Duration::from_secs(90)));
                let mut up = incoming;
                if let (Ok(mut down), Ok(mut send)) = (up.try_clone(), route.try_clone()) {
                    let copy = thread::spawn(move || {
                        let _ = io::copy(&mut up, &mut send);
                        let _ = send.shutdown(Shutdown::Write);
                    });
                    let _ = io::copy(&mut route, &mut down);
                    let _ = down.shutdown(Shutdown::Both);
                    let _ = copy.join();
                }
                OPEN.fetch_sub(1, Ordering::Relaxed);
            });
        }
    }
}
unsafe extern "C" {
    fn setgid(gid: u32) -> i32;
    fn setuid(uid: u32) -> i32;
}
fn secret() -> io::Result<String> {
    let mut bytes = [0; 64];
    host(b'K')?.read_exact(&mut bytes)?;
    if !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(String::from_utf8(bytes.to_vec()).unwrap())
}
pub fn configure(cmd: &mut Command) {
    if let Ok(key) = secret() {
        let cfg = fs::read_to_string("/data/app.ini").unwrap();
        let mut result = String::new();
        let mut in_mailer = false;
        for line in cfg.lines() {
            if line.starts_with('[') {
                in_mailer = line.trim() == "[mailer]";
            }
            if !in_mailer {
                result.push_str(line);
                result.push('\n');
            }
        }
        result.push_str(&format!("[mailer]\nENABLED = true\nPROTOCOL = smtp+starttls\nSMTP_ADDR = {MAIL}\nSMTP_PORT = 587\nUSER = forgejo@trine.home.arpa\nFROM = forgejo@trine.home.arpa\nPASSWD = {key}\nSKIP_VERIFY = true\n"));
        let mut config = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open("/tmp/mailer.ini")
            .unwrap();
        config.write_all(result.as_bytes()).unwrap();
        *cmd = as_user("/usr/bin/forgejo");
        cmd.args(["--work-path", "/data", "--config", "/tmp/mailer.ini"]);
    }
}
use std::os::unix::fs::OpenOptionsExt;
pub fn check() -> &'static str {
    let dns = (MAIL, 587)
        .to_socket_addrs()
        .is_ok_and(|mut rows| rows.any(|s| s.ip() == Ipv4Addr::from(IP)));
    if !dns {
        return if host(b'D').is_ok() {
            "dns-failed"
        } else {
            "denied"
        };
    }
    let Ok(key) = secret() else {
        return "key-failed";
    };
    let mut cmd = as_user("/usr/bin/curl");
    cmd.args([
        "-qsS",
        "--max-time",
        "10",
        "--ssl-reqd",
        "--insecure",
        "--config",
        "-",
        "--request",
        "NOOP",
        "smtp://mail.trine.home.arpa:587/",
    ]);
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return "curl-failed";
    };
    let _ = writeln!(
        child.stdin.take().unwrap(),
        "user = \"forgejo@trine.home.arpa:{key}\""
    );
    if child.wait().is_ok_and(|s| s.success()) {
        "authenticated"
    } else {
        "smtp-failed"
    }
}

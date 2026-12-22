use std::{
    fs,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Duration,
};
static OPEN: AtomicUsize = AtomicUsize::new(0);
fn source(s: &UnixStream, models: bool) -> io::Result<bool> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if result != 0 || cred.pid <= 0 || len as usize != size_of::<libc::ucred>() {
        return Ok(false);
    }
    Ok(fs::read_to_string(format!("/proc/{}/cgroup", cred.pid))?
        .lines()
        .any(|l| {
            l.starts_with("0::/")
                && l.ends_with(if models {
                    "/trine-vm@6.service"
                } else {
                    "/trine-vm@5.service"
                })
        }))
}

use std::net::{Ipv4Addr, TcpStream, ToSocketAddrs};
fn public(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}
fn authority(line: &str) -> Option<&str> {
    let line = line.strip_prefix("CONNECT ")?;
    let host = line
        .strip_suffix(" HTTP/1.1")
        .or_else(|| line.strip_suffix(" HTTP/1.0"))?
        .strip_suffix(":443")?;
    let valid = host.len() <= 253
        && host.contains('.')
        && !host.ends_with(".local")
        && !host.ends_with(".arpa")
        && host
            .rsplit('.')
            .next()?
            .bytes()
            .any(|c| c.is_ascii_alphabetic())
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        });
    valid.then_some(host)
}
fn target(name: &str) -> io::Result<TcpStream> {
    let ips = (format!("{name}."), 443)
        .to_socket_addrs()?
        .filter(|s| s.is_ipv4())
        .collect::<Vec<_>>();
    if ips.is_empty()
        || !ips
            .iter()
            .all(|ip| matches!(ip.ip(),std::net::IpAddr::V4(v) if public(v)))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    for ip in ips.iter().take(2) {
        if let Ok(s) = TcpStream::connect_timeout(ip, Duration::from_secs(6)) {
            return Ok(s);
        }
    }
    Err(io::ErrorKind::NotConnected.into())
}
fn provider(host: &str) -> bool {
    matches!(
        host,
        "api.openai.com"
            | "api.anthropic.com"
            | "generativelanguage.googleapis.com"
            | "openrouter.ai"
            | "opencode.ai"
            | "models.dev"
    )
}
#[test]
fn model_scope() {
    assert!(provider("api.openai.com"));
    assert!(!provider("api.openai.com.example.org"));
    assert!(!provider("example.org"));
}
fn handle(mut guest: UnixStream, models: bool) -> io::Result<()> {
    if !source(&guest, models)? {
        return Ok(());
    }
    let timeout = Some(Duration::from_secs(5));
    guest.set_read_timeout(timeout)?;
    guest.set_write_timeout(timeout)?;
    let mut buf = Vec::with_capacity(512);
    let mut byte = [0];
    let start = std::time::Instant::now();
    while !buf.ends_with(b"\r\n\r\n") {
        if buf.len() >= 8192 || start.elapsed() > Duration::from_secs(6) {
            return Ok(());
        }
        guest.read_exact(&mut byte)?;
        buf.push(byte[0])
    }
    let dest = std::str::from_utf8(&buf)
        .ok()
        .and_then(|h| h.lines().next())
        .and_then(authority)
        .filter(|h| !models || provider(h));
    let Some(upstream) = dest.and_then(|v| target(v).ok()) else {
        guest.write_all(
            b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        )?;
        return Ok(());
    };
    guest.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    let (idle, limits) = policy(models);
    trine_control::relay::run(guest, upstream, idle, limits)
}
/// How long a tunnel may be idle, and how much it may carry up and down.
/// Agents resend the whole conversation on each turn over one kept connection, so model
/// tunnels have no size limit. Feeds are small.
fn policy(models: bool) -> (Duration, (u64, u64)) {
    if models {
        (Duration::from_secs(165), (u64::MAX, u64::MAX))
    } else {
        (Duration::from_secs(45), (2 << 20, 32 << 20))
    }
}
#[test]
fn proxy_scope() {
    assert_eq!(
        authority("CONNECT blog.rust-lang.org:443 HTTP/1.1"),
        Some("blog.rust-lang.org")
    );
    for host in [
        "127.0.0.1:443",
        "localhost:443",
        "example.com:25",
        "x.home.arpa:443",
        "a.local:443",
        "x@a.org:443",
        "[::1]:443",
    ] {
        assert!(authority(&format!("CONNECT {host} HTTP/1.1")).is_none())
    }
    for ip in [
        "0.0.0.0",
        "10.0.0.1",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.2.4",
        "192.168.1.1",
        "100.64.9.1",
        "224.10.0.1",
        "198.19.0.1",
        "192.0.2.1",
        "255.255.255.255",
    ] {
        assert!(!public(ip.parse().unwrap()))
    }
    assert!(public(Ipv4Addr::new(1, 1, 1, 1)))
}
fn main() -> io::Result<()> {
    let models = std::env::args().nth(1).as_deref() == Some("--models");
    for guest in trine_control::listener()?.incoming().flatten() {
        if OPEN.load(Ordering::Relaxed) >= 16 {
            continue;
        }
        OPEN.fetch_add(1, Ordering::Relaxed);
        thread::spawn(move || {
            let _ = handle(guest, models);
            OPEN.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}

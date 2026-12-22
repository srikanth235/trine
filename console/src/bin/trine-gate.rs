use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Duration,
};
static OPEN: AtomicUsize = AtomicUsize::new(0);
fn source(s: &UnixStream) -> io::Result<bool> {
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
        .any(|l| l.starts_with("0::/") && l.ends_with("/trine-vm@3.service")))
}
fn handle(mut guest: UnixStream) -> Result<(), Box<dyn std::error::Error>> {
    if !source(&guest)? {
        return Ok(());
    }
    guest.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut byte = [0];
    guest.read_exact(&mut byte)?;
    let vault: Value = trine_control::environment::read()?;
    let Some(secret) = vault["smtp"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
    else {
        guest.write_all(&[0])?;
        return Ok(());
    };
    match byte[0] {
        b'D' => guest.write_all(&[1])?,
        b'K' => {
            guest.write_all(&[1])?;
            guest.write_all(secret.as_bytes())?;
        }
        b'S' => {
            let mail = UnixStream::connect("/run/trine-vm-4/submit.sock")?;
            guest.write_all(&[1])?;
            let limits = (u64::MAX, u64::MAX);
            trine_control::relay::run(guest, mail, Duration::from_secs(90), limits)?;
        }
        _ => (),
    }
    Ok(())
}
fn main() -> io::Result<()> {
    for guest in trine_control::listener()?.incoming().flatten() {
        if OPEN.load(Ordering::Relaxed) >= 16 {
            continue;
        }
        OPEN.fetch_add(1, Ordering::Relaxed);
        thread::spawn(move || {
            let _ = handle(guest);
            OPEN.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}

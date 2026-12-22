use std::{
    fs,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::Duration,
};
use trine_control::environment::{self, encode, settings};
fn slot(cgroup: &str) -> Option<u8> {
    (3..=6).find(|id| {
        cgroup
            .lines()
            .any(|s| s.starts_with("0::/") && s.ends_with(&format!("/trine-vm@{id}.service")))
    })
}
fn send(mut stream: UnixStream) -> io::Result<()> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    } != 0
        || cred.pid <= 0
        || len != size_of::<libc::ucred>() as libc::socklen_t
    {
        return Ok(());
    }
    let Some(id) = slot(&fs::read_to_string(format!("/proc/{}/cgroup", cred.pid))?) else {
        return Ok(());
    };
    let timeout = Some(Duration::from_secs(2));
    stream.set_write_timeout(timeout)?;
    stream.set_read_timeout(timeout)?;
    let mut b = [0; 4];
    stream.read_exact(&mut b)?;
    let data = match &b {
        b"ENV1" => encode(&settings(&environment::read()?, id)?),
        b"CFG1" if id == 6 => trine_control::settings::packet(&environment::read()?, id)?,
        _ => return Ok(()),
    };
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(&data)
}
fn main() -> io::Result<()> {
    for client in trine_control::listener()?.incoming().flatten() {
        let _ = send(client);
    }
    Ok(())
}
#[test]
fn identity() {
    assert_eq!(slot("0::/system.slice/trine-vm@6.service"), Some(6));
    for s in [
        "0::/user.slice/test",
        "0::/system.slice/trine-vm@96.service",
        "0::/system.slice/trine-vm@6.service/child",
        "0::/trine-vm@2.service",
    ] {
        assert_eq!(slot(s), None);
    }
}

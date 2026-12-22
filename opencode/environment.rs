use std::{
    io::{self, Read, Write},
    os::{fd::FromRawFd, unix::net::UnixStream},
    process::Command,
    time::Duration,
};
#[repr(C)]
struct Address {
    family: u16,
    reserved: u16,
    port: u32,
    cid: u32,
    flags: u8,
    pad: [u8; 3],
}
unsafe extern "C" {
    fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
    fn connect(fd: i32, addr: *const Address, len: u32) -> i32;
}
pub fn fetch(request: &[u8; 4]) -> io::Result<Vec<u8>> {
    if !std::fs::read_to_string("/proc/cmdline")?
        .split_whitespace()
        .any(|v| v == "trine.env=1")
    {
        return Ok(Vec::new());
    }
    let fd = unsafe { socket(40, 1 | 0x80000, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut s = unsafe { UnixStream::from_raw_fd(fd) };
    let address = Address {
        family: 40,
        reserved: 0,
        port: 8592,
        cid: 2,
        flags: 0,
        pad: [0; 3],
    };
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    if unsafe { connect(fd, &address, size_of::<Address>() as u32) } != 0 {
        return Err(io::Error::last_os_error());
    }
    s.write_all(request)?;
    let mut size = [0; 4];
    s.read_exact(&mut size)?;
    let n = u32::from_be_bytes(size) as usize;
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    if n > 32768 {
        return Err(bad());
    }
    let mut data = vec![0; n];
    s.read_exact(&mut data)?;
    Ok(data)
}
pub fn apply(app: &mut Command) -> io::Result<usize> {
    let data = fetch(b"ENV1")?;
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let mut count = 0;
    for pair in std::str::from_utf8(&data)
        .map_err(|_| bad())?
        .split_terminator('\0')
    {
        let (name, value) = pair.split_once('=').ok_or_else(bad)?;
        if name.is_empty() {
            return Err(bad());
        }
        app.env(name, value);
        count += 1;
    }
    Ok(count)
}

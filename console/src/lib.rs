pub mod environment;
pub mod jobs;
pub mod manifest;
#[path = "../../opencode/relay.rs"]
pub mod relay;
pub mod settings;
pub mod vault;
use std::{
    fs, io,
    os::{fd::FromRawFd, unix::net::UnixListener},
};

pub fn listener() -> io::Result<UnixListener> {
    if std::env::var("LISTEN_FDS").as_deref() != Ok("1")
        || std::env::var("LISTEN_PID").ok() != Some(std::process::id().to_string())
    {
        return Err(io::Error::other("requires a systemd socket"));
    }
    Ok(unsafe { UnixListener::from_raw_fd(3) })
}
pub fn read_kib(input: &str, key: &str) -> Option<u64> {
    input.lines().find_map(|line| {
        line.strip_prefix(key)?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}
pub fn mem() -> io::Result<(u64, u64)> {
    let text = fs::read_to_string("/proc/meminfo")?;
    let get = |key| read_kib(&text, key).ok_or(io::Error::other("missing memory counter"));
    Ok((get("MemTotal:")?, get("MemAvailable:")?))
}
/// Identifies this boot, so work left behind by a power cut can be told apart from live work.
pub fn boot_id() -> io::Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned())
}
pub const JOB_BOOT: &str = "/var/lib/trine-control/job-boot";
pub fn valid(id: u8) -> bool {
    (1..=16).contains(&id)
}
#[test]
fn proportional_memory() {
    assert_eq!(
        read_kib("Rss: 512 kB\nPss: 256 kB\nPss_Anon: 12 kB", "Pss:"),
        Some(256)
    );
    assert_eq!(read_kib("Pss_Anon: 10 kB", "Pss:"), None);
}

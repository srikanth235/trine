use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};
use trine_control::manifest::{Manifest, Profile};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
fn connect(id: u8) -> io::Result<UnixStream> {
    let s = UnixStream::connect(format!("/run/trine-vm-{id}/http.sock"))?;
    let timeout = Some(Duration::from_secs(5));
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    Ok(s)
}
fn validate(page: &[u8]) -> Result {
    if page.len() > 32768
        || !page
            .get(..15)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"<!doctype html>"))
    {
        return Err("Expected a Zola index page up to 32 KiB".into());
    }
    std::str::from_utf8(page)?;
    Ok(())
}
fn main() -> Result {
    let id = env::args()
        .nth(1)
        .ok_or("Missing VM number")?
        .parse::<u8>()?;
    let mut page = Vec::new();
    io::stdin().take(32769).read_to_end(&mut page)?;
    validate(&page)?;
    let lock = File::open("/var/lib/trine-control/operations.lock")?;
    lock.try_lock()?;
    if !trine_control::valid(id)
        || matches!(id, 3 | 4)
        || !Manifest::load()?
            .app(id)
            .is_some_and(|a| a.profile == Profile::Zola)
    {
        return Err("Choose a Zola VM listed in Apps".into());
    }
    let mut s = connect(id)?;
    s.write_all(b"TRINE PUBLISH\n")?;
    s.write_all(&(page.len() as u32).to_be_bytes())?;
    s.write_all(&page)?;
    let mut response = [0; 10];
    s.read_exact(&mut response)?;
    if &response != b"published\n" {
        return Err("Missing publish acknowledgment".into());
    }
    drop(s);
    let mut s = connect(id)?;
    s.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
    let mut data = String::new();
    s.take(36865).read_to_string(&mut data)?;
    let (headers, body) = data
        .split_once("\r\n\r\n")
        .ok_or("Invalid guest response")?;
    if data.len() > 36864 || !headers.starts_with("HTTP/1.1 200 ") || body.as_bytes() != page {
        return Err("Published page differs from the rendered page".into());
    }
    println!(
        "Published and verified {} bytes on Zola VM {id}.",
        page.len()
    );
    Ok(())
}
#[test]
fn only_bounded_html() {
    assert!(validate(b"<!DOCTYPE html>hello").is_ok());
    assert!(validate(b"<!doctype html>\xff").is_err());
    assert!(validate(b"").is_err());
    let mut page = b"<!doctype html>".to_vec();
    page.resize(32769, b' ');
    assert!(validate(&page).is_err());
}

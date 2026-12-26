//! Fixed loopback destination. No proxy configuration, DNS, redirects, shell
//! commands, remote response bodies or problem details cross this boundary.
use super::Dispatch;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};

pub struct Endpoint {
    port: u16,
    path: String,
    pub(super) fingerprint: [u8; 32],
}

impl Endpoint {
    /// The service account must own the file. Only the owner supplies a route.
    pub fn load(path: &Path) -> Option<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let metadata = file.metadata().ok()?;
        // SAFETY: geteuid takes no arguments and cannot fail.
        let owner = unsafe { libc::geteuid() };
        if metadata.uid() != owner || !metadata.is_file() || metadata.mode() & 0o077 != 0 {
            return None;
        }
        let mut url = String::new();
        file.take(1025).read_to_string(&mut url).ok()?;
        if url.len() > 1024 {
            return None;
        }
        Self::parse(url.strip_suffix('\n').unwrap_or(&url))
    }

    fn parse(url: &str) -> Option<Self> {
        let (port, path) = url.strip_prefix("http://127.0.0.1:")?.split_once('/')?;
        let number: u16 = port.parse().ok()?;
        if number < 1024
            || port != number.to_string()
            || path.starts_with('/')
            || path.split('/').any(|part| matches!(part, "." | ".."))
            || !path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
        {
            return None;
        }
        Some(Self {
            port: number,
            path: format!("/{path}"),
            fingerprint: Sha256::digest(url.as_bytes()).into(),
        })
    }

    /// Never forward the scope or receiver response. A 2xx receipt only proves
    /// the local service accepted the event.
    pub fn send(&self, work: &Dispatch, observer: bool) -> bool {
        if self.fingerprint != work.destination
            || work.token.len() != 32
            || !work.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return false;
        }
        let body = json!({
            "source": if observer { "observer" } else { "server" },
            "id": work.token,
            "event": work.kind,
            "incident": work.incident,
            "at": work.at,
        })
        .to_string();
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nContent-Type: application/json\r\nIdempotency-Key: {}\r\nContent-Length: {}\r\n\r\n{}",
            self.path,
            self.port,
            work.token,
            body.len(),
            body
        );
        self.post(request.as_bytes()).unwrap_or(false)
    }

    fn post(&self, mut bytes: &[u8]) -> io::Result<bool> {
        let budget = Duration::from_secs(2);
        let began = Instant::now();
        let remaining = || {
            budget
                .checked_sub(began.elapsed())
                .ok_or(io::ErrorKind::TimedOut)
        };
        let address = (Ipv4Addr::LOCALHOST, self.port).into();
        let mut stream = TcpStream::connect_timeout(&address, budget)?;
        while !bytes.is_empty() {
            stream.set_write_timeout(Some(remaining()?))?;
            let n = stream.write(bytes)?;
            if n == 0 {
                return Ok(false);
            }
            bytes = &bytes[n..];
        }
        // Cap response headers and use a cumulative deadline even when a
        // local process sends one byte at a time.
        let mut headers = [0; 4096];
        let mut used = 0;
        while used < headers.len() {
            stream.set_read_timeout(Some(remaining()?))?;
            let n = stream.read(&mut headers[used..])?;
            if n == 0 {
                return Ok(false);
            }
            used += n;
            let reply = &headers[..used];
            if reply.windows(4).any(|s| s == b"\r\n\r\n") {
                return Ok(matches!(reply.get(..9), Some(b"HTTP/1.1 " | b"HTTP/1.0 "))
                    && reply.get(9) == Some(&b'2')
                    && reply
                        .get(10..12)
                        .is_some_and(|s| s.iter().all(u8::is_ascii_digit))
                    && matches!(reply.get(12), Some(b' ' | b'\r')));
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_loopback_http_hooks_are_accepted() {
        assert!(Endpoint::parse("http://127.0.0.1:8080/alerts").is_some());
        for url in [
            "http://localhost:8080/alerts",
            "http://127.0.0.1:80/alerts",
            "http://127.0.0.1:8080/a/../b",
            "http://127.0.0.1:8080/a\r\nHost: elsewhere",
            "http://127.0.0.1:8080//example.org/path",
            "http://127.0.0.1:8080@elsewhere/path",
            "https://example.org/alerts",
        ] {
            assert!(Endpoint::parse(url).is_none());
        }
    }
}

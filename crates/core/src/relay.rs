//! Copies bytes both ways between two sockets. The host's proxy and the guest share it.
use std::{
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::unix::net::UnixStream,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

/// Long enough for programs that keep a quiet connection open, such as mail clients.
pub const IDLE: Duration = Duration::from_secs(3600);

/// What setting a time limit on a socket came to. macOS refuses one on a socket that is closed both ways.
/// Nothing waits there any more, but what has arrived can still be read.
pub fn limited(set: io::Result<()>) -> io::Result<()> {
    match set {
        Err(e) if cfg!(target_os = "macos") && e.kind() == ErrorKind::InvalidInput => Ok(()),
        set => set,
    }
}
/// Whether to try again to connect to a socket on this computer, after having waited that long: only a
/// few connections can wait there until they are taken in. macOS says the same when nobody listens.
pub fn full(e: &io::Error, waited: Duration) -> bool {
    match e.kind() {
        ErrorKind::WouldBlock => waited < Duration::from_secs(10),
        ErrorKind::ConnectionRefused if cfg!(target_os = "macos") => {
            waited < Duration::from_secs(1)
        }
        _ => false,
    }
}

pub trait Socket: Read + Write + Send + Sized {
    fn twin(&self) -> io::Result<Self>;
    fn read_limit(&self, wait: Duration) -> io::Result<()>;
    fn write_limit(&self, wait: Duration) -> io::Result<()>;
    fn close(&self, how: Shutdown) -> io::Result<()>;
}
macro_rules! socket {
    ($kind:ty) => {
        impl Socket for $kind {
            fn twin(&self) -> io::Result<Self> {
                self.try_clone()
            }
            fn read_limit(&self, wait: Duration) -> io::Result<()> {
                limited(self.set_read_timeout(Some(wait)))
            }
            fn write_limit(&self, wait: Duration) -> io::Result<()> {
                limited(self.set_write_timeout(Some(wait)))
            }
            fn close(&self, how: Shutdown) -> io::Result<()> {
                self.shutdown(how)
            }
        }
    };
}
socket!(TcpStream);
socket!(UnixStream);

/// When either direction last moved a byte. A quiet upload is normal while a long answer
/// streams down, so the connection is idle only when both directions are.
struct Clock {
    start: Instant,
    last: AtomicU64,
    idle: Duration,
}
impl Clock {
    fn moved(&self) {
        let now = self.start.elapsed().as_millis() as u64;
        self.last.fetch_max(now, Ordering::Relaxed);
    }
    fn left(&self) -> io::Result<Duration> {
        let end = Duration::from_millis(self.last.load(Ordering::Relaxed)) + self.idle;
        end.checked_sub(self.start.elapsed())
            .map(|left| left.max(Duration::from_millis(1)))
            .ok_or(ErrorKind::TimedOut.into())
    }
}
/// Returns `Ok` at a real end of input, or when `to` takes no more. Other errors and idleness are
/// `Err`.
fn pump(from: &mut impl Socket, to: &mut impl Socket, clock: &Clock) -> io::Result<()> {
    let waiting = |e: &io::Error| {
        matches!(
            e.kind(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
        )
    };
    let mut buf = [0; 16384];
    loop {
        from.read_limit(clock.left()?)?;
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if waiting(&e) => continue,
            Err(e) => return Err(e),
        };
        clock.moved();
        let mut rest = &buf[..n];
        while !rest.is_empty() {
            to.write_limit(clock.left()?)?;
            match to.write(rest) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => {
                    clock.moved();
                    rest = &rest[n..]
                }
                Err(e) if waiting(&e) => (),
                // It wants no more, but may have answered already. The other direction finds out.
                Err(e)
                    if matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset) =>
                {
                    return from.close(Shutdown::Read);
                }
                Err(e) => return Err(e),
            }
        }
    }
}
/// Relays until both sides finish. One side ending passes its end on and lets the other finish.
/// Anything else closes both at once, so neither peer mistakes a cut stream for a complete one.
pub fn run<A: Socket, B: Socket>(mut a: A, mut b: B, idle: Duration) -> io::Result<()> {
    let clock = Clock {
        start: Instant::now(),
        last: AtomicU64::new(0),
        idle,
    };
    let (mut a_in, mut b_out) = (a.twin()?, b.twin()?);
    thread::scope(|s| {
        let clock = &clock;
        let upload = thread::Builder::new()
            .spawn_scoped(s, move || one_way(&mut a_in, &mut b_out, clock))?;
        let received = one_way(&mut b, &mut a, clock);
        let sent = upload
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("Relay stopped")));
        sent.and(received)
    })
}
fn one_way(from: &mut impl Socket, to: &mut impl Socket, clock: &Clock) -> io::Result<()> {
    let result = pump(from, to, clock);
    if result.is_ok() {
        let _ = to.close(Shutdown::Write);
    } else {
        let _ = from.close(Shutdown::Both);
        let _ = to.close(Shutdown::Both);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::{JoinHandle, sleep};
    const IDLE: Duration = Duration::from_millis(300);

    fn relayed() -> (UnixStream, UnixStream, JoinHandle<io::Result<()>>) {
        let (client, a) = UnixStream::pair().unwrap();
        let (b, server) = UnixStream::pair().unwrap();
        for s in [&client, &server] {
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        (client, server, thread::spawn(move || run(a, b, IDLE)))
    }
    #[test]
    fn quiet_upload_keeps_a_long_answer_open() {
        let (mut client, mut server, relay) = relayed();
        client.write_all(b"ask").unwrap();
        server.read_exact(&mut [0; 3]).unwrap();
        for _ in 0..12 {
            sleep(IDLE / 4);
            server.write_all(b".").unwrap();
            client.read_exact(&mut [0]).unwrap();
        }
        // Three idle limits later the request side is still open.
        server.set_nonblocking(true).unwrap();
        assert_eq!(
            server.read(&mut [0]).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        server.set_nonblocking(false).unwrap();
        client.write_all(b"more").unwrap();
        server.read_exact(&mut [0; 4]).unwrap();
        drop((client, server));
        let _ = relay.join().unwrap();
    }
    #[test]
    fn end_of_input_lets_the_answer_finish() {
        let (mut client, mut server, relay) = relayed();
        client.write_all(b"ask").unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut text = String::new();
        server.read_to_string(&mut text).unwrap();
        assert_eq!(text, "ask");
        server.write_all(b"answer").unwrap();
        drop(server);
        text.clear();
        client.read_to_string(&mut text).unwrap();
        assert_eq!(text, "answer");
        relay.join().unwrap().unwrap();
    }
    #[test]
    fn an_answer_before_the_end_of_the_question_arrives() {
        for _ in 0..200 {
            let (mut client, mut server, relay) = relayed();
            server.write_all(b"too long").unwrap();
            drop(server);
            let _ = client.write_all(&[0; 1000]);
            let mut text = String::new();
            client.read_to_string(&mut text).unwrap();
            assert_eq!(text, "too long");
            drop(client);
            let _ = relay.join().unwrap();
        }
    }
    #[test]
    fn idle_closes_both_ends() {
        let (mut client, mut server, relay) = relayed();
        let start = Instant::now();
        assert_eq!(
            relay.join().unwrap().unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        assert!(start.elapsed() >= IDLE);
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
        assert!(server.write_all(b"late").is_err());
    }
    #[test]
    fn a_stuck_reader_counts_as_idle() {
        let (mut client, _server, relay) = relayed();
        client
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        while client.write_all(&[0; 65536]).is_ok() {}
        assert!(relay.join().unwrap().is_err());
    }
    #[test]
    fn large_transfers_arrive_whole() {
        let data = (0..40_000_000u32)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>();
        let sent = data.clone();
        // Keep allocation and the 40 MB comparison outside the relay's idle
        // window. On a busy machine either can outlast the test timeout.
        let mut got = vec![0; data.len()];
        let (mut client, mut server, relay) = relayed();
        let upload = thread::spawn(move || {
            client.write_all(&sent).unwrap();
            client
        });
        server.read_exact(&mut got).unwrap();
        drop((upload.join().unwrap(), server));
        relay.join().unwrap().unwrap();
        assert!(got == data);
    }
}

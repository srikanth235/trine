//! Copies bytes both ways between two sockets. The proxies on the Pi and in the guests share it.
use std::{
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::unix::net::UnixStream,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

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
                self.set_read_timeout(Some(wait))
            }
            fn write_limit(&self, wait: Duration) -> io::Result<()> {
                self.set_write_timeout(Some(wait))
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
/// Returns `Ok` only at a real end of input. Errors, idleness and the byte limit are all `Err`.
fn pump(from: &mut impl Socket, to: &mut impl Socket, limit: u64, clock: &Clock) -> io::Result<()> {
    let waiting = |e: &io::Error| {
        matches!(
            e.kind(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
        )
    };
    let mut buf = [0; 16384];
    let mut total = 0;
    loop {
        from.read_limit(clock.left()?)?;
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if waiting(&e) => continue,
            Err(e) => return Err(e),
        };
        clock.moved();
        total += n as u64;
        if total > limit {
            return Err(ErrorKind::QuotaExceeded.into());
        }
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
                Err(e) => return Err(e),
            }
        }
    }
}
/// Relays until both sides finish. One side ending passes its end on and lets the other finish.
/// Anything else closes both at once, so neither peer mistakes a cut stream for a complete one.
/// `up` and `down` cap the bytes from `a` to `b` and from `b` to `a`.
pub fn run<A: Socket, B: Socket>(
    mut a: A,
    mut b: B,
    idle: Duration,
    (up, down): (u64, u64),
) -> io::Result<()> {
    let clock = Clock {
        start: Instant::now(),
        last: AtomicU64::new(0),
        idle,
    };
    let (mut a_in, mut b_out) = (a.twin()?, b.twin()?);
    thread::scope(|s| {
        let clock = &clock;
        let upload = thread::Builder::new()
            .spawn_scoped(s, move || one_way(&mut a_in, &mut b_out, up, clock))?;
        let received = one_way(&mut b, &mut a, down, clock);
        let sent = upload
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("Relay stopped")));
        sent.and(received)
    })
}
fn one_way(
    from: &mut impl Socket,
    to: &mut impl Socket,
    limit: u64,
    clock: &Clock,
) -> io::Result<()> {
    let result = pump(from, to, limit, clock);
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
    const ANY: (u64, u64) = (u64::MAX, u64::MAX);

    fn relayed(limits: (u64, u64)) -> (UnixStream, UnixStream, JoinHandle<io::Result<()>>) {
        let (client, a) = UnixStream::pair().unwrap();
        let (b, server) = UnixStream::pair().unwrap();
        for s in [&client, &server] {
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        (
            client,
            server,
            thread::spawn(move || run(a, b, IDLE, limits)),
        )
    }
    #[test]
    fn quiet_upload_keeps_a_long_answer_open() {
        let (mut client, mut server, relay) = relayed(ANY);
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
        let (mut client, mut server, relay) = relayed(ANY);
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
    fn idle_closes_both_ends() {
        let (mut client, mut server, relay) = relayed(ANY);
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
        let (mut client, _server, relay) = relayed(ANY);
        client
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        while client.write_all(&[0; 65536]).is_ok() {}
        assert!(relay.join().unwrap().is_err());
    }
    #[test]
    fn limit_closes_both_ends() {
        let (mut client, mut server, relay) = relayed((1000, u64::MAX));
        client.write_all(&[1; 1000]).unwrap();
        server.read_exact(&mut [0; 1000]).unwrap();
        client.write_all(&[1]).unwrap();
        assert_eq!(
            relay.join().unwrap().unwrap_err().kind(),
            ErrorKind::QuotaExceeded
        );
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
        assert!(server.write_all(b"late").is_err());
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
    }
    #[test]
    fn large_transfers_arrive_whole() {
        let data = (0..40_000_000u32)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>();
        let sent = data.clone();
        let (mut client, mut server, relay) = relayed(ANY);
        let upload = thread::spawn(move || {
            client.write_all(&sent).unwrap();
            client
        });
        let mut got = vec![0; data.len()];
        server.read_exact(&mut got).unwrap();
        assert!(got == data);
        drop((upload.join().unwrap(), server));
        relay.join().unwrap().unwrap();
    }
}

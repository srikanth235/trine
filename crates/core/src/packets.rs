//! Datagrams on a stream, which is all there is between an app and the host. Each has its length in
//! front. On a stream for all devices at home, the one it is from or for comes next.
use std::{
    collections::HashMap,
    hash::Hash,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4},
    time::{Duration, Instant},
};

/// The most that fits in one.
pub const LONGEST: usize = 65_507;
/// Without a word for this long, a sender is forgotten, and nothing can be answered any more.
pub const QUIET: Duration = Duration::from_secs(60);

/// A device's address and port, as it stands in front of what it sends.
pub fn device(at: SocketAddrV4) -> [u8; 6] {
    let ([a, b, c, d], [e, f]) = (at.ip().octets(), at.port().to_be_bytes());
    [a, b, c, d, e, f]
}
pub fn read_device(from: &mut impl Read) -> io::Result<SocketAddrV4> {
    let mut bytes = [0; 6];
    from.read_exact(&mut bytes)?;
    let [a, b, c, d, e, f] = bytes;
    Ok(SocketAddrV4::new(
        Ipv4Addr::new(a, b, c, d),
        u16::from_be_bytes([e, f]),
    ))
}
pub fn send(to: &mut impl Write, at: Option<SocketAddrV4>, bytes: &[u8]) -> io::Result<()> {
    let length = u16::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut all = Vec::with_capacity(8 + bytes.len());
    all.extend(length.to_be_bytes());
    all.extend(at.iter().flat_map(|at| device(*at)));
    all.extend(bytes);
    to.write_all(&all)
}
pub fn receive(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let length = length(from)?;
    rest(from, length)
}
pub fn receive_from(from: &mut impl Read) -> io::Result<(SocketAddrV4, Vec<u8>)> {
    let length = length(from)?;
    Ok((read_device(from)?, rest(from, length)?))
}
fn length(from: &mut impl Read) -> io::Result<usize> {
    let mut length = [0; 2];
    from.read_exact(&mut length)?;
    Ok(u16::from_be_bytes(length).into())
}
fn rest(from: &mut impl Read, length: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; length];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Who sent something lately, and what goes with them. With too many, whoever has been quiet the
/// longest makes room, so a flood can't shut anyone else out for long.
pub struct Recent<K, V> {
    most: usize,
    quiet: Duration,
    all: HashMap<K, (Instant, V)>,
}
impl<K: Eq + Hash + Copy, V> Recent<K, V> {
    pub fn new(most: usize, quiet: Duration) -> Self {
        Self {
            most,
            quiet,
            all: HashMap::new(),
        }
    }
    /// They sent something again. `None` for someone new.
    pub fn heard(&mut self, who: K) -> Option<&mut V> {
        let (last, what) = self.all.get_mut(&who)?;
        *last = Instant::now();
        Some(what)
    }
    pub fn add(&mut self, who: K, what: V) {
        self.all.retain(|_, (last, _)| last.elapsed() < self.quiet);
        if self.all.len() >= self.most
            && let Some(oldest) = self.all.iter().min_by_key(|(_, (last, _))| *last)
        {
            let oldest = *oldest.0;
            self.all.remove(&oldest);
        }
        self.all.insert(who, (Instant::now(), what));
    }
    /// `None` when they have been quiet for too long, and then nothing of them is left.
    pub fn get(&mut self, who: K) -> Option<&V> {
        if self.all.get(&who)?.0.elapsed() >= self.quiet {
            self.all.remove(&who);
        }
        self.all.get(&who).map(|(_, what)| what)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_datagram_arrives_whole_and_says_whose_it_is() {
        let phone: SocketAddrV4 = "192.168.1.50:40000".parse().unwrap();
        let long = vec![7; LONGEST];
        let mut stream = vec![];
        send(&mut stream, Some(phone), b"ask").unwrap();
        send(&mut stream, Some(phone), b"").unwrap();
        send(&mut stream, None, &long).unwrap();
        send(&mut stream, None, b"cut short").unwrap();
        assert_eq!(stream[..8], [0, 3, 192, 168, 1, 50, 0x9c, 0x40]);
        let mut from = &stream[..stream.len() - 1];
        assert_eq!(receive_from(&mut from).unwrap(), (phone, b"ask".to_vec()));
        assert_eq!(receive_from(&mut from).unwrap(), (phone, vec![]));
        assert_eq!(receive(&mut from).unwrap(), long);
        assert!(receive(&mut from).is_err());
        assert!(send(&mut vec![], None, &vec![0; 65_536]).is_err());
    }
    #[test]
    fn whoever_is_quiet_the_longest_makes_room() {
        let mut recent = Recent::new(2, Duration::from_millis(200));
        recent.add(1, "one");
        recent.add(2, "two");
        assert_eq!(recent.heard(1).copied(), Some("one"));
        recent.add(3, "three");
        assert_eq!(
            [1, 2, 3].map(|n| recent.get(n).is_some()),
            [true, false, true]
        );
        assert!(recent.heard(2).is_none());
        std::thread::sleep(Duration::from_millis(250));
        assert!(recent.get(1).is_none());
        recent.add(4, "four");
        assert_eq!(recent.all.len(), 1, "3 was quiet too");
    }
}

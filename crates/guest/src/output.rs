//! Puts a service's name before each of its lines, so that the host can tell who said what. Nothing
//! a service writes can end up looking like another's line.
use std::{
    io::{self, BufRead, Write},
    time::Instant,
};

/// Longer lines are cut into pieces of this size.
const LONGEST: usize = 4096;
/// What a service may write at once, and per second in the long run. All apps share the box's
/// journal, so one that never stops writing would push out what the others wrote.
const AT_ONCE: u64 = 1024 * 1024;
const PER_SECOND: u64 = 4096;
/// After it wrote too much, it has to have this much room again. So its log has whole stretches in
/// it, not a line now and then.
const STRETCH: u64 = 64 * 1024;
/// What the journal keeps along with each line.
const BESIDES: u64 = 256;

/// Copies until the input ends.
pub fn label(service: &str, from: impl io::Read, mut line: impl FnMut(&[u8])) -> io::Result<()> {
    let mut from = io::BufReader::new(from);
    let mut out = format!("[{service}] ").into_bytes();
    let start = out.len();
    let mut buffer = vec![];
    loop {
        buffer.clear();
        let n = io::Read::take(&mut from, LONGEST as u64).read_until(b'\n', &mut buffer)?;
        if n == 0 {
            return Ok(());
        }
        out.truncate(start);
        plain(&String::from_utf8_lossy(&buffer), &mut out);
        out.push(b'\n');
        line(&out);
    }
}
/// Leaves out colours and everything else that isn't text.
fn plain(text: &str, out: &mut Vec<u8>) {
    let mut letters = text.chars().peekable();
    while let Some(c) = letters.next() {
        if c == '\x1b' {
            if letters.next_if_eq(&'[').is_some() {
                while letters.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
            }
        } else if c == '\t' || !c.is_control() {
            out.extend(c.encode_utf8(&mut [0; 4]).bytes());
        }
    }
}
/// Leaves out lines of a service that writes too much, and says so.
pub struct Meter {
    /// Who writes.
    who: String,
    room: u64,
    since: Instant,
    missed: Option<u64>,
}
impl Meter {
    pub fn new(who: &str, now: Instant) -> Self {
        Self {
            who: who.into(),
            room: AT_ONCE,
            since: now,
            missed: None,
        }
    }
    pub fn pass(&mut self, line: &[u8], now: Instant, mut out: impl FnMut(&[u8])) {
        let passed = now.duration_since(self.since).as_millis() as u64;
        let more = passed * PER_SECOND / 1000;
        if more > 0 {
            self.room = (self.room + more).min(AT_ONCE);
            self.since = now;
        }
        if let Some(missed) = &mut self.missed {
            if self.room < STRETCH {
                *missed += 1;
                return;
            }
            out(format!("trine: {missed} lines of {} were left out\n", self.who).as_bytes());
            self.missed = None;
        }
        let size = line.len() as u64 + BESIDES;
        if size > self.room {
            self.missed = Some(1);
            let why = "writes too much, so lines are left out";
            out(format!("trine: {} {why}\n", self.who).as_bytes());
            return;
        }
        self.room -= size;
        out(line);
    }
}
/// One line at a time, whole.
pub fn print(line: &[u8]) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(line);
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn lines(input: &[u8]) -> Vec<String> {
        let mut out = vec![];
        label("db", input, |line| {
            out.push(String::from_utf8(line.to_vec()).unwrap())
        })
        .unwrap();
        out
    }
    #[test]
    fn every_line_has_its_service() {
        assert_eq!(
            lines(b"one\n\n[app] two\r\nno end"),
            ["[db] one\n", "[db] \n", "[db] [app] two\n", "[db] no end\n"]
        );
    }
    #[test]
    fn nothing_but_a_line_end_starts_a_line() {
        for bad in [
            &b"a\0[app] x"[..],
            b"a\r[app] x",
            b"\x1b[31ma\x1b[0m[app] x",
            b"\xff\xfe[app] x",
        ] {
            let lines = lines(bad);
            assert_eq!(lines.len(), 1);
            assert!(lines[0].starts_with("[db] "));
            assert!(!lines[0].trim_end().contains(['\0', '\r', '\x1b']));
        }
    }
    #[test]
    fn long_lines_are_cut() {
        let lines = lines(&[b'x'; 3 * LONGEST]);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| l.len() == LONGEST + 6));
    }
    #[test]
    fn a_service_that_never_stops_writing_leaves_room_for_others() {
        let start = Instant::now();
        let mut meter = Meter::new("web", start);
        let mut said = vec![];
        let mut write = |meter: &mut Meter, line: &str, at: u64| {
            meter.pass(line.as_bytes(), start + Duration::from_millis(at), |l| {
                said.push(String::from_utf8(l.to_vec()).unwrap())
            });
        };
        // An hour of a line in each millisecond.
        for at in 0..3_600_000 {
            write(&mut meter, "[web] the same thing over and over\n", at);
        }
        // It is quiet for a while, and is heard again.
        write(&mut meter, "[web] at last\n", 3_700_000);
        let bytes: usize = said.iter().map(|l| l.len() + BESIDES as usize).sum();
        assert!(bytes < 17 << 20, "{bytes}");
        let notes: Vec<_> = said.iter().filter(|l| l.starts_with("trine: ")).collect();
        assert_eq!(
            notes[0],
            "trine: web writes too much, so lines are left out\n"
        );
        assert!(notes[1].ends_with(" lines of web were left out\n"));
        assert!(notes.len() < 500, "{}", notes.len());
        assert_eq!(said.last().unwrap(), "[web] at last\n");
        let lost: u64 = notes
            .iter()
            .filter_map(|l| l.split(' ').nth(1)?.parse::<u64>().ok())
            .sum();
        assert_eq!(lost + (said.len() - notes.len()) as u64, 3_600_001);
    }
    #[test]
    fn a_long_start_is_heard_whole() {
        let now = Instant::now();
        let mut meter = Meter::new("web", now);
        let mut lines = 0;
        for _ in 0..2_000 {
            meter.pass(&[b'x'; 200], now, |_| lines += 1);
        }
        assert_eq!(lines, 2_000);
    }
}

//! Puts a service's name before each of its lines, so that the host can tell who said what. Nothing
//! a service writes can end up looking like another's line.
use std::io::{self, BufRead, Write};

/// Longer lines are cut into pieces of this size.
const LONGEST: usize = 4096;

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
/// One line at a time, whole.
pub fn print(line: &[u8]) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(line);
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

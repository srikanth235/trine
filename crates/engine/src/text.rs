//! Text that people read: no hidden characters, no secrets.

/// Characters that can hide text or change the order it is shown in.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}
/// One line of at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let visible: String = text
        .chars()
        .map(|c| if is_hidden(c) { ' ' } else { c })
        .collect();
    let line = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}
/// A name, path or address that an agent or an image chose, marked as a value. Without that, one
/// could read as part of Trine's own sentence.
pub fn quoted(text: &str, max: usize) -> String {
    format!("`{}`", clean(text, max).replace('`', "'"))
}
/// Like `2026-12-22 14:03 UTC`.
pub fn time(unix: i64) -> String {
    let (days, seconds) = (unix.div_euclid(86400), unix.rem_euclid(86400));
    // Howard Hinnant's `civil_from_days`, in years that start in March.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02} UTC",
        seconds / 3600,
        seconds % 3600 / 60
    )
}

const CUT: &str = "[secret]";
/// Shorter values would cut up ordinary words.
const SHORTEST: usize = 6;

/// Cuts secret values out of text, also when they are written in a common encoding.
pub struct Redactor {
    /// Longest first, so that a value inside another doesn't leave the rest behind.
    forms: Vec<String>,
}
impl Redactor {
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut forms: Vec<String> = values
            .into_iter()
            // Logs come line by line.
            .flat_map(|value| std::iter::once(value).chain(value.lines()))
            .map(str::trim)
            .filter(|value| value.chars().count() >= SHORTEST)
            .flat_map(forms)
            .filter(|form| form.len() >= SHORTEST)
            .collect();
        forms.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
        forms.dedup();
        Self { forms }
    }
    pub fn cut(&self, text: &str) -> String {
        self.forms.iter().fold(text.to_owned(), |text, form| {
            if text.contains(form.as_str()) {
                text.replace(form.as_str(), CUT)
            } else {
                text
            }
        })
    }
}
fn forms(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let percent = |kept: &[u8], lower: bool| -> String {
        bytes
            .iter()
            .map(|b| {
                if b.is_ascii_alphanumeric() || kept.contains(b) {
                    char::from(*b).to_string()
                } else if lower {
                    format!("%{b:02x}")
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect()
    };
    let json = serde_json::to_string(value).unwrap_or_default();
    let mut all = vec![
        value.to_owned(),
        hex.to_uppercase(),
        hex,
        percent(b"-._~", false),
        percent(b"-._~", true),
        // As JavaScript does it.
        percent(b"-_.!~*'()", false),
        json.trim_matches('"').to_owned(),
        value.escape_debug().to_string(),
        value.chars().rev().collect(),
    ];
    for start in 0..3 {
        let plain = base64_inside(bytes, start);
        all.push(plain.replace('+', "-").replace('/', "_"));
        all.push(plain);
    }
    all
}
/// The part of the base64 that is the same whatever comes before and after the value, when the
/// value begins `start` bytes into a group of three.
fn base64_inside(bytes: &[u8], start: usize) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bit = |n: usize| bytes[n / 8] >> (7 - n % 8) & 1;
    // The first digit that holds only bits of the value.
    let first = (6 - start * 8 % 6) % 6;
    (first..)
        .step_by(6)
        .take_while(|n| n + 6 <= bytes.len() * 8)
        .map(|n| {
            let digit = (n..n + 6).fold(0, |digit, n| digit << 1 | bit(n));
            char::from(DIGITS[digit as usize])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secrets_are_cut_in_common_encodings() {
        let cut = Redactor::new(["hunter2+/\"é", "short", "first line\nsecond line"]);
        for text in [
            "password=hunter2+/\"é;",
            // printf 'user:hunter2+/"é' | base64, and with other lengths before it.
            "dXNlcjpodW50ZXIyKy8iw6k=",
            "YTpodW50ZXIyKy8iw6k=",
            "aHVudGVyMisvIsOp",
            "68756e746572322b2f22c3a9",
            "url?p=hunter2%2B%2F%22%C3%A9",
            r#"{"p":"hunter2+/\"é"}"#,
        ] {
            let out = cut.cut(text);
            assert!(out.contains(CUT), "{text} -> {out}");
            assert!(!out.contains("hunter2"), "{text} -> {out}");
        }
        assert_eq!(cut.cut("a short word"), "a short word");
        assert_eq!(cut.cut("> second line"), "> [secret]");
    }
    #[test]
    fn a_secret_inside_another_leaves_nothing_behind() {
        let cut = Redactor::new(["abcdef", "abcdefghijkl"]);
        assert_eq!(cut.cut("abcdefghijkl abcdef"), "[secret] [secret]");
    }
    #[test]
    fn hidden_characters_go() {
        assert_eq!(
            clean("a\u{202e}b\n\n c\u{200b}\u{1b}[31m", 50),
            "a b c [31m"
        );
        assert_eq!(clean("abcdef", 3), "abc…");
    }
    #[test]
    fn times() {
        assert_eq!(time(0), "1970-01-01 00:00 UTC");
        assert_eq!(time(1_709_164_800), "2024-02-29 00:00 UTC");
        assert_eq!(time(1_798_761_599), "2026-12-31 23:59 UTC");
    }
}

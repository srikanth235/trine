//! The short code that someone types on a device to connect it. Nine letters can't say where a server is.
//! So both ends work out the same key from them, and the server waits at its relay under that key for as
//! long as the code works. The device knocks there and hears where the server really is. From then on
//! everything is as with the picture, which has all of it in it.
//!
//! - **A relay sees the public half of that key** and could try every code against it. There are 512 billion,
//!   each try is slow on purpose, and it counts for one ten minutes of the clock only. Half of them in that
//!   time takes hundreds of thousands of graphics cards. That is all that guards it: a right guess gets in as
//!   the owner, and uses the code up, which the owner then sees.
//! - **A wrong code leads to no server at all**, so no server has guesses to count.
use argon2::{Algorithm, Argon2, Params, Version};

/// Without vowels they spell nothing. Without digits a phone keeps the same keyboard.
pub const LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
pub const LENGTH: usize = 9;
/// How long a code works.
pub const SECONDS: i64 = 600;
const MEMORY_KIB: u32 = 64 * 1024;
const ROUNDS: u32 = 3;

/// What a code comes to.
pub struct Meeting {
    /// The server's secret key where it waits.
    pub room: [u8; 32],
    /// What it takes in place of the letters. The picture has it in its link.
    pub secret: String,
}

/// The code in what someone typed, with or without what sets its letters apart.
pub fn read(typed: &str) -> Option<String> {
    let code: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let right = code.len() == LENGTH && code.bytes().all(|b| LETTERS.contains(&b));
    right.then_some(code)
}
/// As a person reads it.
pub fn shown(code: &str) -> String {
    let parts: Vec<_> = code
        .as_bytes()
        .chunks(3)
        .map(String::from_utf8_lossy)
        .collect();
    parts.join("-")
}
/// `made` is when the server made the code. The same ten minutes of the clock give the same, so the other
/// end tries the ones it is in and those before.
pub fn meeting(code: &str, made: i64) -> Meeting {
    let salt = format!("trine code {}", made.div_euclid(SECONDS));
    let mut out = [0; 48];
    Params::new(MEMORY_KIB, ROUNDS, 1, Some(out.len()))
        .and_then(|params| {
            Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(
                code.as_bytes(),
                salt.as_bytes(),
                &mut out,
            )
        })
        .expect("these sizes are allowed");
    let (room, secret) = out.split_at(32);
    Meeting {
        room: room.try_into().expect("32 bytes"),
        secret: secret.iter().map(|b| format!("{b:02x}")).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_however_it_is_typed() {
        for typed in ["KWM-TRQ-XPD", "kwmtrqxpd", " kwm trq xpd\n", "Kwm-trqXPD"] {
            assert_eq!(read(typed).as_deref(), Some("KWMTRQXPD"), "{typed}");
        }
        for typed in [
            "",
            "KWM-TRQ-XP",
            "KWM-TRQ-XPDB",
            "KWM-TRQ-XPA",
            "KWM-TRQ-XP1",
            "KWM-TRQ-XPÄ",
        ] {
            assert_eq!(read(typed), None, "{typed}");
        }
        assert_eq!(shown("KWMTRQXPD"), "KWM-TRQ-XPD");
    }
    #[test]
    fn a_code_comes_to_something_else_ten_minutes_later() {
        let first = meeting("KWMTRQXPD", 1_800_000_000);
        let same = meeting("KWMTRQXPD", 1_800_000_599);
        assert_eq!((first.room, &first.secret), (same.room, &same.secret));
        for (code, made) in [("KWMTRQXPD", 1_800_000_600), ("KWMTRQXPB", 1_800_000_000)] {
            let other = meeting(code, made);
            assert_ne!(first.room, other.room);
            assert_ne!(first.secret, other.secret);
        }
        assert_eq!(first.secret.len(), 32);
    }
}

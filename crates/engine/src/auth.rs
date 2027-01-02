//! Who is asking: the owner's password and sessions, and from where agents are let in.
use crate::{
    now,
    store::{Known, Store},
};
use argon2::Argon2;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use trine_core::{
    api::{Actor, PlaceKind},
    manifest::is_name,
};

const SESSION_DAYS: i64 = 30;
const PASSWORD: &str = "password";
const SETUP: &str = "setup";

pub fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| format!("No random numbers: {e}"))?;
    Ok(bytes)
}
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn new_token() -> Result<String, String> {
    Ok(format!("trine_{}", hex(&random::<32>()?)))
}
/// Letters and digits, each as likely as the others.
pub fn random_text(length: usize) -> Result<String, String> {
    random_of(
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
        length,
    )
}
/// Each of the `letters` is as likely.
pub fn random_of(letters: &[u8], length: usize) -> Result<String, String> {
    let even = 256 - 256 % letters.len();
    let mut text = String::new();
    while text.len() < length {
        text.extend(
            random::<64>()?
                .into_iter()
                .map(usize::from)
                .filter(|b| *b < even)
                .take(length - text.len())
                .map(|b| char::from(letters[b % letters.len()])),
        );
    }
    Ok(text)
}
/// Tokens are long and random, so a fast hash is enough.
pub fn hash(token: &str) -> String {
    hex(&Sha256::digest(token))
}
/// Takes as long whether or not they are the same.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// `agent` is what the caller calls itself, if it is on the engine's socket itself, as the box's
/// user `uid`, or comes through the door.
pub fn who(
    store: &Store,
    token: &str,
    agent: Option<&str>,
    uid: u32,
) -> Result<Option<Actor>, String> {
    let hash = hash(token);
    let of_user = token.is_empty() && agent.is_some();
    if !of_user {
        if store.sessions(now())?.iter().any(|s| same(s, &hash)) {
            return Ok(Some(Actor::OWNER));
        }
        if let Some(name) = store.agent(&hash)? {
            return Ok(Some(Actor::Agent { name }));
        }
    }
    let known = |(_, known): &(_, Known)| match known {
        Known::User(user) => of_user && *user == uid,
        Known::Device { tokens, .. } => !of_user && tokens.iter().any(|t| same(t, &hash)),
    };
    let Some((place, _)) = store.places()?.into_iter().find(known) else {
        return Ok(None);
    };
    // A user made later can have the number of one that is gone.
    if of_user && user_name(uid).as_ref() != Some(&place.name) {
        return Ok(None);
    }
    if place.kind == PlaceKind::Phone {
        // Only its page has this token, and no agent runs there. Someone else's only opens their apps.
        let owners = place.person.is_none() && store.passkey(&place.name)?.is_some();
        if agent.is_some() || !owners {
            return Ok(None);
        }
        store.saw(&place.name, now())?;
        let phone = Some(place.name);
        return Ok(Some(Actor::Owner { phone }));
    }
    store.saw(&place.name, now())?;
    let agent = match place.kind {
        // The place is the app already.
        PlaceKind::Chat => "chat",
        _ => agent.filter(|a| is_name(a)).unwrap_or("agent"),
    };
    let name = format!("{agent}@{}", place.name);
    Ok(Some(Actor::Agent { name }))
}
pub fn user_name(uid: u32) -> Option<String> {
    let mut buffer = vec![0; 16384];
    // SAFETY: the struct is plain data, and the pointers in it point into `buffer`, which outlives
    // their use.
    unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        libc::getpwuid_r(
            uid,
            &raw mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut found,
        );
        if found.is_null() {
            return None;
        }
        let name = std::ffi::CStr::from_ptr(entry.pw_name);
        Some(name.to_string_lossy().into_owned())
    }
}

fn stretch(password: &str, salt: &str) -> Result<String, String> {
    let mut out = [0; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt.as_bytes(), &mut out)
        .map_err(|e| format!("The password can't be hashed: {e}"))?;
    Ok(hex(&out))
}
/// A phone's keyboard or autofill adds white space at the ends, and nobody sees it. So it is never part of
/// the password.
pub(crate) fn is_long_enough(password: &str) -> bool {
    (10..=1024).contains(&password.trim().chars().count())
}
/// Build the same verifier for setup and for the atomic recovery transaction.
pub(crate) fn password_record(password: &str) -> Result<String, String> {
    let salt = hex(&random::<16>()?);
    let hash = stretch(password.trim(), &salt)?;
    Ok(format!("{salt} {hash}"))
}
/// Whoever got in with the one before is out. The first one leaves the owner's devices, which needed none.
pub fn set_password(store: &Store, password: &str) -> Result<(), String> {
    let first = !has_password(store)?;
    store.set(PASSWORD, Some(&password_record(password)?))?;
    if first { Ok(()) } else { store.end_sessions() }
}
pub fn is_password(store: &Store, password: &str) -> Result<bool, String> {
    let saved = store.get(PASSWORD)?.unwrap_or_default();
    let (salt, hash) = saved.split_once(' ').unwrap_or(("no password yet", "none"));
    let bare = password.trim();
    // Up to 0.4.1 the white space counted, so a password saved then can still need it.
    Ok(same(&stretch(bare, salt)?, hash)
        || bare != password && same(&stretch(password, salt)?, hash))
}
pub fn has_password(store: &Store) -> Result<bool, String> {
    Ok(store.get(PASSWORD)?.is_some())
}
pub fn new_session(store: &Store) -> Result<String, String> {
    let token = new_token()?;
    store.add_session(&hash(&token), now() + SESSION_DAYS * 86400)?;
    Ok(token)
}

pub fn new_setup_code(store: &Store) -> Result<String, String> {
    let text = hex(&random::<8>()?);
    let code = [&text[..4], &text[4..8], &text[8..12], &text[12..]].join("-");
    store.set(SETUP, Some(&hash(&code)))?;
    Ok(code)
}
pub fn is_setup_code(store: &Store, code: &str) -> Result<bool, String> {
    let code = hash(&code.trim().to_ascii_lowercase());
    Ok(store.get(SETUP)?.is_some_and(|saved| same(&saved, &code)))
}
pub fn end_setup_code(store: &Store) -> Result<(), String> {
    store.set(SETUP, None)
}

/// Slows down guessing. After a few wrong passwords, each further one costs a wait of at most a
/// minute. Asking during the wait doesn't make it longer, so nobody is locked out for good, and
/// whoever is signed in stays signed in. Each user of the box has their own wait: an agent on the
/// socket can't use up the web server's.
#[derive(Default)]
pub struct Attempts(Mutex<HashMap<u32, (u32, Instant)>>);
const FREE_TRIES: u32 = 5;
const LONGEST_WAIT: u64 = 60;
impl Attempts {
    /// Serialize emergency revocation with password checks and session creation.
    pub(crate) fn hold(&self) -> impl Drop + '_ {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Runs `check` for the user `from`. Only one runs at a time, because hashing takes memory.
    pub fn attempt(
        &self,
        from: u32,
        check: impl FnOnce() -> Result<bool, String>,
    ) -> Result<bool, String> {
        let mut waits = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, until)) = waits.get(&from)
            && let Some(left) = until.checked_duration_since(Instant::now())
        {
            return Err(format!(
                "Too many wrong passwords. Try again in {} seconds.",
                left.as_secs() + 1
            ));
        }
        if check()? {
            waits.remove(&from);
            return Ok(true);
        }
        let (tries, until) = waits.entry(from).or_insert((0, Instant::now()));
        *tries += 1;
        if *tries >= FREE_TRIES {
            let wait = 1 << (*tries - FREE_TRIES).min(6);
            *until = Instant::now() + Duration::from_secs(wait.min(LONGEST_WAIT));
        }
        Ok(false)
    }
}

//! Approving from the chat. Trine sends the owner a code for one change, to an address that no
//! agent knows. An agent that has the code has it from the owner, so it may go ahead with that
//! change as it was in the message, and with nothing else.
use crate::{
    auth,
    engine::{Engine, lock},
    now,
    text::clean,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use trine_core::api::{Actor, Change, Code as Kind, Failure, State};

const SETTING: &str = "codes";
/// Where messages go. Only here, because `/etc/trine/config.toml` is for every user to read.
pub(crate) const ADDRESS: &str = "messages";
/// Wrong codes for one change, and for all of them in a day. Then only the dashboard approves.
/// There are a million codes.
const TRIES: u32 = 5;
const WRONG_A_DAY: usize = 10;
const DAY: i64 = 86400;
/// A message has to show all that a change does. ntfy takes 4096 bytes.
const LONGEST: usize = 1500;

/// In the database, which only root can read.
#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Codes {
    codes: BTreeMap<u64, Code>,
    /// When wrong ones were tried.
    wrong: Vec<i64>,
}
#[derive(Serialize, Deserialize)]
struct Code {
    /// Absent when none was sent.
    code: Option<String>,
    /// What the change was when it was sent.
    of: String,
    made: i64,
    tries: u32,
}
impl Codes {
    pub fn load(store: &crate::store::Store) -> Self {
        let saved = store.get(SETTING).ok().flatten();
        saved
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
    fn blocked(&self) -> bool {
        self.wrong.iter().filter(|at| **at > now() - DAY).count() >= WRONG_A_DAY
    }
}
impl Code {
    fn works(&self) -> bool {
        self.code.is_some() && self.tries < TRIES && self.made > now() - DAY
    }
}
/// Changes with anything that the owner has to know of the change.
pub(crate) fn print_of(change: &Change) -> String {
    let all = serde_json::to_string(&(&change.action, &change.preview)).unwrap_or_default();
    auth::hash(&all)
}
/// All that the change does and why the owner decides, in Trine's words. `None` when a message
/// can't hold it, or when the owner has to type something in.
fn summary(change: &Change) -> Option<String> {
    let Actor::Agent { name } = &change.by else {
        return None;
    };
    if change.state != State::Waiting || !change.preview.asks.is_empty() {
        return None;
    }
    let list = |lines: &[String]| {
        lines
            .iter()
            .map(|line| format!("- {}\n", clean(line, LONGEST)))
            .collect::<String>()
    };
    let what = match (&change.app, change.undoes) {
        (Some(app), Some(id)) => format!("undo change {id} to {app}"),
        (Some(app), None) => format!("{} {app}", change.action.kind().replace('_', " ")),
        (None, _) => change.action.kind().replace('_', " "),
    };
    let text = format!(
        "{} wants to {what}.\n\nWhat it does:\n{}\nWhy you decide:\n{}",
        clean(name, 80),
        list(&change.preview.effects),
        list(&change.preview.needs_approval),
    );
    (text.len() <= LONGEST).then_some(text)
}

impl Engine {
    pub(crate) fn address(&self) -> Result<Option<String>, String> {
        self.store.get(ADDRESS)
    }
    pub(crate) fn set_address(&self, url: Option<&str>) -> Result<(), String> {
        // Whoever reads the old address doesn't get to use what was sent there.
        let mut codes = lock(&self.codes);
        codes.codes.clear();
        self.save_codes(&codes)?;
        self.store.set(ADDRESS, url)
    }
    fn save_codes(&self, codes: &Codes) -> Result<(), String> {
        let text = serde_json::to_string(codes).map_err(|e| e.to_string())?;
        self.store.set(SETTING, Some(&text))
    }
    /// Whether the owner has a code for it, or will in a moment.
    pub(crate) fn takes_code(&self, change: &Change) -> Result<bool, String> {
        if summary(change).is_none() || self.address()?.is_none() {
            return Ok(false);
        }
        let codes = lock(&self.codes);
        Ok(!codes.blocked() && codes.codes.get(&change.id).is_none_or(Code::works))
    }
    /// The message about a waiting change, with a new code if it can have one.
    pub(crate) fn ask_owner(&self, change: &Change) -> Result<String, String> {
        let mut codes = lock(&self.codes);
        let summary = summary(change).filter(|_| !codes.blocked());
        let code = match summary {
            Some(_) => Some(format!(
                "{:06}",
                u64::from_le_bytes(auth::random::<8>()?) % 1_000_000
            )),
            None => None,
        };
        let entry = Code {
            code: code.clone(),
            of: print_of(change),
            made: now(),
            tries: 0,
        };
        codes.codes.insert(change.id, entry);
        self.save_codes(&codes)?;
        drop(codes);
        Ok(match (summary, code) {
            (Some(summary), Some(code)) => self.cut(&format!(
                "{summary}\nTo allow it, type {} {} in the chat with your agent. The code is for this change only. Nothing happens until you decide.",
                &code[..3],
                &code[3..],
            )),
            _ => {
                let what = match &change.app {
                    Some(app) => format!("A change to {app}"),
                    None => "A change".into(),
                };
                format!("{what} waits for you in the dashboard. Nothing happens until you decide.")
            }
        })
    }
    /// Codes of changes that no longer wait go.
    pub(crate) fn drop_codes(&self, waiting: &[Change]) -> Result<(), String> {
        let mut codes = lock(&self.codes);
        let before = codes.codes.len();
        codes
            .codes
            .retain(|id, _| waiting.iter().any(|c| c.id == *id));
        if codes.codes.len() == before {
            return Ok(());
        }
        self.save_codes(&codes)
    }
    /// What the change was in the message with this code.
    pub(crate) fn check_code(&self, id: u64, given: &str) -> Result<String, Failure> {
        let fail = |message: String| Failure {
            code: Kind::Invalid,
            message,
        };
        let internal = |message| Failure {
            code: Kind::Internal,
            message,
        };
        let given: String = given
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '\u{a0}'))
            .collect();
        if given.len() != 6 || !given.bytes().all(|b| b.is_ascii_digit()) {
            return Err(fail("A code has six digits. The owner has it.".into()));
        }
        let mut codes = lock(&self.codes);
        let blocked = codes.blocked();
        let found = codes.codes.get_mut(&id).filter(|c| !blocked && c.works());
        let Some(found) = found else {
            return Err(fail(format!(
                "Change {id} has no code that works. The owner decides in the dashboard."
            )));
        };
        if found
            .code
            .as_ref()
            .is_some_and(|code| auth::same(code, &given))
        {
            return Ok(found.of.clone());
        }
        found.tries += 1;
        let left = TRIES - found.tries;
        codes.wrong.retain(|at| *at > now() - DAY);
        codes.wrong.push(now());
        self.save_codes(&codes).map_err(internal)?;
        Err(fail(if left > 0 {
            "That isn't the code for this change. Ask the owner to look again. Never guess.".into()
        } else {
            format!(
                "That was wrong {TRIES} times, so the code no longer works. The owner decides in the dashboard."
            )
        }))
    }
}
/// Letters and digits that can't be taken for each other, because someone types this on a phone.
pub(crate) fn new_address() -> Result<String, String> {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let text: String = auth::random::<16>()?
        .iter()
        .map(|b| char::from(LETTERS[usize::from(b % 32)]))
        .collect();
    Ok(format!(
        "https://ntfy.sh/trine-{}-{}-{}-{}",
        &text[..4],
        &text[4..8],
        &text[8..12],
        &text[12..]
    ))
}

//! Approving in the app that the owner chats with their agent in. That app asks them before the agent
//! may call Trine's `approve`, and shows what the agent passes to it. Trine only takes its own
//! description of the change there, so an agent can't ask for one thing and describe another.
//!
//! Trine can't see who answered, so the owner can turn this off. A secret that the owner has to type
//! never goes this way: it would be in the chat.
use crate::{
    engine::{Engine, fail},
    text::clean,
};
use trine_core::{
    api::{Actor, Change, Code, Failure, RiskTier, State},
    config::Approve,
    wake::AGENT,
};

const MARK: &str = "Trine change ";

/// The app shows it on a phone too.
const LONGEST: usize = 1200;

impl Engine {
    /// All that the change does and why the owner decides, in Trine's words. `None` when they have
    /// to look at it in the dashboard.
    pub(crate) fn allows(&self, change: &Change) -> Option<String> {
        let review = change.preview.review.as_ref()?;
        if self.config.approve != Approve::Chat
            || !self.agent_mode().is_ok_and(|mode| mode == "normal")
            || change.state != State::Waiting
            || asker(&change.by).is_err()
            || review.private
            || review.risk_tier >= RiskTier::T3
            || !change.preview.asks.is_empty()
            || change.action.tells()
            || crate::now().saturating_sub(change.created) > crate::approval::TTL
        {
            return None;
        }
        let app = change.app.as_deref().or(change.action.app());
        let what = change.title(app.unwrap_or_default());
        let mut text = format!("{MARK}{}: {what}.", change.id);
        let mut add = |lines: &[String]| {
            for line in lines {
                text.push(' ');
                text.push_str(&one_line(&clean(line, LONGEST)));
            }
        };
        // Codex shows only the first words, so what matters most is there.
        add(&change.preview.needs_approval);
        add(&["All it does:".into()]);
        add(&change.preview.effects);
        (text.len() <= LONGEST).then_some(text)
    }
}
/// The agent's name. The one that Trine woke has nobody there to ask.
pub(crate) fn asker(you: &Actor) -> Result<&str, Failure> {
    match you {
        Actor::Agent { name } if name != AGENT && name != crate::wake::OBSERVER => Ok(name),
        _ => fail(Code::OwnerOnly, "The owner decides this in the dashboard."),
    }
}
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// Whether an agent passed on Trine's own words. They tend to change quotes and spaces as they copy,
/// and to leave out the beginning. That alters nothing for who reads it. Another number does.
pub(crate) fn same(given: &str, right: &str) -> bool {
    let plain = |text: &str| {
        one_line(text)
            .replace(['\u{2018}', '\u{2019}'], "'")
            .replace(['\u{201c}', '\u{201d}'], "\"")
    };
    let (given, right) = (plain(given), plain(right));
    let words = right.split_once(": ").map(|(_, words)| words);
    given == right || words == Some(&given)
}

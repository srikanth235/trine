//! Approving in the app that the owner chats with their agent in. That app asks them before the agent
//! may call Trine's `approve`, and shows what the agent passes to it. Trine only takes its own
//! description of the change there, so an agent can't ask for one thing and describe another.
//!
//! Trine can't see who answered, so the owner can turn this off. A secret that the owner has to type
//! never goes this way: it would be in the chat.
use crate::{
    engine::{Engine, fail, place},
    text::clean,
};
use trine_core::{
    api::{Action, Actor, Change, Code, Failure, PlaceKind, State},
    config::Approve,
    wake::AGENT,
};

const IN_CHAT: &str = "It will be in this chat, so whoever runs the AI model gets it too.";

const MARK: &str = "Trine change ";

/// The app shows it on a phone too.
const LONGEST: usize = 1200;

impl Engine {
    /// All that the change does and why the owner decides, in Trine's words. `None` when they have
    /// to look at it in the dashboard.
    pub(crate) fn allows(&self, change: &Change) -> Option<String> {
        let here = self.config.approve == Approve::Chat
            && self.agent_mode().is_ok_and(|mode| mode == "normal")
            && !change
                .preview
                .needs_approval
                .iter()
                .any(|n| n == crate::protection::REVIEW_IMAGE)
            && !matches!(
                change.action,
                Action::Recurring { .. }
                    | Action::Objective { .. }
                    | Action::RestoreIsolated { .. }
                    | Action::Reconnect { .. }
                    | Action::ExportKit
                    | Action::Alerts { .. }
                    | Action::Emergency { .. }
                    | Action::AgentGuard { .. }
                    | Action::Quarantine { .. }
                    | Action::WebAccess { .. }
                    | Action::WebPolicy { .. }
                    | Action::BlockIp { .. }
                    | Action::Https { .. }
                    | Action::TrafficWatch { .. }
                    | Action::RateLimit { .. }
                    | Action::Firewall { .. }
                    | Action::StorageQuota { .. }
                    | Action::LockBackups { .. }
                    | Action::ImagePolicy { .. }
                    | Action::Delegate { .. }
                    | Action::RecoveryTarget { .. }
                    | Action::ConfirmCheck { .. }
                    | Action::Schedule { .. }
                    | Action::RestoreDrill { .. }
            )
            && change.state == State::Waiting
            && matches!(change.by, Actor::Agent { .. })
            && !self.is_too_far(&change.by, &change.action)
            && change.preview.asks.is_empty();
        if !here {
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
        if change.action.tells() {
            add(&[IN_CHAT.into()]);
        }
        add(&["All it does:".into()]);
        add(&change.preview.effects);
        (text.len() <= LONGEST).then_some(text)
    }
}
impl Engine {
    /// A key for cloud sessions lies in the settings of a cloud, and Trine can't tell whether the
    /// owner's agent uses it. So it isn't enough for what nothing brings back, and for secrets.
    pub(crate) fn is_too_far(&self, you: &Actor, action: &Action) -> bool {
        let grave = action.tells() || matches!(action, Action::Erase { .. });
        let far = |place: &str| match self.store.place(place) {
            Ok(Some(place)) => place.kind == PlaceKind::Cloud,
            // It was shut out meanwhile.
            _ => true,
        };
        grave && place(you).is_some_and(far)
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

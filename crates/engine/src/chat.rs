//! Approving in the app that the owner chats with their agent in. That app asks them before the agent
//! may call Trine's `approve`, and shows what the agent passes to it. Trine only takes its own
//! description of the change there, so an agent can't ask for one thing and describe another.
//!
//! Trine can't see who answered. So this is not for what can't be undone, nor for secrets, and the
//! owner can turn it off.
use crate::{engine::Engine, text::clean};
use trine_core::{
    api::{Action, Actor, Change, State},
    config::Approve,
};

/// The app shows it on a phone too.
const LONGEST: usize = 1200;

impl Engine {
    /// All that the change does and why the owner decides, in Trine's words. `None` when they have
    /// to look at it in the dashboard.
    pub(crate) fn allows(&self, change: &Change) -> Option<String> {
        let here = self.config.approve == Approve::Chat
            && change.state == State::Waiting
            && matches!(change.by, Actor::Agent { .. })
            && change.preview.asks.is_empty();
        if !here {
            return None;
        }
        let app = change.app.as_deref().unwrap_or_default();
        let what = match (&change.action, change.undoes) {
            (Action::Erase { .. } | Action::RestoreBox | Action::SetSecret { .. }, _) => {
                return None;
            }
            (_, Some(id)) => format!("undo change {id} to {app}"),
            (Action::Apply { .. }, _) if change.before.is_none() => format!("add {app}"),
            (Action::Apply { .. }, _) => format!("change {app}"),
            (Action::Start { .. }, _) => format!("start {app}"),
            (Action::Stop { .. }, _) => format!("stop {app}"),
            (Action::Restart { .. }, _) => format!("restart {app}"),
            (Action::Restore { .. }, _) => format!("put {app} back to a saved copy"),
            (Action::Remove { .. }, _) => format!("remove {app}"),
            (Action::Backup, _) => "back up every app".into(),
        };
        let mut text = format!("Trine change {}: {what}.", change.id);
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
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// Agents tend to change quotes and spaces as they copy, which alters nothing for who reads it.
pub(crate) fn same(a: &str, b: &str) -> bool {
    let plain = |text: &str| {
        one_line(text)
            .replace(['\u{2018}', '\u{2019}'], "'")
            .replace(['\u{201c}', '\u{201d}'], "\"")
    };
    plain(a) == plain(b)
}

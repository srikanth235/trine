//! Approving in the app that the owner chats with their agent in. That app asks them before the agent
//! may call Trine's `approve`, and shows what the agent passes to it. Trine only takes its own
//! description of the change there, so an agent can't ask for one thing and describe another.
//!
//! Trine can't see who answered, so the owner can turn this off. A secret that the owner has to type
//! never goes this way: it would be in the chat.
use crate::{
    engine::{Answer, Engine, fail, internal},
    now,
    store::Hidden,
    text::clean,
};
use trine_core::{
    api::{Action, Actor, Change, Code, Failure, Preview, Reply, State},
    config::Approve,
    wake::AGENT,
};

const IN_CHAT: &str = "It will be in this chat, so whoever runs the AI model gets it too.";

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
            (_, Some(id)) => format!("undo change {id} to {app}"),
            (Action::Apply { .. }, _) if change.before.is_none() => format!("add {app}"),
            (Action::Apply { .. }, _) => format!("change {app}"),
            (Action::Start { .. }, _) => format!("start {app}"),
            (Action::Stop { .. }, _) => format!("stop {app}"),
            (Action::Restart { .. }, _) => format!("restart {app}"),
            (Action::Restore { .. }, _) => format!("put {app} back to a saved copy"),
            (Action::Remove { .. }, _) => format!("remove {app}"),
            (Action::Erase { backup, .. }, _) => format!(
                "erase {app} for good{}",
                if *backup { ", from the backup too" } else { "" }
            ),
            (Action::SetSecret { secret, .. }, _) => format!("a new secret `{secret}` for {app}"),
            (Action::Backup, _) => "back up every app".into(),
            _ => return None,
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

    /// What isn't a change to an app. It is done at once or not at all, and then on record.
    pub(crate) fn in_chat(&self, you: &Actor, action: Action, allows: Option<&str>) -> Answer {
        let agent = asker(you)?;
        if self.config.approve == Approve::Dashboard {
            return fail(Code::OwnerOnly, "The owner does this in the dashboard.");
        }
        let right = self.asked(&action)?;
        let Some(allows) = allows else {
            return Ok(Reply::Allows { allows: right });
        };
        if !same(allows, &right) {
            return wrong(&right);
        }
        let reply = match &action {
            Action::ShowSecret { app, secret } => self.reveal(app, secret)?,
            Action::ShowBackupPassword => Reply::Secret {
                value: self.backup_password().map_err(internal)?,
            },
            Action::KeptBackupPassword => {
                self.password_saved().map_err(internal)?;
                Reply::Done
            }
            Action::AddAgent { name } => self.add_agent(name)?,
            Action::RemoveAgent { name } => match name.strip_prefix('@') {
                Some(user) => self.remove_account(user)?,
                None => self.remove_agent(name)?,
            },
            _ => unreachable!("`asked` refuses the others"),
        };
        let mut change = Change {
            id: 0,
            // Not the app's: nothing about it changed, so there is nothing to undo there.
            app: None,
            by: you.clone(),
            action,
            reason: "Asked for in the chat.".into(),
            preview: Preview {
                effects: vec![right],
                needs_approval: vec![],
                asks: std::collections::BTreeMap::new(),
                undoable: false,
            },
            before: None,
            state: State::Done,
            steps: vec![self.step(&approved_by(agent))],
            created: now(),
            finished: Some(now()),
            undoes: None,
            undone_by: None,
            can_undo: false,
            allows: None,
        };
        self.store
            .add_change(&mut change, &Hidden::default())
            .map_err(internal)?;
        Ok(reply)
    }
    /// The words for it, if it can be done.
    fn asked(&self, action: &Action) -> Result<String, Failure> {
        Ok(match action {
            Action::ShowSecret { app, secret } => {
                let found = self.present(app)?;
                if found.secrets.get(secret).is_some_and(|held| held.typed) {
                    return fail(
                        Code::OwnerOnly,
                        "The owner typed this secret, so they have it. Agents never see it.",
                    );
                }
                self.reveal(app, secret)?;
                format!("Trine: show the secret `{secret}` of {app}. {IN_CHAT}")
            }
            Action::ShowBackupPassword => {
                if self.config.backup.is_none() {
                    return fail(Code::Invalid, "Backups aren't set up, so there is none.");
                }
                format!(
                    "Trine: show the backup password. With it, whoever gets at the backup can read the data of every app. {IN_CHAT}"
                )
            }
            Action::KeptBackupPassword => {
                "Trine: note that you keep the backup password somewhere other than this server. Without it, a backup can't be read once the server is gone.".into()
            }
            Action::AddAgent { name } => {
                self.may_add(name)?;
                format!(
                    "Trine: let in another agent, {name}, with a token. It can then do all that an agent may. {IN_CHAT}"
                )
            }
            Action::RemoveAgent { name } => {
                let known = match name.strip_prefix('@') {
                    Some(user) => {
                        let accounts = self.store.accounts().map_err(internal)?;
                        accounts.iter().any(|a| a.user == user)
                    }
                    None => {
                        let agents = self.store.agents().map_err(internal)?;
                        agents.iter().any(|a| a.name == *name)
                    }
                };
                if !known {
                    let name = clean(name, 40);
                    return fail(
                        Code::NotFound,
                        format!("There is no agent called \"{name}\"."),
                    );
                }
                let whom = match name.strip_prefix('@') {
                    Some(user) => format!("all agents of the user {user}"),
                    None => format!("the agent {name}"),
                };
                format!("Trine: shut out {whom}. What waits for you from there is turned down.")
            }
            _ => return fail(Code::Invalid, "Propose this one, as a change."),
        })
    }
}
/// The agent's name. The one that Trine woke has nobody there to ask.
pub(crate) fn asker(you: &Actor) -> Result<&str, Failure> {
    match you {
        Actor::Agent { name } if name != AGENT => Ok(name),
        _ => fail(Code::OwnerOnly, "The owner decides this in the dashboard."),
    }
}
pub(crate) fn approved_by(agent: &str) -> String {
    format!("{agent} says the owner approved it in the chat.")
}
pub(crate) fn wrong<T>(right: &str) -> Result<T, Failure> {
    fail(
        Code::Invalid,
        format!(
            "Nothing was approved. `allows` must be these words, for the owner to see: {right}"
        ),
    )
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

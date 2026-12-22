//! What touches no app: telling the owner a secret, and who is let in. They are changes like all
//! others, so an agent can ask for them, the owner decides, and they are on record.
use crate::{
    auth,
    backup::PASSWORD,
    engine::{Answer, Engine, fail, internal},
    now, policy,
    policy::{Plan, Target},
    text::clean,
};
use trine_core::{
    api::{Action, Actor, Code, Failure, Reply, State},
    manifest::is_name,
    wake::AGENT,
};

impl Engine {
    pub(crate) fn plan_at_once(&self, action: &Action, by: &Actor) -> Result<Plan, Failure> {
        let (effect, need) = match action {
            Action::ShowSecret { app, secret } => {
                self.secret(app, secret, by)?;
                (
                    format!("Shows you the secret `{secret}` of `{app}`."),
                    "Whoever has it can use it.",
                )
            }
            Action::ShowBackupPassword => {
                let made = self.store.get(PASSWORD).map_err(internal)?.is_some();
                if !made && self.config.backup.is_none() {
                    return fail(Code::Invalid, "Backups aren't set up, so there is none.");
                }
                (
                    "Shows you the backup password.".into(),
                    "Whoever has it and gets at the backup can read the data of every app.",
                )
            }
            Action::KeptBackupPassword => (
                "Trine stops reminding you to keep the backup password.".into(),
                "Only you know that you keep it somewhere other than this server. Without it, a backup can't be read once the server is gone.",
            ),
            Action::AddAgent { name } => {
                self.may_add(name)?;
                (
                    format!("Makes a token for the agent `{name}` and shows it to you, once."),
                    "Whoever has the token can do all that an agent may.",
                )
            }
            Action::RemoveAgent { name } => {
                if !self.is_let_in(name).map_err(internal)? {
                    let name = clean(name, 40);
                    return fail(
                        Code::NotFound,
                        format!("There is no agent called \"{name}\"."),
                    );
                }
                (
                    format!(
                        "Shuts out `{name}` at once, and turns down what waits for you from there."
                    ),
                    "You let it in.",
                )
            }
            _ => unreachable!("the others are about an app"),
        };
        Ok(policy::plain(action, Target::Nothing, by, &effect, &[need]))
    }
    /// Does it, and tells whoever approved it what they asked to see. Nobody holds `busy`.
    pub(crate) fn do_at_once(&self, id: u64, action: &Action, by: &Actor) -> Answer {
        let told = match action {
            Action::ShowSecret { app, secret } => self.secret(app, secret, by).map(Some),
            Action::ShowBackupPassword => self.backup_password().map(Some).map_err(internal),
            Action::KeptBackupPassword => self.password_saved().map(|()| None).map_err(internal),
            Action::AddAgent { name } => self.add_agent(name).map(Some),
            Action::RemoveAgent { name } => self.remove_agent(name).map(|()| None),
            _ => unreachable!("the others are about an app"),
        };
        let (state, step) = match &told {
            Ok(_) => (State::Done, "Done."),
            Err(failure) => (State::Failed, failure.message.as_str()),
        };
        self.end(id, state, step);
        let mut reply = self.change(id)?;
        if let Reply::Change(change) = &mut reply {
            change.told = told.unwrap_or_default();
        }
        Ok(reply)
    }

    fn secret(&self, app: &str, secret: &str, by: &Actor) -> Result<String, Failure> {
        match self.present(app)?.secrets.get(secret) {
            Some(held) if held.typed && *by != Actor::Owner => fail(
                Code::OwnerOnly,
                "The owner typed this secret, so they have it. Agents can't ask to see it.",
            ),
            Some(held) => Ok(held.value.clone()),
            None => fail(
                Code::NotFound,
                format!(
                    "`{app}` has no value for a secret called \"{}\".",
                    clean(secret, 48)
                ),
            ),
        }
    }
    fn may_add(&self, name: &str) -> Result<(), Failure> {
        if name == AGENT {
            return fail(
                Code::Invalid,
                "`wake` is the agent that Trine starts itself. Choose another name.",
            );
        }
        if !is_name(name) {
            return fail(
                Code::Invalid,
                "Use up to 32 lowercase letters, digits and dashes for an agent's name, starting with a letter.",
            );
        }
        if self.is_let_in(name).map_err(internal)? {
            return fail(
                Code::Invalid,
                format!(
                    "There is an agent called `{name}` already. Remove it first, or choose another name."
                ),
            );
        }
        Ok(())
    }
    /// `name` may be `@ana`, for all agents of that user of the box.
    fn is_let_in(&self, name: &str) -> Result<bool, String> {
        Ok(match name.strip_prefix('@') {
            Some(user) => self.store.accounts()?.iter().any(|a| a.user == user),
            None => self.store.agents()?.iter().any(|a| a.name == name),
        })
    }
    fn add_agent(&self, name: &str) -> Result<String, Failure> {
        self.may_add(name)?;
        let token = auth::new_token().map_err(internal)?;
        self.store
            .put_agent(name, &auth::hash(&token), now())
            .map_err(internal)?;
        Ok(token)
    }
    fn remove_agent(&self, name: &str) -> Result<(), Failure> {
        let _busy = self.decide();
        let removed = match name.strip_prefix('@') {
            Some(user) => self.store.remove_account(user),
            None => self.store.remove_agent(name),
        };
        if !removed.map_err(internal)? {
            return fail(Code::NotFound, "It was gone already.");
        }
        let agent = Actor::Agent { name: name.into() };
        for change in self.waiting_of(&agent).map_err(internal)? {
            self.turn_down(change.id, "Its agent was removed.")
                .map_err(internal)?;
        }
        Ok(())
    }
}

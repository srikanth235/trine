//! What touches no app: telling the owner a secret, and who is let in. They are changes like all
//! others, so an agent can ask for them, the owner decides, and they are on record.
use crate::{
    backup::PASSWORD,
    engine::{Answer, Engine, fail, internal},
    places::kind,
    policy,
    policy::{Plan, Target},
    store::CHAT,
    text::clean,
};
use trine_core::api::{Action, Actor, Code, Failure, PlaceKind, Reply, State, Told};

impl Engine {
    pub(crate) fn plan_at_once(&self, action: &Action, by: &Actor) -> Result<Plan, Failure> {
        let (effect, need) = match action {
            Action::ExportKit => (
                "Give the owner a private recovery kit for this server.".into(),
                "Keep this document off the server. Store credentials separately.",
            ),
            Action::Emergency { .. } => return self.plan_operation(action, by),
            Action::Invite { .. } | Action::SetRole { .. } | Action::RemovePerson { .. } => {
                return self.plan_person(action, by);
            }
            Action::Alerts { .. }
            | Action::Objective { .. }
            | Action::Recurring { .. }
            | Action::AgentGuard { .. }
            | Action::LockBackups { .. }
            | Action::WebPolicy { .. }
            | Action::BlockIp { .. }
            | Action::TrafficWatch { .. }
            | Action::RateLimit { .. }
            | Action::WebAccess { .. }
            | Action::Firewall { .. }
            | Action::ImagePolicy { .. }
            | Action::Delegate { .. }
            | Action::RecoveryTarget { .. }
            | Action::ConfirmCheck { .. }
            | Action::Schedule { .. } => {
                return self.plan_operation(action, by);
            }
            Action::ShowSecret { app, secret } => {
                self.secret(app, secret, by)?;
                (
                    format!("Shows you the secret `{secret}` of `{app}`."),
                    "Whoever has it can use it.",
                )
            }
            Action::ShowBackupPassword => {
                let made = self.store.get(PASSWORD).map_err(internal)?.is_some();
                if !made && self.config().backup.is_none() {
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
            Action::Pair {
                name,
                cloud,
                phone,
                person,
            } => {
                let kind = kind(name.as_deref(), *cloud, *phone, person.as_deref())?;
                let name = name.as_deref().unwrap_or(CHAT);
                self.may_pair(name, kind)?;
                match (kind, self.whose(person.as_deref())?) {
                    (_, Some(person)) => (
                        format!(
                            "Shows you a picture and a short code, for {}'s phone, tablet or computer. It becomes `{name}` and opens the apps for {}, from anywhere. It shows nothing else of this server.",
                            person.title,
                            person.role.group()
                        ),
                        "Whoever uses the code first, within ten minutes, is signed in to those apps as them, until you disconnect it.",
                    ),
                    (PlaceKind::Chat, _) => (
                        "Shows you a message to paste in a chat of your Claude, ChatGPT or Grok app. That chat can then look after this server."
                            .into(),
                        "Whoever uses the message first, within ten minutes, can do all that an agent may, until you disconnect it. What can't be undone still asks you here.",
                    ),
                    (PlaceKind::Phone, _) => (
                        format!(
                            "Shows you a picture and a short code, for a phone, tablet or computer of yours. It becomes `{name}`. In its browser you can see how things are and approve changes from anywhere, after you sign in with your password."
                        ),
                        "You can then approve anything there, each time with your fingerprint, face or screen lock.",
                    ),
                    (PlaceKind::Device | PlaceKind::User, _) => (
                        format!(
                            "Shows you a code that pairs one computer, as `{name}`. Agents there can then use this server from anywhere, and you can open this dashboard there."
                        ),
                        "Whoever uses the code first, within ten minutes, can do all that an agent may, until you disconnect it.",
                    ),
                    (PlaceKind::Cloud, _) => (
                        format!(
                            "Shows you a key for cloud sessions, as `{name}`. Agents there can then use this server from anywhere."
                        ),
                        "Whoever has the key can do all that an agent may, until you disconnect it. Only it can't have anything erased for good, or see a password.",
                    ),
                }
            }
            Action::ShutOut { name } => {
                self.is_let_in(name)?;
                (
                    format!(
                        "Disconnects `{name}` at once, and turns down what waits for you from there."
                    ),
                    "You let them in.",
                )
            }
            _ => unreachable!("the others are about an app"),
        };
        Ok(policy::plain(action, Target::Nothing, by, &effect, &[need]))
    }
    /// Does it, and tells whoever approved it what they asked to see. Nobody holds `busy`.
    pub(crate) fn do_at_once(&self, id: u64, action: &Action, by: &Actor) -> Answer {
        let plainly = |text| {
            Some(Told {
                text,
                steps: vec![],
                qr: vec![],
            })
        };
        let told = match action {
            Action::Emergency { .. } => return self.do_emergency(id, action, by),
            Action::ExportKit => self.private_kit().map(plainly),
            Action::Alerts { .. }
            | Action::Objective { .. }
            | Action::Recurring { .. }
            | Action::AgentGuard { .. }
            | Action::LockBackups { .. }
            | Action::WebPolicy { .. }
            | Action::BlockIp { .. }
            | Action::TrafficWatch { .. }
            | Action::RateLimit { .. }
            | Action::WebAccess { .. }
            | Action::Firewall { .. }
            | Action::ImagePolicy { .. }
            | Action::Delegate { .. }
            | Action::RecoveryTarget { .. }
            | Action::ConfirmCheck { .. }
            | Action::Schedule { .. } => {
                return self.save_operation(id, action, by);
            }
            Action::ShowSecret { app, secret } => self.secret(app, secret, by).map(plainly),
            Action::ShowBackupPassword => self.backup_password().map(plainly).map_err(internal),
            Action::KeptBackupPassword => self.password_saved().map(|()| None).map_err(internal),
            Action::Pair {
                name,
                cloud,
                phone,
                person,
            } => {
                let (name, person) = (name.as_deref(), person.as_deref());
                kind(name, *cloud, *phone, person)
                    .and_then(|kind| self.pair(name.unwrap_or(CHAT), kind, person))
                    .map(Some)
            }
            Action::Invite { .. } | Action::SetRole { .. } | Action::RemovePerson { .. } => {
                self.do_to_person(action)
            }
            Action::ShutOut { name } => self.shut_out(name).map(|()| None),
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
        let secrets = self.present(app)?.secrets;
        match secrets.get(secret) {
            Some(held) if held.typed && !by.is_owner() => fail(
                Code::OwnerOnly,
                "The owner typed this secret, so they have it. Agents can't ask to see it.",
            ),
            Some(held) => Ok(held.value.clone()),
            None => fail(
                Code::NotFound,
                format!(
                    "`{app}` has no value for a secret called \"{}\". It has: {}.",
                    clean(secret, 48),
                    secrets.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            ),
        }
    }
}

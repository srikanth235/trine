//! A locked-out owner can use a one-time offline key on the server itself.
//! The engine stores only its verifier. The approval response is the one
//! place where the owner receives a newly prepared key.
mod db;

use crate::{
    auth,
    engine::{Answer, Engine, fail, internal},
};
use rusqlite::Connection;
use serde_json::Value;
use trine_core::{
    api::{Action, Actor, Code, Failure, Reply, State, Told},
    manifest::is_name,
};

fn failed(_: rusqlite::Error) -> Failure {
    internal("Could not complete the emergency operation safely. Check emergency_status before retrying.".into())
}

fn effect(db: &Connection, action: &Action, simulated: bool) -> Result<String, Failure> {
    let Action::Emergency { mode, device } = action else {
        return fail(Code::Invalid, "Expected an emergency operation.");
    };
    match (mode.as_str(), device.as_deref()) {
        ("prepare", None) => {
            let old = db::prepared(db).map_err(failed)?;
            let replace = old["change"]
                .as_u64()
                .map(|id| format!(" Invalidate the previous key from change {id}."))
                .unwrap_or_default();
            Ok(format!(
                "Show the owner a new offline recovery key once.{replace} Anyone with this key \
                 and administrator access on the server can replace the dashboard password, \
                 disconnect all devices and freeze agent writes. Store it away from the server. \
                 Apps stay online."
            ))
        }
        ("lockdown", device) => {
            let revoke = if let Some(name) = device {
                let invalid = "Choose a connected device, paired computer, chat app or cloud key from agents.";
                if !is_name(name) {
                    return fail(Code::Invalid, invalid);
                }
                let Some(label) = db::registration(db, name).map_err(failed)? else {
                    return fail(Code::Invalid, invalid);
                };
                format!("Revoke {label}. Other agents can still read.")
            } else {
                "Disconnect all connected devices, paired computers, chat apps, cloud keys and local agents.".into()
            };
            Ok(format!(
                "{revoke} Freeze agent writes, sign you out everywhere, invalidate \
                 setup and pairing codes, reject pending requests and cancel queued and recurring \
                 maintenance. Running work may finish. Apps and automatic backups continue. \
                 Sign in again with your password to restore access."
            ))
        }
        ("drill", None) if simulated => Ok(
            "Rehearse owner recovery with a throwaway key on this simulated server. Roll back \
             all access and queue changes and record the result. Check your real key separately."
                .into(),
        ),
        ("drill", None) => fail(
            Code::Invalid,
            "Run this drill on a disposable simulated server. To check the offline key privately, \
             use sudo trine recover-owner drill on the server.",
        ),
        _ => fail(
            Code::Invalid,
            "Choose prepare, drill or lockdown. An optional device is valid only for lockdown.",
        ),
    }
}

impl Engine {
    pub(crate) fn emergency_effect(&self, action: &Action) -> Result<String, Failure> {
        effect(&self.store.db(), action, self.simulated)
    }
    pub(crate) fn emergency_status(&self) -> Result<Value, Failure> {
        db::status(&self.store.db(), self.simulated).map_err(failed)
    }
    pub(crate) fn do_emergency(&self, id: u64, action: &Action, by: &Actor) -> Answer {
        // Both paths acquire the sign-in lock before the decision lock. No
        // old login can finish creating a session after the lockdown commits.
        let login = self.attempts.hold();
        let guard = self.decide();
        let (approved, _) = self
            .store
            .change(id)
            .map_err(internal)?
            .ok_or_else(|| internal("Missing emergency change.".into()))?;
        if approved.state != State::Running || approved.action != *action || approved.by != *by {
            return fail(Code::Conflict, "This emergency change is no longer ready.");
        }
        let save = || -> Result<Option<String>, Failure> {
            self.authorize(by, Some(action))?;
            let mut plan = self.plan_operation(action, by)?;
            self.classify(&mut plan, by, &self.store.apps().map_err(internal)?)?;
            if approved.preview != plan.preview {
                return fail(
                    Code::Conflict,
                    "The emergency target changed. Review a new proposal.",
                );
            }
            let Action::Emergency { mode, device } = action else {
                return fail(Code::Invalid, "Expected an emergency operation.");
            };
            let key = if mode == "prepare" {
                Some(auth::random_text(40).map_err(internal)?)
            } else {
                None
            };
            let test = if mode == "drill" {
                Some((
                    auth::hash(&auth::new_token().map_err(internal)?),
                    auth::password_record(&auth::new_token().map_err(internal)?)
                        .map_err(internal)?,
                ))
            } else {
                None
            };
            db::transaction(&self.store, |tx| {
                let current = effect(tx, action, self.simulated)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                if approved.preview.effects != [current] {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                match (mode.as_str(), &key, &test) {
                    ("prepare", Some(key), _) => db::issue(tx, &auth::hash(key), id)?,
                    ("drill", _, Some((digest, password))) => db::drill(tx, digest, password)?,
                    ("lockdown", _, _) => {
                        db::lockdown(tx, device.as_deref(), false)?;
                    }
                    _ => return Err(rusqlite::Error::InvalidQuery),
                }
                db::done(tx, id)
            })
            .map_err(failed)?;
            Ok(key)
        };
        let key = match save() {
            Ok(value) => value,
            Err(error) => {
                self.end(id, State::Failed, &error.message);
                None
            }
        };
        drop(guard);
        drop(login);
        let mut reply = self.change(id)?;
        if let Reply::Change(change) = &mut reply {
            change.told = key.map(|text| Told {
                text,
                steps: vec![],
                qr: vec![],
            });
        }
        Ok(reply)
    }

    pub(crate) fn recover_owner(
        &self,
        code: String,
        password: String,
        drill: bool,
        from: u32,
    ) -> Answer {
        // SAFETY: geteuid has no arguments. Only a disposable simulation can
        // use its own non-root UID in place of the server administrator.
        if from != 0 && !(self.simulated && from == unsafe { libc::geteuid() }) {
            return fail(
                Code::OwnerOnly,
                "Use sudo trine recover-owner at a private server terminal.",
            );
        }
        if drill && !password.is_empty()
            || !drill && (password.trim().chars().count() < 10 || password.chars().count() > 1024)
        {
            return fail(
                Code::Invalid,
                "For recovery, choose a new password of 10 to 1024 characters. A drill takes no password.",
            );
        }
        let digest = auth::hash(code.trim());
        let right = self
            .attempts
            .attempt(from, || {
                if !db::matches(&self.store.db(), &digest).map_err(|e| failed(e).message)? {
                    return Ok(false);
                }
                let verifier = (!drill)
                    .then(|| auth::password_record(&password))
                    .transpose()?;
                let _guard = self.decide();
                db::transaction(&self.store, |tx| {
                    db::use_key(tx, &digest, verifier.as_deref())
                })
                .map(|result| result.is_some())
                .map_err(|e| failed(e).message)
            })
            .or_else(|e| fail(Code::SignIn, e))?;
        if !right {
            return fail(
                Code::SignIn,
                "The recovery key is invalid, replaced or already used.",
            );
        }
        Ok(Reply::Done)
    }
}

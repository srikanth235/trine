//! A private change arms delivery to a tested local receiver. Observations
//! and outstanding HTTP deliveries survive engine and receiver restarts.
mod delivery;
mod outbox;

pub use delivery::Endpoint;
pub use outbox::{Channel, Dispatch};

use crate::{
    engine::{Engine, fail, internal},
    now,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc};
use trine_core::api::{Action, Actor, Code, Failure, Health, Reply};

const SETTING: &str = "alerts";
const SETUP: &str = "The owner must configure a private alerts.url beside config.toml. Read the alert delivery guide.";

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    revision: u64,
    channel: Channel,
}

fn read(text: Option<&str>) -> Result<Saved, String> {
    text.map(serde_json::from_str)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| "Could not load the alert delivery record.".into())
}

fn encode(saved: &Saved) -> Result<String, String> {
    serde_json::to_string(saved).map_err(|_| "Could not save the alert delivery record.".into())
}

/// Called inside the same SQLite transaction that marks the change done.
pub(crate) fn apply(previous: Option<&str>, id: u64, action: &Action) -> Result<String, String> {
    let mut saved = read(previous)?;
    let Action::Alerts { mode, incident } = action else {
        return Err("Expected an alert delivery change.".into());
    };
    match (mode.as_str(), incident) {
        ("enable", None) => saved.channel.enable()?,
        ("disable", None) => saved.channel.disable(),
        ("test", None) => saved.channel.test()?,
        ("acknowledge", Some(id)) => saved.channel.acknowledge(*id)?,
        _ => return Err("Unknown alert delivery change.".into()),
    }
    saved.revision = id;
    encode(&saved)
}

impl Engine {
    fn endpoint(&self) -> Option<Endpoint> {
        Endpoint::load(&self.paths.config.with_file_name("alerts.url"))
    }

    pub(crate) fn alert_effect(&self, action: &Action) -> Result<String, Failure> {
        let Action::Alerts { mode, incident } = action else {
            return fail(Code::Invalid, "Expected an alert delivery change.");
        };
        let raw = self.store.get(SETTING).map_err(internal)?;
        let mut saved = read(raw.as_deref()).map_err(internal)?;
        let message = match (mode.as_str(), incident) {
            ("enable", None) => {
                let Some(endpoint) = self.endpoint() else { return fail(Code::Invalid, SETUP); };
                if !saved.channel.tested(&endpoint) {
                    return fail(Code::Invalid, "Test this destination first and confirm delivery in notifications.");
                }
                if let Err(e) = saved.channel.enable() {
                    return fail(Code::Invalid, e);
                }
                "Send incident and recovery notices for active problems and pending decisions to the tested local receiver. No app names or problem details are sent.".into()
            }
            ("disable", None) => "Stop local delivery and cancel pending notices. A request already in flight may arrive. Independent observers continue.".into(),
            ("test", None) => {
                if self.endpoint().is_none() { return fail(Code::Invalid, SETUP); }
                "Queue a single test for the owner's local receiver. Check notifications for the receipt. This does not enable delivery.".into()
            }
            ("acknowledge", Some(id)) => {
                if let Err(e) = saved.channel.acknowledge(*id) {
                    return fail(Code::Conflict, e);
                }
                format!("Acknowledge incident {id} and stop its opening retries. Keep watching for recovery. This does not fix the underlying problem.")
            }
            _ => return fail(Code::Invalid, "Choose enable, disable, test, or acknowledge. Supply incident only for acknowledge."),
        };
        Ok(format!(
            "{message} Current delivery revision {}.",
            saved.revision
        ))
    }

    pub(crate) fn alert_report(&self) -> Result<Value, String> {
        let saved = read(self.store.get(SETTING)?.as_deref())?;
        let mut report = saved.channel.report(self.endpoint().as_ref());
        report["revision"] = saved.revision.into();
        Ok(report)
    }

    /// Group changing counts and timestamps into one continuing incident per
    /// affected app, one for server problems, and one for pending decisions.
    fn active_alerts(&self, channel: &Channel) -> Result<BTreeSet<String>, String> {
        let Reply::Status(status) = self.status(Actor::Trine)? else {
            return Err("Could not read the server status.".into());
        };
        let mut active = BTreeSet::new();
        // A restart or an in-progress change can temporarily hide an app's
        // previous health evidence. Wait for a settled reading before recovery.
        for app in status.apps {
            let scope = format!("app:{}", app.name);
            if (app.health == Health::Starting || app.change.is_some()) && channel.open(&scope) {
                active.insert(scope);
            }
        }
        for problem in status.problems {
            active.insert(
                problem
                    .app
                    .map_or_else(|| "server".into(), |app| format!("app:{app}")),
            );
        }
        if status
            .waiting
            .iter()
            .any(|change| !matches!(change.action, Action::Alerts { .. }))
        {
            active.insert("decisions".into());
        }
        Ok(active)
    }

    pub(crate) fn alerts_tick(self: &Arc<Self>) -> Result<(), String> {
        let Some(raw) = self.store.get(SETTING)? else {
            return Ok(());
        };
        let mut saved = read(Some(&raw))?;
        // Status reads the decision lock. Snapshot outside it, then discard a
        // stale observation if an approval or a delivery changed the record.
        if saved.channel.enabled() {
            let active = self.active_alerts(&saved.channel)?;
            saved.channel.observe(&active)?;
        }
        let endpoint = self.endpoint();
        let dispatch = endpoint
            .as_ref()
            .and_then(|e| saved.channel.claim(e, now()));
        let next = encode(&saved)?;
        if next == raw {
            return Ok(());
        }
        {
            let _guard = self.decide();
            if self.store.get(SETTING)?.as_ref() != Some(&raw) {
                return Ok(());
            }
            self.store.set(SETTING, Some(&next))?;
        }
        let (Some(endpoint), Some(work)) = (endpoint, dispatch) else {
            return Ok(());
        };
        // A slow sink must not stall app supervision. At most one small event
        // is started per tick and each socket has a cumulative deadline.
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("alert delivery".into())
            .spawn(move || {
                let ok = endpoint.send(&work, false);
                if let Some(engine) = weak.upgrade()
                    && engine.finish_alert(&work, ok).is_err()
                {
                    eprintln!("Could not record the alert receipt.");
                }
            })
            .map_err(|_| "Could not start alert delivery.")?;
        Ok(())
    }

    fn finish_alert(&self, work: &Dispatch, accepted: bool) -> Result<(), String> {
        let _guard = self.decide();
        let mut saved = read(self.store.get(SETTING)?.as_deref())?;
        saved.channel.complete(work, accepted);
        self.store.set(SETTING, Some(&encode(&saved)?))
    }
}

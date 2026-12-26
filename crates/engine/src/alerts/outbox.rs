//! Durable transitions shared by the engine and a paired observer. A notice
//! keeps its random id across retries. A receiver can therefore deduplicate a
//! retry after a crash between HTTP acceptance and the local commit.
use super::Endpoint;
use crate::now;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const CAPACITY: usize = 64;
const ATTEMPTS: u8 = 8;

#[derive(Serialize, Deserialize, Default)]
pub struct Channel {
    enabled_for: Option<[u8; 32]>,
    tested: Option<[u8; 32]>,
    test: Option<Notice>,
    next_id: u64,
    incidents: Vec<Incident>,
    full: bool,
}

#[derive(Serialize, Deserialize)]
struct Incident {
    id: u64,
    scope: String,
    opened: Notice,
    acknowledged_at: Option<i64>,
    recovered: Option<Notice>,
    disabled_at: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct Notice {
    id: String,
    at: i64,
    attempts: u8,
    retry_at: Option<i64>,
    delivered_at: Option<i64>,
    failed_at: Option<i64>,
    cancelled_at: Option<i64>,
}

pub struct Dispatch {
    pub(super) destination: [u8; 32],
    pub(super) token: String,
    pub(super) incident: Option<u64>,
    pub(super) kind: &'static str,
    pub(super) at: i64,
}

impl Notice {
    fn new() -> Result<Self, String> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| "Could not issue an alert id.")?;
        let at = now();
        Ok(Self {
            id: format!("{:032x}", u128::from_be_bytes(bytes)),
            at,
            attempts: 0,
            retry_at: Some(at),
            delivered_at: None,
            failed_at: None,
            cancelled_at: None,
        })
    }

    fn cancel(&mut self) {
        if self.retry_at.take().is_some() {
            self.cancelled_at = Some(now());
        }
    }

    fn claim(
        &mut self,
        endpoint: &Endpoint,
        at: i64,
        incident: Option<u64>,
        kind: &'static str,
    ) -> Option<Dispatch> {
        if self.attempts >= ATTEMPTS || self.retry_at.is_none_or(|due| due > at) {
            return None;
        }
        self.attempts += 1;
        self.retry_at = (self.attempts < ATTEMPTS).then(|| at + (30 << (self.attempts - 1)));
        Some(Dispatch {
            destination: endpoint.fingerprint,
            token: self.id.clone(),
            incident,
            kind,
            at: self.at,
        })
    }

    fn finish(&mut self, accepted: bool) {
        if accepted {
            self.delivered_at = Some(now());
            self.retry_at = None;
            self.cancelled_at = None;
        } else {
            self.failed_at = Some(now());
        }
    }
}

impl Incident {
    fn open(&self) -> bool {
        self.disabled_at.is_none() && self.recovered.is_none()
    }

    fn settled(&self) -> bool {
        !self.open() && self.recovered.as_ref().is_none_or(|r| r.retry_at.is_none())
    }
}

impl Channel {
    pub fn enabled(&self) -> bool {
        self.enabled_for.is_some()
    }

    pub fn enabled_for(&self, endpoint: &Endpoint) -> bool {
        self.enabled_for.as_ref() == Some(&endpoint.fingerprint)
    }

    pub fn tested(&self, endpoint: &Endpoint) -> bool {
        self.tested.as_ref() == Some(&endpoint.fingerprint)
            && self.test.as_ref().is_some_and(|t| t.delivered_at.is_some())
    }

    pub fn test(&mut self) -> Result<(), String> {
        self.test = Some(Notice::new()?);
        Ok(())
    }

    pub fn enable(&mut self) -> Result<(), String> {
        if self.test.as_ref().is_none_or(|t| t.delivered_at.is_none()) || self.tested.is_none() {
            return Err("First confirm a successful delivery test in notifications.".into());
        }
        if self.enabled() && self.enabled_for != self.tested {
            return Err("Disable the old destination before enabling a new one.".into());
        }
        self.enabled_for = self.tested;
        Ok(())
    }

    pub fn disable(&mut self) {
        self.enabled_for = None;
        self.full = false;
        if let Some(test) = &mut self.test {
            test.cancel();
        }
        for incident in &mut self.incidents {
            if incident.open() {
                incident.disabled_at = Some(now());
            }
            incident.opened.cancel();
            if let Some(recovery) = &mut incident.recovered {
                recovery.cancel();
            }
        }
    }

    pub fn acknowledge(&mut self, id: u64) -> Result<(), String> {
        let Some(incident) = self
            .incidents
            .iter_mut()
            .find(|i| i.id == id && i.open() && i.acknowledged_at.is_none())
        else {
            return Err("Choose an open, unacknowledged incident.".into());
        };
        incident.acknowledged_at = Some(now());
        incident.opened.cancel();
        Ok(())
    }

    pub(super) fn open(&self, scope: &str) -> bool {
        self.incidents.iter().any(|i| i.open() && i.scope == scope)
    }

    pub fn observe(&mut self, active: &BTreeSet<String>) -> Result<(), String> {
        if !self.enabled() {
            return Ok(());
        }
        self.full = false;
        for incident in &mut self.incidents {
            if incident.open() && !active.contains(&incident.scope) {
                incident.opened.cancel();
                incident.recovered = Some(Notice::new()?);
            }
        }
        for scope in active {
            if self.open(scope) {
                continue;
            }
            if self.incidents.len() >= CAPACITY {
                let Some(oldest) = self.incidents.iter().position(Incident::settled) else {
                    self.full = true;
                    break;
                };
                self.incidents.remove(oldest);
            }
            self.next_id = self
                .next_id
                .checked_add(1)
                .ok_or("Alert numbers exhausted.")?;
            self.incidents.push(Incident {
                id: self.next_id,
                scope: scope.clone(),
                opened: Notice::new()?,
                acknowledged_at: None,
                recovered: None,
                disabled_at: None,
            });
        }
        Ok(())
    }

    /// Reserve at most one delivery. Persist the reservation before posting.
    pub fn claim(&mut self, endpoint: &Endpoint, at: i64) -> Option<Dispatch> {
        if let Some(work) = self
            .test
            .as_mut()
            .and_then(|t| t.claim(endpoint, at, None, "test"))
        {
            return Some(work);
        }
        if !self.enabled_for(endpoint) {
            return None;
        }
        for i in &mut self.incidents {
            let work = if let Some(recovered) = &mut i.recovered {
                recovered.claim(endpoint, at, Some(i.id), "recovered")
            } else {
                i.opened.claim(endpoint, at, Some(i.id), "opened")
            };
            if work.is_some() {
                return work;
            }
        }
        None
    }

    pub fn complete(&mut self, work: &Dispatch, accepted: bool) {
        if let Some(test) = self.test.as_mut().filter(|t| t.id == work.token) {
            test.finish(accepted);
            test.retry_at = None; // Tests are one-shot. Another test requires an explicit decision.
            if accepted {
                self.tested = Some(work.destination);
            }
            return;
        }
        for i in &mut self.incidents {
            if i.opened.id == work.token {
                i.opened.finish(accepted);
            } else if let Some(recovery) = i.recovered.as_mut().filter(|r| r.id == work.token) {
                recovery.finish(accepted);
            }
        }
    }

    pub fn report(&self, endpoint: Option<&Endpoint>) -> Value {
        json!({
            "configured": endpoint.is_some(),
            "tested": endpoint.is_some_and(|e| self.tested(e)),
            "enabled": self.enabled(),
            "destination_changed": self.enabled() && !endpoint.is_some_and(|e| self.enabled_for(e)),
            "test": self.test,
            "incidents": self.incidents,
            "capacity_reached": self.full
        })
    }
}

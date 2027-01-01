//! Evidence of load, not attribution. Only the local HTTP service can submit samples.
use crate::{
    auth,
    engine::{Answer, Engine, fail, internal, lock},
    gateway::Activation,
    now,
    text::clean,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use trine_core::{
    address::{Address, Served},
    api::{Action, Code, Failure, Problem, Reply, WebCounts, WebRule, WebSample},
    config::Config,
};

pub(crate) const PRESSURE_WINDOWS: usize = 3;

#[derive(Default)]
pub(crate) struct Traffic {
    last: Option<(i64, WebSample)>,
    observations: Value,
    // Version, last sample end, number of successive pressured windows.
    streaks: BTreeMap<u64, (u64, i64, u32)>,
    windows: VecDeque<(i64, WebSample)>,
    alerts: BTreeMap<String, Problem>,
    /// The address that is to take the place of the one there is, once it works.
    pub(crate) coming: Option<Address>,
    /// How often the web server asked what to do.
    pub(crate) exchanges: u64,
}
impl Traffic {
    /// What the web server said about that address just now.
    pub(crate) fn served(&self, address: &Address) -> Option<Served> {
        let (at, sample) = self.last.as_ref()?;
        let served = sample.served.iter();
        let mut here = served.filter(|s| (&s.name, s.port) == (&address.name, address.port));
        here.next().filter(|_| now() - at <= 10).cloned()
    }
    /// Where the web server answers itself. The one that is coming may be the same with a new token.
    fn serve(&self, config: &Config) -> Vec<Address> {
        let at = |address: &Address| (address.name.clone(), address.port);
        let coming = self.coming.as_ref().map(at);
        let here = config.address.iter().filter(|a| Some(at(a)) != coming);
        here.chain(&self.coming)
            .filter(|a| !a.proxy)
            .cloned()
            .collect()
    }
    pub(crate) fn runtime(&self) -> (Option<i64>, Value) {
        (
            self.last.as_ref().map(|(at, _)| *at),
            self.observations.clone(),
        )
    }
}
fn suspected(c: &WebCounts) -> bool {
    c.requests >= 1000
        || (c.requests >= 100 && c.errors.saturating_add(c.slow) >= c.requests.div_ceil(4))
}
impl Engine {
    /// Return app names from three successive completed windows. Never include
    /// clients, paths, or any other request-controlled text in a wake prompt.
    pub(crate) fn sustained_pressure(&self) -> Vec<String> {
        let data = lock(&self.traffic);
        let mut last = now();
        if data.windows.len() < PRESSURE_WINDOWS
            || data
                .windows
                .iter()
                .take(PRESSURE_WINDOWS)
                .any(|(at, sample)| {
                    let gap = last - at;
                    last = *at;
                    !(0..=15).contains(&gap) || sample.seconds > 15
                })
        {
            return vec![];
        }
        data.windows[0]
            .1
            .apps
            .keys()
            .filter(|app| {
                data.windows
                    .iter()
                    .take(PRESSURE_WINDOWS)
                    .all(|(_, s)| s.apps.get(*app).is_some_and(suspected))
            })
            .cloned()
            .collect()
    }
    pub(crate) fn web_rule(&self, born: u64) -> Result<WebRule, Failure> {
        let mut rule = WebRule::default();
        for key in ["rate", "access"] {
            if let Some(value) = self.store.get(&format!("{key}:{born}")).map_err(internal)? {
                match serde_json::from_str::<Action>(&value)
                    .map_err(|_| internal("Unreadable HTTP policy.".into()))?
                {
                    Action::RateLimit {
                        per_second, until, ..
                    } if until > now() => {
                        rule.per_second = per_second;
                        rule.limit_until = until;
                    }
                    Action::WebAccess { mode, until, .. } => {
                        rule.closed = mode == "closed"
                            || mode == "temporary" && until.is_none_or(|end| end <= now());
                        rule.open_until = until;
                    }
                    _ => {}
                }
            }
        }
        rule.closed |= self.objective_closed(born)? || self.recovery_closed(born)?;
        Ok(rule)
    }
    pub(crate) fn is_web(&self, from: u32) -> Result<(), Failure> {
        // SAFETY: geteuid takes no arguments and cannot fail.
        let itself = self.simulated && from == unsafe { libc::geteuid() };
        if itself || auth::user_name(from).as_deref() == Some(trine_host::WEB_USER) {
            return Ok(());
        }
        fail(Code::OwnerOnly, "Only the local web service asks this.")
    }
    pub(crate) fn web_sample(&self, sample: WebSample, from: u32) -> Answer {
        self.is_web(from)?;
        self.web_sample_at(sample, now())
    }
    pub(crate) fn web_sample_at(&self, mut sample: WebSample, at: i64) -> Answer {
        let apps = self.store.apps().map_err(internal)?;
        let mut rules = BTreeMap::new();
        let mut gateways = BTreeMap::new();
        for (name, app) in &apps {
            let rule = self.web_rule(app.born)?;
            // Preserve a closed gate throughout removal and undo, including
            // the interval before the next exchange after reactivation.
            if (!app.removed && app.manifest.web.is_some()) || rule != WebRule::default() {
                rules.insert(name.clone(), rule);
                gateways.insert(name.clone(), self.gateway(app)?);
            }
        }
        sample.apps.retain(|name, _| rules.contains_key(name));
        sample.served.truncate(4);
        for served in &mut sample.served {
            for said in [&mut served.step, &mut served.problem]
                .into_iter()
                .flatten()
            {
                *said = clean(said, 400);
            }
        }
        // The web service asks this every second, so the proxy hears of a new app when it does.
        self.show_listener(&apps);
        let phones = self.phones(&apps).map_err(internal)?;
        let config = self.config();
        let mut data = lock(&self.traffic);
        data.exchanges += 1;
        data.observations = std::mem::take(&mut sample.gateway);
        data.streaks.retain(|_, (_, last, _)| at - *last <= 15);
        for (name, g) in &gateways {
            if let Some(&version) = g.versions.get("mitigation")
                && g.running
                && g.mitigation.per_second > 0
                && (10..=15).contains(&sample.seconds)
            {
                let entry = data.streaks.entry(g.born).or_default();
                let pressured = sample.apps.get(name).is_some_and(suspected);
                if entry.0 != version || !pressured || !(8..=15).contains(&(at - entry.1)) {
                    entry.2 = 0;
                }
                *entry = (version, at, entry.2.saturating_add(u32::from(pressured)));
                if entry.2 >= PRESSURE_WINDOWS as u32 {
                    let mut history = self.activations(g.born)?;
                    if history
                        .first()
                        .is_none_or(|e| e.policy != version || e.cooldown_until <= at)
                    {
                        let until = at + i64::from(g.mitigation.duration_seconds);
                        history.insert(
                            0,
                            Activation {
                                policy: version,
                                started: at,
                                until,
                                cooldown_until: until + i64::from(g.mitigation.cooldown_seconds),
                                per_second: g.mitigation.per_second,
                                last_window_requests: sample.apps[name].requests,
                            },
                        );
                        history.truncate(20);
                        self.store
                            .set(
                                &format!("responses:{}", g.born),
                                Some(&json!(history).to_string()),
                            )
                            .map_err(internal)?;
                        entry.2 = 0;
                    }
                }
            }
            if let Some(rule) = rules.get_mut(name) {
                self.combine_limits(g, rule)?;
            }
        }
        data.alerts
            .retain(|name, p| at - p.since < 300 && (name.is_empty() || rules.contains_key(name)));
        let mut alert = |name: &str, c: &WebCounts| {
            data.alerts.insert(name.into(), Problem {
                app: (!name.is_empty()).then(|| name.to_owned()),
                since: at,
                text: format!(
                    "Suspected request flood or overload. {} requests, {} server errors, {} slow responses in {} seconds. Inspect traffic before limiting an app. This does not establish an attack.",
                    c.requests, c.errors, c.slow, sample.seconds
                ),
            });
        };
        if suspected(&sample.total) || sample.peak_connections >= 360 {
            alert("", &sample.total);
        }
        for (name, counts) in &sample.apps {
            if suspected(counts) {
                alert(name, counts);
            }
        }
        // Reports within a window are cumulative. Only store completed windows.
        if sample.seconds >= 10 {
            data.windows.push_front((at, sample.clone()));
            data.windows.truncate(30);
        }
        data.last = Some((at, sample));
        Ok(Reply::Report {
            data: json!(trine_core::gateway::Dispatch {
                url: config.url(),
                rules,
                gateways,
                serve: match self.simulated {
                    true => vec![],
                    false => data.serve(&config),
                },
                phones,
            }),
        })
    }
    pub(crate) fn traffic_alerts(&self) -> Vec<Problem> {
        lock(&self.traffic)
            .alerts
            .values()
            .filter(|a| now() - a.since < 300)
            .cloned()
            .collect()
    }
    pub(crate) fn traffic_report(&self, app: Option<&str>) -> Result<Value, Failure> {
        let mut rules = BTreeMap::new();
        if let Some(name) = app {
            self.present(name)?;
        }
        for (name, record) in self.store.apps().map_err(internal)? {
            if app.is_none_or(|a| a == name) && !record.removed && record.manifest.web.is_some() {
                let mut rule = self.web_rule(record.born)?;
                self.combine_limits(&self.gateway(&record)?, &mut rule)?;
                rules.insert(name, rule);
            }
        }
        let (mut latest, windows) = {
            let data = lock(&self.traffic);
            (data.last.clone(), data.windows.clone())
        };
        let history: Vec<_> = windows
            .into_iter()
            .filter(|(end, _)| now() - end <= 300)
            .map(|(end, window)| {
                let counts = match app {
                    Some(name) => window.apps.get(name),
                    None => Some(&window.total),
                };
                json!({"end":end,"seconds":window.seconds,"counts":counts,
                    "server_peak_connections":window.peak_connections})
            })
            .collect();
        let at = latest.as_ref().map(|(at, _)| *at);
        if let (Some(name), Some((_, sample))) = (app, &mut latest) {
            sample.apps.retain(|a, _| name == a);
        }
        let alerts: Vec<_> = self
            .traffic_alerts()
            .into_iter()
            .filter(|p| app.is_none() || p.app.is_none() || p.app.as_deref() == app)
            .collect();
        Ok(
            json!({"now":now(),"sample_at":at,"stale":at.is_none_or(|t|now()-t>6),"sample":latest.map(|s|s.1),
            "alerts":alerts,"rules":rules,"recent_windows":history,
            "history_scope":"Completed windows from the last five minutes, newest first, for the requested app or the whole server. A live sample at the same end time overlaps. No persisted addresses.",
            "scope":"HTTP seen by Trine. Total includes dashboard and invalid hosts. Peer counts are bounded and may reflect a proxy. Counters reset every 10 seconds. Limits apply to new requests, not established streams.",
            "detection":"Alerts last five minutes. At least 1000 requests, or 100 with slow and server error counts adding up to 25%, or 360 simultaneous connections. No upstream bandwidth measurement or proof of DDoS."}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_need_volume_or_correlated_distress() {
        let mut counts = WebCounts {
            requests: 99,
            errors: 50,
            ..Default::default()
        };
        assert!(!suspected(&counts));
        counts.requests = 150;
        assert!(suspected(&counts));
        counts.errors = 0;
        assert!(!suspected(&counts));
        counts.requests = 1000;
        assert!(suspected(&counts));
    }
}

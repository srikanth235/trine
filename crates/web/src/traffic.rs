//! Count requests locally and exchange one small report with the engine per second.
//! No headers, URLs, IPs or app bodies are sent. Only installed app names get buckets.
use super::{Body, Server, pages};
use hyper::{Response, StatusCode};
use std::{
    collections::{BTreeMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;
use trine_core::api::{Envelope, Reply, Request, WebCounts, WebRule, WebSample};

#[derive(Default)]
struct Bucket {
    stats: WebCounts,
    peers: HashSet<IpAddr>,
    allowance: Option<(Instant, u32)>,
}
impl Bucket {
    fn count(&mut self, peer: IpAddr) {
        self.stats.requests += 1;
        if self.peers.len() < 512 {
            self.peers.insert(peer);
        }
        self.stats.peers = self.peers.len() as u32;
    }
    fn gate(&mut self, rule: &WebRule, now: i64) -> Option<StatusCode> {
        if rule.closed || rule.open_until.is_some_and(|end| end <= now) {
            self.stats.denied += 1;
            return Some(StatusCode::FORBIDDEN);
        }
        if rule.per_second > 0 && rule.limit_until > now {
            let (start, used) = self.allowance.get_or_insert((Instant::now(), 0));
            if start.elapsed() >= Duration::from_secs(1) {
                *start = Instant::now();
                *used = 0;
            }
            if *used >= rule.per_second {
                self.stats.limited += 1;
                return Some(StatusCode::TOO_MANY_REQUESTS);
            }
            *used += 1;
        }
        None
    }
    fn result(&mut self, status: StatusCode, elapsed: Duration) {
        self.stats.denied += u64::from(status == StatusCode::FORBIDDEN);
        self.stats.limited += u64::from(status == StatusCode::TOO_MANY_REQUESTS);
        self.stats.errors += u64::from(status.is_server_error());
        self.stats.slow += u64::from(elapsed >= Duration::from_secs(2));
    }
    fn clear(&mut self) {
        self.peers.clear();
        self.stats = WebCounts::default();
    }
}
#[derive(Default)]
struct State {
    start: Option<Instant>,
    ready: bool,
    gateways: BTreeMap<String, Arc<trine_core::gateway::Gateway>>,
    refreshed: Option<Instant>,
    total: Bucket,
    peak: u32,
    apps: BTreeMap<String, (WebRule, Bucket)>,
}

#[derive(Default)]
pub(crate) struct Traffic(Mutex<State>);
impl Traffic {
    pub fn gateway(&self, name: &str) -> Option<Arc<trine_core::gateway::Gateway>> {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.gateways.get(name).cloned()
    }
    fn stats(&self, server: &Server) -> serde_json::Value {
        let apps = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gateways
            .clone();
        let mut stats = serde_json::Map::new();
        for (name, g) in apps {
            let key = format!("{name}:{}", g.born);
            stats.insert(name.clone(),serde_json::json!({"born":g.born,"versions":g.versions,
                "filter":server.filter.counts(&key),"cache":server.cache.counts(&key),"sessions":server.gates.count(&key)}));
        }
        serde_json::json!({"apps":stats,"https":server.https.status(),"datasets":server.sources.status()})
    }
    pub fn gate(&self, app: Option<&str>, peer: IpAddr) -> Option<Response<Body>> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.total.count(peer);
        let name = app?;
        if !state.ready
            || state
                .refreshed
                .is_some_and(|t| t.elapsed() > Duration::from_secs(15))
        {
            return Some(pages::text(
                StatusCode::SERVICE_UNAVAILABLE,
                "Waiting for the server's access rules.",
            ));
        }
        let (rule, bucket) = state.apps.get_mut(name)?;
        bucket.count(peer);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let status = bucket.gate(rule, now)?;
        if status == StatusCode::FORBIDDEN {
            state.total.stats.denied += 1;
            Some(pages::text(status, "Web access is closed."))
        } else {
            state.total.stats.limited += 1;
            let mut reply = pages::text(status, "Too many requests. Try again shortly.");
            reply.headers_mut().insert(
                hyper::header::RETRY_AFTER,
                hyper::header::HeaderValue::from_static("1"),
            );
            Some(reply)
        }
    }
    pub fn result(&self, app: Option<&str>, status: StatusCode, elapsed: Duration) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.total.result(status, elapsed);
        if let Some((_, bucket)) = app.and_then(|name| state.apps.get_mut(name)) {
            bucket.result(status, elapsed);
        }
    }
    pub fn connections(&self, open: u32) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.peak = state.peak.max(open);
    }
    fn sample(&self, open: u32) -> WebSample {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let elapsed = s.start.get_or_insert_with(Instant::now).elapsed().as_secs();
        let sample = WebSample {
            gateway: serde_json::Value::Null,
            seconds: elapsed.min(u64::from(u32::MAX)) as u32,
            connections: open,
            peak_connections: s.peak.max(open),
            total: s.total.stats.clone(),
            apps: s
                .apps
                .iter()
                .map(|(k, (_, v))| (k.clone(), v.stats.clone()))
                .collect(),
        };
        if elapsed >= 10 {
            s.start = Some(Instant::now());
            s.total.clear();
            s.peak = open;
            for (_, bucket) in s.apps.values_mut() {
                bucket.clear();
            }
        }
        sample
    }
    fn update(
        &self,
        rules: BTreeMap<String, WebRule>,
        policies: BTreeMap<String, trine_core::gateway::Gateway>,
    ) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.ready = true;
        state.refreshed = Some(Instant::now());
        state.gateways = policies
            .into_iter()
            .map(|(k, v)| (k, Arc::new(v)))
            .collect();
        state.apps.retain(|app, _| rules.contains_key(app));
        for (name, rule) in rules {
            let (previous, bucket) = state.apps.entry(name).or_default();
            if *previous != rule {
                bucket.allowance = None;
                *previous = rule;
            }
        }
    }
}
pub async fn exchange(server: &Server, slots: &Semaphore) {
    let _exchange = server.exchange.lock().await;
    let open = (super::CONNECTIONS - slots.available_permits()) as u32;
    let mut sample = server.traffic.sample(open);
    sample.gateway = server.traffic.stats(server);
    let request = Envelope {
        token: String::new(),
        agent: None,
        request: Request::WebSample { sample },
    };
    if let Ok(Ok((_, line))) =
        tokio::time::timeout(Duration::from_secs(2), server.api.ask(&request)).await
        && let Ok(Reply::Report { data }) = serde_json::from_slice(&line)
        && let Ok(rules) = serde_json::from_value::<trine_core::gateway::Dispatch>(data)
    {
        if rules.url == server.site.url {
            server.https.update(rules.https, rules.hosts);
        } else {
            server.https.update(Default::default(), Vec::new());
        }
        server.traffic.update(rules.rules, rules.gateways);
        let now = |app: &str| {
            server
                .traffic
                .gateway(app)
                .map(|gateway| (*gateway).clone())
        };
        server.gates.keep(now);
        server.windows.keep(rules.phones, now);
    }
}

pub async fn report(server: Arc<Server>, slots: Arc<Semaphore>) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        exchange(&server, &slots).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_apply_across_clients_and_expire_locally() {
        let mut b = Bucket::default();
        let mut rule = WebRule {
            per_second: 1,
            limit_until: 20,
            ..Default::default()
        };
        assert_eq!(b.gate(&rule, 10), None);
        assert_eq!(b.gate(&rule, 10), Some(StatusCode::TOO_MANY_REQUESTS));
        b.clear();
        assert_eq!(b.gate(&rule, 10), Some(StatusCode::TOO_MANY_REQUESTS));
        assert_eq!(b.gate(&rule, 20), None);
        rule.open_until = Some(23);
        assert_eq!(b.gate(&rule, 23), Some(StatusCode::FORBIDDEN));
    }
    #[test]
    fn unknown_names_cannot_fill_memory_or_restrict_the_dashboard() {
        let t = Traffic::default();
        let ip = "127.0.0.1".parse().unwrap();
        t.update(
            [(
                "notes".into(),
                WebRule {
                    closed: true,
                    ..Default::default()
                },
            )]
            .into(),
            BTreeMap::new(),
        );
        assert!(t.gate(None, ip).is_none());
        assert!(t.gate(Some("unknown"), ip).is_none());
        assert_eq!(
            t.gate(Some("notes"), ip).unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let sample = t.sample(2);
        assert_eq!(sample.apps.len(), 1);
        assert_eq!(sample.total.denied, 1);
        assert!(
            !serde_json::to_string(&sample)
                .unwrap()
                .contains("127.0.0.1")
        );
    }
}

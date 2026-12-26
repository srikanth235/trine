//! A bounded request filter at the app boundary, before cache and upstream.
//! Client identity always comes from the proxy's trusted address selection.
mod browser;
mod content;

use crate::{Body, pages};
use hyper::{
    Request, Response, StatusCode,
    header::{RETRY_AFTER, USER_AGENT},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use trine_core::filter::{Bots, FilterPolicy, Login};

// A new client cannot evict an active limit or login ban. The bound is
// independent of the number of different URLs a client can request.
const MAX_CLIENTS: usize = 2048;
const MAX_APPS: usize = 128;
const SECOND: Duration = Duration::from_secs(1);

/// A real app may set its own cookies, but can't plant a browser pass.
pub(crate) fn reserved_cookie(value: &str) -> bool {
    value
        .as_bytes()
        .windows(browser::COOKIE_NAME.len())
        .any(|w| w.eq_ignore_ascii_case(browser::COOKIE_NAME.as_bytes()))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn deny() -> (StatusCode, &'static str) {
    (
        StatusCode::FORBIDDEN,
        "This request was refused by the app's firewall.",
    )
}
fn limited(seconds: u64) -> Response<Body> {
    let mut reply = pages::text(
        StatusCode::TOO_MANY_REQUESTS,
        "Too many attempts. Try again later.",
    );
    reply.headers_mut().insert(RETRY_AFTER, seconds.into());
    reply
}
fn busy() -> Response<Body> {
    pages::text(
        StatusCode::SERVICE_UNAVAILABLE,
        "The app's request filter is busy. Try again later.",
    )
}
fn matches_path(path: &str, prefix: &str) -> bool {
    prefix == "/"
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}
fn automated(request: &Request<Body>) -> bool {
    if request.headers().get_all(USER_AGENT).iter().count() != 1 {
        return true;
    }
    let Some(agent) = request
        .headers()
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
    else {
        return true;
    };
    let agent = agent.trim().to_ascii_lowercase();
    agent.is_empty()
        || [
            "bot/",
            "bot ",
            "crawler",
            "spider",
            "headlesschrome",
            "scrapy",
            "python-requests",
            "go-http-client",
            "curl/",
            "wget/",
        ]
        .iter()
        .any(|p| agent.contains(p))
        || agent.ends_with("bot")
}

#[derive(Default)]
struct Window {
    end: Option<Instant>,
    count: u32,
}
impl Window {
    fn increment(&mut self, now: Instant, duration: Duration) -> u32 {
        if self.end.is_none_or(|end| now >= end) {
            self.count = 0;
            self.end = Some(now + duration);
        }
        self.count = self.count.saturating_add(1);
        self.count
    }
    fn over(&mut self, now: Instant, limit: u32) -> bool {
        limit > 0 && self.increment(now, SECOND) > limit
    }
}
struct Client {
    last: Instant,
    rate: Window,
    endpoint: HashMap<usize, Window>,
    failures: Window,
    locked_until: Option<Instant>,
}
impl Client {
    fn new(now: Instant) -> Self {
        Self {
            last: now,
            rate: Window::default(),
            endpoint: HashMap::new(),
            failures: Window::default(),
            locked_until: None,
        }
    }
    fn locked(&self, now: Instant) -> Option<Instant> {
        self.locked_until.filter(|end| *end > now)
    }
    fn needed(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) < SECOND
            || self.failures.end.is_some_and(|end| end > now)
            || self.locked(now).is_some()
    }
    fn failed(&mut self, now: Instant, rule: &Login) -> bool {
        if self.locked(now).is_some() {
            return false;
        }
        if self
            .failures
            .increment(now, Duration::from_secs(rule.window_seconds.into()))
            < rule.failures
        {
            return false;
        }
        self.failures = Window::default();
        self.locked_until = Some(now + Duration::from_secs(rule.ban_seconds.into()));
        true
    }
}

#[derive(Serialize, Default)]
struct Counts {
    hits: u64,
    blocked: u64,
    rate_limited: u64,
    login_failures: u64,
    login_lockouts: u64,
    login_denied: u64,
    waf_denied: u64,
    bot_matches: u64,
    bot_denied: u64,
    browser_checks: u64,
    browser_passes: u64,
    api_denied: u64,
    at_capacity: u64,
}
struct State {
    policy: FilterPolicy,
    clients: HashMap<IpAddr, Client>,
    limits: Vec<Window>,
    browser: browser::Browser,
    cleaned: Instant,
    totals: Counts,
}
impl State {
    fn new(policy: &FilterPolicy, now: Instant) -> Self {
        Self {
            policy: policy.clone(),
            clients: HashMap::new(),
            limits: policy.endpoints.iter().map(|_| Window::default()).collect(),
            browser: browser::Browser::default(),
            cleaned: now,
            totals: Counts::default(),
        }
    }
    fn reserve(&mut self, client: IpAddr, path: &str, now: Instant) -> Option<Response<Body>> {
        if now.saturating_duration_since(self.cleaned) >= SECOND {
            self.clients.retain(|_, state| state.needed(now));
            self.browser.expire(now);
            self.cleaned = now;
        }
        let endpoint = self
            .policy
            .endpoints
            .iter()
            .enumerate()
            .filter(|(_, rule)| matches_path(path, &rule.path))
            .max_by_key(|(_, rule)| rule.path.len());
        let login = self
            .policy
            .login
            .as_ref()
            .is_some_and(|rule| matches_path(path, &rule.path));
        if self.policy.per_ip > 0 || endpoint.is_some_and(|(_, e)| e.per_ip > 0) || login {
            if self.clients.len() >= MAX_CLIENTS && !self.clients.contains_key(&client) {
                self.totals.at_capacity += 1;
                return Some(busy());
            }
            let peer = self
                .clients
                .entry(client)
                .or_insert_with(|| Client::new(now));
            peer.last = now;
            if login && let Some(end) = peer.locked(now) {
                self.totals.login_denied += 1;
                return Some(limited(end.duration_since(now).as_secs() + 1));
            }
            if peer.rate.over(now, self.policy.per_ip)
                || endpoint.is_some_and(|(i, rule)| {
                    rule.per_ip > 0 && peer.endpoint.entry(i).or_default().over(now, rule.per_ip)
                })
            {
                self.totals.rate_limited += 1;
                return Some(limited(1));
            }
        }
        if endpoint.is_some_and(|(i, rule)| self.limits[i].over(now, rule.per_second)) {
            self.totals.rate_limited += 1;
            return Some(limited(1));
        }
        None
    }
}

#[derive(Default)]
pub(crate) struct Filter(Mutex<HashMap<String, Arc<Mutex<State>>>>);
impl Filter {
    pub(crate) fn counts(&self, app: &str) -> Value {
        let state = lock(&self.0).get(app).cloned();
        let Some(state) = state else {
            return json!({});
        };
        let state = lock(&state);
        let mut value = json!(state.totals);
        let now = Instant::now();
        value["active_lockouts"] = json!(
            state
                .clients
                .values()
                .filter(|c| c.locked(now).is_some())
                .count()
        );
        value
    }

    fn state(&self, app: &str, policy: &FilterPolicy, now: Instant) -> Option<Arc<Mutex<State>>> {
        let mut map = lock(&self.0);
        if let Some(existing) = map.get(app) {
            if lock(existing).policy == *policy {
                return Some(Arc::clone(existing));
            }
        } else if map.len() >= MAX_APPS {
            // Keep active restrictions. Drop only entries older than the maximum ban.
            map.retain(|_, s| {
                now.saturating_duration_since(lock(s).cleaned) <= Duration::from_secs(86401)
            });
            if map.len() >= MAX_APPS {
                return None;
            }
        }
        let entry = Arc::new(Mutex::new(State::new(policy, now)));
        map.insert(app.to_owned(), Arc::clone(&entry));
        Some(entry)
    }

    pub(crate) async fn check(
        &self,
        app: &str,
        client: IpAddr,
        policy: &FilterPolicy,
        request: &mut Request<Body>,
    ) -> Option<Response<Body>> {
        let client = client.to_canonical();
        let cookie = browser::take_cookie(request);
        if policy.bots != Bots::Challenge {
            request.headers_mut().remove(browser::CHECK);
        }
        if *policy == FilterPolicy::default() {
            lock(&self.0).remove(app);
            return None;
        }
        let now = Instant::now();
        let Some(entry) = self.state(app, policy, now) else {
            return Some(busy());
        };
        let path = content::path(request.uri().path());
        {
            let mut state = lock(&entry);
            state.totals.hits += 1;
            let Some(path) = &path else {
                state.totals.waf_denied += 1;
                state.totals.blocked += 1;
                return Some(pages::text(
                    StatusCode::BAD_REQUEST,
                    "Use an unambiguous path.",
                ));
            };
            if let Some(response) = state.reserve(client, path, now) {
                state.totals.blocked += 1;
                return Some(response);
            }
            if policy.bots != Bots::Off {
                if automated(request) {
                    state.totals.bot_matches += 1;
                    if policy.bots == Bots::Block {
                        state.totals.bot_denied += 1;
                        state.totals.blocked += 1;
                        return Some(pages::text(
                            StatusCode::FORBIDDEN,
                            "The app's policy restricts automated clients.",
                        ));
                    }
                }
                if policy.bots == Bots::Challenge
                    && let Some(reply) =
                        state.browser.check(client, request, cookie.as_deref(), now)
                {
                    if reply.status().is_success() {
                        state.totals.browser_passes += 1;
                    } else {
                        state.totals.browser_checks += 1;
                        state.totals.blocked += 1;
                    }
                    return Some(reply);
                }
            }
        }
        if policy.waf && content::waf(request) {
            let mut state = lock(&entry);
            state.totals.waf_denied += 1;
            state.totals.blocked += 1;
            let (status, message) = deny();
            return Some(pages::text(status, message));
        }
        let api = policy
            .api
            .iter()
            .filter(|rule| path.as_ref().is_some_and(|p| matches_path(p, &rule.path)))
            .max_by_key(|rule| rule.path.len());
        if (api.is_some() || policy.waf)
            && let Err((status, message)) = content::inspect(request, api, policy.waf).await
        {
            let mut state = lock(&entry);
            state.totals.blocked += 1;
            if api.is_none() || status == StatusCode::FORBIDDEN {
                state.totals.waf_denied += 1;
            } else {
                state.totals.api_denied += 1;
            }
            return Some(pages::text(status, message));
        }
        None
    }

    /// Only the upstream app's authentication responses count as failures.
    pub(crate) fn observe(
        &self,
        app: &str,
        client: IpAddr,
        policy: &FilterPolicy,
        path: &str,
        status: StatusCode,
    ) {
        if !matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return;
        }
        let Some(rule) = &policy.login else {
            return;
        };
        if !content::path(path).is_some_and(|path| matches_path(&path, &rule.path)) {
            return;
        }
        let Some(state) = lock(&self.0).get(app).cloned() else {
            return;
        };
        let mut state = lock(&state);
        if state.policy != *policy {
            return;
        }
        state.totals.login_failures += 1;
        let now = Instant::now();
        let client = client.to_canonical();
        if state.clients.len() >= MAX_CLIENTS && !state.clients.contains_key(&client) {
            state.totals.at_capacity += 1;
            return;
        }
        let peer = state
            .clients
            .entry(client)
            .or_insert_with(|| Client::new(now));
        peer.last = now;
        if peer.failed(now, rule) {
            state.totals.login_lockouts += 1;
        }
    }
}

#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod tests;

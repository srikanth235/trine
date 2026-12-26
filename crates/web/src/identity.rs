//! The login form belongs to the dashboard's origin, where an app cannot
//! read it, replace it with a service worker or intercept passwords.
mod credentials;
pub use credentials::{enroll, remove};

use self::credentials::Generation;
use super::{Body, pages};
use data_encoding::BASE64URL_NOPAD;
use http_body_util::{BodyExt, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    header::{
        CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, LOCATION, ORIGIN,
        REFERRER_POLICY, SET_COOKIE,
    },
};
use std::{
    collections::HashMap,
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Semaphore, time::timeout};
use trine_core::{gateway::IdentityPolicy, manifest::is_name, paths::Paths};

const ROOT: &str = "/_trine/auth";
const REQUEST: &str = "__Host-Trine-ID-Request";
const FORM: &str = "__Host-Trine-ID-Form";
const SESSION: &str = "__Host-Trine-ID-Session";
const LOGIN_SECONDS: u64 = 300;
const MAX_PENDING: usize = 512;
const MAX_SESSIONS: usize = 4096;
const MAX_RATES: usize = 4096;

fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes)
}
fn token() -> Option<String> {
    Some(BASE64URL_NOPAD.encode(&random::<32>()?))
}

#[derive(Clone)]
struct Credentials {
    folder: PathBuf,
    ledger: PathBuf,
    owner: u32,
}

pub(crate) struct Identity {
    credentials: Credentials,
    state: Mutex<State>,
    hashing: Arc<Semaphore>,
}
struct Login {
    app: String,
    origin: String,
    client: IpAddr,
    policy: IdentityPolicy,
    device: String,
    csrf: Option<String>,
    expires: Instant,
}
struct Handoff {
    login: Login,
    user: String,
    generation: Generation,
    expires: Instant,
}
#[derive(Clone)]
struct Session {
    app: String,
    user: String,
    generation: Generation,
    revision: u64,
    expires: Instant,
}

#[derive(Default)]
struct State {
    logins: HashMap<String, Login>,
    handoffs: HashMap<String, Handoff>,
    sessions: HashMap<String, Session>,
    attempts: HashMap<String, (Instant, u8)>,
}
impl State {
    fn prune(&mut self) {
        let now = Instant::now();
        self.logins.retain(|_, p| p.expires > now);
        self.handoffs.retain(|_, p| p.expires > now);
        self.sessions.retain(|_, s| s.expires > now);
        self.attempts.retain(|_, (end, _)| *end > now);
    }

    // Bound both the client's rate and the rate for one person across clients.
    fn admit(&mut self, bucket: String, limit: u8) -> bool {
        if self.attempts.len() >= MAX_RATES && !self.attempts.contains_key(&bucket) {
            return false;
        }
        let (_, used) = self
            .attempts
            .entry(bucket)
            .or_insert_with(|| (Instant::now() + Duration::from_secs(60), 0));
        if *used >= limit {
            return false;
        }
        *used += 1;
        true
    }
}

fn reserved(input: &str) -> bool {
    input.to_ascii_lowercase().contains("__host-trine-id-")
}

// Collect each private cookie at most once and remove all reserved names,
// including on disabled routes. Browsers may send multiple Cookie headers.
fn strip_request(headers: &mut HeaderMap) -> HashMap<String, String> {
    let mut our = HashMap::new();
    if headers
        .get_all(COOKIE)
        .iter()
        .all(|v| v.to_str().is_ok_and(|line| !reserved(line)))
    {
        return our;
    }
    let mut keep = Vec::new();
    for value in headers.get_all(COOKIE) {
        let Ok(line) = value.to_str() else { continue };
        for field in line.split(';').map(str::trim) {
            if reserved(field) {
                if let Some((name, value)) = field.split_once('=')
                    && [REQUEST, SESSION, FORM].contains(&name)
                    && our.insert(name.to_string(), value.to_owned()).is_some()
                {
                    our.insert(name.to_string(), String::new());
                }
            } else if !field.is_empty() {
                keep.push(field);
            }
        }
    }
    let cookies = keep.join("; ");
    headers.remove(COOKIE);
    if !cookies.is_empty()
        && let Ok(value) = HeaderValue::from_str(&cookies)
    {
        headers.insert(COOKIE, value);
    }
    our
}
fn cookie(reply: &mut Response<Body>, name: &str, value: &str, seconds: u64) {
    let line = format!("{name}={value}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={seconds}");
    if let Ok(value) = HeaderValue::from_str(&line) {
        reply.headers_mut().append(SET_COOKIE, value);
    }
}
fn denied() -> Response<Body> {
    pages::text(
        StatusCode::FORBIDDEN,
        "Sign-in is unavailable or has expired. Open the app again over HTTPS.",
    )
}
fn busy() -> Response<Body> {
    pages::text(
        StatusCode::TOO_MANY_REQUESTS,
        "Sign-in is busy. Try again in a minute.",
    )
}
fn redirect(location: &str) -> Response<Body> {
    let Ok(target) = HeaderValue::from_str(location) else {
        return denied();
    };
    let mut reply = pages::text(StatusCode::SEE_OTHER, "Continue in your browser.");
    reply.headers_mut().insert(LOCATION, target);
    reply
        .headers_mut()
        .insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    reply
}
fn page(form: &str, destination: &str) -> Response<Body> {
    let mut reply = pages::text(
        StatusCode::OK,
        &format!(
            r#"<!doctype html><html lang="en"><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><title>Trine access</title>
<style>body{{font:1rem/1.5 system-ui,sans-serif;color:#182e32;background:#f0f4f2;padding:5vh 12px}}main{{max-width:23rem;margin:auto;background:white;padding:2rem;border-radius:1rem}}h1{{font-size:1.4rem}}label{{display:block;margin-top:1rem}}input,button{{display:block;font:inherit;width:100%;box-sizing:border-box;padding:.65rem;border:1px solid #799396;border-radius:.4rem}}button{{margin-top:1.5rem;background:#125851;color:white;cursor:pointer}}</style>
<main>{form}</main></html>"#
        ),
    );
    let headers = reply.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    // Browsers consult form-action even for the final 303. Only the exact
    // configured app may receive that redirect. A no-referrer policy would
    // cause some browsers to suppress the Origin on the same-origin POST.
    let policy = format!(
        "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'; form-action 'self' {destination}"
    );
    let Ok(value) = HeaderValue::from_str(&policy) else {
        return denied();
    };
    headers.insert(CONTENT_SECURITY_POLICY, value);
    reply
}
fn app_origin(app: &str, dashboard: &str) -> Option<String> {
    let host = dashboard.strip_prefix("https://")?;
    if !is_name(app)
        || host.is_empty()
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-.:".contains(&c))
    {
        return None;
    }
    Some(format!("https://{app}.{host}"))
}
fn from_origin(headers: &HeaderMap, expected: &str) -> bool {
    let mut values = headers.get_all(ORIGIN).iter();
    values.next().is_some_and(|v| v == expected) && values.next().is_none()
}

struct Form {
    user: String,
    password: String,
    code: String,
}
async fn parse(request: Request<Body>) -> Option<Form> {
    let kind = request
        .headers()
        .get(CONTENT_TYPE)?
        .to_str()
        .ok()?
        .split(';')
        .next()?
        .trim();
    if kind != "application/x-www-form-urlencoded" {
        return None;
    }
    let input = timeout(
        Duration::from_secs(10),
        Limited::new(request.into_body(), 2048).collect(),
    )
    .await
    .ok()?
    .ok()?
    .to_bytes();
    let mut values = HashMap::new();
    for (key, value) in form_urlencoded::parse(&input) {
        if values.insert(key, value).is_some() {
            return None;
        }
    }
    let user = values.remove("user")?.into_owned();
    let password = values.remove("password")?.into_owned();
    let code = values.remove("code")?.into_owned();
    if !values.is_empty()
        || !is_name(&user)
        || password.len() > 256
        || code.len() != 6
        || !code.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(Form {
        user,
        password,
        code,
    })
}

impl Identity {
    pub(crate) fn new(paths: &Paths) -> Self {
        Self {
            credentials: Credentials::new(paths),
            state: Mutex::default(),
            hashing: Arc::new(Semaphore::new(2)),
        }
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) async fn status(&self, app: &str, policy: &IdentityPolicy) -> serde_json::Value {
        let missing = self.credentials.missing_enrollments(&policy.users).await;
        let now = Instant::now();
        let active = self
            .state()
            .sessions
            .values()
            .filter(|s| s.app == app && s.expires > now)
            .count();
        serde_json::json!({
            "missing_enrollments": missing,
            "unexpired_sessions": active,
            "method": "password + authenticator code on HTTPS",
            "sign_in_window_seconds": LOGIN_SECONDS
        })
    }
    pub(crate) fn strip_response(&self, response: &mut Response<Body>) {
        let headers = response.headers_mut();
        let keep: Vec<_> = headers
            .get_all(SET_COOKIE)
            .iter()
            .filter(|value| {
                value
                    .to_str()
                    .is_ok_and(|v| !reserved(v) && !crate::filter::reserved_cookie(v))
            })
            .cloned()
            .collect();
        headers.remove(SET_COOKIE);
        for header in keep {
            headers.append(SET_COOKIE, header);
        }
    }

    fn begin(
        &self,
        app: &str,
        client: IpAddr,
        policy: &IdentityPolicy,
        dashboard: &str,
    ) -> Response<Body> {
        let (Some(id), Some(device)) = (token(), token()) else {
            return denied();
        };
        let mut state = self.state();
        state.prune();
        if state.logins.len() >= MAX_PENDING || !state.admit(format!("start:{client}"), 30) {
            return busy();
        }
        state.logins.insert(
            id.clone(),
            Login {
                app: app.into(),
                origin: dashboard.into(),
                client,
                policy: policy.clone(),
                device: device.clone(),
                csrf: None,
                expires: Instant::now() + Duration::from_secs(LOGIN_SECONDS),
            },
        );
        let mut reply = redirect(&format!("{dashboard}{ROOT}/{id}"));
        cookie(&mut reply, REQUEST, &device, LOGIN_SECONDS);
        reply
    }

    // An intercepted callback alone is useless. Redemption also requires the
    // host-only cookie issued to the app's browser before visiting the dashboard.
    async fn finish(
        &self,
        app: &str,
        client: IpAddr,
        policy: &IdentityPolicy,
        id: &str,
        device: Option<&String>,
        dashboard: &str,
    ) -> Response<Body> {
        let Some(grant) = self.state().handoffs.remove(id) else {
            return denied();
        };
        if grant.expires <= Instant::now()
            || grant.login.app != app
            || grant.login.origin != dashboard
            || grant.login.client != client
            || grant.login.policy != *policy
            || Some(&grant.login.device) != device
            || !self
                .credentials
                .current(grant.user.clone(), grant.generation)
                .await
        {
            return denied();
        }
        let Some(id) = token() else { return denied() };
        let seconds = u64::from(policy.session_minutes) * 60;
        let mut state = self.state();
        state.prune();
        if state.sessions.len() >= MAX_SESSIONS {
            return busy();
        }
        state.sessions.insert(
            id.clone(),
            Session {
                app: app.to_owned(),
                user: grant.user,
                generation: grant.generation,
                revision: policy.revision,
                expires: Instant::now() + Duration::from_secs(seconds),
            },
        );
        let mut reply = redirect("/");
        cookie(&mut reply, SESSION, &id, seconds);
        cookie(&mut reply, REQUEST, "", 0);
        reply
    }

    pub(crate) async fn check(
        &self,
        app: &str,
        client: IpAddr,
        policy: &IdentityPolicy,
        request: &mut Request<Body>,
        secure: bool,
        dashboard: &str,
    ) -> Option<Response<Body>> {
        let cookies = strip_request(request.headers_mut());
        let path = request.uri().path();
        let auth_path = path == ROOT || path.starts_with("/_trine/auth/");
        if policy.users.is_empty() {
            return auth_path.then(denied);
        }
        let Some(origin) = app_origin(app, dashboard) else {
            return Some(denied());
        };
        if !secure || !(1..=1440).contains(&policy.session_minutes) {
            return Some(denied());
        }
        if let Some(id) = path.strip_prefix("/_trine/auth/finish/")
            && request.method() == Method::GET
        {
            return Some(
                self.finish(app, client, policy, id, cookies.get(REQUEST), dashboard)
                    .await,
            );
        }
        if path == "/_trine/auth/logout" {
            if request.method() == Method::GET {
                return Some(page(
                    r#"<h1>End Trine access</h1><form method="post"><button>Sign out</button></form>"#,
                    "",
                ));
            }
            if request.method() != Method::POST || !from_origin(request.headers(), &origin) {
                return Some(denied());
            }
            if let Some(id) = cookies.get(SESSION) {
                self.state().sessions.remove(id);
            }
            let mut reply = pages::text(StatusCode::OK, "Signed out of Trine access for this app.");
            cookie(&mut reply, SESSION, "", 0);
            return Some(reply);
        }
        if auth_path {
            return Some(denied());
        }
        if let Some(id) = cookies.get(SESSION) {
            let session = self.state().sessions.get(id).cloned();
            if let Some(session) = session
                && session.app == app
            {
                if session.expires > Instant::now()
                    && session.revision == policy.revision
                    && policy.users.contains(&session.user)
                    && self
                        .credentials
                        .current(session.user, session.generation)
                        .await
                {
                    return None;
                }
                self.state().sessions.remove(id);
            }
        }
        // Background requests (including tabs refreshing after expiration)
        // must not replace the nonce for a browser that's signing in.
        if request.method() != Method::GET
            || request
                .headers()
                .get("sec-fetch-mode")
                .is_some_and(|v| v != "navigate")
        {
            return Some(pages::text(
                StatusCode::UNAUTHORIZED,
                "Sign in through the app's HTTPS address in a browser first.",
            ));
        }
        Some(self.begin(app, client, policy, dashboard))
    }

    pub(crate) async fn dashboard(
        &self,
        mut request: Request<Body>,
        secure: bool,
        client: IpAddr,
        origin: &str,
    ) -> Response<Body> {
        if !secure || !origin.starts_with("https://") {
            return denied();
        }
        let cookies = strip_request(request.headers_mut());
        let Some(id) = request.uri().path().strip_prefix("/_trine/auth/") else {
            return denied();
        };
        let login = {
            let mut state = self.state();
            state.prune();
            let Some(pending) = state.logins.get_mut(id) else {
                return denied();
            };
            if pending.origin != origin || pending.client != client {
                return denied();
            }
            if request.method() == Method::GET {
                let Some(csrf) = token() else { return denied() };
                pending.csrf = Some(csrf.clone());
                // Only validated app names can reach the template.
                let Some(destination) = app_origin(&pending.app, origin) else {
                    return denied();
                };
                let mut reply = page(
                    &format!(
                        r#"<h1>Open {}</h1><p>Use your Trine gateway account. Keep your dashboard password private.</p>
<form method="post"><label>Name<input name="user" autocomplete="username" required maxlength=32></label>
<label>Gateway password<input type="password" name="password" required maxlength=256 autocomplete="current-password"></label>
<label>Authenticator code<input name="code" autocomplete="one-time-code" inputmode="numeric" required pattern="[0-9]{{6}}"></label>
<button>Sign in</button></form>"#,
                        pending.app
                    ),
                    &destination,
                );
                cookie(&mut reply, FORM, &csrf, LOGIN_SECONDS);
                return reply;
            }
            if request.method() != Method::POST
                || !from_origin(request.headers(), origin)
                || pending.csrf.is_none()
                || pending.csrf.as_ref() != cookies.get(FORM)
            {
                return denied();
            }
            state
                .logins
                .remove(id)
                .expect("login was checked while locked")
        };
        let Some(form) = parse(request).await else {
            return denied();
        };
        let allowed = login.policy.users.contains(&form.user);
        {
            let mut state = self.state();
            if !state.admit(format!("login:{client}"), 10)
                || (allowed && !state.admit(format!("user:{}", form.user), 6))
            {
                return busy();
            }
        }
        let Ok(permit) = self.hashing.clone().try_acquire_owned() else {
            return busy();
        };
        let store = self.credentials.clone();
        let user = form.user;
        let verified = {
            let user = user.clone();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
                store.verify(&user, allowed, &form.password, &form.code, now)
            })
            .await
        };
        if login.expires <= Instant::now() {
            return denied();
        }
        let Ok(Some(generation)) = verified else {
            return pages::text(
                StatusCode::UNAUTHORIZED,
                "Sign-in failed. Open the app again and try a fresh code.",
            );
        };
        let (Some(code), Some(app_origin)) = (token(), app_origin(&login.app, origin)) else {
            return denied();
        };
        let mut state = self.state();
        if state.handoffs.len() >= MAX_PENDING {
            return busy();
        }
        state.handoffs.insert(
            code.clone(),
            Handoff {
                login,
                user,
                generation,
                expires: Instant::now() + Duration::from_secs(30),
            },
        );
        let mut reply = redirect(&format!("{app_origin}{ROOT}/finish/{code}"));
        cookie(&mut reply, FORM, "", 0);
        reply
    }
}

#[cfg(test)]
mod tests;

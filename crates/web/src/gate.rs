//! Asks who someone is before they get to an app that doesn't ask by itself. Pocket ID knows them.
//! Trine asks it the way any app does: it sends the browser there, gets a code back, and trades the
//! code for a name. Then it lets that browser in for a day.
use crate::{
    Body, connect,
    cookies::{self, ENTRY, HOST, INSIDE},
    pages::{self, Notice},
    proxy::Proxy,
};
use data_encoding::BASE64URL_NOPAD;
use http_body_util::{BodyExt, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    client::conn::http1,
    header::{
        ACCEPT, CONTENT_TYPE, HOST as HOST_NAME, HeaderMap, HeaderValue, LOCATION, SET_COOKIE,
    },
};
use hyper_util::rt::TokioIo;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::{sync::watch, time::timeout};
use trine_core::{
    gateway::{GATE_BACK, Gate, Gateway},
    manifest::PEOPLE,
};

/// Then Pocket ID is asked again. It mostly answers without asking anyone anything.
const INSIDE_FOR: Duration = Duration::from_secs(24 * 3600);
/// Making a passkey on the way takes a while.
const ENTRY_FOR: Duration = Duration::from_secs(3600);
const PATIENCE: Duration = Duration::from_secs(10);
const SESSIONS: usize = 4096;
const GATE_OUT: &str = "/_trine/out";

/// What the browsers that were let in hold.
#[derive(Default)]
pub(crate) struct Gates(Mutex<HashMap<String, Session>>);
struct Session {
    /// The app, and when it was installed.
    app: String,
    /// The app's own address, as it was then.
    back: String,
    /// Their id at Pocket ID.
    user: String,
    until: Instant,
    /// What was opened with this ends when this goes.
    open: watch::Sender<()>,
}
/// Tells a connection to end, as soon as whoever opened it has to go. A request that comes with one
/// is of someone who is known already.
#[derive(Clone)]
pub(crate) struct Over(pub watch::Receiver<()>);
impl Over {
    pub async fn wait(over: Option<Self>) {
        match over {
            Some(Self(mut session)) => while session.changed().await.is_ok() {},
            None => std::future::pending().await,
        }
    }
}

/// What a browser holds on its way in. Everything about that way comes from it, so Trine has
/// nothing to remember, and two tabs can go the same way.
struct Entry(String);
impl Entry {
    fn part(&self, what: &str) -> String {
        BASE64URL_NOPAD.encode(&Sha256::digest(format!("{what}:{}", self.0)))
    }
    /// It comes back with the browser. The page that they wanted is in it.
    fn state(&self, page: &str) -> String {
        let page = if page.len() > 1500 { "/" } else { page };
        format!(
            "{}.{}",
            self.part("state"),
            BASE64URL_NOPAD.encode(page.as_bytes())
        )
    }
    fn page(&self, state: &str) -> Option<String> {
        let (mine, page) = state.split_once('.')?;
        let page = BASE64URL_NOPAD.decode(page.as_bytes()).ok()?;
        let page = String::from_utf8(page).ok()?;
        (mine == self.part("state") && page.starts_with('/')).then_some(page)
    }
}
fn token() -> Option<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(BASE64URL_NOPAD.encode(&bytes))
}
fn encoded(text: &str) -> String {
    utf8_percent_encode(text, NON_ALPHANUMERIC).to_string()
}
fn form(fields: &[(&str, &str)]) -> String {
    let fields = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", encoded(value)));
    fields.collect::<Vec<_>>().join("&")
}
fn given(query: &str, name: &str) -> Option<String> {
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    let (_, value) = pairs.find(|(found, _)| *found == name)?;
    Some(percent_decode_str(value).decode_utf8().ok()?.into_owned())
}
fn lead(to: &str) -> Response<Body> {
    let mut reply = pages::text(StatusCode::SEE_OTHER, "Go on in your browser.\n");
    if let Ok(to) = HeaderValue::from_str(to) {
        reply.headers_mut().insert(LOCATION, to);
    }
    reply
}
fn set(reply: &mut Response<Body>, secure: bool, name: &str, value: &str, seconds: u64) {
    let (prefix, secure) = if secure { (HOST, "; Secure") } else { ("", "") };
    let line = format!(
        "{prefix}{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}"
    );
    if let Ok(line) = HeaderValue::from_str(&line) {
        reply.headers_mut().append(SET_COOKIE, line);
    }
}
/// Whether it is a person who opens a page, and not something that the page does.
fn opens_a_page(request: &Request<Body>) -> bool {
    let has = |name: &str, what: &str| {
        let value = request.headers().get(name).and_then(|v| v.to_str().ok());
        value.map(|value| value.contains(what))
    };
    request.method() == Method::GET
        && has("sec-fetch-mode", "navigate")
            .or_else(|| has(ACCEPT.as_str(), "text/html"))
            .unwrap_or(false)
}

/// What the gate has to know about a request.
pub(crate) struct Visit<'a> {
    pub app: &'a str,
    /// The app, and when it was installed.
    pub key: &'a str,
    pub dashboard: &'a str,
    pub proxy: &'a Proxy,
}

impl Gates {
    fn sessions(&self) -> MutexGuard<'_, HashMap<String, Session>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Ends what the rules of now don't allow. Its connections end with it.
    pub fn keep(&self, gateways: impl Fn(&str) -> Option<Gateway>) {
        let now = Instant::now();
        self.sessions().retain(|_, session| {
            let app = session.app.split(':').next().unwrap_or_default();
            let there = gateways(app).is_some_and(|gateway| {
                session.app == format!("{app}:{}", gateway.born)
                    && gateway.gate.is_some_and(|gate| {
                        gate.back == session.back
                            && gate
                                .people
                                .is_none_or(|people| people.contains(&session.user))
                    })
            });
            there && session.until > now
        });
    }
    pub fn count(&self, key: &str) -> usize {
        let now = Instant::now();
        let sessions = self.sessions();
        let mine = |session: &&Session| session.app == key && session.until > now;
        sessions.values().filter(mine).count()
    }

    /// Answers in the app's place until someone signed in who may use it.
    pub async fn check(
        &self,
        visit: &Visit<'_>,
        gate: Option<&Gate>,
        request: &mut Request<Body>,
    ) -> Option<Response<Body>> {
        let secure = gate.is_some_and(|gate| gate.back.starts_with("https://"));
        let prefix = if secure { HOST } else { "" };
        let inside = cookies::take(request.headers_mut(), prefix, INSIDE);
        let entry = cookies::take(request.headers_mut(), prefix, ENTRY);
        if request.extensions().get::<Over>().is_some() {
            return None;
        }
        let gate = gate?;
        let session = inside.and_then(|held| {
            let sessions = self.sessions();
            let session = sessions.get(&held)?;
            let holds = session.app == visit.key
                && session.back == gate.back
                && session.until > Instant::now();
            holds.then(|| (held, Over(session.open.subscribe())))
        });
        let path = request.uri().path();
        if path == GATE_OUT {
            return Some(self.let_out(session.map(|(held, _)| held), gate, secure));
        }
        if let Some((_, over)) = session {
            if path == GATE_BACK {
                return Some(lead("/"));
            }
            request.extensions_mut().insert(over);
            return None;
        }
        if path == GATE_BACK {
            let query = request.uri().query().unwrap_or_default().to_owned();
            let entry = entry.map(Entry);
            return Some(self.let_in(visit, gate, entry, &query, secure).await);
        }
        if !opens_a_page(request) {
            return Some(pages::text(
                StatusCode::UNAUTHORIZED,
                "Sign in first. Open the app's page in a browser.\n",
            ));
        }
        Some(send_to_sign_in(visit, gate, entry, request, secure))
    }

    fn let_out(&self, session: Option<String>, gate: &Gate, secure: bool) -> Response<Body> {
        if let Some(session) = session {
            let mut sessions = self.sessions();
            if let Some(gone) = sessions.remove(&session) {
                // On every device, and out of the other apps like this one.
                sessions.retain(|_, other| other.user != gone.user);
            }
        }
        let mut reply = lead(&format!("{}/logout", gate.issuer));
        set(&mut reply, secure, INSIDE, "", 0);
        reply
    }

    async fn let_in(
        &self,
        visit: &Visit<'_>,
        gate: &Gate,
        entry: Option<Entry>,
        query: &str,
        secure: bool,
    ) -> Response<Body> {
        let again = |text: &str| {
            pages::notice(
                StatusCode::BAD_REQUEST,
                visit.dashboard,
                &Notice {
                    title: "That sign-in didn’t work",
                    text,
                    link: "/",
                    label: "Try again",
                    again: false,
                },
            )
        };
        let state = given(query, "state").unwrap_or_default();
        let Some((entry, page)) = entry.and_then(|entry| {
            let page = entry.page(&state)?;
            Some((entry, page))
        }) else {
            return again("It took too long, or this browser doesn’t keep cookies for this page.");
        };
        let Some(code) = given(query, "code") else {
            return again("Pocket ID let nobody in.");
        };
        let user = match who(visit, gate, &entry, &code).await {
            Ok(user) => user,
            Err(why) => {
                eprintln!("Signing in to `{}`: {why}", visit.app);
                return again("Pocket ID and Trine don’t agree about it.");
            }
        };
        let Some(token) = token() else {
            return again("The server has no random numbers.");
        };
        let mut sessions = self.sessions();
        if sessions.len() >= SESSIONS {
            return again("Too many people are signed in.");
        }
        let session = Session {
            app: visit.key.into(),
            back: gate.back.clone(),
            user,
            until: Instant::now() + INSIDE_FOR,
            open: watch::Sender::new(()),
        };
        sessions.insert(token.clone(), session);
        // The address is the app's own whatever is in `page`.
        let mut reply = lead(&format!("{}{page}", origin(gate)));
        set(&mut reply, secure, INSIDE, &token, INSIDE_FOR.as_secs());
        reply
    }
}
fn origin(gate: &Gate) -> &str {
    gate.back.strip_suffix(GATE_BACK).unwrap_or_default()
}
fn send_to_sign_in(
    visit: &Visit<'_>,
    gate: &Gate,
    entry: Option<String>,
    request: &Request<Body>,
    secure: bool,
) -> Response<Body> {
    let page = request
        .uri()
        .path_and_query()
        .map_or("/", |page| page.as_str());
    // Pocket ID sends people back to one address only, and cookies stay with the one that set them.
    if !is_at(request.headers(), origin(gate)) {
        return lead(&format!("{}{page}", origin(gate)));
    }
    if !visit.proxy.installed(PEOPLE) {
        return pages::notice(
            StatusCode::SERVICE_UNAVAILABLE,
            visit.dashboard,
            &Notice {
                title: "Nobody can sign in right now",
                text: "Pocket ID, which knows who may open this, isn’t running. If it’s starting, this page goes on by itself.",
                link: &format!("{}/apps/{PEOPLE}", visit.dashboard),
                label: "See it in Trine",
                again: true,
            },
        );
    }
    let usable = |entry: &String| entry.len() == 43 && entry.bytes().all(|b| b.is_ascii_graphic());
    let Some(entry) = entry.filter(usable).or_else(token) else {
        return pages::text(StatusCode::SERVICE_UNAVAILABLE, "Try again in a minute.\n");
    };
    let entry = Entry(entry);
    let challenge = Sha256::digest(entry.part("verifier"));
    let asked = form(&[
        ("client_id", visit.app),
        ("redirect_uri", &gate.back),
        ("response_type", "code"),
        ("scope", "openid profile"),
        ("state", &entry.state(page)),
        ("nonce", &entry.part("nonce")),
        ("code_challenge", &BASE64URL_NOPAD.encode(&challenge)),
        ("code_challenge_method", "S256"),
    ]);
    let mut reply = lead(&format!("{}/authorize?{asked}", gate.issuer));
    set(&mut reply, secure, ENTRY, &entry.0, ENTRY_FOR.as_secs());
    reply
}
fn is_at(headers: &HeaderMap, origin: &str) -> bool {
    let (scheme, host) = origin.split_once("://").unwrap_or_default();
    let usual = if scheme == "https" { ":443" } else { ":80" };
    let asked = headers
        .get(HOST_NAME)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let plain = |host: &str| {
        host.strip_suffix(usual)
            .unwrap_or(host)
            .to_ascii_lowercase()
    };
    plain(asked) == plain(host)
}
/// Trades the code for who came with it. This goes to Pocket ID itself, over a socket that only
/// Trine gives to it, so the answer needs no signature.
async fn who(visit: &Visit<'_>, gate: &Gate, entry: &Entry, code: &str) -> Result<String, String> {
    let asked = form(&[
        ("grant_type", "authorization_code"),
        ("client_id", visit.app),
        ("redirect_uri", &gate.back),
        ("code", code),
        ("code_verifier", &entry.part("verifier")),
    ]);
    let answer = async {
        let stream = connect(&visit.proxy.socket(PEOPLE))
            .await
            .map_err(|e| e.to_string())?;
        let (mut sender, connection) = http1::handshake::<_, Body>(TokioIo::new(stream))
            .await
            .map_err(|e| e.to_string())?;
        let ended = tokio::spawn(connection);
        let request = Request::post("/api/oidc/token")
            .header(HOST_NAME, "localhost")
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(crate::full(asked))
            .map_err(|e| e.to_string())?;
        let answer = sender
            .send_request(request)
            .await
            .map_err(|e| e.to_string())?;
        let status = answer.status();
        let body = Limited::new(answer.into_body(), 64 * 1024).collect().await;
        ended.abort();
        let body = body.map_err(|e| e.to_string())?.to_bytes();
        match status.is_success() {
            true => serde_json::from_slice::<Value>(&body).map_err(|e| e.to_string()),
            false => Err(format!("Pocket ID refused the code with {status}.")),
        }
    };
    let answer = timeout(PATIENCE, answer).await;
    let answer = answer.map_err(|_| "Pocket ID took too long.")??;
    let claims = answer["id_token"]
        .as_str()
        .and_then(|token| token.split('.').nth(1))
        .and_then(|part| BASE64URL_NOPAD.decode(part.as_bytes()).ok())
        .and_then(|part| serde_json::from_slice::<Value>(&part).ok())
        .ok_or("Pocket ID said nothing about who it is.")?;
    let meant = &claims["aud"];
    let for_app = *meant == visit.app
        || meant
            .as_array()
            .is_some_and(|all| all.iter().any(|app| *app == visit.app));
    if !for_app || claims["nonce"] != entry.part("nonce").as_str() {
        return Err("Pocket ID's answer is about something else.".into());
    }
    let user = claims["sub"].as_str().filter(|user| !user.is_empty());
    Ok(user
        .ok_or("Pocket ID said nothing about who it is.")?
        .into())
}

#[cfg(test)]
pub(crate) mod tests;

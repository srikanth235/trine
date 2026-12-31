//! Apps in Trine's page on a phone, from anywhere. The phone asks through the door, and shows all
//! apps at one address: the window's, which is a website with next to nothing on it.
//!
//! An app only ever sees its own address, and the window only the window's: this translates between
//! them. A browser would mix up the apps at one address, so what it keeps for each of them, the
//! cookies, stays here instead. Nothing of it is on the phone, and all of it is gone when the phone is.
//!
//! What a phone asks an app goes through the same rules as what any browser asks: see [`pass`].
mod jar;
mod text;

use crate::{
    Body, Server, full,
    gate::Over,
    pages::{self, Absent},
    pass,
    site::Place,
};
use hyper::{
    Method, Request, Response, StatusCode,
    header::{
        ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_SECURITY_POLICY,
        CONTENT_TYPE, COOKIE, HOST, HeaderMap, HeaderName, HeaderValue, LOCATION, ORIGIN, REFERER,
        SET_COOKIE, UPGRADE, X_FRAME_OPTIONS,
    },
};
use jar::Jar;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    net::{Ipv4Addr, SocketAddr},
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use text::{Words, kind, read, squeeze, with_script};
use tokio::sync::watch;
use trine_core::{
    api::{Envelope, Reply, Request as Ask},
    gateway::{Gateway, Phone},
    manifest::PEOPLE,
};

/// The phone's token, and the window's address. Trine's own page puts them on what the window asks,
/// so the window can't say either.
const PHONE: HeaderName = HeaderName::from_static("trine-phone");
const WINDOW: HeaderName = HeaderName::from_static("trine-window");
/// What to show in the app's place: see `web/src/phone/Opened.tsx`.
const INSTEAD: HeaderName = HeaderName::from_static("trine-instead");
/// The cookies that the app's page may read, for `web/src/window/page.js`.
const COOKIES: HeaderName = HeaderName::from_static("trine-cookies");

/// Where the page says that it sets a cookie.
const SET: &str = "/_trine/cookie";
/// Pocket ID as the window has it: nobody sees it there, because Trine knows who has the phone.
const SIGN_IN: &str = "/_trine/sign-in";
const PAGE: &str = "/_trine/page.js";

const COOKIE_BYTES: usize = 8 * 1024;
/// More steps than any app takes to sign someone in.
const STEPS: usize = 8;
/// The engine says so often who may be here.
const NEWS: Duration = Duration::from_millis(1100);

/// What the phones have open, by the hash of each one's token.
#[derive(Default)]
pub(crate) struct Windows(Mutex<HashMap<String, Open>>);
#[derive(Default)]
struct Open {
    phone: Phone,
    apps: HashMap<String, Session>,
}
/// One phone's browser, as one app knows it.
struct Session {
    /// When the app was installed. Another one may have its name later.
    born: u64,
    cookies: Jar,
    over: watch::Sender<()>,
}
impl Windows {
    fn open(&self) -> MutexGuard<'_, HashMap<String, Open>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Ends what the rules of now don't allow. Its connections end with it.
    pub fn keep(
        &self,
        phones: BTreeMap<String, Phone>,
        gateways: impl Fn(&str) -> Option<Gateway>,
    ) {
        let mut open = self.open();
        open.retain(|hash, _| phones.contains_key(hash));
        for (hash, phone) in phones {
            let had = open.entry(hash).or_default();
            let same = had.phone.person == phone.person;
            had.apps.retain(|app, session| {
                same && (app == PEOPLE || phone.apps.contains(app))
                    && gateways(app).is_some_and(|gateway| gateway.born == session.born)
            });
            had.phone = phone;
        }
    }
}

/// Whether this comes from a phone's window.
pub(crate) fn asks(request: &Request<Body>) -> bool {
    request.headers().contains_key(PHONE)
}
/// Trine's page says this in its own words. Whatever else asked can do without.
fn instead(status: StatusCode, what: &'static str) -> Response<Body> {
    let mut reply = pages::text(status, "Trine shows this app inside its own page.\n");
    let headers = reply.headers_mut();
    headers.insert(INSTEAD, HeaderValue::from_static(what));
    // It has to get there, though nobody sees it.
    headers.remove(CONTENT_SECURITY_POLICY);
    headers.remove(X_FRAME_OPTIONS);
    reply
}
fn stopped() -> Response<Body> {
    instead(StatusCode::BAD_GATEWAY, "stopped")
}
fn refused() -> Response<Body> {
    instead(StatusCode::FORBIDDEN, "refused")
}
fn nobody() -> Response<Body> {
    instead(StatusCode::BAD_GATEWAY, "nobody")
}
/// At the window's own address.
fn lead(path: &str) -> Response<Body> {
    let mut reply = Response::new(full(""));
    *reply.status_mut() = StatusCode::SEE_OTHER;
    if let Ok(path) = HeaderValue::from_str(path) {
        reply.headers_mut().insert(LOCATION, path);
    }
    reply
}
/// An address that begins with a path, or whose origin this is.
fn path_at<'a>(address: &'a str, origin: &str) -> Option<&'a str> {
    match address.strip_prefix(origin)? {
        "" => Some("/"),
        path => path.starts_with(['/', '?']).then_some(path),
    }
}
fn is_origin(text: &str) -> bool {
    let host = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"));
    host.is_some_and(|host| {
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':');
        !host.is_empty() && host.bytes().all(plain)
    })
}

/// One phone at one app.
struct Visit<'a> {
    server: &'a Server,
    token: String,
    /// The hash of it.
    phone: String,
    app: String,
    /// The app's own address, and Pocket ID's.
    own: String,
    people: String,
    window: String,
    /// Apps count what one address does. So each phone has one of its own, from a range that is
    /// nobody's (RFC 6598). Else one phone could use up what the others may do.
    from: SocketAddr,
}

pub(crate) async fn answer(server: &Server, mut request: Request<Body>) -> Response<Body> {
    let Some(Place::App { app, .. }) = crate::host(&request).and_then(|h| server.site.place(h))
    else {
        return stopped();
    };
    let headers = request.headers_mut();
    let mut given = |name| {
        let value = headers.remove(name);
        value.and_then(|v| Some(v.to_str().ok()?.to_owned()))
    };
    let (token, window) = (
        given(PHONE).unwrap_or_default(),
        given(WINDOW).unwrap_or_default(),
    );
    if !is_origin(&window) {
        return pages::text(StatusCode::BAD_REQUEST, "The window has no address.\n");
    }
    let digest = Sha256::digest(&token);
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) >> 10;
    let visit = Visit {
        server,
        phone: digest.iter().map(|b| format!("{b:02x}")).collect(),
        token,
        own: server.site.app_url(&app),
        people: server.site.app_url(PEOPLE),
        app,
        window,
        from: (Ipv4Addr::from(0x6440_0000 | number), 0).into(),
    };
    if visit.app == PEOPLE {
        return refused();
    }
    if visit.session(&visit.app, |_| ()).is_none() {
        // The phone, the app or whoever it is may be here since a moment ago.
        tokio::time::sleep(NEWS).await;
    }
    let path = request
        .uri()
        .path_and_query()
        .map_or("/", |path| path.as_str())
        .to_owned();
    if path == SET && request.method() == Method::POST {
        return visit.set_cookie(request).await;
    }
    match path.strip_prefix(SIGN_IN) {
        Some(asked) => visit.sign_in(asked).await,
        None => visit.pass(request, &path).await,
    }
}

impl Visit<'_> {
    /// `None` when this phone may not be at the app.
    fn session<T>(&self, app: &str, act: impl FnOnce(&mut Session) -> T) -> Option<T> {
        let born = self.server.traffic.gateway(app)?.born;
        let mut open = self.server.windows.open();
        let open = open.get_mut(&self.phone)?;
        if app != PEOPLE && !open.phone.apps.iter().any(|may| may == app) {
            return None;
        }
        Some(act(open.apps.entry(app.into()).or_insert_with(|| {
            Session {
                born,
                cookies: Jar::default(),
                over: watch::Sender::new(()),
            }
        })))
    }
    /// From the window's addresses to the app's, and back. An app may show Pocket ID's among its
    /// settings, and gets it back when someone saves them.
    fn inward(&self) -> Words {
        let sign_in = format!("{}{SIGN_IN}", self.window);
        Words::new(&[(&sign_in, &self.people), (&self.window, &self.own)])
    }
    fn outward(&self) -> Words {
        let sign_in = format!("{}{SIGN_IN}", self.window);
        Words::new(&[(&self.people, &sign_in), (&self.own, &self.window)])
    }

    /// Someone who isn't among the people here yet can do something about that.
    fn refused(&self) -> Response<Body> {
        let open = self.server.windows.open();
        match open.get(&self.phone) {
            Some(open) if open.phone.person.is_none() => nobody(),
            _ => refused(),
        }
    }

    async fn set_cookie(&self, request: Request<Body>) -> Response<Body> {
        let (line, rest) = read(request.into_body(), COOKIE_BYTES).await;
        if let (None, Ok(line)) = (rest, std::str::from_utf8(&line)) {
            self.session(&self.app, |session| session.cookies.keep(line, true));
        }
        let mut reply = Response::new(full(""));
        *reply.status_mut() = StatusCode::NO_CONTENT;
        reply
    }

    async fn pass(&self, mut request: Request<Body>, path: &str) -> Response<Body> {
        if self.server.traffic.gateway(&self.app).is_none() {
            return stopped();
        }
        let held = self.session(&self.app, |session| {
            let over = Over(session.over.subscribe());
            (session.cookies.sent(path), over)
        });
        let Some((cookies, over)) = held else {
            return self.refused();
        };
        let inward = self.inward();
        let Ok(at) = inward.swap(path).parse() else {
            return pages::text(StatusCode::BAD_REQUEST, "That isn't an address.\n");
        };
        *request.uri_mut() = at;
        let writes = !matches!(*request.method(), Method::GET | Method::HEAD);
        let headers = request.headers_mut();
        let is_page = headers
            .get("sec-fetch-mode")
            .is_some_and(|mode| mode == "navigate");
        let writes = writes || headers.contains_key(UPGRADE);
        let from = headers.remove(REFERER);
        for ours in [COOKIE, ORIGIN] {
            headers.remove(ours);
        }
        let host = self.own.split_once("://").map_or("", |(_, host)| host);
        let from = from.and_then(|from| Some(inward.swap(from.to_str().ok()?)));
        for (name, value) in [
            (HOST, Some(host)),
            (ACCEPT_ENCODING, Some("identity")),
            (REFERER, from.as_deref()),
            (ORIGIN, writes.then_some(&*self.own)),
            (COOKIE, (!cookies.is_empty()).then_some(&*cookies)),
        ] {
            if let Some(value) = value.and_then(|value| HeaderValue::from_str(value).ok()) {
                headers.insert(name, value);
            }
        }
        if matches!(
            kind(headers),
            "application/json" | "application/x-www-form-urlencoded"
        ) {
            let body = std::mem::replace(request.body_mut(), full(""));
            let (text, rest) = read(body, text::MOST).await;
            let body = match rest {
                None => {
                    let text = inward.swap_all(text);
                    request
                        .headers_mut()
                        .insert(CONTENT_LENGTH, text.len().into());
                    full(text)
                }
                Some(rest) => rest.after(text),
            };
            *request.body_mut() = body;
        }
        request.extensions_mut().insert(over);
        let reply = pass(self.server, request, self.from, None).await;
        self.back(reply, is_page).await
    }

    async fn back(&self, mut reply: Response<Body>, is_page: bool) -> Response<Body> {
        if reply.extensions().get::<Absent>().is_some() {
            return stopped();
        }
        let set: Vec<_> = reply
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .cloned()
            .collect();
        let headers = reply.headers_mut();
        for name in [SET_COOKIE, X_FRAME_OPTIONS, INSTEAD, COOKIES] {
            headers.remove(name);
        }
        let shown = self.session(&self.app, |session| {
            for line in set.iter().filter_map(|line| line.to_str().ok()) {
                session.cookies.keep(line, false);
            }
            let shown = json!(session.cookies.shown()).to_string();
            utf8_percent_encode(&shown, NON_ALPHANUMERIC).to_string()
        });
        let Some(shown) = shown else {
            return self.refused();
        };
        if reply.status() == StatusCode::SWITCHING_PROTOCOLS {
            return reply;
        }
        if !set.is_empty()
            && let Ok(shown) = HeaderValue::from_str(&shown)
        {
            reply.headers_mut().insert(COOKIES, shown);
        }
        let outward = self.outward();
        if let Some(to) = reply.headers_mut().remove(LOCATION) {
            let to = to.to_str().unwrap_or("/");
            if reply.status().is_redirection()
                && let Some(asked) = path_at(to, &self.people)
            {
                return self.sign_in(asked).await;
            }
            if let Ok(to) = HeaderValue::from_str(&outward.swap(to)) {
                reply.headers_mut().insert(LOCATION, to);
            }
        }
        let nonce = let_it_in(reply.headers_mut(), &outward);
        let kind = kind(reply.headers()).to_owned();
        if reply.status() == StatusCode::PARTIAL_CONTENT
            || reply.headers().contains_key(CONTENT_ENCODING)
            || !(text::has_addresses(&kind) || text::is_loose(&kind))
        {
            return reply;
        }
        let (mut head, body) = reply.into_parts();
        let (mut bytes, rest) = read(body, text::MOST).await;
        if let Some(rest) = rest {
            // It is long, so it isn't a page. Or it was cut off, which the phone has to see too.
            return Response::from_parts(head, rest.after(bytes));
        }
        if bytes.is_empty() {
            return Response::from_parts(head, full(bytes));
        }
        if text::has_addresses(&kind) {
            bytes = outward.swap_all(bytes);
        }
        if is_page && kind == "text/html" {
            bytes = with_script(
                bytes,
                &format!("<script src=\"{PAGE}\" data-cookies=\"{shown}\"{nonce}></script>"),
            );
        }
        if let Some(squeezed) = squeeze(&bytes) {
            bytes = squeezed;
            let gzip = HeaderValue::from_static("gzip");
            head.headers.insert(CONTENT_ENCODING, gzip);
        }
        // So the phone can tell when some of it is missing.
        head.headers.insert(CONTENT_LENGTH, bytes.len().into());
        Response::from_parts(head, full(bytes))
    }

    /// Whatever the app wants from Pocket ID, Trine gets it for whoever has the phone. The window
    /// goes on where that ends, at the app.
    async fn sign_in(&self, asked: &str) -> Response<Body> {
        let path = asked.split('?').next().unwrap_or_default();
        if !path.ends_with("/authorize") {
            // The app has signed them out. At Pocket ID nothing in the window is signed in.
            return lead("/");
        }
        if self.session(&self.app, |_| ()).is_none() {
            return self.refused();
        }
        match self.ask_pocket_id(&self.inward().swap(asked)).await {
            Ok(to) => match to.as_deref().and_then(|to| path_at(to, &self.own)) {
                Some(path) => lead(path),
                None => refused(),
            },
            Err(why) => {
                eprintln!("Signing in to `{}` on a phone: {why}", self.app);
                nobody()
            }
        }
    }
    /// Goes at Pocket ID where a browser would go, until that leads to an app. `None` when it stays
    /// at a page of Pocket ID, which is how it says no.
    async fn ask_pocket_id(&self, asked: &str) -> Result<Option<String>, String> {
        for again in [false, true] {
            let known = self.session(PEOPLE, |session| !session.cookies.is_empty());
            // A session there ends too, and only trying tells.
            if again || known != Some(true) {
                self.enter_pocket_id().await?;
            }
            let mut path = asked.to_owned();
            for _ in 0..STEPS {
                let reply = self.at_pocket_id(Request::get(&path), "").await?;
                let to = reply.headers().get(LOCATION);
                let Some(to) = to.and_then(|to| to.to_str().ok()) else {
                    break;
                };
                match path_at(to, &self.people).or(to.starts_with('/').then_some(to)) {
                    Some(next) => path = next.to_owned(),
                    None => return Ok(Some(to.to_owned())),
                }
            }
        }
        Ok(None)
    }
    /// The engine vouches for whoever has this phone.
    async fn enter_pocket_id(&self) -> Result<(), String> {
        let ask = Envelope {
            token: self.token.clone(),
            agent: None,
            request: Ask::Vouch,
        };
        let (_, line) = self.server.api.ask(&ask).await.map_err(|e| e.to_string())?;
        let token = match serde_json::from_slice(&line) {
            Ok(Reply::Token { token }) => token,
            Ok(Reply::Error(failure)) => return Err(failure.message),
            _ => return Err("The engine said something else.".into()),
        };
        self.session(PEOPLE, |session| session.cookies = Jar::default());
        let ask = Request::post("/api/one-time-access-token");
        let ask = ask.header(CONTENT_TYPE, "application/json");
        let reply = self
            .at_pocket_id(ask, &json!({ "token": token }).to_string())
            .await?;
        match reply.status().is_success() {
            true => Ok(()),
            false => Err(format!("Pocket ID refused with {}.", reply.status())),
        }
    }
    async fn at_pocket_id(
        &self,
        ask: hyper::http::request::Builder,
        body: &str,
    ) -> Result<Response<Body>, String> {
        let host = self.people.split_once("://").map_or("", |(_, host)| host);
        let ask = ask.header(HOST, host).header(ACCEPT, "text/html");
        let mut ask = ask
            .header(CONTENT_LENGTH, body.len())
            .body(full(body.to_owned()))
            .map_err(|e| e.to_string())?;
        let path = ask.uri().path().to_owned();
        let cookies = self.session(PEOPLE, |session| session.cookies.sent(&path));
        let cookies = cookies.ok_or("Pocket ID isn't installed.")?;
        if let Ok(cookies) = HeaderValue::from_str(&cookies) {
            ask.headers_mut().insert(COOKIE, cookies);
        }
        let reply = pass(self.server, ask, self.from, None).await;
        if reply.extensions().get::<Absent>().is_some() {
            return Err("Pocket ID isn't running.".into());
        }
        self.session(PEOPLE, |session| {
            for line in reply.headers().get_all(SET_COOKIE) {
                session
                    .cookies
                    .keep(line.to_str().unwrap_or_default(), false);
            }
        });
        Ok(reply)
    }
}
/// An app may say where it can be shown and what may run in it. The window is inside Trine's page, and
/// has a script of its own. Gives what that script needs to be let in.
fn let_it_in(headers: &mut HeaderMap, outward: &Words) -> String {
    let mut nonce = String::new();
    let rules: Vec<_> = headers
        .get_all(CONTENT_SECURITY_POLICY)
        .iter()
        .filter_map(|rules| rules.to_str().ok())
        .map(|rules| {
            let kept = outward.swap(rules);
            let kept = kept.split(';').filter(|rule| {
                let name = rule.trim().split(' ').next().unwrap_or_default();
                !matches!(name, "frame-ancestors" | "upgrade-insecure-requests")
            });
            kept.collect::<Vec<_>>().join(";")
        })
        .collect();
    headers.remove(CONTENT_SECURITY_POLICY);
    for rules in rules {
        if let Some((_, after)) = rules.split_once("'nonce-")
            && let Some((given, _)) = after.split_once('\'')
            && given
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=-_".contains(&b))
        {
            nonce = format!(" nonce=\"{given}\"");
        }
        if let Ok(rules) = HeaderValue::from_str(&rules) {
            headers.append(CONTENT_SECURITY_POLICY, rules);
        }
    }
    nonce
}

#[cfg(test)]
mod tests;

//! Passes a request to an app and its answer back, without reading either.
use crate::{
    Body, Slot, connect,
    gate::Over,
    pages,
    site::{Place, Site},
};
use http_body_util::BodyExt;
use hyper::{
    Method, Request, Response, StatusCode, Uri, Version,
    client::conn::http1,
    header::{
        CONNECTION, COOKIE, EXPECT, HeaderMap, HeaderName, HeaderValue, ORIGIN, REFERRER_POLICY,
        UPGRADE,
    },
};
use hyper_util::rt::TokioIo;
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::Semaphore;
use trine_core::manifest::PEOPLE;

/// So that one app can't use up the connections of the others and the dashboard.
pub const PER_APP: usize = 100;

pub struct Proxy {
    /// Has `<app>.sock` for each running app.
    folder: PathBuf,
    slots: Mutex<HashMap<String, Arc<Semaphore>>>,
}
impl Proxy {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            slots: Mutex::default(),
        }
    }
    pub(crate) fn installed(&self, app: &str) -> bool {
        self.socket(app).exists()
    }
    pub(crate) fn socket(&self, app: &str) -> PathBuf {
        self.folder.join(format!("{app}.sock"))
    }
    pub async fn pass(
        &self,
        mut request: Request<Body>,
        app: &str,
        scheme: &'static str,
        dashboard: &str,
        peer: SocketAddr,
    ) -> Response<Body> {
        // Connecting comes first, so names without an app are never remembered.
        let Ok(stream) = connect(&self.socket(app)).await else {
            return pages::absent(app, dashboard);
        };
        let Some(slot) = self.slot(app) else {
            return plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "This app has too many open connections. Close some of its tabs and try again.\n",
            );
        };
        let upgrade = prepare(&mut request, scheme, peer);
        let client = upgrade.then(|| hyper::upgrade::on(&mut request));

        let Ok((mut sender, connection)) = http1::Builder::new()
            .preserve_header_case(true)
            .handshake(TokioIo::new(stream))
            .await
        else {
            return pages::absent(app, dashboard);
        };
        let slots = (slot.clone(), request.extensions().get::<Slot>().cloned());
        let over = request.extensions().get::<Over>().cloned();
        let ends = Over::wait(over.clone());
        tokio::spawn(async move {
            let _slot = slot;
            tokio::select! {
                _ = connection.with_upgrades() => {}
                () = ends => {}
            }
        });
        let Ok(mut response) = sender.send_request(request).await else {
            return pages::absent(app, dashboard);
        };
        if response.status() == StatusCode::SWITCHING_PROTOCOLS {
            let Some(client) = client else {
                return plain(
                    StatusCode::BAD_GATEWAY,
                    "The app changed the protocol unasked.\n",
                );
            };
            let app = hyper::upgrade::on(&mut response);
            tokio::spawn(async move {
                let _slots = slots;
                if let (Ok(client), Ok(app)) = tokio::join!(client, app) {
                    let (mut client, mut app) = (TokioIo::new(client), TokioIo::new(app));
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut client, &mut app) => {}
                        () = Over::wait(over) => {}
                    }
                }
            });
        } else {
            drop_connection_headers(response.headers_mut());
            let_forms_say_their_origin(response.headers_mut());
            *response.version_mut() = Version::HTTP_11;
        }
        response.map(|body| body.boxed())
    }
    fn slot(&self, app: &str) -> Option<Slot> {
        let mut slots = self.slots.lock().expect("no panics while held");
        let slots = slots
            .entry(app.into())
            .or_insert_with(|| Arc::new(Semaphore::new(PER_APP)));
        let slot = slots.clone().try_acquire_owned().ok()?;
        Some(Slot(Arc::new(slot)))
    }
}
pub(crate) fn cross_origin() -> Response<Body> {
    plain(
        StatusCode::FORBIDDEN,
        "Another app's page asked for this. Apps can't use each other.\n",
    )
}

/// What an app's own page asks to sign someone in, when the app can keep no secret. Pocket ID tells
/// anyone these things, for a code or a token and never for a cookie.
const SIGNS_IN: [&str; 4] = [
    "/.well-known/openid-configuration",
    "/.well-known/jwks.json",
    "/api/oidc/token",
    "/api/oidc/userinfo",
];
/// Whether the app gets this request. Another app's page may only ask it for the above, and then as
/// a stranger would.
pub(crate) fn may_come(request: &mut Request<Body>, site: &Site, app: &str) -> bool {
    if !from_another_app(request, site, app) {
        return true;
    }
    request.headers_mut().remove(COOKIE);
    app == PEOPLE && !names_upgrade(request.headers()) && SIGNS_IN.contains(&request.uri().path())
}
/// Below a real domain, a browser counts all apps as one site and sends an app's cookies along
/// when another app's page makes a request. Opening a link is fine. Anything else isn't.
///
/// `Sec-Fetch-Site` tells most, but it comes over HTTPS only, and never with a WebSocket. `Origin`
/// comes with each of those and with everything that writes.
fn from_another_app(request: &Request<Body>, site: &Site, app: &str) -> bool {
    let headers = request.headers();
    let says = |name: &str, value: &str| headers.get(name).is_some_and(|v| v == value);
    let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
    let elsewhere = match origin.map(|o| o.split_once("://").map_or(o, |(_, host)| host)) {
        // A page can have this said to hide where it is.
        Some("null") => !headers.contains_key("sec-fetch-site"),
        Some(host) => {
            matches!(site.place(host), Some(Place::App { app: other, .. }) if other != app)
        }
        None => false,
    };
    let opens_a_link = matches!(*request.method(), Method::GET | Method::HEAD)
        && says("sec-fetch-mode", "navigate")
        && says("sec-fetch-dest", "document");
    elsewhere || says("sec-fetch-site", "same-site") && !opens_a_link
}
/// With `no-referrer` a browser says "null" for an app's own forms too, and they would be refused.
/// `same-origin` tells other sites just as little.
fn let_forms_say_their_origin(headers: &mut HeaderMap) {
    if let Some(policy) = headers.get_mut(REFERRER_POLICY)
        && policy == "no-referrer"
    {
        *policy = HeaderValue::from_static("same-origin");
    }
}
/// Makes the request ours to send. Says whether it asks for another protocol, such as WebSocket.
fn prepare(request: &mut Request<Body>, scheme: &'static str, peer: SocketAddr) -> bool {
    let path = request.uri().path_and_query().map_or("/", |p| p.as_str());
    if let Ok(uri) = path.parse::<Uri>() {
        *request.uri_mut() = uri;
    }
    *request.version_mut() = Version::HTTP_11;
    let headers = request.headers_mut();
    let upgrade = names_upgrade(headers)
        .then(|| headers.get(UPGRADE).cloned())
        .flatten();
    drop_connection_headers(headers);
    headers.remove(EXPECT);
    // Only what this server saw itself counts.
    let claims: Vec<HeaderName> = headers
        .keys()
        .filter(|name| {
            let name = name.as_str();
            name.starts_with("x-forwarded-") || matches!(name, "forwarded" | "x-real-ip")
        })
        .cloned()
        .collect();
    for name in claims {
        headers.remove(name);
    }
    headers.insert("x-forwarded-proto", HeaderValue::from_static(scheme));
    let from = peer.ip().to_canonical().to_string();
    if let Ok(from) = HeaderValue::from_str(&from) {
        headers.insert("x-forwarded-for", from);
    }
    if let Some(host) = headers.get("host").cloned() {
        headers.insert("x-forwarded-host", host);
    }
    let asked = upgrade.is_some();
    if let Some(protocol) = upgrade {
        headers.insert(CONNECTION, HeaderValue::from_static("upgrade"));
        headers.insert(UPGRADE, protocol);
    }
    asked
}
fn names_upgrade(headers: &HeaderMap) -> bool {
    connection_names(headers).any(|name| name == "upgrade")
}
fn connection_names(headers: &HeaderMap) -> impl Iterator<Item = String> {
    headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|name| name.trim().to_ascii_lowercase())
}
/// These describe one connection and mean nothing on the next.
fn drop_connection_headers(headers: &mut HeaderMap) {
    let named: Vec<String> = connection_names(headers).collect();
    // Host is never a connection header, whatever a client claims.
    for name in named.iter().filter(|name| *name != "host") {
        headers.remove(name.as_str());
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}
/// Said at the app's origin, so without the dashboard's headers.
fn plain(status: StatusCode, message: &'static str) -> Response<Body> {
    let mut response = Response::new(crate::full(message));
    *response.status_mut() = status;
    response.headers_mut().insert(
        "content-type",
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

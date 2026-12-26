//! The unprivileged web gateway enforces the engine's rules before forwarding HTTP.
//! It owns TLS keys and checks web credentials separately from dashboard authentication.
//!
//! The dashboard is at the box's own name. Each app is one name below it, so a browser gives every
//! app an origin of its own and keeps the dashboard's token away from it. Any other name is
//! refused, because a stranger's site could make its own name lead here.
mod api;
mod cache;
mod filter;
mod https;
pub mod identity;
mod pages;
mod proxy;
mod site;
mod sources;
mod traffic;
pub mod vault;

use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::HOST,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use site::{Place, Site};
use std::{
    convert::Infallible,
    net::SocketAddr,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream, UnixStream},
    sync::{OwnedSemaphorePermit, Semaphore},
};
use trine_core::{config::Config, paths::Paths, relay};

type Body = BoxBody<Bytes, hyper::Error>;

/// Each may take two file descriptors, and a process has 1024 unless told otherwise.
const CONNECTIONS: usize = 400;
/// How long a client may take to send its headers, and to sit idle between requests.
const HEADERS: Duration = Duration::from_secs(30);
const HEADER_BYTES: usize = 64 * 1024;

/// Held for as long as a client's connection lasts, also after it became a WebSocket.
#[derive(Clone)]
struct Slot(#[allow(dead_code)] Arc<OwnedSemaphorePermit>);

struct Server {
    site: Site,
    api: api::Api,
    pages: pages::Pages,
    proxy: proxy::Proxy,
    traffic: traffic::Traffic,
    filter: filter::Filter,
    sources: sources::Datasets,
    cache: cache::Cache,
    identity: identity::Identity,
    https: https::Https,
    slots: Arc<Semaphore>,
    exchange: tokio::sync::Mutex<()>,
}

fn server(paths: &Paths, config: &Config, pages: &Path) -> Arc<Server> {
    Arc::new(Server {
        site: Site::new(config),
        traffic: traffic::Traffic::default(),
        filter: filter::Filter::default(),
        sources: sources::Datasets::new(paths),
        cache: cache::Cache::default(),
        identity: identity::Identity::new(paths),
        https: https::Https::new(paths, config),
        slots: Arc::new(Semaphore::new(CONNECTIONS)),
        exchange: tokio::sync::Mutex::new(()),
        api: api::Api::new(paths.engine()),
        pages: pages::Pages::new(pages),
        proxy: proxy::Proxy::new(paths.web()),
    })
}
/// Serves `pages` (the built dashboard), `/api` and the apps.
pub fn run(paths: &Paths, config: &Config, pages: &Path) -> Result<(), String> {
    let server = server(paths, config, pages);
    tokio::runtime::Runtime::new()
        .map_err(|e| format!("The web server can't start: {e}"))?
        .block_on(async {
            let listener = TcpListener::bind(config.listen)
                .await
                .map_err(|e| format!("Can't listen on {}: {e}", config.listen))?;
            serve(listener, server).await
        })
}
async fn serve(listener: TcpListener, server: Arc<Server>) -> Result<(), String> {
    server.sources.run();
    let slots = server.slots.clone();
    traffic::exchange(&server, &slots).await;
    server.https.run(server.clone(), slots.clone());
    tokio::spawn(traffic::report(server.clone(), slots.clone()));
    loop {
        let slot = slots.clone().acquire_owned().await.expect("never closed");
        let slot = Slot(Arc::new(slot));
        let (stream, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                // Usually too many open files. That passes when connections end.
                eprintln!("Can't accept a connection: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        notice_lost_clients(&stream);
        server
            .traffic
            .connections((CONNECTIONS - slots.available_permits()) as u32);
        let server = server.clone();
        tokio::spawn(serve_connection(server, stream, peer, slot, None));
    }
}
async fn serve_connection<S>(
    server: Arc<Server>,
    stream: S,
    peer: SocketAddr,
    slot: Slot,
    secure: Option<String>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let service = service_fn(|mut request: Request<Incoming>| {
        let server = server.clone();
        let secure = secure.clone();
        request.extensions_mut().insert(slot.clone());
        async move { Ok::<_, Infallible>(answer(&server, request, peer, secure.as_deref()).await) }
    });
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADERS)
        .max_buf_size(HEADER_BYTES)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
}
/// A phone that leaves the network says nothing. Without this its connections would stay forever.
fn notice_lost_clients(stream: &TcpStream) {
    let often = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(60))
        .with_interval(Duration::from_secs(20));
    let _ = socket2::SockRef::from(stream).set_tcp_keepalive(&often);
    let _ = stream.set_nodelay(true);
}

/// Connects to a socket of the engine or of an app. Only a few connections can wait at one until they
/// are taken in. Others that come in the same moment are told to try again.
async fn connect(path: &Path) -> std::io::Result<UnixStream> {
    let began = Instant::now();
    loop {
        match UnixStream::connect(path).await {
            Err(e) if relay::full(&e, began.elapsed()) => {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            done => return done,
        }
    }
}

async fn answer(
    server: &Server,
    request: Request<Incoming>,
    peer: SocketAddr,
    sni: Option<&str>,
) -> Response<Body> {
    let place = host(&request).and_then(|host| server.site.place(host));
    if let Some(tls_name) = sni {
        let matches = host(&request)
            .and_then(|h| h.parse::<hyper::http::uri::Authority>().ok())
            .is_some_and(|h| h.host().eq_ignore_ascii_case(tls_name));
        if !matches
            || !(matches!(
                &place,
                Some(Place::App {
                    scheme: "https",
                    ..
                })
            ) || matches!(&place,Some(Place::Dashboard{origin}) if origin.starts_with("https://")))
        {
            return pages::text(
                StatusCode::MISDIRECTED_REQUEST,
                "The HTTPS name and address must match.",
            );
        }
    }
    let secure = sni.is_some() || peer.ip().is_loopback();
    let name = match &place {
        Some(Place::App { app, .. }) => Some(app.to_string()),
        _ => None,
    };
    if let Some(ref app) = name
        && server.traffic.gateway(app).is_none()
        && server.proxy.installed(app)
    {
        traffic::exchange(server, &server.slots).await;
    }
    if sni.is_some_and(|tls_name| !server.https.allows(tls_name)) {
        return pages::text(
            StatusCode::MISDIRECTED_REQUEST,
            "This name is not enabled for HTTPS.",
        );
    }
    if let Some(reply) = server.traffic.gate(name.as_deref(), peer.ip()) {
        return reply;
    }
    let began = Instant::now();
    let reply = match place {
        None => pages::text(
            StatusCode::MISDIRECTED_REQUEST,
            &format!("Trine isn't at this address. Open {}\n", server.site.url),
        ),
        Some(_) if request.method() == Method::CONNECT => {
            pages::text(StatusCode::METHOD_NOT_ALLOWED, "This isn't a proxy.\n")
        }
        Some(Place::Dashboard { origin }) => {
            let path = request.uri().path();
            if path == "/_trine/auth" || path.starts_with("/_trine/auth/") {
                server
                    .identity
                    .dashboard(
                        request.map(BodyExt::boxed),
                        secure,
                        peer.ip().to_canonical(),
                        &origin,
                    )
                    .await
            } else if path == "/api" {
                server.api.answer(request, &origin).await
            } else if path.starts_with("/api/") {
                pages::text(StatusCode::NOT_FOUND, "Send requests to /api.\n")
            } else {
                server.pages.answer(request.method(), path).await
            }
        }
        Some(Place::App {
            app,
            scheme,
            dashboard,
        }) => {
            let Some(policy) = server.traffic.gateway(&app) else {
                return pages::absent(&app, &dashboard);
            };
            let mut request = request.map(BodyExt::boxed);
            let ip = peer.ip().to_canonical();
            let key = format!("{app}:{}", policy.born);
            // Determine eligibility before the gateway strips private cookies.
            let cache_key = server
                .cache
                .key(&key, scheme, &policy, &request)
                .filter(|_| {
                    policy.running
                        && policy.identity.users.is_empty()
                        && server.proxy.installed(&app)
                });
            if let Some(reply) = server.sources.check(&policy, ip) {
                reply
            } else if let Some(reply) = server
                .identity
                .check(
                    &app,
                    ip,
                    &policy.identity,
                    &mut request,
                    secure && scheme == "https",
                    &dashboard,
                )
                .await
            {
                reply
            } else if proxy::from_another_app(&request, &server.site, &app) {
                proxy::cross_origin()
            } else if let Some(reply) = server
                .filter
                .check(&key, ip, &policy.filter, &mut request)
                .await
            {
                reply
            } else if let Some(response) = cache_key.as_ref().and_then(|k| server.cache.hit(k)) {
                response
            } else {
                let path = request.uri().path().to_string();
                let mut response = server
                    .proxy
                    .pass(request, &app, scheme, &dashboard, peer)
                    .await;
                server
                    .filter
                    .observe(&key, ip, &policy.filter, &path, response.status());
                if let Some(cache_key) = cache_key {
                    response = server.cache.store(cache_key, response).await;
                }
                server.identity.strip_response(&mut response);
                response
            }
        }
    };
    server
        .traffic
        .result(name.as_deref(), reply.status(), began.elapsed());
    reply
}
/// The one name the client asked for. Two different ones mean it is trying something.
fn host(request: &Request<Incoming>) -> Option<&str> {
    let mut hosts = request.headers().get_all(HOST).iter();
    let host = hosts.next()?.to_str().ok()?;
    let agrees = request
        .uri()
        .authority()
        .is_none_or(|a| a.as_str().eq_ignore_ascii_case(host));
    (hosts.next().is_none() && agrees).then_some(host)
}
fn full(body: impl Into<Bytes>) -> Body {
    Full::new(body.into()).map_err(|e| match e {}).boxed()
}

#[cfg(test)]
mod tests;

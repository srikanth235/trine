//! A loopback-only, single-repository restic REST v2 destination.
//! Use an owner-managed TLS proxy or SSH tunnel for transport off this box.
mod store;
#[cfg(test)]
mod tests;

use data_encoding::BASE64;
use futures_util::stream;
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::BoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    header::{self, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    convert::Infallible,
    io::{self, Read, Seek, SeekFrom},
    net::SocketAddr,
    path::Path,
    sync::Arc,
    time::Duration,
};
use store::{Entry, Store};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

const V2: &str = "application/vnd.x.restic.rest.v2";
const TIMEOUT: Duration = Duration::from_secs(20);
const CONNECTIONS: usize = 16;

type Body = BoxBody<Bytes, io::Error>;
type Result<T> = std::result::Result<T, Fault>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    Bad,
    Unauthorized,
    Missing,
    Conflict,
    Full,
    Length,
    Range,
    Timeout,
    Io,
}
use Fault::{Bad as BAD, Conflict as CONFLICT, Full as FULL};

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        if matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)) {
            FULL
        } else {
            Self::Io
        }
    }
}

fn body(data: impl Into<Bytes>) -> Body {
    Full::new(data.into()).map_err(|e| match e {}).boxed()
}

impl Fault {
    fn response(self) -> Response<Body> {
        let (code, text) = match self {
            BAD => (StatusCode::BAD_REQUEST, "invalid vault request"),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "authentication required"),
            Self::Missing => (StatusCode::NOT_FOUND, "not found"),
            CONFLICT => (
                StatusCode::CONFLICT,
                "object exists, operation in progress, or quota changed",
            ),
            FULL => (StatusCode::INSUFFICIENT_STORAGE, "disk quota exceeded"),
            Self::Length => (StatusCode::LENGTH_REQUIRED, "supply Content-Length"),
            Self::Range => (StatusCode::RANGE_NOT_SATISFIABLE, "invalid range"),
            Self::Timeout => (StatusCode::REQUEST_TIMEOUT, "timed out"),
            Self::Io => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "vault storage unavailable",
            ),
        };
        let mut out = Response::new(body(text));
        *out.status_mut() = code;
        if self == Self::Unauthorized {
            out.headers_mut()
                .insert(header::CONNECTION, HeaderValue::from_static("close"));
            out.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"trine\""),
            );
        }
        out
    }
}

struct Vault {
    secret: String,
    store: Arc<Store>,
}

impl Vault {
    fn open(root: &Path, quota_mib: u64, password: &str) -> std::result::Result<Arc<Self>, String> {
        if !(32..=256).contains(&password.len()) || !password.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(
                "Choose a vault password of 32 to 256 printable ASCII characters without spaces."
                    .into(),
            );
        }
        let secret = BASE64.encode(format!("trine:{password}").as_bytes());
        let store = Store::open(root, quota_mib)
            .map_err(|e| format!("Can't open the backup vault. {e}"))?;
        Ok(Arc::new(Self { secret, store }))
    }

    fn authorized(&self, request: &Request<Incoming>) -> bool {
        let mut headers = request.headers().get_all(header::AUTHORIZATION).iter();
        let Some((scheme, token)) = headers
            .next()
            .and_then(|h| h.to_str().ok())
            .and_then(|v| v.split_once(' '))
        else {
            return false;
        };
        headers.next().is_none()
            && scheme.eq_ignore_ascii_case("basic")
            && bool::from(token.as_bytes().ct_eq(self.secret.as_bytes()))
    }

    async fn answer(&self, mut req: Request<Incoming>) -> Result<Response<Body>> {
        if !self.authorized(&req) {
            return Err(Fault::Unauthorized);
        }
        let uri = req.uri();
        if let Some(query) = uri.query() {
            if req.method() != Method::POST || uri.path() != "/" || query != "create=true" {
                return Err(BAD);
            }
            small(req, 0).await?;
            self.store.initialize()?;
            return Ok(Response::new(body("")));
        }
        if uri.path() == "/trine-quota" {
            let quota = match *req.method() {
                Method::GET => self.store.quota()?,
                Method::PUT => {
                    let bytes = small(req, 1024).await?;
                    self.store
                        .adjust(serde_json::from_slice(&bytes).map_err(|_| BAD)?)?
                }
                _ => return Err(BAD),
            };
            let mut out = Response::new(body(serde_json::to_vec(&quota).map_err(|_| Fault::Io)?));
            out.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            return Ok(out);
        }
        let path = uri.path().strip_prefix('/').ok_or(BAD)?;
        let key = if path == "config" {
            path.to_owned()
        } else {
            let (kind, id) = path.split_once('/').ok_or(BAD)?;
            if id.is_empty() && req.method() == Method::GET {
                return Ok(list(self.store.list(kind)?));
            }
            if !object(kind, id) {
                return Err(BAD);
            }
            format!("{kind}-{id}")
        };
        match *req.method() {
            Method::GET | Method::HEAD => {
                let mut reader = self.store.read(&key)?;
                let size = reader.entry.size;
                let range = req.headers().get(header::RANGE);
                let (start, end) = match range {
                    Some(value) => byte_range(value.to_str().map_err(|_| Fault::Range)?, size)?,
                    None => (0, size - 1),
                };
                let len = end - start + 1;
                let data = if req.method() == Method::HEAD {
                    body("")
                } else {
                    reader.file.seek(SeekFrom::Start(start))?;
                    // Keep the reader charged until its descriptor closes.
                    let chunks =
                        stream::try_unfold((reader, len), |(mut reader, left)| async move {
                            if left == 0 {
                                return Ok::<_, io::Error>(None);
                            }
                            let mut buf = vec![0; left.min(64 * 1024) as usize];
                            reader.file.read_exact(&mut buf)?;
                            let count = buf.len() as u64;
                            Ok(Some((
                                Frame::data(Bytes::from(buf)),
                                (reader, left - count),
                            )))
                        });
                    StreamBody::new(chunks).boxed()
                };
                let mut out = Response::new(data);
                out.headers_mut().insert(header::CONTENT_LENGTH, len.into());
                out.headers_mut()
                    .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                if range.is_some() {
                    *out.status_mut() = StatusCode::PARTIAL_CONTENT;
                    let value = format!("bytes {start}-{end}/{size}")
                        .parse()
                        .map_err(|_| BAD)?;
                    out.headers_mut().insert(header::CONTENT_RANGE, value);
                }
                Ok(out)
            }
            Method::POST => {
                let length = req
                    .headers()
                    .get(header::CONTENT_LENGTH)
                    .and_then(|h| h.to_str().ok())
                    .and_then(|n| n.parse().ok())
                    .ok_or(Fault::Length)?;
                let mut upload = match self.store.reserve(key, length) {
                    Ok(upload) => upload,
                    Err(fault) => {
                        // An early close while the client is still sending a pack
                        // can mask 507 as a broken pipe. Discard only a bounded
                        // authenticated request, without creating a staging file.
                        if length <= store::MAX_OBJECT
                            && !req.headers().contains_key(header::EXPECT)
                        {
                            let _ = timeout(TIMEOUT, async {
                                while let Ok(Some(Ok(_))) =
                                    timeout(Duration::from_millis(500), req.body_mut().frame())
                                        .await
                                {}
                            })
                            .await;
                        }
                        return Err(fault);
                    }
                };
                while let Some(frame) = timeout(TIMEOUT, req.body_mut().frame())
                    .await
                    .map_err(|_| Fault::Timeout)?
                {
                    let bytes = frame.map_err(|_| BAD)?.into_data().map_err(|_| BAD)?;
                    upload.write(&bytes)?;
                }
                upload.finish()?;
                Ok(Response::new(body("")))
            }
            Method::DELETE => {
                self.store.remove(&key)?;
                Ok(Response::new(body("")))
            }
            _ => Err(BAD),
        }
    }
}

async fn small(req: Request<Incoming>, max: usize) -> Result<Bytes> {
    timeout(TIMEOUT, Limited::new(req.into_body(), max).collect())
        .await
        .map_err(|_| Fault::Timeout)?
        .map(|b| b.to_bytes())
        .map_err(|_| BAD)
}

fn category(kind: &str) -> bool {
    matches!(kind, "data" | "locks" | "index" | "snapshots" | "keys")
}

fn object(kind: &str, id: &str) -> bool {
    category(kind)
        && id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn byte_range(header: &str, size: u64) -> Result<(u64, u64)> {
    let (a, b) = header
        .strip_prefix("bytes=")
        .and_then(|s| s.split_once('-'))
        .ok_or(Fault::Range)?;
    let start = a.parse::<u64>().map_err(|_| Fault::Range)?;
    let end = if b.is_empty() {
        size - 1
    } else {
        b.parse::<u64>().map_err(|_| Fault::Range)?.min(size - 1)
    };
    if start > end {
        return Err(Fault::Range);
    }
    Ok((start, end))
}

fn list(entries: Vec<Arc<Entry>>) -> Response<Body> {
    // Send a stable listing in small chunks even for large repositories.
    let chunks = stream::unfold((entries, Some(0usize)), |(entries, pos)| async move {
        let from = pos?;
        let end = (from + 256).min(entries.len());
        let mut buf = Vec::new();
        if from == 0 {
            buf.push(b'[');
        }
        for (i, item) in entries[from..end].iter().enumerate() {
            if from + i > 0 {
                buf.push(b',');
            }
            serde_json::to_writer(&mut buf, item.as_ref())
                .expect("fixed JSON fields to a byte buffer");
        }
        if end == entries.len() {
            buf.push(b']');
        }
        let next = (end < entries.len()).then_some(end);
        Some((
            Ok::<_, io::Error>(Frame::data(Bytes::from(buf))),
            (entries, next),
        ))
    });
    let mut out = Response::new(StreamBody::new(chunks).boxed());
    out.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(V2));
    out
}

/// Serve one encrypted restic repository on a private loopback endpoint.
/// The CLI ceiling cannot be exceeded through the network policy API.
pub fn serve(
    root: &Path,
    listen: SocketAddr,
    quota_mib: u64,
    password: &str,
) -> std::result::Result<(), String> {
    if !listen.ip().is_loopback() {
        return Err(
            "The vault listens on loopback only. Use a TLS proxy or SSH tunnel for remote access."
                .into(),
        );
    }
    let vault = Vault::open(root, quota_mib, password)?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(async {
            let listener = TcpListener::bind(listen)
                .await
                .map_err(|e| format!("Can't listen for backups. {e}"))?;
            run(listener, vault).await.map_err(|e| e.to_string())
        })
}

async fn run(listener: TcpListener, vault: Arc<Vault>) -> io::Result<()> {
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let slot = slots.clone().acquire_owned().await.expect("never closed");
        let (stream, peer) = match listener.accept().await {
            Ok(pair) => pair,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        let vault = vault.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(move |req| {
                let vault = vault.clone();
                async move {
                    let mut response = vault.answer(req).await.unwrap_or_else(Fault::response);
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    Ok::<_, Infallible>(response)
                }
            });
            let mut http = http1::Builder::new();
            http.timer(TokioTimer::new())
                .max_buf_size(32 * 1024)
                .header_read_timeout(TIMEOUT);
            let _ = timeout(
                Duration::from_secs(15 * 60),
                http.serve_connection(TokioIo::new(stream), service),
            )
            .await;
        });
    }
}

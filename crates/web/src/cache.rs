//! A shared cache only for explicitly public, anonymous static files.
//! Check the original request before removing credentials. Always enforce
//! the current gateway policy before looking up the resulting key.
use crate::{Body, full};
use http_body_util::BodyExt;
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body as _, Bytes},
    header::{AGE, HeaderMap},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::Semaphore;
use trine_core::gateway::Gateway;

const MAX_FILE: usize = 1024 * 1024;
const MAX_BYTES: usize = 16 * MAX_FILE;
const MAX_FILES: usize = 128;
const MAX_SECONDS: u32 = 3600;
const FILL_TIME: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct Cache(Mutex<State>);

pub(crate) struct Key {
    variant: Variant,
    began: Instant,
}

#[derive(PartialEq, Eq, Hash)]
struct Variant {
    app: String,
    born: u64,
    revision: u64,
    versions: BTreeMap<String, u64>,
    seconds: u32,
    host: String,
    scheme: String,
    path: String,
    encoding: Option<String>,
}

struct Entry {
    stored: Instant,
    age: Duration,
    lifetime: Duration,
    headers: HeaderMap,
    body: Bytes,
}

#[derive(Default)]
struct Counts {
    hits: u64,
    misses: u64,
    stores: u64,
    last: Option<Instant>,
}

#[derive(Default)]
struct State {
    files: HashMap<Variant, Entry>,
    counts: HashMap<String, Counts>,
}

impl State {
    fn purge(&mut self, now: Instant) {
        self.files
            .retain(|_, e| e.age + now.saturating_duration_since(e.stored) < e.lifetime);
    }

    fn note(&mut self, app: &str, now: Instant) -> &mut Counts {
        if self.counts.len() >= MAX_FILES
            && !self.counts.contains_key(app)
            && let Some(old) = self
                .counts
                .iter()
                .min_by_key(|(_, c)| c.last)
                .map(|(name, _)| name.clone())
        {
            self.counts.remove(&old);
        }
        let counts = self.counts.entry(app.to_owned()).or_default();
        counts.last = Some(now);
        counts
    }

    fn insert(&mut self, key: Variant, entry: Entry, now: Instant) {
        self.purge(now);
        if self.files.contains_key(&key)
            || entry.age + now.saturating_duration_since(entry.stored) >= entry.lifetime
        {
            return;
        }
        let mut bytes = self.files.values().map(|e| e.body.len()).sum::<usize>() + entry.body.len();
        while self.files.len() >= MAX_FILES || bytes > MAX_BYTES {
            let Some(oldest) = self.files.values().map(|e| e.stored).min() else {
                return;
            };
            self.files.retain(|_, e| {
                if e.stored == oldest {
                    bytes -= e.body.len();
                    false
                } else {
                    true
                }
            });
        }
        self.note(&key.app, now).stores += 1;
        self.files.insert(key, entry);
    }
}

// Restrict extensions and response media types together. A static-looking
// route that returns a login page must behave exactly like a cache miss.
fn media(path: &str) -> Option<&'static [&'static str]> {
    Some(match path.rsplit_once('.')?.1 {
        "js" | "mjs" => &["text/javascript", "application/javascript"],
        "css" => &["text/css"],
        "png" => &["image/png"],
        "jpg" | "jpeg" => &["image/jpeg"],
        "gif" => &["image/gif"],
        "webp" => &["image/webp"],
        "avif" => &["image/avif"],
        "ico" => &["image/x-icon", "image/vnd.microsoft.icon"],
        "woff" => &["font/woff"],
        "woff2" => &["font/woff2"],
        _ => return None,
    })
}

fn safe_path(path: &str) -> bool {
    path.len() <= 512
        && path.starts_with('/')
        && path[1..].split('/').all(|s| {
            !s.is_empty()
                && !s.starts_with('.')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        && media(path).is_some()
}

// Allowlist instead of guessing which custom headers carry private identity.
// Exclude revalidation, ranges, protocol changes and ambiguous duplicates.
fn anonymous(headers: &HeaderMap, scheme: &str) -> bool {
    headers.iter().all(|(name, value)| {
        let Ok(value) = value.to_str() else {
            return false;
        };
        if headers.get_all(name).iter().count() != 1 {
            return false;
        }
        match name.as_str() {
            "host" => !value.is_empty() && value.len() <= 255 && !value.contains('@'),
            "accept-encoding" => value.len() <= 128,
            "referer" => value.parse::<hyper::Uri>().is_ok_and(|u| {
                u.scheme_str() == Some(scheme)
                    && u.query().is_none()
                    && u.authority().is_some_and(|authority| {
                        headers
                            .get("host")
                            .is_some_and(|host| host == authority.as_str())
                    })
            }),
            "accept" | "accept-language" | "user-agent" | "sec-fetch-dest" | "sec-fetch-mode"
            | "sec-fetch-site" | "sec-fetch-user" | "sec-ch-ua" | "sec-ch-ua-mobile"
            | "sec-ch-ua-platform" => true,
            "content-length" => value == "0",
            "connection" => {
                value.eq_ignore_ascii_case("close") || value.eq_ignore_ascii_case("keep-alive")
            }
            _ => false,
        }
    })
}

fn seconds(s: &str) -> Option<Duration> {
    if !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok().map(|n| Duration::from_secs(n.into()))
}

// The configured lifetime only lowers the origin's explicit freshness.
fn lifetime(control: &str, limit: u32) -> Option<Duration> {
    let mut public = false;
    let mut max = None;
    let mut shared = None;
    for directive in control.to_ascii_lowercase().split(',').map(str::trim) {
        match directive {
            "public" if !public => public = true,
            "immutable" | "must-revalidate" | "no-transform" => {}
            v if v.starts_with("max-age=") && max.is_none() => max = Some(seconds(&v[8..])?),
            v if v.starts_with("s-maxage=") && shared.is_none() => shared = Some(seconds(&v[9..])?),
            _ => return None,
        }
    }
    let mut ttl = Duration::from_secs(limit.into()).min(max?);
    if let Some(shared) = shared {
        ttl = ttl.min(shared);
    }
    (public && !ttl.is_zero()).then_some(ttl)
}

fn public(headers: &HeaderMap, key: &Variant) -> bool {
    let mut total = 0;
    headers.iter().all(|(name, value)| {
        total += name.as_str().len() + value.len();
        if total > 8192 || headers.get_all(name).iter().count() != 1 {
            return false;
        }
        let Ok(v) = value.to_str() else { return false };
        match name.as_str() {
            "cache-control"
            | "content-length"
            | "content-type"
            | "age"
            | "date"
            | "last-modified"
            | "etag"
            | "expires"
            | "server"
            | "accept-ranges"
            | "x-content-type-options"
            | "x-frame-options"
            | "referrer-policy"
            | "strict-transport-security"
            | "cross-origin-resource-policy"
            | "cross-origin-opener-policy" => true,
            "vary" => v.eq_ignore_ascii_case("accept-encoding"),
            "access-control-allow-origin" => v == "*",
            "content-encoding" => {
                matches!(v, "gzip" | "br" | "zstd")
                    && key.encoding.as_deref().is_some_and(|line| {
                        line.split(',')
                            .any(|encoding| encoding.trim().eq_ignore_ascii_case(v))
                    })
            }
            _ => false,
        }
    })
}

struct Eligible {
    len: usize,
    age: Duration,
    lifetime: Duration,
}

fn eligible(key: &Key, reply: &Response<Body>, now: SystemTime) -> Option<Eligible> {
    let headers = reply.headers();
    if reply.status() != StatusCode::OK || !public(headers, &key.variant) {
        return None;
    }
    let text = |name: &'static str| headers.get(name)?.to_str().ok();
    let len = text("content-length")?.parse::<usize>().ok()?;
    if len == 0 || len > MAX_FILE || reply.body().size_hint().exact() != Some(len as u64) {
        return None;
    }
    let mut parts = text("content-type")?.split(';').map(str::trim);
    let kind = parts.next()?;
    if !media(&key.variant.path)?
        .iter()
        .any(|m| m.eq_ignore_ascii_case(kind))
        || parts.any(|v| !v.eq_ignore_ascii_case("charset=utf-8"))
    {
        return None;
    }
    let lifetime = lifetime(text("cache-control")?, key.variant.seconds)?;
    let mut age = match text("age") {
        Some(s) => seconds(s)?,
        None => Duration::ZERO,
    } + key.began.elapsed();
    if let Some(value) = text("date") {
        let date = httpdate::parse_http_date(value).ok()?;
        age = age.max(now.duration_since(date).unwrap_or_default());
    }
    (age < lifetime).then_some(Eligible { len, age, lifetime })
}

impl Cache {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn key(
        &self,
        app: &str,
        scheme: &str,
        policy: &Gateway,
        request: &Request<Body>,
    ) -> Option<Key> {
        let path = request.uri().path();
        if !policy.running
            || policy.gate.is_some()
            || !(1..=MAX_SECONDS).contains(&policy.cache.seconds)
            || !matches!(scheme, "http" | "https")
            || request.method() != Method::GET
            || !request.body().is_end_stream()
            || request.uri().query().is_some()
            || !policy
                .cache
                .paths
                .iter()
                .any(|p| p.len() >= 3 && p.ends_with('/') && path.starts_with(p))
            || !safe_path(path)
            || !anonymous(request.headers(), scheme)
        {
            return None;
        }
        Some(Key {
            began: Instant::now(),
            variant: Variant {
                app: app.to_owned(),
                born: policy.born,
                revision: policy.revision,
                versions: policy.versions.clone(),
                seconds: policy.cache.seconds,
                scheme: scheme.to_owned(),
                path: path.to_owned(),
                host: request.headers().get("host")?.to_str().ok()?.to_owned(),
                encoding: request
                    .headers()
                    .get("accept-encoding")
                    .map(|v| v.to_str().map(str::to_owned))
                    .transpose()
                    .ok()?,
            },
        })
    }

    pub(crate) fn hit(&self, key: &Key) -> Option<Response<Body>> {
        let mut state = self.state();
        let now = Instant::now();
        state.purge(now);
        let app = &key.variant.app;
        let Some(entry) = state.files.get(&key.variant) else {
            state.note(app, now).misses += 1;
            return None;
        };
        let age = entry.age + now.saturating_duration_since(entry.stored);
        let mut reply = Response::new(full(entry.body.clone()));
        *reply.headers_mut() = entry.headers.clone();
        reply.headers_mut().insert(AGE, age.as_secs().into());
        state.note(app, now).hits += 1;
        Some(reply)
    }

    pub(crate) async fn store(&self, key: Key, mut reply: Response<Body>) -> Response<Body> {
        let stored = Instant::now();
        let Some(rule) = eligible(&key, &reply, SystemTime::now()) else {
            return reply;
        };
        static FILLS: Semaphore = Semaphore::const_new(8);
        let Ok(_permit) = FILLS.try_acquire() else {
            return reply;
        };
        let mut data = Vec::with_capacity(rule.len);
        let read = async {
            while let Some(frame) = reply.body_mut().frame().await {
                let frame = frame.ok()?.into_data().ok()?;
                if frame.len() > rule.len - data.len() {
                    return None;
                }
                data.extend_from_slice(&frame);
            }
            Some(())
        };
        match tokio::time::timeout(FILL_TIME, read).await {
            Ok(Some(())) if data.len() == rule.len => {}
            Err(_) => {
                // Serve a slow response without caching or discarding its prefix.
                use futures_util::{StreamExt, stream};
                use http_body_util::{BodyStream, StreamBody};
                let first = stream::iter([Ok(hyper::body::Frame::data(Bytes::from(data)))]);
                return reply.map(|body| {
                    BodyExt::boxed(StreamBody::new(first.chain(BodyStream::new(body))))
                });
            }
            _ => {
                return crate::pages::text(
                    StatusCode::BAD_GATEWAY,
                    "The app sent an incomplete static file.",
                );
            }
        }
        let body = Bytes::from(data);
        self.state().insert(
            key.variant,
            Entry {
                stored,
                age: rule.age,
                lifetime: rule.lifetime,
                headers: reply.headers().clone(),
                body: body.clone(),
            },
            Instant::now(),
        );
        *reply.body_mut() = full(body);
        reply
    }

    pub(crate) fn counts(&self, app: &str) -> Value {
        let mut state = self.state();
        state.purge(Instant::now());
        let mut entries = 0;
        let mut bytes = 0;
        for (_, e) in state.files.iter().filter(|(v, _)| v.app == app) {
            entries += 1;
            bytes += e.body.len();
        }
        let Some(c) = state.counts.get(app) else {
            return json!({});
        };
        json!({"hits":c.hits,"misses":c.misses,"stores":c.stores,"entries":entries,"bytes":bytes})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;
    use trine_core::gateway::CachePolicy;

    const APP: &str = "notes:4";
    const PATH: &str = "/assets/ui/app.css";

    fn rules() -> Gateway {
        Gateway {
            born: 4,
            revision: 3,
            running: true,
            cache: CachePolicy {
                paths: vec!["/assets/".into()],
                seconds: 30,
            },
            ..Gateway::default()
        }
    }
    fn request(path: &str) -> Request<Body> {
        Request::builder()
            .uri(path)
            .header("host", "notes.localhost")
            .header("accept-encoding", "gzip, br")
            .body(full(""))
            .unwrap()
    }
    fn file() -> Response<Body> {
        Response::builder()
            .header("cache-control", "public, max-age=600, immutable")
            .header("content-type", "text/css; charset=utf-8")
            .header("content-length", "7")
            .header("vary", "Accept-Encoding")
            .body(full("body {}"))
            .unwrap()
    }
    fn key(cache: &Cache) -> Key {
        cache.key(APP, "https", &rules(), &request(PATH)).unwrap()
    }

    #[test]
    fn only_anonymous_ordinary_requests_can_look_up_an_asset() {
        let cache = Cache::default();
        let rules = rules();
        let bypass = |r: Request<Body>| cache.key(APP, "https", &rules, &r).is_none();
        assert!(!bypass(request(PATH)));
        for path in [
            "/app.css",
            "/assets/file.css?theme=dark",
            "/assets/app.json",
            "/assets/../app.css",
            "/assets/%2e/app.css",
            "/assets//app.css",
            "/assets/.hidden.css",
            "/assets/app.html",
        ] {
            assert!(bypass(request(path)), "{path}");
        }
        for (name, value) in [
            ("cookie", "session=example"),
            ("authorization", "Bearer example"),
            ("range", "bytes=0-20"),
            ("upgrade", "websocket"),
            ("x-session", "example"),
            ("cache-control", "no-cache"),
            ("if-none-match", "example"),
            ("content-length", "7"),
            ("accept-encoding", "br"),
            ("referer", "https://elsewhere.example/"),
        ] {
            let mut r = request(PATH);
            r.headers_mut()
                .append(name, HeaderValue::from_static(value));
            assert!(bypass(r), "{name}");
        }
        assert!(bypass(request(PATH).map(|_| full("payload"))));
        let mut post = request(PATH);
        *post.method_mut() = Method::POST;
        assert!(bypass(post));
        let mut private = rules.clone();
        private.gate = Some(trine_core::gateway::Gate::default());
        assert!(cache.key(APP, "https", &private, &request(PATH)).is_none());
        let mut stopped = rules.clone();
        stopped.running = false;
        assert!(cache.key(APP, "https", &stopped, &request(PATH)).is_none());
    }

    #[test]
    fn private_or_ambiguous_responses_never_qualify() {
        let cache = Cache::default();
        let k = key(&cache);
        let now = SystemTime::now();
        for (name, value) in [
            ("cache-control", "private, public, max-age=60"),
            ("cache-control", "public, no-store, max-age=60"),
            ("cache-control", "public, no-cache, max-age=60"),
            ("cache-control", "public, max-age=60, s-maxage=0"),
            ("cache-control", "public, max-age=60, max-age=90"),
            ("cache-control", "public"),
            ("cache-control", "max-age=60"),
            ("vary", "*"),
            ("vary", "Cookie"),
            ("content-type", "text/html"),
            ("set-cookie", "theme=light"),
            ("x-custom", "private"),
            ("content-encoding", "zstd"),
            ("content-length", "8"),
            ("content-length", "1048577"),
            ("age", "31"),
            ("age", "invalid"),
            ("date", "invalid"),
        ] {
            let mut response = file();
            response
                .headers_mut()
                .insert(name, HeaderValue::from_static(value));
            assert!(eligible(&k, &response, now).is_none(), "{name} {value}");
        }
        let mut response = file();
        response.headers_mut().remove("content-length");
        assert!(eligible(&k, &response, now).is_none());
        let mut response = file();
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        assert!(eligible(&k, &response, now).is_none());
        let mut response = file();
        response
            .headers_mut()
            .append("cache-control", HeaderValue::from_static("public"));
        assert!(eligible(&k, &response, now).is_none());
    }

    #[tokio::test]
    async fn bytes_are_reused_only_for_the_exact_installation_host_encoding_and_rules() {
        let cache = Cache::default();
        assert!(cache.hit(&key(&cache)).is_none());
        let response = cache.store(key(&cache), file()).await;
        let hit = cache.hit(&key(&cache)).unwrap();
        assert_eq!(hit.headers()["content-type"], "text/css; charset=utf-8");
        for response in [response, hit] {
            assert_eq!(
                response.into_body().collect().await.unwrap().to_bytes(),
                "body {}"
            );
        }
        let check = |app: &str, scheme: &str, rules: &Gateway, request: &Request<Body>| {
            let k = cache.key(app, scheme, rules, request).unwrap();
            assert!(cache.hit(&k).is_none());
        };
        let r = request(PATH);
        check("other:4", "https", &rules(), &r);
        check(APP, "http", &rules(), &r);
        let mut changed = rules();
        changed.revision += 1;
        check(APP, "https", &changed, &r);
        let mut changed = rules();
        changed.born += 1;
        check(APP, "https", &changed, &r);
        let mut changed = rules();
        changed.versions.insert("cache".into(), 2);
        check(APP, "https", &changed, &r);
        for (name, value) in [("host", "alias.example"), ("accept-encoding", "br")] {
            let mut changed = request(PATH);
            changed
                .headers_mut()
                .insert(name, HeaderValue::from_static(value));
            check(APP, "https", &rules(), &changed);
        }
        let counts = cache.counts(APP);
        assert_eq!(counts["hits"], 1);
        assert_eq!(counts["stores"], 1);
        assert_eq!(counts["bytes"], 7);
        assert!(!counts.to_string().contains("/assets"));
    }

    #[tokio::test]
    async fn expiration_respects_all_origin_limits_and_replays_current_age() {
        let cache = Cache::default();
        let k = key(&cache);
        let mut response = file();
        response.headers_mut().insert("age", 29.into());
        response.headers_mut().insert(
            "cache-control",
            HeaderValue::from_static("public, max-age=60, s-maxage=25"),
        );
        assert!(eligible(&k, &response, SystemTime::now()).is_none());
        let mut response = file();
        let now = SystemTime::now();
        let date = httpdate::fmt_http_date(now - Duration::from_secs(40));
        response
            .headers_mut()
            .insert("date", HeaderValue::from_str(&date).unwrap());
        assert!(eligible(&k, &response, now).is_none());
        let mut response = file();
        response.headers_mut().insert("age", 10.into());
        let _ = cache.store(k, response).await;
        let k = key(&cache);
        let hit = cache.hit(&k).unwrap();
        assert!(hit.headers()[AGE].to_str().unwrap().parse::<u64>().unwrap() >= 10);
        cache.state().files.get_mut(&k.variant).unwrap().age = Duration::from_secs(30);
        assert!(cache.hit(&k).is_none());
        assert_eq!(cache.counts(APP)["entries"], 0);
    }

    #[test]
    fn memory_and_entry_counts_stay_bounded() {
        for (size, limit) in [(MAX_FILE, MAX_BYTES / MAX_FILE), (7, MAX_FILES)] {
            let cache = Cache::default();
            let started = Instant::now();
            let bytes = Bytes::from(vec![0; size]);
            for i in 0..limit + 2 {
                let now = started + Duration::from_millis(i as u64);
                let mut k = key(&cache);
                k.variant.path = format!("/assets/{i}.css");
                cache.state().insert(
                    k.variant,
                    Entry {
                        stored: now,
                        age: Duration::ZERO,
                        lifetime: Duration::from_secs(300),
                        headers: HeaderMap::new(),
                        body: bytes.clone(),
                    },
                    now,
                );
            }
            assert_eq!(cache.counts(APP)["entries"], limit);
            assert_eq!(cache.counts(APP)["bytes"], limit * size);
        }
    }
}

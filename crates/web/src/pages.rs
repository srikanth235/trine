//! The dashboard's files, and the page that stands in for an app that isn't there.
use crate::{Body, full};
use hyper::{
    Method, Response, StatusCode,
    header::{
        ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
        HeaderMap, HeaderName, HeaderValue, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
        X_FRAME_OPTIONS,
    },
};
use std::path::{Path, PathBuf};

const CORP: HeaderName = HeaderName::from_static("cross-origin-resource-policy");

pub struct Pages {
    folder: PathBuf,
}
impl Pages {
    pub fn new(folder: &Path) -> Self {
        Self {
            folder: folder.into(),
        }
    }
    pub async fn answer(&self, method: &Method, path: &str) -> Response<Body> {
        if !matches!(*method, Method::GET | Method::HEAD) {
            return text(StatusCode::METHOD_NOT_ALLOWED, "Use GET.\n");
        }
        // The dashboard's own addresses, such as /apps/git, have no dot. All of them are one page.
        let name = path.trim_start_matches('/');
        let name = if name.contains('.') {
            name
        } else {
            "index.html"
        };
        let file = match is_plain(name) {
            true => tokio::fs::read(self.folder.join(name)).await.ok(),
            false => None,
        };
        let Some(file) = file else {
            return text(StatusCode::NOT_FOUND, "There's nothing here.\n");
        };
        let mut response = Response::new(full(file));
        let headers = response.headers_mut();
        protect(headers);
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind(name)));
        // Built files have a hash in their name, and the letters stay the same.
        let cache = match name.starts_with("assets/") || name.ends_with(".woff2") {
            true => "public, max-age=31536000, immutable",
            false => "no-cache",
        };
        headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
        if name.ends_with(".woff2") {
            // The page that stands in for an app uses the same letters from another origin.
            headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            headers.insert(CORP, HeaderValue::from_static("cross-origin"));
        }
        response
    }
}
fn is_plain(name: &str) -> bool {
    name.split('/').all(|part| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    })
}
fn kind(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        Some("webmanifest") => "application/manifest+json",
        _ => "application/octet-stream",
    }
}
/// What everything at the dashboard's own origin gets. Nothing there runs but its own files, no
/// other page can frame it or hold on to its window, and it never has a service worker.
pub fn protect(headers: &mut HeaderMap) {
    for (name, value) in [
        (
            CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
             img-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'none'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'; \
             require-trusted-types-for 'script'; trusted-types 'none'",
        ),
        (X_FRAME_OPTIONS, "DENY"),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (REFERRER_POLICY, "same-origin"),
        (CORP, "same-origin"),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (
            HeaderName::from_static("permissions-policy"),
            "camera=(), geolocation=(), microphone=(), payment=(), usb=()",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
}
pub fn text(status: StatusCode, message: &str) -> Response<Body> {
    let mut response = Response::new(full(message.to_owned()));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    protect(headers);
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
/// On an answer that isn't the app's, because the app can't give one.
#[derive(Clone)]
pub(crate) struct Absent;
/// Stands in for an app that can't answer. It tries again by itself.
pub fn absent(app: &str, dashboard: &str) -> Response<Body> {
    let mut response = notice(
        StatusCode::BAD_GATEWAY,
        dashboard,
        &Notice {
            title: &format!("{app} isn’t running"),
            text: "It may be starting, stopped or not installed. If it’s starting, this page opens it by itself.",
            link: &format!("{dashboard}/apps/{app}"),
            label: "See it in Trine",
            again: true,
        },
    );
    response.extensions_mut().insert(Absent);
    response
}
pub struct Notice<'a> {
    pub title: &'a str,
    pub text: &'a str,
    pub link: &'a str,
    pub label: &'a str,
    /// Whether to try again after a moment.
    pub again: bool,
}
/// A page at an app's origin, in place of the app. So it carries nothing of the dashboard but its
/// looks. Nothing in it is a stranger's: the names in it were checked.
pub fn notice(status: StatusCode, dashboard: &str, notice: &Notice) -> Response<Body> {
    let again = r#"<meta http-equiv="refresh" content="10" />"#;
    let page = include_str!("notice.html")
        .replace("{again}", if notice.again { again } else { "" })
        .replace("{title}", notice.title)
        .replace("{text}", notice.text)
        .replace("{link}", notice.link)
        .replace("{label}", notice.label)
        .replace("{dashboard}", dashboard);
    let mut response = Response::new(full(page));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let policy = format!(
        "default-src 'none'; style-src 'unsafe-inline'; font-src {dashboard}; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    if let Ok(policy) = HeaderValue::from_str(&policy) {
        headers.insert(CONTENT_SECURITY_POLICY, policy);
    }
    response
}

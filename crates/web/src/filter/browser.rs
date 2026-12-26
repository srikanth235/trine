//! A local browser interaction check. The cookie is a short-lived convenience,
//! never a login credential. Store random values in memory with the app and IP.
use crate::{Body, full, pages};
use hyper::{
    Method, Request, Response, StatusCode,
    header::{
        CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, HeaderValue, SET_COOKIE,
    },
};
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

pub(super) const COOKIE_NAME: &str = "__Host-trine-visit";
pub(super) const CHECK: &str = "x-trine-browser-check";
const MAX: usize = 1024;

#[derive(Default)]
pub(super) struct Browser {
    pending: HashMap<String, (IpAddr, Instant)>,
    passed: HashMap<String, (IpAddr, Instant)>,
}

// This token belongs to Trine. Keep the application's own cookies, including
// multiple Cookie header lines, without ever forwarding the reserved value.
pub(super) fn take_cookie(request: &mut Request<Body>) -> Option<String> {
    let headers = request.headers_mut();
    let has_visit = headers
        .get_all(COOKIE)
        .iter()
        .any(|line| !line.to_str().is_ok_and(|s| !super::reserved_cookie(s)));
    if !has_visit {
        return None;
    }
    let saved = headers.get_all(COOKIE).iter().cloned().collect::<Vec<_>>();
    headers.remove(COOKIE);
    let mut found = None;
    let mut repeated = false;
    for line in saved {
        let Ok(line) = line.to_str() else { continue };
        let mut other = Vec::new();
        for pair in line.split(';').map(str::trim) {
            if super::reserved_cookie(pair) {
                if let Some((COOKIE_NAME, value)) = pair.split_once('=')
                    && found.replace(value.to_owned()).is_some()
                {
                    repeated = true;
                }
            } else if !pair.is_empty() {
                other.push(pair);
            }
        }
        if !other.is_empty()
            && let Ok(value) = HeaderValue::from_str(&other.join("; "))
        {
            headers.append(COOKIE, value);
        }
    }
    if repeated { None } else { found }
}

fn token() -> Option<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).ok()?;
    Some(data_encoding::BASE64URL_NOPAD.encode(&bytes))
}

impl Browser {
    pub fn expire(&mut self, now: Instant) {
        self.pending.retain(|_, (_, end)| *end > now);
        self.passed.retain(|_, (_, end)| *end > now);
    }

    pub fn check(
        &mut self,
        client: IpAddr,
        request: &Request<Body>,
        cookie: Option<&str>,
        now: Instant,
    ) -> Option<Response<Body>> {
        let busy = || {
            pages::text(
                StatusCode::SERVICE_UNAVAILABLE,
                "Browser verification is busy. Try again later.",
            )
        };
        if let Some(given) = request.headers().get(CHECK) {
            let valid = given.to_str().ok().and_then(|s| self.pending.remove(s));
            if request.method() != Method::GET
                || request.headers().get_all(CHECK).iter().count() != 1
                || !valid.is_some_and(|(ip, end)| ip == client && end > now)
            {
                return Some(pages::text(
                    StatusCode::FORBIDDEN,
                    "The browser check expired. Reload the page.",
                ));
            }
            if self.passed.len() >= MAX {
                return Some(busy());
            }
            let Some(pass) = token() else {
                return Some(busy());
            };
            let value = format!(
                "{COOKIE_NAME}={pass}; HttpOnly; SameSite=Lax; Secure; Path=/; Max-Age=600"
            );
            self.passed
                .insert(pass, (client, now + Duration::from_secs(600)));
            let mut reply = pages::text(StatusCode::NO_CONTENT, "");
            reply.headers_mut().insert(
                SET_COOKIE,
                HeaderValue::from_str(&value).expect("Base64 URL cookie"),
            );
            return Some(reply);
        }
        if cookie
            .and_then(|s| self.passed.get(s))
            .is_some_and(|(ip, end)| *ip == client && *end > now)
        {
            return None;
        }
        if request.method() != Method::GET {
            return Some(pages::text(
                StatusCode::FORBIDDEN,
                "Complete the browser check on the app's home page first.",
            ));
        }
        if self.pending.len() >= MAX {
            return Some(busy());
        }
        let (Some(challenge), Some(nonce)) = (token(), token()) else {
            return Some(busy());
        };
        self.pending
            .insert(challenge.clone(), (client, now + Duration::from_secs(120)));
        let page = format!(
            r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>Browser check · Trine</title>
<main><h1>Open this app</h1><p>Continue to confirm you are using a browser. This check lasts ten minutes.</p>
<button id="continue" type="button">Continue</button><p id="message" role="status"></p>
<noscript>Enable JavaScript to complete the check.</noscript></main>
<script nonce="{nonce}">
const button = document.getElementById("continue");
if (!window.isSecureContext || !navigator.cookieEnabled) {{
  button.disabled = true;
  document.getElementById("message").textContent = "Open the app over HTTPS with cookies enabled to continue.";
}}
button.addEventListener("click", async () => {{
  button.disabled = true;
  try {{
    const response = await fetch(location.href, {{headers: {{"{CHECK}": "{challenge}"}}, cache:"no-store", redirect:"error"}});
    if (response.status === 204) {{ location.reload(); return; }}
  }} catch {{}}
  document.getElementById("message").textContent = "The check could not finish. Reload this page to try again.";
}});
</script></html>"#
        );
        let mut reply = Response::new(full(page));
        *reply.status_mut() = StatusCode::FORBIDDEN;
        let headers = reply.headers_mut();
        pages::protect(headers);
        let csp = format!(
            "default-src 'none'; script-src 'nonce-{nonce}'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        );
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_str(&csp).expect("Base64 URL nonce"),
        );
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Some(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;
    #[test]
    fn a_check_is_single_use_and_the_cookie_stays_out_of_the_app() {
        let mut browser = Browser::default();
        let ip = IpAddr::from([127, 0, 0, 1]);
        let other = IpAddr::from([127, 0, 0, 2]);
        let now = Instant::now();
        let mut request = Request::new(full(""));
        let page = browser.check(ip, &request, None, now).unwrap();
        assert_eq!(page.status(), StatusCode::FORBIDDEN);
        assert_eq!(page.headers()[CACHE_CONTROL], "no-store");
        let code = browser.pending.keys().next().unwrap().clone();
        request
            .headers_mut()
            .insert(CHECK, HeaderValue::from_str(&code).unwrap());
        let reply = browser.check(ip, &request, None, now).unwrap();
        assert_eq!(reply.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            browser.check(ip, &request, None, now).unwrap().status(),
            StatusCode::FORBIDDEN
        );
        request.headers_mut().remove(CHECK);
        let cookie = reply.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        request.headers_mut().append(
            COOKIE,
            HeaderValue::from_str(&format!("other=ok; {cookie}")).unwrap(),
        );
        request
            .headers_mut()
            .append(COOKIE, HeaderValue::from_static("theme=light"));
        let pass = take_cookie(&mut request).unwrap();
        assert_eq!(
            request.headers().get_all(COOKIE).iter().collect::<Vec<_>>(),
            ["other=ok", "theme=light"]
        );
        assert!(browser.check(ip, &request, Some(&pass), now).is_none());
        assert!(browser.check(other, &request, Some(&pass), now).is_some());
        request.headers_mut().insert(
            COOKIE,
            HeaderValue::from_str(&format!("{cookie}; {cookie}")).unwrap(),
        );
        assert!(take_cookie(&mut request).is_none());
        assert!(!request.headers().contains_key(COOKIE));
        assert!(
            browser
                .check(ip, &request, Some(&pass), now + Duration::from_secs(601))
                .is_some()
        );
    }
}

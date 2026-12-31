//! Cookies that are Trine's own. An app gets none of them and can't set any.
use crate::Body;
use hyper::{
    Response,
    header::{COOKIE, HeaderMap, HeaderValue, SET_COOKIE},
};

/// What a browser keeps to the one name that set it, and only over HTTPS.
pub(crate) const HOST: &str = "__Host-";
/// A browser passed the check for one.
pub(crate) const VISIT: &str = "trine-visit";
/// Someone signed in.
pub(crate) const INSIDE: &str = "trine-inside";
/// Someone is about to.
pub(crate) const ENTRY: &str = "trine-entry";

/// Wherever the name turns up, because a server may split a line in ways of its own.
fn names(line: &HeaderValue, cookie: &str) -> bool {
    let there = |line: &str| {
        let mut parts = line.as_bytes().windows(cookie.len());
        parts.any(|part| part.eq_ignore_ascii_case(cookie.as_bytes()))
    };
    line.to_str().map_or(true, there)
}
/// Takes out every cookie with this name, and gives the value of the one that is exactly
/// `prefix` and the name. Two of those mean that someone is trying something.
pub(crate) fn take(headers: &mut HeaderMap, prefix: &str, name: &str) -> Option<String> {
    let lines: Vec<_> = headers.get_all(COOKIE).iter().cloned().collect();
    if !lines.iter().any(|line| names(line, name)) {
        return None;
    }
    headers.remove(COOKIE);
    let mut found = vec![];
    for line in lines.iter().filter_map(|line| line.to_str().ok()) {
        let mut kept = vec![];
        for pair in line.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let value = pair.split_once('=');
            if !HeaderValue::from_str(pair).is_ok_and(|pair| names(&pair, name)) {
                kept.push(pair);
            } else if let Some((given, value)) = value
                && given.strip_prefix(prefix) == Some(name)
            {
                found.push(value.to_owned());
            }
        }
        if !kept.is_empty()
            && let Ok(line) = HeaderValue::from_str(&kept.join("; "))
        {
            headers.append(COOKIE, line);
        }
    }
    found.pop().filter(|_| found.is_empty())
}
/// Lets through what the app sets, but nothing that looks like ours.
pub(crate) fn keep_ours(response: &mut Response<Body>) {
    let headers = response.headers_mut();
    let ours = |line: &&HeaderValue| [VISIT, INSIDE, ENTRY].iter().any(|name| names(line, name));
    if !headers.get_all(SET_COOKIE).iter().any(|line| ours(&line)) {
        return;
    }
    let lines: Vec<_> = headers.get_all(SET_COOKIE).iter().cloned().collect();
    headers.remove(SET_COOKIE);
    for line in lines.into_iter().filter(|line| !ours(&line)) {
        headers.append(SET_COOKIE, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_app_gets_its_own_cookies_and_none_of_trines() {
        let sent = |lines: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for line in lines {
                headers.append(COOKIE, HeaderValue::from_static(line));
            }
            headers
        };
        let left = |headers: &HeaderMap| {
            let lines = headers.get_all(COOKIE).iter();
            lines
                .map(|l| l.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let mut headers = sent(&["a=1; __Host-trine-inside=x; b=2", "c=3"]);
        assert_eq!(take(&mut headers, HOST, INSIDE).as_deref(), Some("x"));
        assert_eq!(left(&headers), ["a=1; b=2", "c=3"]);
        // One of the two was planted, and nobody can tell which.
        let mut headers = sent(&["__Host-trine-inside=x; __Host-trine-inside=y"]);
        assert_eq!(take(&mut headers, HOST, INSIDE), None);
        assert!(left(&headers).is_empty());
        // Another name below the same one could set this. A browser marks what it couldn't.
        let mut headers = sent(&["trine-inside=x; a=1", "__HOST-Trine-Inside=x"]);
        assert_eq!(take(&mut headers, HOST, INSIDE), None);
        assert_eq!(left(&headers), ["a=1"]);
    }
    #[test]
    fn an_app_cant_set_trines_cookies() {
        let mut response = Response::new(crate::full(""));
        for line in [
            "theme=light; Path=/",
            "trine-inside=x",
            "__Host-trine-visit=x; Secure",
        ] {
            let line = HeaderValue::from_static(line);
            response.headers_mut().append(SET_COOKIE, line);
        }
        keep_ours(&mut response);
        let left: Vec<_> = response.headers().get_all(SET_COOKIE).iter().collect();
        assert_eq!(left, ["theme=light; Path=/"]);
    }
}

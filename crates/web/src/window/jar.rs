//! The cookies of one app on one phone, which a browser would keep for it.
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime},
};

/// No app needs more. A page can set them as it likes.
const MOST: usize = 100;
const LONGEST: usize = 4096;

#[derive(Default)]
pub(super) struct Jar(BTreeMap<Name, Cookie>);
/// A cookie for one path doesn't replace one for another.
type Name = (String, String);
struct Cookie {
    value: String,
    /// The page can't read it.
    hidden: bool,
    until: Option<SystemTime>,
}
impl Cookie {
    fn holds(&self) -> bool {
        self.until.is_none_or(|until| until > SystemTime::now())
    }
}
impl Jar {
    pub fn is_empty(&self) -> bool {
        !self.0.values().any(Cookie::holds)
    }
    /// Takes one `Set-Cookie`, or what a page's script sets, which can't touch a hidden one.
    pub fn keep(&mut self, line: &str, by_script: bool) {
        let mut parts = line.split(';').map(str::trim);
        let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
            return;
        };
        let (name, value) = (name.trim(), value.trim());
        let (mut path, mut hidden, mut until, mut age) = ("/", false, None, None);
        for part in parts {
            let (what, value) = part.split_once('=').unwrap_or((part, ""));
            match what.trim().to_ascii_lowercase().as_str() {
                "path" if value.starts_with('/') => path = value,
                "httponly" => hidden = true,
                "expires" => until = httpdate::parse_http_date(value).ok(),
                "max-age" => age = value.parse::<i64>().ok(),
                _ => {}
            }
        }
        if let Some(seconds) = age {
            let left = Duration::from_secs(seconds.clamp(0, 400 * 86400) as u64);
            until = Some(SystemTime::now() + left);
        }
        let plain = |text: &str| !text.bytes().any(|b| b.is_ascii_control());
        let key = (name.to_owned(), path.to_owned());
        let had = self.0.get(&key);
        if name.is_empty()
            || line.len() > LONGEST
            || !plain(line)
            || by_script && (hidden || had.is_some_and(|had| had.hidden))
        {
            return;
        }
        let cookie = Cookie {
            value: value.into(),
            hidden,
            until,
        };
        self.0.retain(|_, cookie| cookie.holds());
        if !cookie.holds() {
            self.0.remove(&key);
        } else if self.0.len() < MOST || self.0.contains_key(&key) {
            self.0.insert(key, cookie);
        }
    }
    /// What goes along with a request, as one line.
    pub fn sent(&self, to: &str) -> String {
        let to = to.split('?').next().unwrap_or_default();
        let mine = |path: &str| {
            to.strip_prefix(path)
                .is_some_and(|rest| path.ends_with('/') || rest.is_empty() || rest.starts_with('/'))
        };
        let cookies = self.0.iter();
        let sent = cookies.filter(|((_, path), cookie)| mine(path) && cookie.holds());
        sent.map(|((name, _), cookie)| format!("{name}={}", cookie.value))
            .collect::<Vec<_>>()
            .join("; ")
    }
    /// What the page can read.
    pub fn shown(&self) -> BTreeMap<&str, &str> {
        let cookies = self.0.iter();
        let shown = cookies.filter(|(_, cookie)| !cookie.hidden && cookie.holds());
        shown
            .map(|((name, _), cookie)| (name.as_str(), cookie.value.as_str()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cookie_is_kept_the_way_a_browser_keeps_it() {
        let mut jar = Jar::default();
        jar.keep("id=1; Path=/; HttpOnly", false);
        jar.keep("theme=dark; Max-Age=60; SameSite=Lax", false);
        jar.keep("token=2; Path=/api/auth; HttpOnly", false);
        assert_eq!(jar.sent("/"), "id=1; theme=dark");
        assert_eq!(jar.sent("/api/auth?x"), "id=1; theme=dark; token=2");
        assert_eq!(jar.sent("/api/author"), "id=1; theme=dark");
        assert_eq!(jar.shown(), [("theme", "dark")].into());
        jar.keep("theme=; Expires=Thu, 01 Jan 1970 00:00:00 GMT", false);
        jar.keep("id=1; Max-Age=0", false);
        assert_eq!(jar.sent("/"), "");
    }
    #[test]
    fn a_page_cant_touch_a_cookie_that_is_hidden_from_it() {
        let mut jar = Jar::default();
        jar.keep("id=1; HttpOnly", false);
        jar.keep("id=2", true);
        jar.keep("other=3; HttpOnly", true);
        jar.keep("id=; Max-Age=0", true);
        jar.keep("a=b\r\nHost: x", true);
        assert_eq!(jar.sent("/"), "id=1");
        assert!(jar.shown().is_empty());
    }
}

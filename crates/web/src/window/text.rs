//! What goes between an app and the window, where Trine has to read it.
use crate::Body;
use flate2::{Compression, write::GzEncoder};
use futures_util::{StreamExt, stream};
use http_body_util::{BodyExt, BodyStream, StreamBody};
use hyper::{
    body::{Bytes, Frame},
    header::{CONTENT_TYPE, HeaderMap},
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use std::io::Write;

/// What is longer goes by as it is. Some apps have a script of more than 4 MB.
pub(super) const MOST: usize = 16 * 1024 * 1024;

pub(super) fn kind(headers: &HeaderMap) -> &str {
    let kind = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let kind = kind.and_then(|kind| kind.split(';').next());
    kind.unwrap_or_default().trim()
}
/// Where an app writes its own address down.
pub(super) fn has_addresses(kind: &str) -> bool {
    matches!(kind, "text/html" | "application/json")
}
/// Gets much shorter when it is squeezed.
pub(super) fn is_loose(kind: &str) -> bool {
    matches!(
        kind,
        "text/css"
            | "text/javascript"
            | "application/javascript"
            | "application/wasm"
            | "image/svg+xml"
            | "font/ttf"
            | "font/otf"
    )
}

/// Words, and what stands for each on the other side.
pub(super) struct Words(Vec<(String, String)>);
impl Words {
    /// Of addresses, in the ways that pages, JSON and other addresses write one.
    pub fn new(addresses: &[(&str, &str)]) -> Self {
        // As `encodeURIComponent` does it.
        const PART: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'_')
            .remove(b'.')
            .remove(b'~');
        let encoded = |text: &str| utf8_percent_encode(text, PART).to_string();
        let ways = addresses.iter().flat_map(|(from, to)| {
            [
                ((*from).into(), (*to).into()),
                (from.replace('/', "\\/"), to.replace('/', "\\/")),
                (encoded(from), encoded(to)),
            ]
        });
        Self(ways.collect())
    }
    pub fn swap(&self, text: &str) -> String {
        let swapped = |text: String, (from, to): &(String, String)| text.replace(from, to);
        self.0.iter().fold(text.into(), swapped)
    }
    pub fn swap_all(&self, bytes: Vec<u8>) -> Vec<u8> {
        match String::from_utf8(bytes) {
            Ok(text) => self.swap(&text).into(),
            Err(e) => e.into_bytes(),
        }
    }
}

/// What came after as much as was read.
pub(super) struct Rest(Option<Result<Frame<Bytes>, hyper::Error>>, Body);
impl Rest {
    /// The whole again.
    pub fn after(self, read: Vec<u8>) -> Body {
        let read = stream::iter([Ok(Frame::data(read.into()))]);
        let all = read
            .chain(stream::iter(self.0))
            .chain(BodyStream::new(self.1));
        BodyExt::boxed(StreamBody::new(all))
    }
}
/// Reads until the end, or until there are more than `most` bytes, or until it breaks off.
pub(super) async fn read(mut body: Body, most: usize) -> (Vec<u8>, Option<Rest>) {
    let mut bytes = vec![];
    while bytes.len() <= most {
        match body.frame().await {
            None => return (bytes, None),
            Some(Ok(frame)) => match frame.into_data() {
                Ok(data) => bytes.extend_from_slice(&data),
                Err(trailers) => return (bytes, Some(Rest(Some(Ok(trailers)), body))),
            },
            Some(broken) => return (bytes, Some(Rest(Some(broken), body))),
        }
    }
    (bytes, Some(Rest(None, body)))
}

/// Puts the script before all others of the page.
pub(super) fn with_script(page: Vec<u8>, script: &str) -> Vec<u8> {
    let low = page.to_ascii_lowercase();
    // The end of the first tag called so.
    let after = |tag: &str| {
        let begins = low.windows(tag.len()).enumerate();
        let begins = begins.filter(|(_, word)| *word == tag.as_bytes());
        let is_whole = |at: &usize| matches!(low.get(at + tag.len()), Some(b'>' | b' ' | b'\n'));
        let at = begins.map(|(at, _)| at).find(is_whole)?;
        Some(at + low[at..].iter().position(|b| *b == b'>')? + 1)
    };
    let at = after("<head").or_else(|| after("<html"));
    let at = at.or_else(|| after("<!doctype")).unwrap_or(0);
    [&page[..at], script.as_bytes(), &page[at..]].concat()
}
/// `None` when it isn't worth it.
pub(super) fn squeeze(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = GzEncoder::new(vec![], Compression::new(6));
    (bytes.len() > 1000).then(|| out.write_all(bytes).ok())??;
    out.finish().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_address_is_translated_however_it_is_written() {
        let words = Words::new(&[("http://git.localhost:7474", "https://window.example")]);
        for (said, meant) in [
            (
                "<a href=\"http://git.localhost:7474/a\">",
                "<a href=\"https://window.example/a\">",
            ),
            (
                r#"{"url":"http:\/\/git.localhost:7474\/a"}"#,
                r#"{"url":"https:\/\/window.example\/a"}"#,
            ),
            (
                "/authorize?redirect_uri=http%3A%2F%2Fgit.localhost%3A7474%2Fback",
                "/authorize?redirect_uri=https%3A%2F%2Fwindow.example%2Fback",
            ),
            (
                "http://mygit.localhost:7474/",
                "http://mygit.localhost:7474/",
            ),
        ] {
            assert_eq!(words.swap(said), meant);
        }
        assert_eq!(words.swap_all(vec![0xff, b'a']), [0xff, b'a']);
    }
    #[test]
    fn the_windows_script_comes_first_and_leaves_the_page_as_it_is() {
        for (page, with) in [
            (
                "<!DOCTYPE html><html><HEAD lang=en><script>",
                "<!DOCTYPE html><html><HEAD lang=en>+<script>",
            ),
            (
                "<!doctype html>\n<html lang=\"en\">\n<title>",
                "<!doctype html>\n<html lang=\"en\">+\n<title>",
            ),
            ("<!doctype html><header>", "<!doctype html>+<header>"),
            ("<p>", "+<p>"),
        ] {
            assert_eq!(with_script(page.into(), "+"), with.as_bytes());
        }
    }
}

//! Buffer only the small bodies selected by the owner's policy. Forward the
//! original bytes after validation, irrespective of the declared frame length.
use super::deny;
use crate::{Body, full};
use http_body_util::BodyExt;
use hyper::{
    Method, Request, StatusCode,
    body::Body as _,
    header::{
        CONNECTION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, TRAILER, TRANSFER_ENCODING,
        UPGRADE,
    },
};
use percent_encoding::percent_decode_str;
use serde::de::{self, Deserialize, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{borrow::Cow, fmt, time::Duration};
use tokio::sync::Semaphore;
use trine_core::filter::{Api, MAX_BYTES};

pub(super) fn path(raw: &str) -> Option<Cow<'_, str>> {
    // Reject ambiguous path separators, dot segments and second-stage escapes
    // instead of guessing how the target's router will interpret them.
    let path = percent_decode_str(raw).decode_utf8().ok()?;
    if !path.starts_with('/')
        || path.contains("//")
        || path.chars().any(|c| c.is_control() || "\\;?#%".contains(c))
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || path.as_bytes().iter().filter(|&&b| b == b'/').count()
            != raw.as_bytes().iter().filter(|&&b| b == b'/').count()
    {
        return None;
    }
    Some(path)
}

fn suspicious(s: &str) -> bool {
    let text = percent_decode_str(s)
        .decode_utf8_lossy()
        .to_ascii_lowercase();
    let words = text
        .split(|c: char| c == '+' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    [
        "\0",
        "<script",
        "javascript:",
        "onerror=",
        "onload=",
        "../",
        "..\\",
        "file://",
        "<?php",
        "<!entity",
        "${jndi:",
        "information_schema.",
    ]
    .iter()
    .any(|p| text.contains(p))
        || words
            .clone()
            .zip(words.skip(1))
            .any(|pair| matches!(pair, ("union", "select") | ("drop", "table")))
}

fn overrides(request: &Request<Body>) -> bool {
    [
        "x-http-method-override",
        "x-method-override",
        "x-http-method",
        "x-original-url",
        "x-rewrite-url",
    ]
    .iter()
    .any(|key| request.headers().contains_key(*key))
}

pub(super) fn waf(request: &Request<Body>) -> bool {
    if matches!(*request.method(), Method::CONNECT | Method::TRACE) {
        return true;
    }
    let uri = request.uri();
    let path = percent_decode_str(uri.path())
        .decode_utf8_lossy()
        .to_ascii_lowercase();
    path.split('/')
        .any(|p| matches!(p, ".git" | ".env" | ".svn" | ".htpasswd" | ".ssh"))
        || suspicious(uri.path_and_query().map_or("", |p| p.as_str()))
        || overrides(request)
        || ["user-agent", "referer"].iter().any(|name| {
            request
                .headers()
                .get_all(*name)
                .iter()
                .any(|value| value.to_str().is_ok_and(suspicious))
        })
}

type Refusal = (StatusCode, &'static str);

fn api_headers(request: &Request<Body>, api: &Api) -> Result<(), Refusal> {
    if !api.methods.iter().any(|m| m == request.method().as_str()) {
        return Err((
            StatusCode::METHOD_NOT_ALLOWED,
            "This API path does not accept that method.",
        ));
    }
    let headers = request.headers();
    if overrides(request)
        || headers.contains_key(UPGRADE)
        || headers.contains_key(TRAILER)
        || headers.get_all(CONNECTION).iter().any(|h| {
            !h.to_str().is_ok_and(|line| {
                line.split(',').all(|v| {
                    let name = v.trim();
                    name.eq_ignore_ascii_case("close") || name.eq_ignore_ascii_case("keep-alive")
                })
            })
        })
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "This API cannot change protocol, method or destination.",
        ));
    }
    Ok(())
}

fn is_json(media: &str) -> bool {
    media == "application/json"
        || media
            .strip_prefix("application/")
            .and_then(|s| s.strip_suffix("+json"))
            .is_some_and(|subtype| {
                !subtype.is_empty()
                    && subtype
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
            })
}

pub(super) async fn inspect(
    request: &mut Request<Body>,
    api: Option<&Api>,
    waf: bool,
) -> Result<(), Refusal> {
    if let Some(api) = api {
        api_headers(request, api)?;
    }
    let headers = request.headers();
    let mime = headers
        .get(CONTENT_TYPE)
        .map(|v| v.to_str().map(str::to_ascii_lowercase))
        .transpose()
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid Content-Type."))?
        .unwrap_or_default();
    let mut parameters = mime.split(';').map(str::trim);
    let media = parameters.next().unwrap_or("");
    if headers.get_all(CONTENT_TYPE).iter().count() > 1 {
        return Err((StatusCode::BAD_REQUEST, "Send a single Content-Type."));
    }
    let json = is_json(media);
    if api.is_none()
        && !(media.is_empty()
            || media.starts_with("text/")
            || json
            || media == "application/x-www-form-urlencoded"
            || media == "application/xml"
            || media.ends_with("+xml"))
    {
        // Preserve streaming binary, multipart and other opaque uploads.
        return Ok(());
    }
    let read_only = matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    let schema = api.and_then(|a| a.schema.as_ref()).filter(|_| !read_only);
    if request.body().is_end_stream() && schema.is_none() {
        return Ok(());
    }
    if headers.contains_key(CONTENT_ENCODING) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send an uncompressed body.",
        ));
    }
    let limit = match api {
        Some(_) if read_only => 0,
        Some(api) => api.max_bytes,
        None => MAX_BYTES,
    };
    let too_large = (
        StatusCode::PAYLOAD_TOO_LARGE,
        "Request exceeds this path's body limit.",
    );
    if headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > limit as u64)
    {
        return Err(too_large);
    }
    static BUFFERS: Semaphore = Semaphore::const_new(24);
    let _permit = BUFFERS.try_acquire().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Request inspection is busy. Try again later.",
        )
    })?;
    let read = async {
        let mut data = Vec::new();
        while let Some(frame) = request.body_mut().frame().await {
            let frame = frame.ok().and_then(|f| f.into_data().ok()).ok_or((
                StatusCode::BAD_REQUEST,
                "Send a complete body without trailers.",
            ))?;
            if frame.len() > limit - data.len() {
                return Err(too_large);
            }
            data.extend_from_slice(&frame);
        }
        Ok(data)
    };
    let bytes = tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .map_err(|_| {
            (
                StatusCode::REQUEST_TIMEOUT,
                "The request body took too long.",
            )
        })??;
    if !bytes.is_empty() {
        if api.is_some()
            && (!json
                || !matches!(
                    parameters.next(),
                    None | Some("charset=utf-8" | "charset=\"utf-8\"")
                )
                || parameters.next().is_some())
        {
            return Err((
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Send application/json in UTF-8.",
            ));
        }
        if waf && suspicious(&String::from_utf8_lossy(&bytes)) {
            return Err(deny());
        }
        if json {
            let data = serde_json::from_slice::<Unique>(&bytes)
                .map_err(|_| {
                    (
                        StatusCode::BAD_REQUEST,
                        "Send valid JSON with distinct field names.",
                    )
                })?
                .0;
            if schema.is_some_and(|s| !s.accepts(&data)) {
                return Err((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "The body does not match this API's JSON schema.",
                ));
            }
            // Also inspect JSON string escapes after parsing.
            if waf && suspicious(&data.to_string()) {
                return Err(deny());
            }
        }
    } else if schema.is_some() {
        return Err((StatusCode::BAD_REQUEST, "This API requires a JSON body."));
    }
    let headers = request.headers_mut();
    headers.remove(TRANSFER_ENCODING);
    headers.remove(TRAILER);
    headers.insert(CONTENT_LENGTH, bytes.len().into());
    *request.body_mut() = full(bytes);
    Ok(())
}

// serde_json::Value normally keeps the last duplicate key. Other servers
// could interpret the exact same bytes differently.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON with unique keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Unique, A::Error> {
                let mut map = serde_json::Map::new();
                while let Some((name, Unique(value))) = input.next_entry::<String, Unique>()? {
                    if map.insert(name, value).is_some() {
                        return Err(de::Error::custom("duplicate field"));
                    }
                }
                Ok(Unique(Value::Object(map)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut input: A) -> Result<Unique, A::Error> {
                let mut list = Vec::new();
                while let Some(Unique(value)) = input.next_element::<Unique>()? {
                    list.push(value);
                }
                Ok(Unique(Value::Array(list)))
            }
            fn visit_unit<E>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
        }
        d.deserialize_any(Read)
    }
}

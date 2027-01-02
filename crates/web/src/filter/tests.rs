use super::*;
use crate::full;
use http_body_util::BodyExt;
use hyper::header::{CONTENT_TYPE, USER_AGENT};
use serde_json::json;
const ONE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));
const TWO: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 2));
fn policy(spec: Value) -> FilterPolicy {
    let p: FilterPolicy = serde_json::from_value(spec).unwrap();
    p.validate().unwrap();
    p
}
fn request(path: &str) -> Request<Body> {
    Request::builder()
        .uri(path)
        .header(USER_AGENT, "Browser")
        .body(full(""))
        .unwrap()
}
async fn check(
    filter: &Filter,
    p: &FilterPolicy,
    client: IpAddr,
    path: &str,
) -> Option<StatusCode> {
    filter
        .check("notes", client, p, &mut request(path))
        .await
        .map(|r| r.status())
}

#[tokio::test]
async fn path_limits_are_distinct_from_per_client_limits() {
    let p = policy(json!({"per_ip":3,"endpoints":[
        {"path":"/api","per_second":3,"per_ip":1},
        {"path":"/api/read","per_second":1}
    ]}));
    let f = Filter::default();
    assert_eq!(check(&f, &p, ONE, "/api/?offset=2").await, None);
    assert_eq!(
        check(&f, &p, ONE, "/%61pi").await,
        Some(StatusCode::TOO_MANY_REQUESTS)
    );
    assert_eq!(check(&f, &p, ONE, "/api/read/a").await, None);
    assert_eq!(
        check(&f, &p, ONE, "/").await,
        Some(StatusCode::TOO_MANY_REQUESTS)
    );
    assert_eq!(
        check(&f, &p, TWO, "/api/read/b").await,
        Some(StatusCode::TOO_MANY_REQUESTS)
    );
    assert_eq!(check(&f, &p, TWO, "/api").await, None);
    assert_eq!(check(&f, &p, TWO, "/apiculture").await, None);
    assert_eq!(
        check(&f, &p, TWO, "/api//read").await,
        Some(StatusCode::BAD_REQUEST)
    );
    assert_eq!(f.counts("notes")["rate_limited"], 3);
    assert_eq!(check(&f, &FilterPolicy::default(), ONE, "/api").await, None);
    assert_eq!(f.counts("notes"), json!({}));
}

#[tokio::test]
async fn failed_logins_lock_one_client_and_only_on_the_login_path() {
    let p = policy(
        json!({"login":{"path":"/account/login","failures":2,"window_seconds":60,"ban_seconds":300}}),
    );
    let f = Filter::default();
    let login = "/account/login";
    assert_eq!(check(&f, &p, ONE, login).await, None);
    f.observe(
        "notes",
        ONE,
        &p,
        "/account/loginx",
        StatusCode::UNAUTHORIZED,
    );
    f.observe("notes", ONE, &p, login, StatusCode::INTERNAL_SERVER_ERROR);
    f.observe("notes", ONE, &p, login, StatusCode::UNAUTHORIZED);
    assert_eq!(check(&f, &p, ONE, login).await, None);
    f.observe("notes", ONE, &p, login, StatusCode::FORBIDDEN);
    assert_eq!(
        check(&f, &p, ONE, "/account/log%69n").await,
        Some(StatusCode::TOO_MANY_REQUESTS)
    );
    assert_eq!(check(&f, &p, TWO, login).await, None);
    assert_eq!(check(&f, &p, ONE, "/account").await, None);
    assert!(
        f.check("other", ONE, &p, &mut request(login))
            .await
            .is_none()
    );
    let report = f.counts("notes");
    assert_eq!(report["login_failures"], 2);
    assert_eq!(report["active_lockouts"], 1);
    assert!(!report.to_string().contains("192.0.2."));
    let now = Instant::now();
    let mut client = Client::new(now);
    let rules = p.login.as_ref().unwrap();
    assert!(!client.failed(now, rules));
    assert!(!client.failed(now + Duration::from_secs(60), rules));
    assert!(client.failed(now + Duration::from_secs(61), rules));
    assert!(client.locked(now + Duration::from_secs(361)).is_none());
}

#[tokio::test]
async fn the_firewall_and_bot_filter_refuse_suspicious_requests_before_the_app() {
    let f = Filter::default();
    let p = policy(json!({"waf":true,"bots":"block"}));
    assert_eq!(check(&f, &p, ONE, "/notes").await, None);
    assert_eq!(
        check(&f, &p, ONE, "/.env").await,
        Some(StatusCode::FORBIDDEN)
    );
    assert_eq!(
        check(&f, &p, ONE, "/notes?q=%3Cscript%3E").await,
        Some(StatusCode::FORBIDDEN)
    );
    let mut bot = Request::builder()
        .header(USER_AGENT, "ExampleBot/1.0")
        .body(full(""))
        .unwrap();
    assert_eq!(
        f.check("notes", ONE, &p, &mut bot).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let mut form = Request::builder()
        .method("POST")
        .header(USER_AGENT, "Browser")
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(full("note=%3Cscript%3E"))
        .unwrap();
    assert_eq!(
        f.check("notes", ONE, &p, &mut form).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.counts("notes")["bot_matches"], 1);
    assert_eq!(f.counts("notes")["waf_denied"], 3);
}

#[tokio::test]
async fn api_restrictions_validate_the_actual_bytes_and_preserve_a_valid_body() {
    let f = Filter::default();
    let p = policy(json!({"api":[{
        "path":"/api","methods":["POST"],"max_bytes":64,
        "schema":{"type":"object","properties":{"title":{"type":"string","maxLength":5}},
            "required":["title"],"additionalProperties":false}
    }]}));
    const MIME: &str = "application/json";
    for (method, mime, body, status) in [
        ("GET", MIME, "", StatusCode::METHOD_NOT_ALLOWED),
        (
            "POST",
            "text/plain",
            "{}",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        ("POST", MIME, "", StatusCode::BAD_REQUEST),
        ("POST", MIME, "{}", StatusCode::UNPROCESSABLE_ENTITY),
        (
            "POST",
            MIME,
            r#"{"title":"ok","title":42}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            "POST",
            MIME,
            r#"{"title":"too long"}"#,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "POST",
            MIME,
            r#"{"title":"very long input that is larger than this route permits for a request"}"#,
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let mut r = Request::builder()
            .uri("/api")
            .method(method)
            .header(CONTENT_TYPE, mime)
            .body(full(body))
            .unwrap();
        assert_eq!(
            f.check("notes", ONE, &p, &mut r).await.unwrap().status(),
            status
        );
    }
    let body = r#"{ "title": "ok" }"#;
    let mut r = Request::builder()
        .uri("/api")
        .method("POST")
        .header(CONTENT_TYPE, "application/json; charset=utf-8")
        .body(full(body))
        .unwrap();
    assert!(f.check("notes", ONE, &p, &mut r).await.is_none());
    assert_eq!(
        r.into_body().collect().await.unwrap().to_bytes().as_ref(),
        body.as_bytes()
    );
    assert_eq!(f.counts("notes")["api_denied"], 7);
}

#[test]
fn rate_budgets_expire_and_a_new_client_cannot_evict_a_ban() {
    let p = policy(json!({"per_ip":1}));
    let now = Instant::now();
    let mut state = State::new(&p, now);
    assert!(state.reserve(ONE, "/", now).is_none());
    assert!(state.reserve(ONE, "/", now).is_some());
    assert!(state.reserve(ONE, "/", now + SECOND).is_none());
    for suffix in 0..MAX_CLIENTS {
        state.clients.insert(
            IpAddr::V6((suffix as u128).into()),
            Client::new(now + SECOND),
        );
    }
    assert_eq!(
        state.reserve(TWO, "/", now + SECOND).unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(state.reserve(TWO, "/", now + 2 * SECOND).is_none());
}

#[tokio::test]
async fn api_checks_chunked_bodies_even_without_a_content_length() {
    use futures_util::stream;
    use http_body_util::StreamBody;
    use hyper::body::{Bytes, Frame};
    use hyper::header::{CONTENT_LENGTH, TRANSFER_ENCODING};
    let f = Filter::default();
    let p = policy(json!({"api":[{"path":"/api","methods":["POST"],"max_bytes":7}]}));
    let chunked = |media: &'static str, second: &'static str| {
        let frames = [r#"{"x":"#, second]
            .map(|s| Ok::<_, hyper::Error>(Frame::data(Bytes::from_static(s.as_bytes()))));
        Request::builder()
            .uri("/api")
            .method("POST")
            .header(CONTENT_TYPE, media)
            .header(TRANSFER_ENCODING, "chunked")
            .body(StreamBody::new(stream::iter(frames)).boxed())
            .unwrap()
    };
    let mut good = chunked("application/vnd.notes+json", "1}");
    assert!(f.check("notes", ONE, &p, &mut good).await.is_none());
    assert!(!good.headers().contains_key(TRANSFER_ENCODING));
    assert_eq!(good.headers()[CONTENT_LENGTH], "7");
    assert_eq!(
        good.into_body().collect().await.unwrap().to_bytes(),
        r#"{"x":1}"#
    );
    let mut long = chunked("application/json", "12}");
    assert_eq!(
        f.check("notes", ONE, &p, &mut long).await.unwrap().status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let mut malformed = chunked("application/json, application/vnd.notes+json", "1}");
    assert_eq!(
        f.check("notes", ONE, &p, &mut malformed)
            .await
            .unwrap()
            .status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
}

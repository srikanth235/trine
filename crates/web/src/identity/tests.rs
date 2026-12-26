mod browser;

use super::*;
use crate::full;
use std::os::unix::fs::{PermissionsExt, symlink};
use totp_rs::{Algorithm, TOTP};

const DASHBOARD: &str = "https://home.example";
const PASS: &str = "sample-only-password";
const USER: &str = "alex";
const SEED: [u8; 20] = [19; 20];
const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

fn policy() -> IdentityPolicy {
    IdentityPolicy {
        users: vec![USER.to_string()],
        session_minutes: 1,
        revision: 7,
    }
}
fn get(path: &str, cookie: &str) -> Request<Body> {
    Request::get(path)
        .header(COOKIE, cookie)
        .body(full(""))
        .unwrap()
}
fn post(path: &str, cookie: &str, origin: &str, code: &str) -> Request<Body> {
    Request::post(path)
        .header(COOKIE, cookie)
        .header(ORIGIN, origin)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(full(format!("user={USER}&password={PASS}&code={code}")))
        .unwrap()
}
fn header_cookie(reply: &Response<Body>, name: &str) -> String {
    let header = reply
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .find(|h| h.starts_with(name))
        .unwrap();
    assert!(header.contains("; Path=/; Secure; HttpOnly; SameSite=Lax;"));
    header.split(';').next().unwrap().into()
}
fn code(when: u64) -> String {
    TOTP::new(Algorithm::SHA1, 6, 0, 30, SEED.to_vec())
        .unwrap()
        .generate(when)
}

#[tokio::test]
async fn status_only_counts_unavailable_enrollments_in_this_policy() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::inside(dir.path());
    let gateway = Identity::new(&paths);
    let mut selected = policy();
    selected.users.push("sam".into());
    let expected = |missing: usize| {
        serde_json::json!({
            "unexpired_sessions": 0,
            "missing_enrollments": missing,
            "method": "password + authenticator code on HTTPS",
            "sign_in_window_seconds": LOGIN_SECONDS
        })
    };
    assert_eq!(
        gateway.status("news", &IdentityPolicy::default()).await,
        expected(0)
    );
    assert_eq!(gateway.status("news", &selected).await, expected(2));
    credentials::fixture(&paths, USER, PASS, SEED);
    credentials::fixture(&paths, "unrelated", PASS, [20; 20]);
    assert_eq!(gateway.status("news", &selected).await, expected(1));
    credentials::fixture(&paths, "sam", PASS, [21; 20]);
    assert_eq!(gateway.status("news", &selected).await, expected(0));
    let folder = &gateway.credentials.folder;
    std::fs::write(folder.join(USER), b"invalid").unwrap();
    std::fs::set_permissions(folder.join("sam"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(gateway.status("news", &selected).await, expected(2));
    assert_eq!(
        gateway.status("news", &IdentityPolicy::default()).await,
        expected(0)
    );
}

#[test]
fn both_factors_and_a_private_record_are_required_and_the_code_survives_no_replay() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::inside(dir.path());
    credentials::fixture(&paths, USER, PASS, SEED);
    let store = Credentials::new(&paths);
    let when = 1_000_000_000;
    let valid = code(when);
    let test =
        |secret: &str, otp: &str, allowed: bool| store.verify(USER, allowed, secret, otp, when);
    assert!(test(PASS, &valid, false).is_none());
    assert!(test("wrong", &valid, true).is_none());
    assert!(test(PASS, "invalid", true).is_none());
    assert!(test(PASS, &valid, true).is_some());
    assert!(
        Credentials::new(&paths)
            .verify(USER, true, PASS, &valid, when)
            .is_none()
    );
    let next = when + 30;
    let later = code(next);
    let file = store.folder.join(USER);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(store.verify(USER, true, PASS, &later, next).is_none());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut wrong = store.clone();
    wrong.owner = wrong.owner.wrapping_add(1);
    assert!(wrong.verify(USER, true, PASS, &later, next).is_none());
    std::fs::set_permissions(&store.ledger, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(store.verify(USER, true, PASS, &later, next).is_none());
    std::fs::set_permissions(&store.ledger, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(store.verify(USER, true, PASS, &later, next).is_some());
    std::fs::rename(&file, store.folder.join("saved")).unwrap();
    symlink("saved", file).unwrap();
    assert!(
        store
            .verify(USER, true, PASS, &code(next + 30), next + 30)
            .is_none()
    );
    assert!(enroll(&paths, USER, "short").is_err());
    assert!(enroll(&paths, "../bad", PASS).is_err());
}

#[tokio::test]
async fn replacing_credentials_revokes_sessions_even_with_the_same_password() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::inside(dir.path());
    credentials::fixture(&paths, USER, PASS, SEED);
    let gateway = Identity::new(&paths);
    let when = 1_000_000_000;
    let generation = gateway
        .credentials
        .verify(USER, true, PASS, &code(when), when)
        .unwrap();
    gateway.state().sessions.insert(
        "synthetic".into(),
        Session {
            app: "news".into(),
            user: USER.into(),
            generation,
            revision: policy().revision,
            expires: Instant::now() + Duration::from_secs(60),
        },
    );
    let session = format!("{SESSION}=synthetic");
    let duplicate = format!("{session}; {session}");
    assert!(
        gateway
            .check(
                "news",
                IP,
                &policy(),
                &mut get("/", &duplicate),
                true,
                DASHBOARD
            )
            .await
            .is_some()
    );
    assert!(
        gateway
            .check(
                "news",
                IP,
                &policy(),
                &mut get("/", &session),
                true,
                DASHBOARD
            )
            .await
            .is_none()
    );
    std::fs::remove_file(gateway.credentials.folder.join(USER)).unwrap();
    credentials::fixture(&paths, USER, PASS, [44; 20]);
    let mut background = get("/", &session);
    background
        .headers_mut()
        .insert("sec-fetch-mode", HeaderValue::from_static("cors"));
    let denied = gateway
        .check("news", IP, &policy(), &mut background, true, DASHBOARD)
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    assert!(!denied.headers().contains_key(SET_COOKIE));
    assert_eq!(
        gateway.status("news", &policy()).await["unexpired_sessions"],
        0
    );
}

#[tokio::test]
async fn only_the_dashboard_collects_credentials_and_the_app_only_gets_its_own_cookies() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::inside(dir.path());
    credentials::fixture(&paths, USER, PASS, SEED);
    let gateway = Identity::new(&paths);
    let first = gateway
        .check("news", IP, &policy(), &mut get("/", ""), true, DASHBOARD)
        .await
        .unwrap();
    let device = header_cookie(&first, REQUEST);
    let path = first.headers()[LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix(DASHBOARD)
        .unwrap();
    assert!(path.starts_with("/_trine/auth/"));
    let page = gateway.dashboard(get(path, ""), true, IP, DASHBOARD).await;
    assert_eq!(page.status(), StatusCode::OK);
    let form = header_cookie(&page, FORM);
    for wrong in [
        post(path, "", DASHBOARD, "123456"),
        post(path, &form, "https://elsewhere.example", "123456"),
    ] {
        let reply = gateway.dashboard(wrong, true, IP, DASHBOARD).await;
        assert_eq!(reply.status(), StatusCode::FORBIDDEN);
    }
    let time = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    if time() % 30 == 29 {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let verified = gateway
        .dashboard(
            post(path, &form, DASHBOARD, &code(time())),
            true,
            IP,
            DASHBOARD,
        )
        .await;
    assert_eq!(verified.status(), StatusCode::SEE_OTHER);
    let callback = verified.headers()[LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix("https://news.home.example")
        .unwrap();
    let done = gateway
        .check(
            "news",
            IP,
            &policy(),
            &mut get(callback, &device),
            true,
            DASHBOARD,
        )
        .await
        .unwrap();
    let session = header_cookie(&done, SESSION);
    assert_eq!(done.headers()[LOCATION], "/");
    assert_eq!(
        gateway
            .check(
                "news",
                IP,
                &policy(),
                &mut get(callback, &device),
                true,
                DASHBOARD
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        gateway.status("news", &policy()).await["unexpired_sessions"],
        1
    );
    let mut request = get("/", &format!("a=1; {session}"));
    request
        .headers_mut()
        .append(COOKIE, HeaderValue::from_static("b=2"));
    assert!(
        gateway
            .check("news", IP, &policy(), &mut request, true, DASHBOARD)
            .await
            .is_none()
    );
    assert_eq!(request.headers()[COOKIE], "a=1; b=2");
    assert!(
        gateway
            .check(
                "books",
                IP,
                &policy(),
                &mut get("/", &session),
                true,
                DASHBOARD
            )
            .await
            .is_some()
    );
    std::fs::remove_file(gateway.credentials.folder.join(USER)).unwrap();
    assert!(
        gateway
            .check(
                "news",
                IP,
                &policy(),
                &mut get("/", &session),
                true,
                DASHBOARD
            )
            .await
            .is_some()
    );
    assert_eq!(
        gateway.status("news", &policy()).await["unexpired_sessions"],
        0
    );
}

#[tokio::test]
async fn disabled_rules_never_forward_private_cookies_or_reserved_login_requests() {
    let gateway = Identity::new(&Paths::default());
    let mut request = get("/", &format!("{SESSION}=x; cookie=ok; {FORM}=z"));
    let off = IdentityPolicy::default();
    assert!(
        gateway
            .check(
                "news",
                IP,
                &off,
                &mut get("/_trine/authors", ""),
                false,
                DASHBOARD
            )
            .await
            .is_none()
    );
    assert!(
        gateway
            .check("news", IP, &off, &mut request, false, DASHBOARD)
            .await
            .is_none()
    );
    assert_eq!(request.headers()[COOKIE], "cookie=ok");
    let mut reply = Response::new(full(""));
    cookie(&mut reply, SESSION, "forged", 60);
    cookie(&mut reply, "__Host-trine-visit", "forged", 60);
    reply
        .headers_mut()
        .append(SET_COOKIE, HeaderValue::from_static("mine=stay"));
    gateway.strip_response(&mut reply);
    assert_eq!(reply.headers().get_all(SET_COOKIE).iter().count(), 1);
    assert_eq!(reply.headers()[SET_COOKIE], "mine=stay");
    assert!(
        gateway
            .check(
                "news",
                IP,
                &off,
                &mut post(ROOT, "", DASHBOARD, "123456"),
                true,
                DASHBOARD
            )
            .await
            .is_some()
    );
    assert_eq!(
        gateway
            .check("news", IP, &policy(), &mut get("/", ""), false, DASHBOARD)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        gateway
            .dashboard(get(ROOT, ""), false, IP, DASHBOARD)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn expiry_revocation_and_logout_end_access() {
    let gateway = Identity::new(&Paths::default());
    let key = format!("{SESSION}=example");
    let put = |revision, expires| {
        gateway.state().sessions.insert(
            "example".into(),
            Session {
                app: "news".into(),
                user: USER.into(),
                generation: [0; 16],
                revision,
                expires,
            },
        );
    };
    for (rev, at) in [
        (7, Instant::now()),
        (6, Instant::now() + Duration::from_secs(60)),
    ] {
        put(rev, at);
        assert!(
            gateway
                .check("news", IP, &policy(), &mut get("/", &key), true, DASHBOARD)
                .await
                .is_some()
        );
        assert!(gateway.state().sessions.is_empty());
    }
    put(7, Instant::now() + Duration::from_secs(60));
    let logout = "/_trine/auth/logout";
    let mut bad = post(logout, &key, DASHBOARD, "");
    assert_eq!(
        gateway
            .check("news", IP, &policy(), &mut bad, true, DASHBOARD)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(gateway.state().sessions.len(), 1);
    let mut good = post(logout, &key, "https://news.home.example", "");
    assert_eq!(
        gateway
            .check("news", IP, &policy(), &mut good, true, DASHBOARD)
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert!(gateway.state().sessions.is_empty());
}

#[test]
fn sign_in_attempts_have_limits_and_expire() {
    let mut state = State::default();
    assert!(state.admit("user:alex".into(), 1));
    assert!(!state.admit("user:alex".into(), 1));
    assert!(state.admit("user:sam".into(), 1));
    state.attempts.get_mut("user:alex").unwrap().0 = Instant::now();
    state.prune();
    assert!(state.admit("user:alex".into(), 1));
}

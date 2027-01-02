//! One list of people for all apps, with a pretend Pocket ID that behaves like the real one.
use super::*;
use crate::people::Directory;
use trine_core::{
    api::{Person, RiskTier},
    gateway::GATE_BACK,
    manifest::{PEOPLE, Role},
};

const POCKET_ID: &str = include_str!("../../../../apps/pocket-id.toml");
/// It signs people in itself, and gives whoever comes first the most.
pub const BUDGET: &str = r#"
name = "budget"
title = "Budget"
about = "Keeps count."
memory = "256M"
disk = "1G"
[web]
port = 8080
[sign_in]
callbacks = ["/openid/callback"]
first_is_admin = true
[secrets]
sign_in = { generate = 32 }
[services.app]
image = "docker.io/example/budget:1.0"
data = ["/data"]
[services.app.env]
ISSUER = "{{sign_in.url}}"
SECRET = "{{secret.sign_in}}"
"#;

fn catalog(home: &Home) {
    let folder = &home.engine.paths.apps;
    assert!(folder.starts_with(&home.dir));
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("pocket-id.toml"), POCKET_ID).unwrap();
}
/// Installs or alters an app that people sign in to. Pocket ID comes along when it isn't there.
pub fn install(home: &Home, file: &str) -> Change {
    catalog(home);
    let done = home.owner_does(apply(file));
    assert_eq!(done.state, State::Done, "{done:#?}");
    done
}
/// Without an extra app, `notes` lets Trine ask who comes.
pub fn asking(who: &str) -> String {
    swap(
        NOTES,
        "[secrets]",
        &format!("[sign_in]\nwho = {who}\n[secrets]"),
    )
}
pub fn invite(person: &str, role: Option<Role>) -> Action {
    Action::Invite {
        person: person.into(),
        title: None,
        email: None,
        role,
    }
}
fn people(home: &Home) -> Vec<(String, Role, bool)> {
    match home.agent(Request::People) {
        Reply::People { people, .. } => {
            let short = |p: Person| (p.name, p.role, p.ready);
            people.into_iter().map(short).collect()
        }
        other => panic!("{other:?}"),
    }
}
fn directory(home: &Home) -> Directory {
    home.engine.directory().unwrap()
}
/// What a browser gets from Pocket ID, with what it has of cookies.
fn browse(home: &Home, path: &str, cookie: &str) -> String {
    ask_pocket_id(home, &format!("GET {path}"), cookie, "")
}
pub fn ask_pocket_id(home: &Home, what: &str, cookie: &str, body: &str) -> String {
    let mut stream = UnixStream::connect(directory(home).socket).unwrap();
    let ask = format!(
        "{what} HTTP/1.1\r\nHost: pocket-id\r\nCookie: {cookie}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(ask.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}
/// Opens the link that the owner was given, as the person would, and says what they hold.
fn enter(home: &Home, link: &str) -> String {
    let base = home.config.app_url(PEOPLE);
    let answer = browse(home, link.strip_prefix(&base).unwrap(), "");
    let cookie = answer.split("Set-Cookie: ").nth(1).expect(&answer);
    cookie.split(';').next().unwrap().into()
}
/// Whether Pocket ID sends them on to the app.
fn gets_into(home: &Home, app: &str, cookie: &str) -> bool {
    let client = home.engine.present(app).unwrap();
    let sign_in = client.manifest.sign_in.unwrap();
    let back = sign_in.callbacks.first().map_or(GATE_BACK, String::as_str);
    let back = home.config.app_url(app) + back;
    let path = format!(
        "/authorize?client_id={app}&redirect_uri={back}&state=12345678&code_challenge=x&code_challenge_method=S256"
    );
    browse(home, &path, cookie).contains(&format!("Location: {back}?code="))
}

#[test]
fn the_first_app_that_people_sign_in_to_brings_pocket_id_along() {
    let home = Home::new();
    catalog(&home);
    let Reply::Preview(preview) = home.agent(Request::Preview {
        action: apply(BUDGET),
    }) else {
        panic!("a preview")
    };
    let text = preview.effects.join("\n");
    assert!(
        text.contains("pocket-id") && text.contains("budget"),
        "{text}"
    );
    let done = home.owner_does(apply(BUDGET));
    assert_eq!(done.state, State::Done, "{done:#?}");
    assert_eq!(done.children.len(), 2);
    let app = home.engine.present("budget").unwrap();
    assert_eq!(app.links[PEOPLE].app, PEOPLE);
    // Trine sits where the first visitor could have made themselves the administrator.
    assert!(browse(&home, "/api/signup/setup", "").starts_with("HTTP/1.1 404"));
    assert_eq!(people(&home), []);
    // The next one finds it there.
    let next = home.owner_does(apply(&asking("[\"admin\"]")));
    assert!(next.children.is_empty(), "{next:#?}");
}
#[test]
fn two_apps_that_each_bring_pocket_id_along_can_both_be_asked_for() {
    let home = Home::new();
    catalog(&home);
    let budget = home.agent_does(apply(BUDGET));
    let notes = home.agent_does(apply(&asking("[\"admin\"]")));
    assert_eq!(home.change(budget.id).state, State::Waiting);
    // Asked again, it replaces only itself.
    let again = home.agent_does(apply(&asking("[\"admin\", \"member\"]")));
    assert_eq!(home.change(notes.id).state, State::Rejected);
    assert_eq!(home.change(budget.id).state, State::Waiting);

    let done = home.approve(budget.id, &[]);
    assert_eq!(done.state, State::Done, "{done:#?}");
    // Pocket ID is there by now, so the owner is shown what is left of the second.
    let shown = home.approve(again.id, &[]);
    assert_eq!(shown.state, State::Waiting, "{shown:#?}");
    let done = home.approve(again.id, &[]);
    assert_eq!(done.state, State::Done, "{done:#?}");
}
#[test]
fn a_catalog_app_that_people_sign_in_to_waits_for_the_owner_as_little_as_any_other() {
    let home = Home::new();
    catalog(&home);
    let hash = "a".repeat(64);
    let pinned = |file: &str| swap(file, ":1.0\"", &format!(":1.0@sha256:{hash}\""));
    let notes = pinned(&asking("[\"admin\", \"member\"]"));
    std::fs::write(home.engine.paths.apps.join("notes.toml"), &notes).unwrap();
    let action = apply(&notes);
    let Reply::Preview(preview) = home.agent(Request::Preview { action }) else {
        panic!("a preview")
    };
    assert_eq!(preview.review.unwrap().risk_tier, RiskTier::T1);
    install(&home, &notes);
    // Who can open it is for the owner.
    let wider = swap(&notes, "\"member\"", "\"member\", \"viewer\"");
    let waiting = home.agent_does(apply(&wider));
    assert_eq!(waiting.state, State::Waiting);
    assert_eq!(waiting.preview.review.unwrap().risk_tier, RiskTier::T3);
    let needs = waiting.preview.needs_approval.join("\n");
    assert!(needs.contains("viewer"), "{needs}");
}
#[test]
fn people_come_with_a_link_and_open_what_their_role_opens() {
    let home = Home::new();
    install(&home, &asking("[\"admin\", \"member\"]"));
    // The owner is the first, whatever the agent asks for.
    let member = invite("sam", Some(Role::Member));
    assert_eq!(error(home.owner(propose(member.clone()))).0, Code::Invalid);
    let waiting = home.agent_does(invite("alex", None));
    assert_eq!(waiting.state, State::Waiting);
    let shown = change(home.agent(Request::Change { id: waiting.id }));
    assert!(shown.told.is_none());
    let alex = enter(&home, &home.told(invite("alex", None)));
    assert_eq!(people(&home), [("alex".into(), Role::Admin, true)]);

    let link = home.told(member);
    assert_eq!(people(&home)[1], ("sam".into(), Role::Member, false));
    let sam = enter(&home, &link);
    let ann = enter(&home, &home.told(invite("ann", Some(Role::Viewer))));
    assert!(browse(&home, "/", &sam).contains("Hello, Sam"));
    // A link works once, and a new one is for the same person.
    let used = link.strip_prefix(&home.config.app_url(PEOPLE)).unwrap();
    assert!(!browse(&home, used, "").contains("Set-Cookie"));
    enter(&home, &home.told(invite("sam", None)));
    assert_eq!(people(&home).len(), 3);
    for (who, enters) in [(&alex, true), (&sam, true), (&ann, false)] {
        assert_eq!(gets_into(&home, "notes", who), enters);
    }

    let role = |person: &str, role| Action::SetRole {
        person: person.into(),
        role,
    };
    let remove = |person: &str| Action::RemovePerson {
        person: person.into(),
    };
    let inside = || {
        let gate = home.engine.gate(&home.engine.present("notes").unwrap());
        gate.unwrap().unwrap().people.unwrap()
    };
    let before = inside();
    assert_eq!(before.len(), 2);
    assert_eq!(
        home.agent_does(role("sam", Role::Viewer)).state,
        State::Waiting
    );
    assert_eq!(
        home.owner_does(role("sam", Role::Viewer)).state,
        State::Done
    );
    assert!(!gets_into(&home, "notes", &sam));
    // Trine puts out whoever may no longer be there, and nobody else.
    let after = inside();
    assert!(after.len() == 1 && before.contains(&after[0]));
    assert_eq!(home.owner_does(remove("sam")).state, State::Done);
    assert!(browse(&home, "/", &sam).contains("Sign in"));
    for last in [role("alex", Role::Member), remove("alex")] {
        assert_eq!(error(home.owner(propose(last))).0, Code::Invalid);
    }
    assert_eq!(error(home.owner(propose(remove("sam")))).0, Code::NotFound);
    for name in ["trine", "root", "A", "a b", "x"] {
        assert_eq!(
            error(home.owner(propose(invite(name, None)))).0,
            Code::Invalid
        );
    }
}
#[test]
fn an_app_that_makes_the_first_visitor_its_owner_waits_for_an_admin() {
    let home = Home::new();
    install(&home, BUDGET);
    let alex = enter(&home, &home.told(invite("alex", None)));
    let sam = enter(&home, &home.told(invite("sam", None)));
    assert!(!gets_into(&home, "budget", &sam));
    assert!(gets_into(&home, "budget", &alex));
    let start = Instant::now();
    while !gets_into(&home, "budget", &sam) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "sam never gets in"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // An app that takes the name later knows nobody yet.
    let remove = Action::Remove {
        app: "budget".into(),
    };
    assert_eq!(home.owner_does(remove).state, State::Done);
    let erase = Action::Erase {
        app: "budget".into(),
        backup: false,
    };
    assert_eq!(home.owner_does(erase).state, State::Done);
    install(&home, BUDGET);
    assert!(!gets_into(&home, "budget", &sam));
    assert!(gets_into(&home, "budget", &alex));
}
#[test]
fn an_app_that_signs_people_in_from_the_browser_has_no_secret() {
    let home = Home::new();
    install(&home, BUDGET);
    // What Pocket ID says to an app that shows no secret: a wrong code, or that it has to show one.
    let asks = |home: &Home| {
        let answer = ask_pocket_id(
            home,
            "POST /api/oidc/token",
            "",
            "client_id=budget&code=none",
        );
        answer.contains("secret")
    };
    assert!(asks(&home));
    let bare = swap(BUDGET, "sign_in = { generate = 32 }", "");
    install(&home, &swap(&bare, "SECRET = \"{{secret.sign_in}}\"", ""));
    assert!(!asks(&home));
    install(&home, BUDGET);
    assert!(asks(&home));
}
#[test]
fn what_someone_changes_in_pocket_id_by_hand_is_put_right() {
    let home = Home::new();
    install(&home, BUDGET);
    directory(&home).forget("budget").unwrap();
    let alex = enter(&home, &home.told(invite("alex", None)));
    let start = Instant::now();
    while !gets_into(&home, "budget", &alex) {
        assert!(start.elapsed() < Duration::from_secs(5), "it stays unknown");
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn pocket_id_stays_for_as_long_as_an_app_needs_it() {
    let home = Home::new();
    install(&home, BUDGET);
    let remove = |app: &str| Action::Remove { app: app.into() };
    let erase = |app: &str| Action::Erase {
        app: app.into(),
        backup: false,
    };
    let stop = Action::Stop { app: PEOPLE.into() };
    assert_eq!(home.owner_does(stop).state, State::Done);
    let (code, why) = error(home.owner(propose(apply(&asking("[\"admin\"]")))));
    assert_eq!(code, Code::Invalid);
    assert!(why.contains("Start `pocket-id` first"), "{why}");
    let (_, why) = error(home.owner(propose(invite("alex", None))));
    assert!(why.contains("Start it first"), "{why}");
    assert_eq!(home.owner_does(remove(PEOPLE)).state, State::Done);
    let (_, why) = error(home.owner(propose(erase(PEOPLE))));
    assert!(why.contains("`budget`"), "{why}");
}
#[test]
fn an_app_whose_registration_fails_doesnt_start() {
    let home = Home::new();
    install(&home, BUDGET);
    home.fault(PEOPLE, Fault::Unwell);
    let failed = home.owner_does(apply(&asking("[\"admin\"]")));
    assert_eq!(failed.state, State::RolledBack, "{failed:#?}");
    assert!(home.engine.present("notes").is_err());
    // What has nothing to do with signing in still works.
    let bigger = swap(BUDGET, "256M", "300M");
    let done = home.owner_does(apply(&bigger));
    assert_eq!(done.state, State::Done, "{done:#?}");
}
#[test]
fn a_link_says_where_it_opens() {
    let there = behind_a_proxy("home.example.org", None);
    for (config, here, scans) in [
        (Config::default(), "on this server", false),
        (there, "Alex's own phone", true),
    ] {
        let dir = new_dir();
        let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
        let home = Home::configured(dir, Arc::new(host), config);
        install(&home, BUDGET);
        // What someone with just a phone needs first, before anyone is asked and with the link.
        let first = "`trine address NAME.duckdns.org`";
        let waiting = change(home.agent(propose(invite("alex", None))));
        let effects = waiting.preview.effects.join(" ");
        assert_eq!(effects.contains(first), !scans, "{effects}");
        let done = home.approve(waiting.id, &[]);
        let told = done.told.expect("a link");
        assert!(told.steps[0].about.contains(here), "{told:?}");
        assert_eq!(told.steps[0].about.contains(first), !scans, "{told:?}");
        // A camera would lead a phone to an address that only the server has.
        assert_eq!(!told.qr.is_empty(), scans);
        // The agent that asked hears where it opens, and never gets the link.
        let heard = change(home.agent(Request::Change { id: waiting.id }));
        assert!(heard.told.is_none());
        let heard = serde_json::to_string(&heard).unwrap();
        assert!(!heard.contains("/lc/"), "{heard}");
    }
}

//! Approving in the app that the owner chats with their agent in.
use super::{Home, NOTES, apply, change, error, online, propose, show, swap};
use trine_core::{
    api::{Action, Change, Code, Reply, Request, State},
    config::{Approve, Config},
};

fn waiting(home: &Home, action: Action) -> Change {
    let waiting = home.agent_does(action);
    assert_eq!(waiting.state, State::Waiting);
    waiting
}
fn in_chat(home: &Home, id: u64, allows: &str) -> Reply {
    home.agent(Request::Approve {
        signed: None,
        digest: home.change(id).preview.review.map(|r| r.digest),
        confirm_text: None,
        owner_code: None,
        id,
        allows: Some(allows.into()),
        secrets: Default::default(),
    })
}
fn set_up() -> Home {
    let home = Home::new();
    home.owner_does(apply(NOTES));
    home
}

fn remove() -> Action {
    Action::Remove {
        app: "notes".into(),
    }
}

fn confirm(home: &Home, c: &Change, phrase: &str) -> Reply {
    home.agent(Request::Approve {
        signed: None,
        id: c.id,
        allows: c.allows.clone(),
        digest: c.preview.review.as_ref().map(|r| r.digest.clone()),
        confirm_text: Some(phrase.into()),
        secrets: Default::default(),
        owner_code: None,
    })
}

#[test]
fn a_destructive_change_needs_the_exact_review_and_the_phrase() {
    let home = set_up();
    let c = waiting(&home, remove());
    let words = c.allows.as_deref().unwrap();
    assert!(words.starts_with("Trine change 2:"));
    assert!(!words.contains("A test."));
    assert_eq!(error(in_chat(&home, c.id, words)).0, Code::Invalid);
    for typed in [
        "",
        "remove",
        "remove note",
        "remove notes to confirm",
        "notes",
    ] {
        let (code, said) = error(confirm(&home, &c, typed));
        assert_eq!(code, Code::Invalid, "{typed}");
        assert!(
            said.contains("\"remove notes\"") && said.contains("change 2 still waits"),
            "{said}"
        );
    }
    let mut edited = c.clone();
    edited.allows = Some("A small fix.".into());
    assert_eq!(
        error(confirm(&home, &edited, "remove notes")).0,
        Code::Invalid
    );
    edited = c.clone();
    edited.preview.review.as_mut().unwrap().digest = "stale".into();
    assert_eq!(
        error(confirm(&home, &edited, "remove notes")).0,
        Code::Conflict
    );
    assert_eq!(
        home.follow(confirm(&home, &c, "remove notes")).state,
        State::Done
    );
    assert_eq!(error(confirm(&home, &c, "remove notes")).0, Code::Invalid);
}

#[test]
fn the_phrase_counts_the_way_a_phone_types_it() {
    for typed in [
        "Remove notes ",
        "REMOVE NOTES",
        "\u{201c}remove notes\u{201d}",
    ] {
        let home = set_up();
        let c = waiting(&home, remove());
        let change = home.follow(confirm(&home, &c, typed));
        assert_eq!(change.state, State::Done, "{typed}");
    }
}

#[test]
fn changed_revision_requires_another_decision() {
    let home = set_up();
    let c = waiting(&home, remove());
    home.owner_does(apply(&swap(NOTES, ":1.0", ":2.0")));
    let still = home.follow(confirm(&home, &c, "remove notes"));
    assert_eq!(still.state, State::Waiting);
    assert_ne!(c.preview.review, still.preview.review);
    assert_eq!(
        home.follow(confirm(&home, &still, "remove notes")).state,
        State::Done
    );
}

#[test]
fn what_the_owner_types_is_never_in_the_chat() {
    let home = set_up();
    let file = swap(
        NOTES,
        "[secrets]",
        "[secrets]\nmail = { about = \"The mail password\" }",
    );
    let change = waiting(&home, apply(&file));
    assert_eq!(change.allows, None);
    let (code, said) = error(in_chat(&home, change.id, "Anything."));
    assert_eq!(code, Code::OwnerOnly);
    assert!(
        said.contains("types a secret") && said.contains(&change.link),
        "{said}"
    );
    let typed = home.approve(change.id, &[("mail", "a mail password")]);
    assert_eq!(typed.state, State::Done, "{typed:#?}");
    let (code, said) = error(home.agent(propose(show("notes", "mail"))));
    assert_eq!(code, Code::OwnerOnly);
    assert!(!said.contains("a mail password"), "{said}");
}
#[test]
fn erasing_says_that_it_is_for_good() {
    let home = set_up();
    let app = String::from("notes");
    home.owner_does(Action::Remove { app: app.clone() });
    let backup = false;
    let erase = waiting(&home, Action::Erase { app, backup });
    assert!(erase.allows.is_none());
    assert_eq!(
        error(in_chat(&home, erase.id, "erase notes")).0,
        Code::OwnerOnly
    );
    assert_eq!(home.approve(erase.id, &[]).state, State::Done);
}

#[test]
fn no_client_can_confirm_wider_network_access_or_read_credentials() {
    let home = set_up();
    for action in [online("example.com"), show("notes", "session")] {
        let c = waiting(&home, action);
        assert_eq!(c.allows, None);
        assert_eq!(error(in_chat(&home, c.id, "approve")).0, Code::OwnerOnly);
        assert_eq!(home.change(c.id).state, State::Waiting);
    }
}

#[test]
fn an_owner_in_the_dashboard_sees_what_an_agent_asked_for() {
    let home = set_up();
    let asked = waiting(&home, show("notes", "session"));
    let approved = change(home.owner(super::approve(&asked, &[])));
    assert_eq!(
        approved.told.unwrap().text,
        home.told(show("notes", "session"))
    );
    assert_eq!(home.change(asked.id).told, None, "the agent doesn't");
}
#[test]
fn an_agent_turns_down_what_agents_asked_for() {
    let home = set_up();
    let change = waiting(&home, online("example.com"));
    let why = "Not now".into();
    let id = change.id;
    assert!(matches!(
        home.agent(Request::Reject { id, why }),
        Reply::Change(_)
    ));
    let change = home.change(id);
    assert_eq!(change.state, State::Rejected);
    let said = &change.steps.last().unwrap().text;
    assert_eq!(said, "helper turned it down: Not now");
}
#[test]
fn an_owner_can_have_all_of_it_in_the_dashboard() {
    let mut home = set_up();
    let change = waiting(&home, remove());
    let allows = change.allows.unwrap();
    let strict = Config {
        approve: Approve::Dashboard,
        ..Config::default()
    };
    home.restart_with(
        home.engine.host.clone(),
        &strict,
        std::sync::Arc::new(super::wake::Fake::default()),
    );
    assert_eq!(home.change(change.id).allows, None);
    let (code, said) = error(in_chat(&home, change.id, &allows));
    assert_eq!(code, Code::OwnerOnly);
    assert!(said.contains(&change.link), "{said}");
    assert_eq!(change.link, "http://localhost:7474/changes/2");
    let kept = waiting(&home, Action::KeptBackupPassword);
    assert_eq!(kept.allows, None);
    assert_eq!(home.approve(change.id, &[]).state, State::Waiting);
    assert_eq!(home.approve(change.id, &[]).state, State::Done);
}

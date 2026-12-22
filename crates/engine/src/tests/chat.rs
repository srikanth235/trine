//! Approving in the app that the owner chats with their agent in.
use super::{Home, NOTES, apply, error, online, propose, swap};
use trine_core::{
    api::{Action, Actor, Change, Code, Reply, Request, State},
    config::{Approve, Config},
};

fn waiting(home: &Home, action: Action) -> Change {
    let waiting = home.agent_does(action);
    assert_eq!(waiting.state, State::Waiting);
    waiting
}
fn in_chat(home: &Home, id: u64, allows: &str) -> Reply {
    let allows = allows.into();
    home.agent(Request::ApproveInChat { id, allows })
}
fn set_up() -> Home {
    let home = Home::new();
    home.owner_does(apply(NOTES));
    home
}

#[test]
fn an_agent_passes_on_the_approval_with_the_words_of_trine() {
    let home = set_up();
    let change = waiting(&home, online("example.com"));
    let allows = change.allows.clone().unwrap();
    assert!(
        allows.starts_with("Trine change 2: change notes. "),
        "{allows}"
    );
    assert!(allows.contains("It could reach example.com"), "{allows}");
    assert!(!allows.contains("A test."), "an agent's words: {allows}");

    for other in ["", "A small fix.", &allows[1..]] {
        let (code, said) = error(in_chat(&home, change.id, other));
        assert_eq!(code, Code::Invalid);
        assert!(said.contains(&allows), "{said}");
    }
    assert_eq!(home.change(change.id).state, State::Waiting);

    let wrapped = allows.replacen(' ', "\n  ", 3).replace('\'', "\u{2019}");
    let done = home.follow(in_chat(&home, change.id, &wrapped));
    assert_eq!(done.state, State::Done, "{done:#?}");
    assert_eq!(
        done.steps[0].text,
        "helper says the owner approved it in the chat."
    );
    let helper = Actor::Agent {
        name: "helper".into(),
    };
    assert_eq!(done.by, helper);
    assert_eq!(done.allows, None);
    assert_eq!(
        error(in_chat(&home, change.id, &allows)).0,
        Code::Invalid,
        "once"
    );
    // Not for another change.
    let next = waiting(&home, online("example.org"));
    assert_eq!(error(in_chat(&home, next.id, &allows)).0, Code::Invalid);
}
#[test]
fn a_change_that_became_another_needs_another_approval() {
    let home = set_up();
    let change = waiting(&home, online("example.com"));
    let old = change.allows.unwrap();
    // The app is something else now, so the change does something else.
    home.owner_does(apply(&swap(NOTES, ":1.0", ":2.0")));
    let still = home.follow(in_chat(&home, change.id, &old));
    assert_eq!(still.state, State::Waiting, "{still:#?}");
    let new = still.allows.unwrap();
    assert_ne!(new, old);
    assert_eq!(error(in_chat(&home, change.id, &old)).0, Code::Invalid);
    let done = home.follow(in_chat(&home, change.id, &new));
    assert_eq!(done.state, State::Done);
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
    assert!(said.contains("dashboard"), "{said}");
    let typed = home.approve(change.id, &[("mail", "a mail password")]);
    assert_eq!(typed.state, State::Done, "{typed:#?}");
    let (code, said) = error(ask(&home, show("mail"), None));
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
    let allows = erase.allows.unwrap();
    assert!(allows.contains("erase notes for good. "), "{allows}");
    let done = home.follow(in_chat(&home, erase.id, &allows));
    assert_eq!(done.state, State::Done, "{done:#?}");
}
fn ask(home: &Home, action: Action, allows: Option<&str>) -> Reply {
    let allows = allows.map(String::from);
    home.agent(Request::InChat { action, allows })
}
fn show(secret: &str) -> Action {
    let (app, secret) = ("notes".into(), secret.into());
    Action::ShowSecret { app, secret }
}
fn words(home: &Home, action: Action) -> String {
    match ask(home, action, None) {
        Reply::Allows { allows } => allows,
        other => panic!("{other:?}"),
    }
}
#[test]
fn a_secret_is_shown_once_the_owner_allows_it_and_that_is_on_record() {
    let home = set_up();
    let app = home.app("notes");
    let name = app.secrets.keys().next().unwrap().clone();
    let before = home.newest();
    let allows = words(&home, show(&name));
    assert!(allows.contains("whoever runs the AI model"), "{allows}");
    let refused = error(ask(&home, show(&name), Some("Just a look.")));
    assert_eq!(refused.0, Code::Invalid);
    assert_eq!(home.newest(), before, "asking leaves nothing behind");

    let Reply::Secret { value } = ask(&home, show(&name), Some(&allows)) else {
        panic!("not shown");
    };
    let reveal = Request::Reveal {
        app: "notes".into(),
        secret: name.clone(),
    };
    let same = Reply::Secret {
        value: value.clone(),
    };
    assert_eq!(home.owner(reveal.clone()), same);
    assert_eq!(error(home.agent(reveal)).0, Code::OwnerOnly);

    let record = home.change(home.newest());
    assert_eq!(
        (record.action.clone(), record.state),
        (show(&name), State::Done)
    );
    assert!(record.steps[0].text.starts_with("helper says"));
    assert!(!format!("{record:?}").contains(&value));
    // It is no change that can be proposed, or undone.
    assert!(!record.can_undo);
    assert_eq!(error(home.agent(propose(show(&name)))).0, Code::Invalid);
    let missing = error(ask(&home, show("nothing"), None));
    assert_eq!(missing.0, Code::NotFound);
}
#[test]
fn agents_come_and_go_when_the_owner_allows_it() {
    let home = set_up();
    let name = || "laptop".to_owned();
    let add = Action::AddAgent { name: name() };
    let allows = words(&home, add.clone());
    let Reply::Token { token } = ask(&home, add.clone(), Some(&allows)) else {
        panic!("no token");
    };
    assert!(matches!(
        home.ask(&token, Request::Status),
        Reply::Status(_)
    ));
    assert_eq!(error(ask(&home, add, None)).0, Code::Invalid);
    assert!(matches!(home.agent(Request::Agents), Reply::Agents { .. }));

    let remove = Action::RemoveAgent { name: name() };
    let allows = words(&home, remove.clone());
    assert_eq!(ask(&home, remove.clone(), Some(&allows)), Reply::Done);
    assert_eq!(error(home.ask(&token, Request::Status)).0, Code::SignIn);
    assert_eq!(error(ask(&home, remove, None)).0, Code::NotFound);
    let user = Action::RemoveAgent {
        name: "@nobody".into(),
    };
    assert_eq!(error(ask(&home, user, None)).0, Code::NotFound);
}
#[test]
fn an_agent_turns_down_what_agents_asked_for() {
    let home = set_up();
    let change = waiting(&home, online("example.com"));
    let reason = "Not now".into();
    let id = change.id;
    assert!(matches!(
        home.agent(Request::Reject { id, reason }),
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
    let change = waiting(&home, online("example.com"));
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
    assert_eq!(error(in_chat(&home, change.id, &allows)).0, Code::OwnerOnly);
    let kept = Action::KeptBackupPassword;
    assert_eq!(error(ask(&home, kept, None)).0, Code::OwnerOnly);
    assert_eq!(home.approve(change.id, &[]).state, State::Done);
}

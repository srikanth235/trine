//! Approving in the app that the owner chats with their agent in.
use super::{Home, NOTES, apply, error, online, swap};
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
fn secrets_and_what_is_final_are_for_the_dashboard() {
    let home = set_up();
    let file = swap(
        NOTES,
        "[secrets]",
        "[secrets]\nmail = { about = \"The mail password\" }",
    );
    let secret = waiting(&home, apply(&file));
    home.owner(Request::Reject {
        id: secret.id,
        reason: String::new(),
    });
    let app = String::from("notes");
    home.owner_does(Action::Remove { app: app.clone() });
    let erase = waiting(&home, Action::Erase { app, backup: false });
    assert_eq!((&secret.allows, &erase.allows), (&None, &None));
    let (code, said) = error(in_chat(&home, erase.id, "Anything."));
    assert_eq!(code, Code::OwnerOnly);
    assert!(said.contains("dashboard"), "{said}");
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
    assert_eq!(home.approve(change.id, &[]).state, State::Done);
}

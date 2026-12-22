//! Approving in the app that the owner chats with their agent in.
use super::{Home, NOTES, apply, change, error, online, propose, show, swap};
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
    home.agent(Request::Approve {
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

#[test]
fn an_agent_passes_on_the_approval_with_the_words_of_trine() {
    let home = set_up();
    let change = waiting(&home, online("example.com"));
    let allows = change.allows.clone().unwrap();
    assert!(
        allows.starts_with("Trine change 2: Change notes. "),
        "{allows}"
    );
    assert!(allows.contains("It could reach example.com"), "{allows}");
    assert!(!allows.contains("A test."), "an agent's words: {allows}");

    // The words are right in the last one, and the number is another change's.
    let another = allows.replacen("change 2:", "change 1:", 1);
    for other in ["", "A small fix.", &allows[1..], &another] {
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
    // Not for another change. Its own words do without the beginning.
    let next = waiting(&home, online("example.org"));
    assert_eq!(error(in_chat(&home, next.id, &allows)).0, Code::Invalid);
    let words = next.allows.unwrap();
    let (_, short) = words.split_once(": ").unwrap();
    assert_eq!(
        home.follow(in_chat(&home, next.id, short)).state,
        State::Done
    );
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
    let allows = erase.allows.unwrap();
    assert!(allows.contains(": Erase notes. "), "{allows}");
    assert!(allows.contains("can't be undone"), "{allows}");
    let done = home.follow(in_chat(&home, erase.id, &allows));
    assert_eq!(done.state, State::Done, "{done:#?}");
}
#[test]
fn a_secret_is_shown_once_the_owner_allows_it_and_that_is_on_record() {
    let home = set_up();
    let name = home.app("notes").secrets.keys().next().unwrap().clone();
    let show = show("notes", &name);
    let asked = waiting(&home, show.clone());
    let allows = asked.allows.unwrap();
    assert!(
        allows.contains(&format!(": Show the secret {name} of notes. ")),
        "{allows}"
    );
    assert!(allows.contains("whoever runs the AI model"), "{allows}");
    let refused = error(in_chat(&home, asked.id, "Just a look."));
    assert_eq!(refused.0, Code::Invalid);

    let shown = change(in_chat(&home, asked.id, &allows));
    let value = shown.told.clone().unwrap();
    assert_eq!(home.told(show.clone()), value, "the owner sees the same");
    // Whoever looks at the change afterwards doesn't get it.
    let record = home.change(asked.id);
    assert_eq!((&record.action, record.state), (&show, State::Done));
    assert!(record.steps[0].text.starts_with("helper says"));
    assert!(!format!("{record:?}").contains(&value));
    assert!(!record.can_undo);
    let nothing = propose(super::show("notes", "nothing"));
    assert_eq!(error(home.agent(nothing)).0, Code::NotFound);
}
#[test]
fn an_owner_in_the_dashboard_sees_what_an_agent_asked_for() {
    let home = set_up();
    let asked = waiting(&home, show("notes", "session"));
    let approved = change(home.owner(super::approve(asked.id, &[])));
    assert_eq!(approved.told, Some(home.told(show("notes", "session"))));
    assert_eq!(home.change(asked.id).told, None, "the agent doesn't");
}
#[test]
fn agents_come_and_go_when_the_owner_allows_it() {
    let home = set_up();
    let name = || "laptop".to_owned();
    let add = Action::AddAgent { name: name() };
    let allowed = |action: &Action| {
        let asked = waiting(&home, action.clone());
        change(in_chat(&home, asked.id, &asked.allows.unwrap()))
    };
    let token = allowed(&add).told.unwrap();
    assert!(matches!(
        home.ask(&token, Request::Status),
        Reply::Status(_)
    ));
    assert_eq!(error(home.agent(propose(add))).0, Code::Invalid);
    assert!(matches!(home.agent(Request::Agents), Reply::Agents { .. }));

    let remove = Action::RemoveAgent { name: name() };
    assert_eq!(allowed(&remove).state, State::Done);
    assert_eq!(error(home.ask(&token, Request::Status)).0, Code::SignIn);
    assert_eq!(error(home.agent(propose(remove))).0, Code::NotFound);
    let user = Action::RemoveAgent {
        name: "@nobody".into(),
    };
    assert_eq!(error(home.agent(propose(user))).0, Code::NotFound);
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
    let (code, said) = error(in_chat(&home, change.id, &allows));
    assert_eq!(code, Code::OwnerOnly);
    assert!(said.contains(&change.link), "{said}");
    assert_eq!(change.link, "http://localhost:7474/changes/2");
    let kept = waiting(&home, Action::KeptBackupPassword);
    assert_eq!(kept.allows, None);
    assert_eq!(home.approve(change.id, &[]).state, State::Done);
}

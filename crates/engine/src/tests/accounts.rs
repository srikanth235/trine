//! Agents of users that the owner let in, which have no token.
use super::{Home, NOTES, apply, change, error, online, propose, swap};
use trine_core::api::{Action, Actor, Code, Reply, Request, State};

/// The one user that every box has.
const ROOT: u32 = 0;

#[test]
fn only_a_user_that_the_owner_let_in_needs_no_token() {
    let home = Home::new();
    let status = |uid, agent| home.as_user(uid, agent, Request::Status);
    assert_eq!(error(status(ROOT, "claude")).0, Code::SignIn);
    assert_eq!(
        error(home.as_user(ROOT, "claude", Request::LetIn)).0,
        Code::SignIn
    );
    assert_eq!(error(home.agent(Request::LetIn)).0, Code::OwnerOnly);
    // As it comes from the web server: the owner is signed in, but it is no user's own program.
    assert_eq!(error(home.owner(Request::LetIn)).0, Code::Invalid);
    let envelope = |token: &str, agent: Option<&str>, request| trine_core::api::Envelope {
        token: token.into(),
        agent: agent.map(String::from),
        request,
    };
    let let_in = envelope(&home.owner, Some("shell"), Request::LetIn);
    assert_eq!(home.engine.handle(let_in, ROOT), Reply::Done);

    let Reply::Status(seen) = status(ROOT, "claude") else {
        panic!("not let in");
    };
    let claude = Actor::Agent {
        name: "claude@root".into(),
    };
    assert_eq!(seen.you, claude);
    assert_eq!(error(status(12345, "claude")).0, Code::SignIn);
    // Everyone who reaches the web server gets here with its user, and without a name.
    let web = home
        .engine
        .handle(envelope("", None, Request::Status), ROOT);
    assert_eq!(error(web).0, Code::SignIn);
    // A wrong token isn't made good by the user.
    let wrong = home
        .engine
        .handle(envelope("wrong", Some("claude"), Request::Status), ROOT);
    assert_eq!(error(wrong).0, Code::SignIn);
    // It is an agent, and can't pass for another.
    assert_eq!(
        error(home.as_user(ROOT, "claude", Request::WakeTest)).0,
        Code::OwnerOnly
    );
    for name in ["helper@x", "Owner", "", "a\nb"] {
        let Reply::Status(seen) = status(ROOT, name) else {
            panic!("{name}");
        };
        let agent = Actor::Agent {
            name: "agent@root".into(),
        };
        assert_eq!(seen.you, agent, "{name}");
    }
    let report = Request::WakeReport {
        ok: true,
        words: "hi".into(),
    };
    assert_eq!(error(home.as_user(ROOT, "wake", report)).0, Code::Invalid);

    let Reply::Agents { accounts, .. } = home.owner(Request::Agents) else {
        panic!("no agents");
    };
    assert_eq!((accounts[0].user.as_str(), accounts[0].uid), ("root", ROOT));
    assert!(accounts[0].last_seen.is_some());

    // Removing it ends all of it.
    home.owner_does(apply(NOTES));
    let asked = change(home.as_user(ROOT, "codex", propose(online("example.com"))));
    assert_eq!(asked.state, State::Waiting);
    let name = "@root".into();
    let removed = change(home.owner(propose(Action::RemoveAgent { name })));
    assert_eq!(removed.state, State::Done);
    assert_eq!(error(status(ROOT, "claude")).0, Code::SignIn);
    assert_eq!(home.change(asked.id).state, State::Rejected);
}
#[test]
fn an_account_whose_number_went_to_someone_else_is_out() {
    let home = Home::new();
    home.engine.store.put_account("ana", ROOT, 1).unwrap();
    assert_eq!(
        error(home.as_user(ROOT, "claude", Request::Status)).0,
        Code::SignIn
    );
}
#[test]
fn another_name_gives_an_agent_no_more_changes() {
    let home = Home::new();
    home.engine.store.put_account("root", ROOT, 1).unwrap();
    home.owner_does(apply(NOTES));
    for n in 0..10 {
        let file = swap(NOTES, "\"notes\"", &format!("\"n{n}\""));
        let file = swap(
            &file,
            "[secrets]",
            "[network]\noutbound = [\"example.com:443\"]\n[secrets]",
        );
        let asked = home.as_user(ROOT, &format!("a{n}"), propose(apply(&file)));
        assert_eq!(change(asked).state, State::Waiting);
    }
    let one_more = home.as_user(ROOT, "fresh", propose(online("example.com")));
    assert!(error(one_more).1.contains("wait for the owner"));
    let made = home.engine.store.count_of_agent("other@root", 0).unwrap();
    assert_eq!(made, 10);
    assert_eq!(home.engine.store.count_of_agent("helper", 0).unwrap(), 0);
}

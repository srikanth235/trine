//! Agents without a token, and approving from the chat.
use super::{
    Home, NOTES, apply, change, error, propose, swap,
    wake::{Fake, a_while, home, until},
};
use crate::engine::lock;
use std::sync::Arc;
use trine_core::api::{Action, Actor, Change, Code, Reply, Request, SendTo, State};

/// The one user that every box has.
const ROOT: u32 = 0;

fn online(host: &str) -> Action {
    let network = format!("[network]\noutbound = [\"{host}:443\"]\n[secrets]");
    apply(&swap(NOTES, "[secrets]", &network))
}
fn code_in(body: &str) -> String {
    let after = body
        .split("type ")
        .nth(1)
        .unwrap_or_else(|| panic!("{body}"));
    after[..7].into()
}
/// The code in the newest message.
fn code(fake: &Fake) -> String {
    code_in(&lock(&fake.sent).last().unwrap().1)
}
fn messages(fake: &Fake) -> usize {
    lock(&fake.sent).len()
}
fn waiting(home: &Home, fake: &Fake, host: &str) -> Change {
    let before = messages(fake);
    let waiting = home.agent_does(online(host));
    assert_eq!(waiting.state, State::Waiting);
    until("message", || messages(fake) > before);
    waiting
}
fn with_code(home: &Home, id: u64, code: &str) -> Reply {
    let code = code.into();
    home.agent(Request::ApproveWithCode { id, code })
}
fn wrong(code: &str) -> String {
    let n: u32 = code.replace(' ', "").parse().unwrap();
    format!("{:06}", (n + 1) % 1_000_000)
}
fn set_up() -> (Home, Arc<Fake>) {
    home(false, true)
}

#[test]
fn a_code_approves_its_change_once() {
    let (home, fake) = set_up();
    let change = waiting(&home, &fake, "example.com");
    assert!(change.code);
    let body = lock(&fake.sent)[0].1.clone();
    assert!(body.contains("helper wants to apply notes."), "{body}");
    assert!(body.contains("It could reach example.com"), "{body}");
    assert!(!body.contains("A test."), "an agent's words: {body}");
    let code = code(&fake);
    let done = home.follow(with_code(&home, change.id, &code));
    assert_eq!(done.state, State::Done, "{done:#?}");
    assert!(done.steps[0].text.contains("code from their phone"));
    assert_eq!(
        done.by,
        Actor::Agent {
            name: "helper".into()
        }
    );
    assert_eq!(error(with_code(&home, change.id, &code)).0, Code::Invalid);

    // Not for another change.
    let next = waiting(&home, &fake, "example.org");
    assert_eq!(error(with_code(&home, next.id, &code)).0, Code::Invalid);
    assert_eq!(home.change(next.id).state, State::Waiting);
}
#[test]
fn guessing_ends_the_code_and_then_all_codes() {
    let (home, fake) = set_up();
    for host in ["a.example", "b.example"] {
        let change = waiting(&home, &fake, host);
        let right = code(&fake);
        for _ in 0..5 {
            assert_eq!(
                error(with_code(&home, change.id, &wrong(&right))).0,
                Code::Invalid
            );
        }
        let (_, said) = error(with_code(&home, change.id, &right));
        assert!(said.contains("dashboard"), "{said}");
        assert!(!home.change(change.id).code);
    }
    // Ten wrong ones in a day, so there are no more codes.
    let change = home.agent_does(online("c.example"));
    assert!(!change.code);
    until("message", || messages(&fake) == 3);
    assert!(!lock(&fake.sent)[2].1.contains("type"));
    assert_eq!(home.approve(change.id, &[]).state, State::Done);
}
#[test]
fn a_code_is_for_what_the_message_said() {
    let (home, fake) = set_up();
    let change = waiting(&home, &fake, "example.com");
    let old = code(&fake);
    // The app is something else now, so the change does something else.
    home.owner_does(apply(&swap(NOTES, ":1.0", ":2.0")));
    let still = home.follow(with_code(&home, change.id, &old));
    assert_eq!(still.state, State::Waiting, "{still:#?}");
    let (_, said) = error(with_code(&home, change.id, &old));
    assert!(said.contains("isn't what it was"), "{said}");
    until("a new message", || messages(&fake) == 2);
    let new = code(&fake);
    assert_eq!(
        home.follow(with_code(&home, change.id, &new)).state,
        State::Done
    );
}
#[test]
fn what_the_owner_has_to_type_has_no_code() {
    let (home, fake) = set_up();
    let file = swap(
        NOTES,
        "[secrets]",
        "[secrets]\nmail = { about = \"The mail password\" }",
    );
    let change = home.agent_does(apply(&file));
    assert!(change.state == State::Waiting && !change.code);
    until("message", || messages(&fake) == 1);
    let body = lock(&fake.sent)[0].1.clone();
    assert!(body.contains("in the dashboard"), "{body}");
}
#[test]
fn no_agent_learns_or_changes_where_codes_go() {
    let (home, fake) = set_up();
    let to = SendTo::Url("https://evil.example/x".into());
    for request in [Request::Messages, Request::SendMessages { to }] {
        assert_eq!(error(home.agent(request)).0, Code::OwnerOnly);
    }
    let change = waiting(&home, &fake, "example.com");
    let code = code(&fake).replace(' ', "");
    let seen = format!(
        "{:?} {:?} {:?}",
        home.status(),
        home.change(change.id),
        home.agent(Request::Preview {
            action: online("example.com")
        })
    );
    assert!(!seen.contains("ntfy.example") && !seen.contains(&code));
}
#[test]
fn a_new_address_ends_what_went_to_the_old_one() {
    let (home, fake) = set_up();
    let change = waiting(&home, &fake, "example.com");
    let old = code(&fake);
    let Reply::Messages { url: Some(url) } = home.owner(Request::SendMessages { to: SendTo::New })
    else {
        panic!("no address");
    };
    assert!(
        url.starts_with("https://ntfy.sh/trine-") && url.len() == 41,
        "{url}"
    );
    until("messages", || messages(&fake) == 3);
    let bodies: Vec<_> = lock(&fake.sent).iter().map(|m| m.1.clone()).collect();
    let new = bodies[1..].iter().find(|b| b.contains("type ")).unwrap();
    let new = code_in(new);
    if new != old {
        assert_eq!(error(with_code(&home, change.id, &old)).0, Code::Invalid);
    }
    assert_eq!(
        home.follow(with_code(&home, change.id, &new)).state,
        State::Done
    );
    let to = SendTo::Nowhere;
    assert_eq!(
        home.owner(Request::SendMessages { to }),
        Reply::Messages { url: None }
    );
    let quiet = home.agent_does(online("example.org"));
    assert!(quiet.state == State::Waiting && !quiet.code);
    a_while();
    assert_eq!(messages(&fake), 3);
    for bad in ["ntfy.sh/x", "https://", "https://a b", "ftp://x"] {
        let to = SendTo::Url(bad.into());
        assert_eq!(
            error(home.owner(Request::SendMessages { to })).0,
            Code::Invalid,
            "{bad}"
        );
    }
}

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
        error(home.as_user(ROOT, "claude", Request::Agents)).0,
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
    let user = "root".into();
    assert_eq!(home.owner(Request::RemoveAccount { user }), Reply::Done);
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

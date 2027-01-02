//! Agents of the box's users, which have no token, and those on paired computers.
use super::{Home, NOTES, apply, approve, change, error, online, propose, show, swap};
use crate::{
    auth, now,
    store::{Known, place_of},
};
use trine_core::api::{
    Action, Actor, Change, Code, Door, Envelope, Joined, Place, PlaceKind, Reply, Request, State,
};

/// The one user that every box has.
const ROOT: u32 = 0;

#[test]
fn only_a_user_that_the_owner_let_in_needs_no_token() {
    let home = Home::new();
    let status = |uid, agent| home.as_user(uid, agent, Request::Status);
    assert_eq!(error(status(ROOT, "claude")).0, Code::SignIn);
    assert_eq!(
        error(home.as_user(ROOT, "claude", Request::LetIn { owner_code: None })).0,
        Code::SignIn
    );
    assert_eq!(
        error(home.agent(Request::LetIn { owner_code: None })).0,
        Code::OwnerOnly
    );
    // As it comes from the web server: the owner is signed in, but it is no user's own program.
    assert_eq!(
        error(home.owner(Request::LetIn { owner_code: None })).0,
        Code::Invalid
    );
    let envelope = |token: &str, agent: Option<&str>, request| Envelope {
        token: token.into(),
        agent: agent.map(String::from),
        request,
    };
    let let_in = envelope(
        &home.owner,
        Some("shell"),
        Request::LetIn { owner_code: None },
    );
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

    let places = home.places();
    assert_eq!(
        (places[0].name.as_str(), places[0].kind),
        ("root", PlaceKind::User)
    );
    assert!(places[0].last_seen.is_some());

    // Shutting it out ends all of it.
    home.owner_does(apply(NOTES));
    let asked = change(home.as_user(ROOT, "codex", propose(online("example.com"))));
    assert_eq!(asked.state, State::Waiting);
    let name = "root".into();
    let removed = change(home.owner(propose(Action::ShutOut { name })));
    assert_eq!(removed.state, State::Done);
    assert_eq!(error(status(ROOT, "claude")).0, Code::SignIn);
    assert_eq!(home.change(asked.id).state, State::Rejected);
}
#[test]
fn a_user_whose_number_went_to_someone_else_is_out() {
    let home = Home::new();
    let ana = Known::User(ROOT);
    home.engine.store.put_place("ana", &ana, 1).unwrap();
    assert_eq!(
        error(home.as_user(ROOT, "claude", Request::Status)).0,
        Code::SignIn
    );
}
#[test]
fn another_name_gives_an_agent_no_more_changes() {
    let home = Home::new();
    let root = Known::User(ROOT);
    home.engine.store.put_place("root", &root, 1).unwrap();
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

impl Home {
    fn places(&self) -> Vec<Place> {
        match self.owner(Request::Agents) {
            Reply::Agents { places } => places,
            other => panic!("{other:?}"),
        }
    }
    fn door(&self) -> Door {
        let id = "BOX".into();
        // SAFETY: it can't fail.
        match self.as_nobody(Request::Door { id, since: 0 }, unsafe { libc::geteuid() }) {
            Reply::Door(door) => door,
            other => panic!("{other:?}"),
        }
    }
    fn as_nobody(&self, request: Request, uid: u32) -> Reply {
        let token = String::new();
        let agent = None;
        let envelope = Envelope {
            token,
            agent,
            request,
        };
        self.engine.handle(envelope, uid)
    }
    /// What comes from a device, as the door passes it on.
    fn device(&self, token: &str, request: Request) -> Reply {
        let envelope = Envelope {
            token: token.into(),
            agent: Some("claude".into()),
            request,
        };
        self.engine.handle(envelope, 1000)
    }
    fn join(&self, code: &str) -> Reply {
        self.join_as(code, None)
    }
    fn join_as(&self, code: &str, app: Option<&str>) -> Reply {
        let request = Request::Join {
            code: code.into(),
            name: app.map(Into::into),
            passkey: None,
        };
        self.as_nobody(request, 1000)
    }
    /// The code in the message that the owner pastes.
    fn message(&self) -> String {
        let told = self.told(Action::Pair {
            name: None,
            cloud: false,
            phone: false,
            person: None,
        });
        let words = told.split(" join ").nth(1).unwrap();
        let code = words.strip_suffix("BOX --as NAME").unwrap();
        code.into()
    }
    /// The token of a new chat in that app, and the name it goes by.
    fn chat(&self, app: Option<&str>) -> (String, String) {
        match self.join_as(&self.message(), app) {
            Reply::Joined(joined) => (joined.token, joined.name),
            other => panic!("{other:?}"),
        }
    }
    fn paired(&self, name: &str) -> String {
        let told = self.told(pair(name, false));
        match self.join(told.strip_suffix("BOX").unwrap()) {
            Reply::Joined(joined) => joined.token,
            other => panic!("{other:?}"),
        }
    }
}
fn pair(name: &str, cloud: bool) -> Action {
    let (name, phone) = (Some(name.into()), false);
    Action::Pair {
        name,
        cloud,
        phone,
        person: None,
    }
}
#[test]
fn a_code_pairs_one_device_once() {
    let home = Home::new();
    let (code, why) = error(home.owner(propose(pair("laptop", false))));
    assert_eq!(code, Code::Internal, "{why}");
    assert!(!home.door().expects);

    let old = home.told(pair("laptop", false));
    let told = home.told(pair("laptop", false));
    let code = told.strip_suffix("BOX").unwrap();
    assert!(home.door().expects);
    assert!(home.door().devices.is_empty());
    for wrong in [old.strip_suffix("BOX").unwrap(), &told, ""] {
        assert_eq!(error(home.join(wrong)).0, Code::SignIn);
    }
    let Reply::Joined(Joined { name, token }) = home.join(code) else {
        panic!("not paired");
    };
    assert_eq!(name, "laptop");
    assert_eq!(error(home.join(code)).0, Code::SignIn);
    let door = home.door();
    assert!(!door.expects);
    assert_eq!(door.devices[&auth::hash(&token)].name, "laptop");

    let Reply::Status(seen) = home.device(&token, Request::Status) else {
        panic!("not let in");
    };
    let name = "claude@laptop".into();
    assert_eq!(seen.you, Actor::Agent { name });
    assert_eq!(home.places()[0].kind, PlaceKind::Device);
    // The door passes on whatever a device sends. Nothing for who isn't known gets through.
    let (id, password) = (String::from("ELSEWHERE"), String::from("a guess"));
    let code = String::new();
    for request in [
        Request::Door { id, since: 0 },
        Request::Join {
            code: code.clone(),
            name: None,
            passkey: None,
        },
        Request::SignIn {
            password: password.clone(),
        },
        Request::SetUp { code, password },
    ] {
        assert_eq!(error(home.device(&token, request)).0, Code::Invalid);
    }
    assert_eq!(
        error(home.device(&token, Request::LetIn { owner_code: None })).0,
        Code::OwnerOnly
    );

    home.owner_does(apply(NOTES));
    let asked = change(home.device(&token, propose(online("example.com"))));
    let name = String::from("laptop");
    home.owner_does(Action::ShutOut { name });
    assert_eq!(error(home.device(&token, Request::Status)).0, Code::SignIn);
    assert_eq!(home.change(asked.id).state, State::Rejected);
    assert!(home.door().devices.is_empty());
}
#[test]
fn a_pairing_just_after_a_start_waits_for_the_door() {
    let home = Home::new();
    std::thread::scope(|scope| {
        let told = scope.spawn(|| home.told(pair("laptop", false)));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!told.is_finished());
        home.door();
        assert!(told.join().unwrap().ends_with("BOX"));
    });
}
#[test]
fn the_door_stays_open_while_the_last_code_becomes_a_device() {
    let home = Home::new();
    let store = &home.engine.store;
    let now = now();
    store
        .invite("laptop", PlaceKind::Device, "code", None, now + 600)
        .unwrap();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for _ in 0..32 {
                assert_eq!(
                    store
                        .join("code", "", "token", None, now)
                        .unwrap()
                        .as_deref(),
                    Some("laptop")
                );
                store
                    .invite("laptop", PlaceKind::Device, "code", None, now + 600)
                    .unwrap();
                assert!(store.remove_place("laptop").unwrap());
            }
        });
        loop {
            let door = home.door();
            assert!(door.expects || door.devices.contains_key("token"));
            if writer.is_finished() {
                break;
            }
        }
    });
}

#[test]
fn every_chat_of_an_app_goes_by_its_name_until_the_owner_disconnects_it() {
    let home = Home::new();
    home.door();
    // A new message ends the one before it.
    let old = home.message();
    let (first, name) = home.chat(Some("claude"));
    assert_eq!(name, "claude");
    assert_eq!(error(home.join(&old)).0, Code::SignIn);
    let (second, _) = home.chat(Some("claude"));
    let (other, name) = home.chat(Some("chatgpt"));
    assert_eq!(name, "chatgpt");
    let who = |token: &str| match home.device(token, Request::Status) {
        Reply::Status(seen) => seen.you,
        other => panic!("{other:?}"),
    };
    // What the program there calls itself is no news.
    let agent = |name: &str| Actor::Agent { name: name.into() };
    assert_eq!(who(&first), agent("chat@claude"));
    assert_eq!(who(&second), agent("chat@claude"));
    assert_eq!(who(&other), agent("chat@chatgpt"));
    let places = home.places();
    let kinds: Vec<_> = places.iter().map(|p| (p.name.as_str(), p.kind)).collect();
    assert_eq!(
        kinds,
        [("chatgpt", PlaceKind::Chat), ("claude", PlaceKind::Chat)]
    );
    assert_eq!(home.door().devices.len(), 3);

    home.owner_does(apply(NOTES));
    let asked = change(home.device(&first, propose(online("example.com"))));
    let name = "claude".into();
    home.owner_does(Action::ShutOut { name });
    for token in [&first, &second] {
        assert_eq!(error(home.device(token, Request::Status)).0, Code::SignIn);
    }
    assert_eq!(home.change(asked.id).state, State::Rejected);
    assert_eq!(who(&other), agent("chat@chatgpt"));
}
#[test]
fn a_chat_never_takes_the_place_of_something_else() {
    let home = Home::new();
    home.door();
    let laptop = home.paired("claude");
    assert_eq!(home.chat(Some("claude")).1, "claude-chat");
    assert_eq!(home.chat(Some("claude")).1, "claude-chat");
    assert!(matches!(
        home.device(&laptop, Request::Status),
        Reply::Status(_)
    ));
    // An app that doesn't say what it is, or says something else.
    let long = "a".repeat(30);
    for app in [None, Some("NAME"), Some("a b"), Some(long.as_str())] {
        assert_eq!(home.chat(app).1, "chat", "{app:?}");
    }
    // The name comes with the code for everything else.
    let told = home.told(pair("ana", false));
    let code = told.strip_suffix("BOX").unwrap();
    let Reply::Joined(joined) = home.join_as(code, Some("claude")) else {
        panic!("not paired");
    };
    assert_eq!(joined.name, "ana");
}
#[test]
fn the_oldest_chat_of_an_app_makes_room() {
    let home = Home::new();
    home.door();
    let tokens: Vec<_> = (0..21).map(|_| home.chat(Some("grok")).0).collect();
    let is_in = |token: &str| matches!(home.device(token, Request::Status), Reply::Status(_));
    assert!(!is_in(&tokens[0]));
    assert!(tokens[1..].iter().all(|token| is_in(token)));
}
#[test]
fn a_chat_passes_on_a_yes_but_not_to_what_only_the_owner_decides() {
    let home = Home::new();
    home.door();
    home.owner_does(apply(NOTES));
    let (token, _) = home.chat(Some("claude"));
    let asked = |action: Action| change(home.device(&token, propose(action)));
    let passes_on = |change: &Change, words: Option<&str>| {
        let digest = change.preview.review.as_ref().unwrap().digest.clone();
        let answer = Request::Approve {
            id: change.id,
            allows: change.allows.clone(),
            confirm_text: words.map(Into::into),
            digest: Some(digest),
            owner_code: None,
            signed: None,
            secrets: Default::default(),
        };
        home.device(&token, answer)
    };
    let app = || "notes".to_owned();
    let stop = asked(Action::Stop { app: app() });
    assert_eq!(stop.state, State::Waiting);
    assert_eq!(home.follow(passes_on(&stop, None)).state, State::Done);
    let remove = asked(Action::Remove { app: app() });
    assert!(matches!(passes_on(&remove, Some("yes")), Reply::Error(_)));
    let words = remove.preview.review.as_ref().unwrap().confirm_text.clone();
    let removed = home.follow(passes_on(&remove, words.as_deref()));
    assert_eq!(removed.state, State::Done);
    let (app, backup) = (app(), false);
    let erase = asked(Action::Erase { app, backup });
    assert_eq!(error(passes_on(&erase, None)).0, Code::OwnerOnly);
}

#[test]
fn a_code_ends_after_ten_minutes() {
    let home = Home::new();
    home.door();
    home.told(pair("laptop", false));
    let store = &home.engine.store;
    assert!(store.door(now() + 590, 0).unwrap().expects);
    assert!(!store.door(now() + 610, 0).unwrap().expects);
    // Only what is typed needs a place to be found at.
    assert!(store.door(now(), 0).unwrap().rooms.is_empty());
    let code = auth::hash("late");
    store
        .invite("phone", PlaceKind::Device, &code, None, now() - 1)
        .unwrap();
    assert_eq!(error(home.join("late")).0, Code::SignIn);
}
#[test]
fn a_name_is_one_place() {
    let home = Home::new();
    home.door();
    home.paired("root");
    for name in ["root", "Root", "a b", ""] {
        let refused = home.owner(propose(pair(name, false)));
        assert_eq!(error(refused).0, Code::Invalid, "{name}");
    }
    let let_in = Envelope {
        token: home.owner.clone(),
        agent: Some("shell".into()),
        request: Request::LetIn { owner_code: None },
    };
    let (_, why) = error(home.engine.handle(let_in, ROOT));
    assert!(why.contains("connected as `root` already"), "{why}");
    // One that was taken after the code was made.
    let told = home.told(pair("ana", false));
    let ana = Known::User(12);
    home.engine.store.put_place("ana", &ana, 1).unwrap();
    assert_eq!(
        error(home.join(told.strip_suffix("BOX").unwrap())).0,
        Code::SignIn
    );
}
#[test]
fn only_the_door_says_where_the_box_is() {
    let home = Home::new();
    home.door();
    let id = String::from("ELSEWHERE");
    let other = home.as_nobody(Request::Door { id, since: 0 }, 1);
    assert_eq!(error(other).0, Code::Invalid);
    assert!(home.told(pair("laptop", false)).ends_with("BOX"));
}
#[test]
fn a_cloud_key_never_erases_and_never_shows_a_secret() {
    let home = Home::new();
    home.door();
    home.owner_does(apply(NOTES));
    let told = home.told(pair("phone", true));
    let key = told.strip_suffix("BOX").unwrap();
    let laptop = home.paired("laptop");
    let ask = |token: &str, action: Action| change(home.device(token, propose(action)));
    let allow = |token: &str, change: &Change| {
        let (id, allows) = (change.id, change.allows.clone());
        let secrets = Default::default();
        home.device(
            token,
            Request::Approve {
                signed: None,
                digest: None,
                confirm_text: None,
                owner_code: None,
                id,
                allows,
                secrets,
            },
        )
    };
    let harmless = ask(key, online("example.com"));
    assert_eq!(
        harmless.by,
        Actor::Agent {
            name: "claude@phone".into()
        }
    );
    assert_eq!(error(allow(key, &harmless)).0, Code::OwnerOnly);
    home.approve(harmless.id, &[]);

    for grave in [show("notes", "session"), pair("more", true)] {
        let asked = ask(key, grave.clone());
        assert_eq!(asked.allows, None);
        // Nor does it pass on an approval of what another asked for.
        let asked = ask(&laptop, grave);
        assert!(asked.allows.is_none());
        assert_eq!(error(allow(key, &asked)).0, Code::OwnerOnly);
        assert_eq!(error(allow(&laptop, &asked)).0, Code::OwnerOnly);
        assert!(home.approve(asked.id, &[]).told.is_some());
    }
    home.owner_does(Action::Remove {
        app: "notes".into(),
    });
    let erase = Action::Erase {
        app: "notes".into(),
        backup: false,
    };
    let asked = ask(key, erase);
    assert_eq!((asked.state, &asked.allows), (State::Waiting, &None));
    home.follow(home.owner(approve(&asked, &[])));
    assert_eq!(place_of("claude@phone"), Some("phone"));
}

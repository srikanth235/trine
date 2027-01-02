//! The owner on their phone: what makes it theirs, and what their finger has to be on. The passkey
//! here is a real one in software, and signs what a browser would have it sign.
use super::*;
use crate::{auth, now, passkey, places};
use data_encoding::BASE64URL_NOPAD;
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use trine_core::{
    api::{Actor, Joined, MyApp, Place, PlaceKind, RiskTier, Signed, Told, WebSample},
    code,
    gateway::Dispatch,
    manifest::{PEOPLE, Role},
};

const PASSWORD: &str = "synthetic owner password";
const RECOVERY: [&str; 3] = ["recovery-one", "recovery-two", "recovery-three"];

struct Passkey(EcdsaKeyPair);
/// What a browser says it signed, each part as it may also be wrong.
struct Said {
    kind: &'static str,
    origin: &'static str,
    host: &'static str,
    framed: bool,
    flags: u8,
}
const RIGHT: Said = Said {
    kind: "webauthn.get",
    origin: "https://srikanth235.github.io",
    host: "srikanth235.github.io",
    framed: false,
    flags: 0b1_1101,
};
impl Passkey {
    fn new() -> Self {
        let how = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let random = SystemRandom::new();
        let key = EcdsaKeyPair::generate_pkcs8(how, &random).unwrap();
        Self(EcdsaKeyPair::from_pkcs8(how, key.as_ref(), &random).unwrap())
    }
    fn public(&self) -> String {
        let start = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE";
        let point = self.0.public_key().as_ref();
        format!("{start}{}", BASE64URL_NOPAD.encode(&point[1..]))
    }
    fn signs(&self, challenge: &str, said: &Said) -> Signed {
        let client = json!({
            "type": said.kind, "challenge": challenge, "origin": said.origin,
            "crossOrigin": said.framed,
        });
        let client = client.to_string();
        let mut authenticator = Sha256::digest(said.host).to_vec();
        authenticator.extend([said.flags, 0, 0, 0, 0]);
        let message = [&authenticator, Sha256::digest(&client).as_slice()].concat();
        let signature = self.0.sign(&SystemRandom::new(), &message).unwrap();
        Signed {
            client: BASE64URL_NOPAD.encode(client.as_bytes()),
            authenticator: BASE64URL_NOPAD.encode(&authenticator),
            signature: BASE64URL_NOPAD.encode(signature.as_ref()),
        }
    }
    fn agrees(&self, change: &Change) -> Signed {
        let digest = &change.preview.review.as_ref().unwrap().digest;
        self.signs(&passkey::challenge(change.id, digest), &RIGHT)
    }
}
fn pair_phone(name: &str) -> Action {
    Action::Pair {
        name: Some(name.into()),
        cloud: false,
        phone: true,
        person: None,
    }
}
fn shut_out(name: &str) -> Action {
    Action::ShutOut { name: name.into() }
}
fn approving(change: &Change, signed: Option<Signed>) -> Request {
    let Request::Approve {
        id,
        digest,
        confirm_text,
        ..
    } = approve(change, &[])
    else {
        unreachable!()
    };
    Request::Approve {
        id,
        digest,
        confirm_text,
        signed,
        owner_code: None,
        allows: None,
        secrets: BTreeMap::new(),
    }
}
fn guarded() -> Action {
    Action::ImagePolicy {
        mode: "pinned".into(),
    }
}
impl Home {
    fn with_password() -> Self {
        Self::new().given_a_password()
    }
    fn given_a_password(self) -> Self {
        let home = self;
        auth::set_password(&home.engine.store, PASSWORD).unwrap();
        let owner = auth::new_session(&home.engine.store).unwrap();
        let home = Self {
            owner,
            dir: home.dir.clone(),
            engine: home.engine.clone(),
            agent: home.agent.clone(),
            config: home.config.clone(),
        };
        home.knock();
        home
    }
    /// The door asks all the time. Without it nobody can be paired.
    fn knock(&self) {
        let envelope = Envelope {
            token: String::new(),
            agent: None,
            request: Request::Door {
                id: "BOX".into(),
                since: 0,
            },
        };
        // SAFETY: it can't fail.
        let reply = self.engine.handle(envelope, unsafe { libc::geteuid() });
        assert!(matches!(reply, Reply::Door(_)));
    }
    fn joins(&self, told: &Told) -> String {
        let code = told.text.strip_suffix("BOX").unwrap().into();
        match self.ask("", Request::Join { code, name: None }) {
            Reply::Joined(Joined { token, .. }) => token,
            other => panic!("{other:?}"),
        }
    }
    fn sign_in_phone(&self, token: &str, password: &str, code: &str, key: &str) -> Reply {
        let request = Request::SignInPhone {
            password: password.into(),
            owner_code: Some(code.into()),
            passkey: key.into(),
        };
        self.ask(token, request)
    }
    /// A phone that is the owner's, and its token.
    fn phone(&self, name: &str) -> (Passkey, String) {
        let told = change(self.owner(propose(pair_phone(name)))).told;
        let token = self.joins(&told.unwrap());
        let key = Passkey::new();
        let done = self.sign_in_phone(&token, PASSWORD, "", &key.public());
        assert_eq!(done, Reply::Done);
        (key, token)
    }
    fn place(&self, name: &str) -> Option<Place> {
        self.engine.store.place(name).unwrap()
    }
    fn enroll(&self) {
        let factor = json!({
            "seed": vec![1; 20], "pending": null, "last_step": 0, "failures": 0, "retry": 0,
            "recovery": RECOVERY.map(auth::hash),
        });
        let factor = factor.to_string();
        self.engine
            .store
            .set("owner_factor", Some(&factor))
            .unwrap();
    }
}

#[test]
fn a_phone_is_the_owners_once_they_sign_in_there() {
    let home = Home::with_password();
    let told = change(home.owner(propose(pair_phone("pixel"))))
        .told
        .unwrap();
    let link = &told.steps[1].copy;
    assert_eq!(
        *link,
        format!("https://srikanth235.github.io/trine/#pair={}", told.text)
    );
    assert!(told.qr.len() > 20 && told.qr.iter().all(|row| row.len() == told.qr.len()));

    // What is typed comes to the same, and leads here only until it is used.
    assert!(
        told.steps[0]
            .about
            .contains(" srikanth235.github.io/trine ")
    );
    let code = code::read(&told.steps[0].copy).unwrap();
    let rooms = |at: i64| home.engine.store.door(at, 0).unwrap().rooms;
    let meeting = [0, code::SECONDS]
        .map(|ago| code::meeting(&code, now() - ago))
        .into_iter()
        .find(|meeting| told.text.starts_with(&meeting.secret))
        .expect("the code and the picture come to the same");
    assert_eq!(rooms(now()), [auth::hex(&meeting.room)]);
    assert!(rooms(now() + code::SECONDS).is_empty());

    let token = home.joins(&told);
    assert!(rooms(now()).is_empty());
    assert_eq!(home.place("pixel").unwrap().kind, PlaceKind::Phone);
    let key = Passkey::new().public();
    let status = |token: &str| home.ask(token, Request::Status);
    // Paired is not signed in, and nothing but the owner's password changes that.
    assert_eq!(error(status(&token)).0, Code::SignIn);
    let wrong = home.sign_in_phone(&token, "a guess", "", &key);
    assert_eq!(error(wrong).0, Code::SignIn);
    let unknown = home.sign_in_phone(&token, PASSWORD, "", "MIIBIjANBgkqhkiG");
    assert_eq!(error(unknown).0, Code::Invalid);
    assert_eq!(error(status(&token)).0, Code::SignIn);
    assert_eq!(home.sign_in_phone(&token, PASSWORD, "", &key), Reply::Done);
    let Reply::Status(seen) = status(&token) else {
        panic!("not signed in");
    };
    assert_eq!(
        (seen.you.phone(), seen.you.is_owner()),
        (Some("pixel"), true)
    );
    assert!(home.place("pixel").unwrap().last_seen.is_some());

    // No agent passes for the owner with it.
    let agent = Envelope {
        token: token.clone(),
        agent: Some("claude".into()),
        request: Request::Status,
    };
    assert_eq!(error(home.engine.handle(agent, 1000)).0, Code::SignIn);
    // A computer that is paired doesn't become a phone, whatever it knows.
    let told = change(home.owner(propose(Action::Pair {
        name: Some("laptop".into()),
        cloud: false,
        phone: false,
        person: None,
    })))
    .told
    .unwrap();
    assert!(told.qr.is_empty());
    let laptop = home.joins(&told);
    for token in [laptop.as_str(), home.agent.as_str(), "", "wrong"] {
        let refused = home.sign_in_phone(token, PASSWORD, "", &key);
        assert_eq!(error(refused).0, Code::SignIn, "{token}");
    }
}
#[test]
fn a_phone_is_for_the_owner_and_not_for_agents() {
    let home = Home::with_password();
    home.phone("pixel");
    let both = Action::Pair {
        name: Some("other".into()),
        cloud: true,
        phone: true,
        person: None,
    };
    assert_eq!(error(home.owner(propose(both))).0, Code::Invalid);
    let grant = Action::Delegate {
        name: "pixel".into(),
        mode: "read_only".into(),
        app: None,
        expires: None,
    };
    let (code, why) = error(home.owner(propose(grant)));
    assert_eq!(code, Code::Invalid);
    assert!(why.contains("own phone"), "{why}");
    // An agent may ask for one. Only the owner gets the picture.
    let asked = home.agent_does(pair_phone("tablet"));
    assert_eq!((asked.state, asked.told.is_none()), (State::Waiting, true));
    assert!(change(home.owner(approve(&asked, &[]))).told.is_some());
    assert!(home.change(asked.id).told.is_none());
}
#[test]
fn a_phone_is_only_paired_where_its_page_can_reach_the_box() {
    let other = |phone_page: Option<&str>| {
        let mut config = Config {
            relay: Some("https://relay.example.org".into()),
            ..Config::default()
        };
        if let Some(page) = phone_page {
            config.phone_page = page.into();
        }
        let dir = new_dir();
        let host = Arc::new(Simulated::with_pace(&Paths::inside(&dir), 0.0));
        let home = Home::configured(dir, host, config);
        home.knock();
        home
    };
    let (code, why) = error(other(None).owner(propose(pair_phone("pixel"))));
    assert!(code == Code::Invalid && why.contains("phone_page"), "{why}");
    let own = other(Some("https://phone.example.org/"));
    let told = change(own.owner(propose(pair_phone("pixel"))))
        .told
        .unwrap();
    assert!(
        told.steps[1]
            .copy
            .starts_with("https://phone.example.org/#pair=")
    );
}
#[test]
fn a_new_phone_needs_the_authenticator_too() {
    let home = Home::with_password();
    home.enroll();
    let pair = home.agent_does(pair_phone("pixel"));
    let mut request = approve(&pair, &[]);
    if let Request::Approve { owner_code, .. } = &mut request {
        *owner_code = Some(RECOVERY[0].into());
    }
    let token = home.joins(&change(home.owner(request)).told.unwrap());
    let key = Passkey::new();
    let sign_in = |code| home.sign_in_phone(&token, PASSWORD, code, &key.public());
    // The page tells by this that it has to ask for a code, and that the password was right.
    for code in ["", "wrong"] {
        assert_eq!(error(sign_in(code)).0, Code::Invalid);
    }
    assert_eq!(error(home.ask(&token, Request::Status)).0, Code::SignIn);
    assert_eq!(sign_in(RECOVERY[1]), Reply::Done);

    // From then on the finger stands for the code there, and only there.
    let waiting = home.agent_does(guarded());
    let review = waiting.preview.review.as_ref().unwrap();
    assert!(review.requires_totp);
    let bare = error(home.owner(approving(&waiting, Some(key.agrees(&waiting)))));
    assert_eq!(bare.0, Code::Invalid);
    assert_eq!(home.change(waiting.id).state, State::Waiting);
    let done = home.ask(&token, approving(&waiting, Some(key.agrees(&waiting))));
    assert_eq!(change(done).state, State::Done);
}

#[test]
fn a_serious_change_takes_the_owners_finger_on_that_change() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    let waiting = home.agent_does(guarded());
    let review = waiting.preview.review.clone().unwrap();
    assert_eq!(review.risk_tier, RiskTier::T3);
    let right = passkey::challenge(waiting.id, &review.digest);
    let said = |said: Said| Some(key.signs(&right, &said));
    let cut = {
        let mut signed = key.agrees(&waiting);
        signed.signature.truncate(20);
        signed
    };
    let swapped = {
        let mut signed = key.agrees(&waiting);
        signed.authenticator = BASE64URL_NOPAD.encode(&[0; 20]);
        signed
    };
    for (what, signed) in [
        ("nothing", None),
        (
            "another change",
            Some(key.signs(&passkey::challenge(waiting.id + 1, &review.digest), &RIGHT)),
        ),
        (
            "another review",
            Some(key.signs(&passkey::challenge(waiting.id, "other"), &RIGHT)),
        ),
        ("another passkey", Some(Passkey::new().agrees(&waiting))),
        (
            "a new passkey",
            said(Said {
                kind: "webauthn.create",
                ..RIGHT
            }),
        ),
        (
            "another page",
            said(Said {
                origin: "https://example.org",
                ..RIGHT
            }),
        ),
        (
            "another host",
            said(Said {
                host: "example.org",
                ..RIGHT
            }),
        ),
        (
            "a frame",
            said(Said {
                framed: true,
                ..RIGHT
            }),
        ),
        (
            "only a touch",
            said(Said {
                flags: 0b0001,
                ..RIGHT
            }),
        ),
        (
            "nobody there",
            said(Said {
                flags: 0b0100,
                ..RIGHT
            }),
        ),
        ("half a signature", Some(cut)),
        ("half a record", Some(swapped)),
    ] {
        let refused = error(home.ask(&token, approving(&waiting, signed)));
        assert_eq!(refused.0, Code::Invalid, "{what}: {}", refused.1);
        assert_eq!(home.change(waiting.id).state, State::Waiting, "{what}");
    }
    // An agent that got hold of the finger's work can't use it.
    let taken = home.agent(approving(&waiting, Some(key.agrees(&waiting))));
    assert_eq!(error(taken).0, Code::OwnerOnly);
    let done = home.ask(&token, approving(&waiting, Some(key.agrees(&waiting))));
    let done = change(done);
    assert_eq!(done.state, State::Done);
    assert!(
        done.steps[0]
            .text
            .contains("on their phone pixel, with their fingerprint")
    );
    // It counted once.
    let again = home.ask(&token, approving(&waiting, Some(key.agrees(&waiting))));
    assert!(matches!(again, Reply::Error(_)));
}
#[test]
fn what_the_owner_starts_on_the_phone_waits_for_their_finger_only_when_it_is_serious() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    home.owner_does(apply(NOTES));
    let from_phone = |action| home.ask(&token, propose(action));
    let app = || "notes".to_owned();
    let restart = home.follow(from_phone(Action::Restart { app: app() }));
    assert_eq!(restart.state, State::Done);
    let phone = Actor::Owner {
        phone: Some("pixel".into()),
    };
    assert_eq!(restart.by, phone);

    let shown = change(from_phone(show("notes", "session")));
    assert_eq!((shown.state, shown.told.is_none()), (State::Waiting, true));
    assert!(shown.preview.needs_approval[0].contains("fingerprint"));
    let bare = home.ask(&token, approving(&shown, None));
    assert_eq!(error(bare).0, Code::Invalid);
    let done = home.ask(&token, approving(&shown, Some(key.agrees(&shown))));
    assert_eq!(change(done).told.unwrap().text.len(), 32);

    // The same inside a plan.
    let plan = Action::Plan {
        actions: vec![Action::Stop { app: app() }, online("example.com")],
    };
    let one_app = error(from_phone(plan));
    assert!(one_app.1.contains("single step"), "{}", one_app.1);
    let plan = |action| Action::Plan {
        actions: vec![action],
    };
    let serious = change(from_phone(plan(online("example.com"))));
    assert_eq!(serious.state, State::Waiting);
    let done = home.ask(&token, approving(&serious, Some(key.agrees(&serious))));
    assert_eq!(home.follow(done).state, State::Done);
    let routine = home.follow(from_phone(plan(Action::Restart { app: app() })));
    assert_eq!(routine.state, State::Done);
}
#[test]
fn a_secret_typed_on_the_phone_counts_with_the_finger() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    let file = swap(
        NOTES,
        "session = { generate = 32 }",
        "session = { about = \"Any long word.\" }",
    );
    let typed = [("session", "typed on the phone")];
    let waiting = change(home.ask(&token, typing(apply(&file), &typed)));
    assert_eq!(waiting.state, State::Waiting);
    assert!(home.engine.store.app("notes").unwrap().is_none());
    let mut request = approving(&waiting, Some(key.agrees(&waiting)));
    if let Request::Approve { secrets, .. } = &mut request {
        *secrets = super::typed(&typed);
    }
    let done = home.follow(home.ask(&token, request));
    assert_eq!(done.state, State::Done, "{done:#?}");
    let app = home.engine.store.app("notes").unwrap().unwrap();
    assert_eq!(app.secrets["session"].value, "typed on the phone");
}

#[test]
fn a_phone_that_is_shut_out_decides_nothing_more() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    home.owner_does(apply(NOTES));
    let own = change(home.ask(&token, propose(show("notes", "session"))));
    let agents = home.agent_does(guarded());
    assert_eq!(home.owner_does(shut_out("pixel")).state, State::Done);
    assert_eq!(error(home.ask(&token, Request::Status)).0, Code::SignIn);
    let late = home.ask(&token, approving(&agents, Some(key.agrees(&agents))));
    assert_eq!(error(late).0, Code::SignIn);
    assert_eq!(home.change(own.id).state, State::Rejected);
    assert_eq!(home.change(agents.id).state, State::Waiting);
    // Another phone of that name begins from nothing.
    let told = change(home.owner(propose(pair_phone("pixel")))).told;
    let new = home.joins(&told.unwrap());
    assert_eq!(home.engine.store.passkey("pixel").unwrap(), None);
    for token in [&token, &new] {
        assert_eq!(error(home.ask(token, Request::Status)).0, Code::SignIn);
    }
}
#[test]
fn a_phone_can_shut_itself_out() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    let own = change(home.ask(&token, propose(shut_out("pixel"))));
    let done = home.ask(&token, approving(&own, Some(key.agrees(&own))));
    assert_eq!(change(done).state, State::Done);
    assert!(home.place("pixel").is_none());
}
#[test]
fn signing_out_and_a_new_password_leave_the_phone_paired() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    let is_in = || matches!(home.ask(&token, Request::Status), Reply::Status(_));
    let ends: [&dyn Fn(); 3] = [
        &|| assert_eq!(home.ask(&token, Request::SignOut), Reply::Done),
        &|| auth::set_password(&home.engine.store, PASSWORD).unwrap(),
        // Another device is lost, so the owner signs in again everywhere.
        &|| {
            let db = home.engine.store.db();
            db.execute(
                "insert into place (name, kind, token, added) values ('lost', 'device', 'x', ?1)",
                [now()],
            )
            .unwrap();
            drop(db);
            let action = Action::Emergency {
                mode: "lockdown".into(),
                device: Some("lost".into()),
            };
            let own = change(home.ask(&token, propose(action)));
            let done = home.ask(&token, approving(&own, Some(key.agrees(&own))));
            assert_eq!(change(done).state, State::Done);
        },
    ];
    for end in ends {
        assert!(is_in());
        end();
        assert!(!is_in());
        assert!(home.place("pixel").is_some());
        assert_eq!(
            home.sign_in_phone(&token, PASSWORD, "", &key.public()),
            Reply::Done
        );
    }
}
#[test]
fn cutting_off_agents_keeps_the_owners_phone_and_a_full_lockdown_does_not() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    let from_phone = |action| {
        let own = change(home.ask(&token, propose(action)));
        let done = home.ask(&token, approving(&own, Some(key.agrees(&own))));
        assert_eq!(change(done).state, State::Done);
    };
    home.engine
        .store
        .put_place("ana", &crate::store::Known::User(12345), 1)
        .unwrap();
    from_phone(Action::AgentGuard {
        mode: "revoke".into(),
    });
    assert!(home.place("ana").is_none() && home.place("pixel").is_some());
    assert!(matches!(
        home.ask(&token, Request::Status),
        Reply::Status(_)
    ));
    from_phone(Action::Emergency {
        mode: "lockdown".into(),
        device: None,
    });
    assert!(home.place("pixel").is_none());
}
#[test]
fn an_agent_gets_the_phones_link_while_there_is_a_phone() {
    let home = Home::with_password();
    home.owner_does(apply(NOTES));
    let asked = home.agent_does(show("notes", "session"));
    assert_eq!(asked.phone_link, None);
    assert_eq!(asked.where_to_decide(), asked.link);
    home.phone("pixel");
    let asked = home.change(asked.id);
    let link = format!("https://srikanth235.github.io/trine/#/changes/{}", asked.id);
    assert_eq!(asked.phone_link.as_ref(), Some(&link));
    let (code, why) = error(home.agent(approve(&asked, &[])));
    assert_eq!(code, Code::OwnerOnly);
    assert!(why.contains(&link) && why.contains(&asked.link), "{why}");
    home.owner_does(shut_out("pixel"));
    assert_eq!(home.change(asked.id).phone_link, None);
}
#[test]
fn a_code_makes_only_what_it_was_made_for() {
    assert!(places::kind(Some("pixel"), true, true, None).is_err());
    assert!(places::kind(None, false, true, None).is_err());
    assert!(places::kind(Some("pixel"), false, false, Some("sam")).is_err());
    let home = Home::with_password();
    for (name, phone, kind) in [
        ("pixel", true, PlaceKind::Phone),
        ("laptop", false, PlaceKind::Device),
    ] {
        let action = Action::Pair {
            name: Some(name.into()),
            cloud: false,
            phone,
            person: None,
        };
        let told = change(home.owner(propose(action))).told.unwrap();
        home.joins(&told);
        assert_eq!(home.place(name).unwrap().kind, kind);
    }
}

/// What the web server gets to hear.
fn web(home: &Home, token: &str, request: Request) -> Reply {
    let envelope = Envelope {
        token: token.into(),
        agent: None,
        request,
    };
    // SAFETY: it can't fail.
    home.engine.handle(envelope, unsafe { libc::geteuid() })
}
fn opens(home: &Home, token: &str) -> Option<(Option<String>, Vec<String>)> {
    let sample = WebSample::default();
    let Reply::Report { data } = web(home, "", Request::WebSample { sample }) else {
        panic!("the web server's rules")
    };
    let mut rules: Dispatch = serde_json::from_value(data).unwrap();
    let phone = rules.phones.remove(&auth::hash(token))?;
    Some((phone.person, phone.apps))
}
#[test]
fn the_owners_phone_opens_what_the_first_admin_opens() {
    let home = Home::with_password();
    home.owner_does(apply(&swap(NOTES, "\"notes\"", "\"diary\"")));
    people::install(&home, &people::asking("[\"admin\"]"));
    let told = change(home.owner(propose(pair_phone("pixel")))).told;
    let token = home.joins(&told.unwrap());
    // The code alone opens nothing.
    assert_eq!(opens(&home, &token), None);
    assert_eq!(error(web(&home, &token, Request::Vouch)).0, Code::SignIn);
    let key = Passkey::new().public();
    home.sign_in_phone(&token, PASSWORD, "", &key);
    // Nobody signs in with Trine's one sign-in yet.
    assert_eq!(opens(&home, &token), Some((None, vec!["diary".into()])));
    assert_eq!(error(web(&home, &token, Request::Vouch)).0, Code::NotFound);

    home.told(people::invite("zoe", None));
    home.told(people::invite("alex", Some(Role::Admin)));
    let (zoe, apps) = opens(&home, &token).unwrap();
    assert_eq!(apps, ["diary", "notes"]);
    let Reply::Token { token: once } = web(&home, &token, Request::Vouch) else {
        panic!("a token")
    };
    // A phone can't ask for that itself.
    assert_eq!(error(home.ask(&token, Request::Vouch)).0, Code::OwnerOnly);
    let enters = || {
        let body = json!({ "token": once }).to_string();
        let what = "POST /api/one-time-access-token";
        people::ask_pocket_id(&home, what, "", &body)
    };
    let said = enters();
    let cookie = said.split("Set-Cookie: ").nth(1).expect(&said);
    let cookie = cookie.split(';').next().unwrap();
    let hello = people::ask_pocket_id(&home, "GET /", cookie, "");
    assert!(hello.contains("Hello, Zoe"), "{hello}");
    assert!(enters().starts_with("HTTP/1.1 401"));

    // Who was there first may not be an admin any more.
    let role = Role::Member;
    let person = "zoe".into();
    home.owner_does(Action::SetRole { person, role });
    let (alex, _) = opens(&home, &token).unwrap();
    assert!(alex.is_some() && alex != zoe);
    assert_eq!(home.ask(&token, Request::SignOut), Reply::Done);
    assert_eq!(opens(&home, &token), None);
    assert_eq!(error(web(&home, &token, Request::Vouch)).0, Code::SignIn);
}
#[test]
fn a_phone_of_the_household_opens_that_persons_apps_and_nothing_else() {
    let dir = new_dir();
    let host = Arc::new(Simulated::with_pace(&Paths::inside(&dir), 0.0));
    let shows_apps = Config {
        phone_window: Some("https://apps.example.org".into()),
        ..Config::default()
    };
    let home = Home::configured(dir, host, shows_apps).given_a_password();
    home.owner_does(apply(&swap(NOTES, "\"notes\"", "\"diary\"")));
    people::install(&home, &people::asking("[\"admin\", \"member\"]"));
    home.told(people::invite("zoe", None));
    home.told(people::invite("sam", None));
    let phone_of = |person: &str| Action::Pair {
        name: Some("tablet".into()),
        cloud: false,
        phone: true,
        person: Some(person.into()),
    };
    // Trine's page for phones shows no apps unless it was made to.
    let (_, why) = error(Home::with_password().owner(propose(phone_of("sam"))));
    assert!(why.contains("phone_window"), "{why}");
    assert_eq!(
        error(home.owner(propose(phone_of("kim")))).0,
        Code::NotFound
    );
    // A code for the owner's own phone was there first, and was never used.
    home.told(pair_phone("tablet"));
    let told = change(home.owner(propose(phone_of("sam")))).told.unwrap();
    assert!(told.steps[0].about.contains("Sam's phone"), "{told:?}");
    let token = home.joins(&told);
    assert_eq!(home.place("tablet").unwrap().person.unwrap(), "sam");

    let (sam, apps) = opens(&home, &token).unwrap();
    assert_eq!(apps, ["notes"]);
    let shown = |home: &Home| match home.ask(&token, Request::Mine) {
        Reply::Mine { called, apps } => (called, apps),
        other => panic!("{other:?}"),
    };
    let notes = MyApp {
        name: "notes".into(),
        called: "Notes".into(),
    };
    assert_eq!(shown(&home), ("Sam".into(), vec![notes]));
    let Reply::Token { token: once } = web(&home, &token, Request::Vouch) else {
        panic!("a token")
    };
    let body = json!({ "token": once }).to_string();
    let said = people::ask_pocket_id(&home, "POST /api/one-time-access-token", "", &body);
    assert!(said.starts_with("HTTP/1.1 204"), "{said}");

    // It is nobody to the rest of Trine, and the owner's password makes no difference.
    let key = Passkey::new().public();
    for reply in [
        home.sign_in_phone(&token, PASSWORD, "", &key),
        home.ask(&token, Request::Status),
        home.ask(&token, Request::People),
        home.ask(&token, propose(Action::Backup)),
    ] {
        assert_eq!(error(reply).0, Code::SignIn);
    }
    let (_, owners) = home.phone("pixel");
    assert_eq!(error(home.ask(&owners, Request::Mine)).0, Code::SignIn);

    let role = Role::Viewer;
    let person = "sam".into();
    home.owner_does(Action::SetRole { person, role });
    assert_eq!(opens(&home, &token), Some((sam, vec![])));
    let person = "sam".into();
    home.owner_does(Action::RemovePerson { person });
    assert_eq!(home.place("tablet"), None);
    assert_eq!(opens(&home, &token), None);
    assert_eq!(error(home.ask(&token, Request::Mine)).0, Code::SignIn);
    assert!(home.place("pixel").is_some());
}
#[test]
fn who_is_here_is_known_while_pocket_id_is_down() {
    let home = Home::with_password();
    people::install(&home, &people::asking("[\"admin\"]"));
    home.told(people::invite("alex", None));
    let (_, token) = home.phone("pixel");
    let there = opens(&home, &token);
    home.owner_does(Action::Stop { app: PEOPLE.into() });
    assert_eq!(opens(&home, &token), there);
    assert_eq!(error(web(&home, &token, Request::Vouch)).0, Code::Invalid);
}

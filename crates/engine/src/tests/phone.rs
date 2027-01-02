//! The owner on a device of theirs: what makes it theirs, and what their finger has to be on. The
//! passkeys here are real ones in software, and sign what a browser would have them sign.
use super::*;
use crate::{auth, now, passkey, places};
use data_encoding::BASE64URL_NOPAD;
use ring::{
    rand::SystemRandom,
    signature::{
        ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair, RSA_PKCS1_SHA256, RSA_PKCS1_SHA512,
        RSA_PSS_SHA256, RsaEncoding, RsaKeyPair,
    },
};
use serde_json::json;
use sha2::{Digest, Sha256};
use trine_core::{
    api::{self, Actor, Joined, MyApp, Place, PlaceKind, RiskTier, Signed, Told, WebSample},
    code,
    gateway::Dispatch,
    manifest::{PEOPLE, Role},
};

const PASSWORD: &str = "synthetic owner password";
const RECOVERY: [&str; 3] = ["recovery-one", "recovery-two", "recovery-three"];

/// A secret key made with `openssl` for these tests, which opens nothing.
const RSA: &str = "\
    MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQC61uTcVOHfpNqGSW0Mv_DV6gzyvheruF7lVWK-c108\
    qJHZVZYpeKa4C9fVt4mk7XyFGT2fPQZHbBkHdz9FB3-QDAWnJzsvmBpC3zJaleuMCDvsUCjAA-S33YxCp_UaP9GCcPl7\
    Ovg6tGn3nP1L9015M6OArKJ5cHZ6GZP61mBjXyXcFMRQ0ugsPPAbgrX6NKnflW6NtTqmLM0vmQLuiDQuBjElnFs9_GHX\
    jT4GkePuNxUl4kEEvL5deAcsYSAEevqJjiTivX-9UkmzzxkL4JiXNoJPXtaGLiaBDoSV4nHeaxnjFUfixYa6_9eRfBqr\
    32YR5Ba-xITcqYZYtvam4LNnAgMBAAECggEARcjJxjm1-7A5Jnr6Tg7KxzsaBvhVIwBEAWg472VrZ6KWhxRed7Lmokta\
    HCrnMEC7h4L77yP92mNXneA-M2wviv_ShLI0evxWoq92wTrJtY3Fw-fUsJNDtCD9qE_PTjST7iKALDTETjjgc2mheeQu\
    fZx57y-Lp8wHlGdFTCUR70sQAuXXefk7QWjU0W9xslyr1m87t6BFk_hF07O-ukoQBuAhpCx22EdLV5q5ru5Njo8jAwr8\
    D0Rwc6B2cZwyk0IImc9lttWHc6NzXw7z1b5QD_aHQPhtVdvjpkQwijFvjYJoKL_CEqDa8zm9yt40Lvq480hNkwOqoh2K\
    A6iun1tfMQKBgQD1i81l0RFkKU0Ly3xSdIyz5WNk_B04qNGg8NoYmXbuz15X72PBFqx256DFqt4mEimgESh9hqzSf814\
    ne2GkvLuGOyLND2L52ZNiUvtpw-FNrPGI43reP_d9dMckpfHY9hJWPSwK6F8v_qPQEdLU-4oA7iRwBQ5TA8Whep3xSXI\
    hQKBgQDCyz_18C0Og_NclMEvMMBOTBLD6DBvt2Ql8w10Bt9W417oCeBit2f512iY-JPsE5mlVYE8LezIvvjI5Hm0g_Pl\
    lAsWosX_6c3gEc5rKWQEkKej7xPDzwY7ovln0hMn0qzcAsFJkP_2RrCvPfvdEs2UgRLO0TPi1kZvDtKUV4iF-wKBgQDA\
    ubVCmCEtW5lki5eN5HrXbFFiXtvUr_SxfLnCGxoVgN_M51GFqXU-crlmzKFGgnT3dOAx_jXBlpxAcryPJuHT7e4jqKIy\
    IDLU4tGcu8Zbyb664wcubi9uGNdVkt3cm0qU72RGrkg28TwJmesbfcns0Fba10dIXaFuDTgmP7BTPQKBgQCSN9MZH2IS\
    5UVGF3szmxqfK0diuuWw1i5ctidBEu-O3zmcX92I_DcWOXWQbfdLXCMXEiniLG7y-TbyRV59_BaWHBx-r0yFHtGlAni5\
    w-YJ7zOHQKzLbJk3Jsyj-_LZD7ElrQO93xPjn4h84sAuYDDk6kZd7HdQLJvOPYggRdx7BQKBgA9tHgpWgOSClqnE8wtD\
    uAbNWa927LuAizfzmIedh31lKWAGLDFKX3t5thDMeVvv8clvCAlq3XgRgUG9fw4FPBjCgSmWCiiHnVrRHZqRPGvvMzp6\
    ocfsAL4e-f1_nljFp8p8h4YOjxwnQRPE5LV5O7ewsyTu6GI_SAnqBpawCGHU";
/// The public half of another.
const ANOTHER_RSA: &str = "\
    MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEApw2MaBBixD8GBp6VcKxoG8wujH0X-BVNW9Sl6pYiQ-8olcHn\
    EqlX0bOZWCvfkfNaShWBGPgtMNnmjXOD2XpnpsCq2QIPEpYL1w-Y7jyTRxOnGjVcIpV4MxsiOFrGsAhSstb3jNBv0s4W\
    1D1ly8yUKi0-_ApB4xQVXABhhp0dqe53PpSMOnU31jyRAN7TLcIw3HMv4rzpBF8zx00gPOTKMatWnQ67qbfEGdP9oO-O\
    EoBUklU5ocvCAPuZs43U8FBreJySgVHVTuG7j1biHiyD3PyQahqTHyDMfQQ_AqvUHbO5J9JODd5D8TxIwktUxU59zOjq\
    E_ceCblp3Yo82WjadwIDAQAB";

enum Passkey {
    P256(EcdsaKeyPair),
    Rsa(RsaKeyPair, &'static dyn RsaEncoding),
}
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
        Self::P256(EcdsaKeyPair::from_pkcs8(how, key.as_ref(), &random).unwrap())
    }
    /// What Windows makes, when it signs in this way.
    fn rsa(how: &'static dyn RsaEncoding) -> Self {
        let key = BASE64URL_NOPAD.decode(RSA.as_bytes()).unwrap();
        Self::Rsa(RsaKeyPair::from_pkcs8(&key).unwrap(), how)
    }
    fn public(&self) -> String {
        match self {
            Self::P256(key) => {
                let start = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE";
                let point = key.public_key().as_ref();
                format!("{start}{}", BASE64URL_NOPAD.encode(&point[1..]))
            }
            Self::Rsa(key, _) => {
                let numbers = key.public_key().as_ref();
                BASE64URL_NOPAD.encode(&rsa_public(&RSA_KIND, numbers))
            }
        }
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
        let random = SystemRandom::new();
        let signature = match self {
            Self::P256(key) => key.sign(&random, &message).unwrap().as_ref().to_vec(),
            Self::Rsa(key, how) => {
                let mut signature = vec![0; key.public().modulus_len()];
                key.sign(*how, &random, &message, &mut signature).unwrap();
                signature
            }
        };
        Signed {
            client: BASE64URL_NOPAD.encode(client.as_bytes()),
            authenticator: BASE64URL_NOPAD.encode(&authenticator),
            signature: BASE64URL_NOPAD.encode(&signature),
        }
    }
    fn agrees(&self, change: &Change) -> Signed {
        let digest = &change.preview.review.as_ref().unwrap().digest;
        self.signs(&passkey::challenge(change.id, digest), &RIGHT)
    }
}
/// An RSA key's kind, as its public half begins with it.
const RSA_KIND: [u8; 15] = [
    0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
];
/// One part of a key, in as few bytes as it takes.
fn part(kind: u8, holds: &[&[u8]]) -> Vec<u8> {
    let holds = holds.concat();
    let length = holds.len().to_be_bytes();
    let length = &length[length.iter().take_while(|byte| **byte == 0).count()..];
    let many = 0x80 | u8::try_from(length.len()).unwrap();
    let start = match holds.len() {
        ..0x80 => vec![kind, length.first().copied().unwrap_or(0)],
        _ => [&[kind, many], length].concat(),
    };
    [start, holds].concat()
}
fn rsa_public(kind: &[u8], numbers: &[u8]) -> Vec<u8> {
    part(0x30, &[kind, &part(0x03, &[&[0], numbers])])
}
fn rsa_numbers(modulus: &[u8], exponent: &[u8]) -> Vec<u8> {
    part(0x30, &[&part(0x02, &[modulus]), &part(0x02, &[exponent])])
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
    fn tries(&self, told: &Told, passkey: Option<&str>) -> Reply {
        let request = Request::Join {
            code: told.text.strip_suffix("BOX").unwrap().into(),
            name: None,
            passkey: passkey.map(Into::into),
        };
        self.ask("", request)
    }
    fn joins(&self, told: &Told, passkey: Option<&str>) -> String {
        match self.tries(told, passkey) {
            Reply::Joined(Joined { token, .. }) => token,
            other => panic!("{other:?}"),
        }
    }
    /// After a new password. Before that the code was enough.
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
        let key = Passkey::new();
        let token = self.phone_with(name, &key.public());
        (key, token)
    }
    fn phone_with(&self, name: &str, key: &str) -> String {
        let told = change(self.owner(propose(pair_phone(name)))).told;
        self.joins(&told.unwrap(), Some(key))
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
fn the_first_device_is_the_owners_when_root_tries_trine_out() {
    let home = Home::new();
    home.knock();
    let root = |home: &Home| home.as_user(0, "claude", Request::Status);
    let try_out = |from| {
        let envelope = Envelope {
            token: String::new(),
            agent: Some("claude".into()),
            request: Request::TryOut,
        };
        home.engine.handle(envelope, from)
    };
    let told = || match try_out(0) {
        Reply::Told(told) => told,
        other => panic!("{other:?}"),
    };
    assert_eq!(error(try_out(65534)).1, "Run this as root on the server.");
    assert_eq!(error(root(&home)).0, Code::SignIn);
    // Nobody was quick enough, so there is a second code.
    let (late, first) = (told(), told());
    assert!(!first.qr.is_empty() && first.steps[0].copy.len() == "KWM-TRQ-XPD".len());
    let key = Passkey::new().public();
    assert_eq!(error(home.tries(&late, Some(&key))).0, Code::SignIn);
    let is_owner = |token: &str| match home.ask(token, Request::Status) {
        Reply::Status(seen) => seen.you.is_owner(),
        _ => false,
    };
    let lost = home.joins(&first, Some(&key));
    assert!(is_owner(&lost));
    // Root is an agent here.
    let Reply::Status(seen) = root(&home) else {
        panic!("root isn't let in")
    };
    assert!(!seen.you.is_owner());

    // That device is gone, and another takes its place.
    let token = home.joins(&told(), Some(&key));
    assert!(is_owner(&token) && !is_owner(&lost));

    // A first password shuts out nobody. From then on it takes the owner to let anyone in.
    let code = crate::setup_code(&Paths::inside(&home.dir)).unwrap();
    let password = PASSWORD.into();
    let set = home.ask("", Request::SetUp { code, password });
    assert!(matches!(set, Reply::Token { .. }), "{set:?}");
    assert!(is_owner(&token));
    assert!(error(try_out(0)).1.contains("set up already"));
}
#[test]
fn whoever_uses_a_phones_code_is_the_owner_there() {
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
    let about = &told.steps[0].about;
    assert!(about.contains(" srikanth235.github.io/trine "));
    assert!(about.contains("gets in as you"));
    let code = code::read(&told.steps[0].copy).unwrap();
    let rooms = |at: i64| home.engine.store.door(at, 0).unwrap().rooms;
    let meeting = [0, code::SECONDS]
        .map(|ago| code::meeting(&code, now() - ago))
        .into_iter()
        .find(|meeting| told.text.starts_with(&meeting.secret))
        .expect("the code and the picture come to the same");
    assert_eq!(rooms(now()), [auth::hex(&meeting.room)]);
    assert!(rooms(now() + code::SECONDS).is_empty());

    // An agent that got hold of it can't use it, and doesn't use it up.
    let (_, why) = error(home.tries(&told, None));
    assert!(why.contains("isn't for an agent"), "{why}");
    let unknown = home.tries(&told, Some("MIIBIjANBgkqhkiG"));
    assert_eq!(error(unknown).0, Code::Invalid);
    assert!(home.place("pixel").is_none());

    let key = Passkey::new().public();
    let token = home.joins(&told, Some(&key));
    assert!(rooms(now()).is_empty());
    assert_eq!(home.place("pixel").unwrap().kind, PlaceKind::Phone);
    assert_eq!(error(home.tries(&told, Some(&key))).0, Code::SignIn);
    let Reply::Status(seen) = home.ask(&token, Request::Status) else {
        panic!("not signed in");
    };
    assert_eq!(
        (seen.you.phone(), seen.you.is_owner()),
        (Some("pixel"), true)
    );
    assert!(home.place("pixel").unwrap().last_seen.is_some());

    // No agent passes for the owner with what it got.
    let agent = Envelope {
        token: token.clone(),
        agent: Some("claude".into()),
        request: Request::Status,
    };
    assert_eq!(error(home.engine.handle(agent, 1000)).0, Code::SignIn);
}
#[test]
fn a_code_for_agents_makes_nobody_the_owner() {
    let home = Home::with_password();
    let key = Passkey::new().public();
    let told = change(home.owner(propose(Action::Pair {
        name: Some("laptop".into()),
        cloud: false,
        phone: false,
        person: None,
    })))
    .told
    .unwrap();
    assert!(told.qr.is_empty());
    let (_, why) = error(home.tries(&told, Some(&key)));
    assert!(why.contains("Connect a device"), "{why}");
    let laptop = home.joins(&told, None);
    // Nor does what it gives, even with the password.
    for token in [laptop.as_str(), home.agent.as_str(), "", "wrong"] {
        let refused = home.sign_in_phone(token, PASSWORD, "", &key);
        assert_eq!(error(refused).0, Code::SignIn, "{token}");
    }
}
#[test]
fn a_chat_that_the_owner_connects_on_their_phone_waits_for_nothing() {
    let home = Home::with_password();
    let (_, token) = home.phone("pixel");
    let pair = |name: Option<&str>| Action::Pair {
        name: name.map(Into::into),
        cloud: false,
        phone: false,
        person: None,
    };
    let told = change(home.ask(&token, propose(pair(None)))).told.unwrap();
    assert!(told.text.contains(" join "), "{}", told.text);
    // A computer waits for the finger there, and a chat that an agent asks for waits for the owner.
    let computer = change(home.ask(&token, propose(pair(Some("laptop")))));
    let agents = home.agent_does(pair(None));
    for waiting in [computer, agents] {
        assert_eq!((waiting.state, waiting.told), (State::Waiting, None));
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
    assert!(why.contains("own device"), "{why}");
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
    let with = |code: &str| {
        let mut request = approve(&pair, &[]);
        if let Request::Approve { owner_code, .. } = &mut request {
            *owner_code = Some(code.into());
        }
        home.owner(request)
    };
    assert_eq!(error(with("wrong")).0, Code::Invalid);
    let told = change(with(RECOVERY[0])).told.unwrap();
    let key = Passkey::new();
    let token = home.joins(&told, Some(&key.public()));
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
            .contains("on their device pixel, with their fingerprint, face or screen lock")
    );
    // It counted once.
    let again = home.ask(&token, approving(&waiting, Some(key.agrees(&waiting))));
    assert!(matches!(again, Reply::Error(_)));
}
#[test]
fn a_computer_with_windows_signs_with_its_own_kind_of_passkey() {
    let home = Home::with_password();
    let key = Passkey::rsa(&RSA_PKCS1_SHA256);
    let token = home.phone_with("desktop", &key.public());
    let other = home.phone_with("laptop", ANOTHER_RSA);
    let (phones, phone) = home.phone("pixel");
    let waiting = home.agent_does(guarded());
    let digest = &waiting.preview.review.as_ref().unwrap().digest;
    let right = passkey::challenge(waiting.id, digest);
    let touched = Said {
        flags: 0b0001,
        ..RIGHT
    };
    let mut cut = key.agrees(&waiting);
    cut.signature.truncate(340);
    for (what, token, signed) in [
        ("another key", &other, key.agrees(&waiting)),
        ("a phone's kind of key", &token, phones.agrees(&waiting)),
        ("this kind on a phone", &phone, key.agrees(&waiting)),
        (
            "other padding",
            &token,
            Passkey::rsa(&RSA_PSS_SHA256).agrees(&waiting),
        ),
        (
            "another hash",
            &token,
            Passkey::rsa(&RSA_PKCS1_SHA512).agrees(&waiting),
        ),
        ("only a touch", &token, key.signs(&right, &touched)),
        ("part of a signature", &token, cut),
    ] {
        let refused = error(home.ask(token, approving(&waiting, Some(signed))));
        assert_eq!(refused.0, Code::Invalid, "{what}: {}", refused.1);
        assert_eq!(home.change(waiting.id).state, State::Waiting, "{what}");
    }
    let done = home.ask(&token, approving(&waiting, Some(key.agrees(&waiting))));
    assert_eq!(change(done).state, State::Done);
}
#[test]
fn a_passkey_has_to_be_of_a_kind_that_trine_knows_to_the_last_byte() {
    let modulus = |bytes: usize| [&[0][..], &vec![0xff; bytes]].concat();
    let usual: &[u8] = &[1, 0, 1];
    let rsa = |modulus: &[u8], exponent| rsa_public(&RSA_KIND, &rsa_numbers(modulus, exponent));
    let known = |key: &[u8]| passkey::key(&BASE64URL_NOPAD.encode(key)).is_some();
    for bytes in [256, 384, 512] {
        assert!(known(&rsa(&modulus(bytes), usual)), "{bytes}");
    }
    let good = rsa_numbers(&modulus(256), usual);
    let kind = |change: fn(&mut Vec<u8>)| {
        let mut kind = RSA_KIND.to_vec();
        change(&mut kind);
        rsa_public(&kind, &good)
    };
    // A length in more bytes than it takes.
    let mut long = rsa_public(&RSA_KIND, &good);
    long.splice(1..2, [0x83, 0]);
    let mut even = modulus(256);
    even[256] = 0xfe;
    let mut low = modulus(256);
    low[1] = 0x7f;
    for (what, key) in [
        ("nothing", vec![]),
        ("1024 bits", rsa(&modulus(128), usual)),
        ("2040 bits", rsa(&modulus(255), usual)),
        ("2047 bits", rsa(&low[1..], usual)),
        ("2047 bits with a 0 before", rsa(&low, usual)),
        ("more than 4096 bits", rsa(&modulus(513), usual)),
        ("a negative modulus", rsa(&modulus(256)[1..], usual)),
        (
            "two zeros before the modulus",
            rsa(&[&[0], &modulus(256)[..]].concat(), usual),
        ),
        ("an even modulus", rsa(&even, usual)),
        ("exponent 1", rsa(&modulus(256), &[1])),
        ("exponent 3", rsa(&modulus(256), &[3])),
        (
            "an exponent with a 0 before",
            rsa(&modulus(256), &[0, 1, 0, 1]),
        ),
        (
            "no exponent",
            rsa_public(&RSA_KIND, &part(0x30, &[&part(2, &[&modulus(256)])])),
        ),
        (
            "something after the key",
            [&rsa(&modulus(256), usual)[..], &[0]].concat(),
        ),
        ("less than the key", {
            let whole = rsa(&modulus(256), usual);
            whole[..whole.len() - 1].to_vec()
        }),
        (
            "something after the numbers",
            rsa_public(&RSA_KIND, &[&good[..], &[0]].concat()),
        ),
        ("a third number", {
            let three = [modulus(256), usual.to_vec(), usual.to_vec()].map(|n| part(2, &[&n]));
            rsa_public(&RSA_KIND, &part(0x30, &[&three.concat()]))
        }),
        (
            "unused bits",
            part(0x30, &[&RSA_KIND, &part(3, &[&[1], &good])]),
        ),
        ("a long length", long),
        ("only for PSS", kind(|kind| kind[12] = 10)),
        ("with SHA-256 in its name", kind(|kind| kind[12] = 11)),
        (
            "no parameters",
            kind(|kind| {
                kind.truncate(13);
                kind[1] = 11;
            }),
        ),
        (
            "an edwards key",
            part(
                0x30,
                &[&[0x30, 5, 6, 3, 0x2b, 0x65, 0x70], &part(3, &[&[0; 33]])],
            ),
        ),
    ] {
        assert!(!known(&key), "{what}");
    }
    let phones = Passkey::new().public();
    assert!(passkey::key(&phones).is_some());
    assert!(passkey::key(&(phones + "AAAA")).is_none());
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
fn a_phone_whose_owner_signs_out_is_off_the_list() {
    let home = Home::with_password();
    let (_, token) = home.phone("pixel");
    let browser = auth::new_session(&home.engine.store).unwrap();
    assert_eq!(home.ask(&browser, Request::SignOut), Reply::Done);
    assert!(home.place("pixel").is_some());
    assert_eq!(home.ask(&token, Request::SignOut), Reply::Done);
    assert!(home.place("pixel").is_none());
    assert_eq!(error(home.ask(&token, Request::Status)).0, Code::SignIn);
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
    // Another phone of that name changes nothing for this one.
    let (new, _) = home.phone("pixel");
    let passkey = home.engine.store.passkey("pixel").unwrap();
    assert_eq!(passkey, Some(new.public()));
    assert_eq!(error(home.ask(&token, Request::Status)).0, Code::SignIn);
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
fn a_new_password_asks_for_it_on_the_phone_which_stays_connected() {
    let home = Home::with_password();
    let (key, token) = home.phone("pixel");
    let is_in = || matches!(home.ask(&token, Request::Status), Reply::Status(_));
    let ends: [&dyn Fn(); 2] = [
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
        let sign_in = |password| home.sign_in_phone(&token, password, "", &key.public());
        assert_eq!(error(sign_in("a guess")).0, Code::SignIn);
        assert!(!is_in());
        assert_eq!(sign_in(PASSWORD), Reply::Done);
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
    // The page there asks for the new password, and then shows the change.
    home.phone("tablet");
    auth::set_password(&home.engine.store, PASSWORD).unwrap();
    assert_eq!(home.change(asked.id).phone_link, Some(link));
}
#[test]
fn a_code_makes_only_what_it_was_made_for() {
    assert!(places::kind(Some("pixel"), true, true, None).is_err());
    assert!(places::kind(None, false, true, None).is_err());
    assert!(places::kind(Some("pixel"), false, false, Some("sam")).is_err());
    let home = Home::with_password();
    let key = Passkey::new().public();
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
        home.joins(&told, phone.then_some(key.as_str()));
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
    let (_, token) = home.phone("pixel");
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
    // With a new password the phone opens nothing until the owner signs in there.
    auth::set_password(&home.engine.store, PASSWORD).unwrap();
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
    assert!(
        told.steps[0].about.contains("Sam's phone or tablet"),
        "{told:?}"
    );
    let key = Passkey::new().public();
    let token = home.joins(&told, Some(&key));
    assert_eq!(home.place("tablet").unwrap().person.unwrap(), "sam");
    assert!(!home.engine.store.has_phone().unwrap());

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

#[test]
fn a_device_is_called_what_its_name_says() {
    for (name, called) in [
        ("device", "their device"),
        ("device-2", "their device 2"),
        ("tablet", "their tablet"),
        ("pixel", "their device pixel"),
    ] {
        assert_eq!(api::their_phone(name), called);
    }
}

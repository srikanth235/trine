//! From where agents are let in: the box's users, known by their number, and paired computers and chat
//! apps, known by a token. They get it for a code that works once, and bring both through the door. A
//! device that is connected for a person gets in the same way. No agent uses it.
use crate::{
    auth,
    engine::{Answer, Engine, NEWS, fail, internal, lock},
    factor::qr,
    now, passkey,
    store::Known,
    text::clean,
};
use std::{
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    api::{Actor, Code, Failure, Joined, Place, PlaceKind, Reply, ToDo, Told},
    code,
    manifest::is_name,
    paths::DOOR,
};

/// Nobody guesses either.
const CODE_LETTERS: usize = 24;
const TOKEN_LETTERS: usize = 48;
/// More can go behind what a chat's app calls itself.
const LONGEST_APP: usize = 24;
const UNKNOWN_PASSKEY: &str = "This device's passkey is of a kind that Trine doesn't know.";
/// What the owner's first device is called, as it can't be asked.
const FIRST: &str = "device";
/// On a computer without Trine. It takes a command of `trine` to run there.
const INSTALL: &str = "curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sh -s --";

/// Where devices find the door, and when it last asked.
pub(crate) struct At {
    id: String,
    seen: Instant,
}

pub(crate) fn kind(
    name: Option<&str>,
    cloud: bool,
    phone: bool,
    person: Option<&str>,
) -> Result<PlaceKind, Failure> {
    if name.is_none() {
        if cloud || phone || person.is_some() {
            return fail(Code::Invalid, "Say what to call it, such as `phone`.");
        }
        return Ok(PlaceKind::Chat);
    }
    match (cloud, phone) {
        (true, true) => fail(
            Code::Invalid,
            "Choose `cloud` for cloud sessions or `phone` for a person's device, not both.",
        ),
        (_, false) if person.is_some() => fail(
            Code::Invalid,
            "`person` says whose device it is, so it needs `phone`.",
        ),
        (true, _) => Ok(PlaceKind::Cloud),
        (_, true) => Ok(PlaceKind::Phone),
        _ => Ok(PlaceKind::Device),
    }
}

impl Engine {
    /// Lets in whatever runs as this user of the box.
    pub(crate) fn let_in(&self, uid: u32) -> Answer {
        if uid == 0 && !self.simulated {
            return fail(
                Code::Invalid,
                "Agents don't run as root. Do this as the user yours run as, without sudo.",
            );
        }
        self.let_user_in(uid)
    }
    fn let_user_in(&self, uid: u32) -> Answer {
        let Some(user) = auth::user_name(uid) else {
            return fail(Code::Invalid, "The user you run as has no name here.");
        };
        let there = self.store.place(&user).map_err(internal)?;
        if there.is_some_and(|place| place.kind != PlaceKind::User) {
            return fail(
                Code::Invalid,
                format!(
                    "Something else is connected as `{user}` already. Disconnect it first, and connect it again under another name."
                ),
            );
        }
        self.store
            .put_place(&user, &Known::User(uid), now())
            .map_err(internal)?;
        Ok(Reply::Done)
    }

    /// Root has everything here already, so it needs no code. Once there is a password, only its owner lets
    /// anyone in.
    pub(crate) fn try_out(&self, from: u32) -> Answer {
        // SAFETY: it can't fail.
        let itself = self.simulated && from == unsafe { libc::geteuid() };
        if from != 0 && !itself {
            return fail(Code::Invalid, "Run this as root on the server.");
        }
        if auth::has_password(&self.store).map_err(internal)? {
            return fail(
                Code::Invalid,
                "This server is set up already. Its owner connects another device in the dashboard under Agents, or with `trine pair NAME --phone --owner`.",
            );
        }
        // From an earlier try. Root could take the server over anyway, and that device may be gone.
        self.store.remove_place(FIRST).map_err(internal)?;
        let told = self.pair(FIRST, PlaceKind::Phone, None)?;
        self.let_user_in(from)?;
        Ok(Reply::Told(told))
    }

    pub(crate) fn may_pair(&self, name: &str, kind: PlaceKind) -> Result<String, Failure> {
        if kind != PlaceKind::Chat && !is_name(name) {
            return fail(
                Code::Invalid,
                "Use up to 32 lowercase letters, digits and dashes for the name, starting with a letter.",
            );
        }
        if self.store.place(name).map_err(internal)?.is_some() {
            return fail(
                Code::Invalid,
                format!(
                    "`{name}` is connected already. Disconnect it first, or choose another name."
                ),
            );
        }
        if kind == PlaceKind::Phone && !self.config().phone_page_reaches_box() {
            return fail(
                Code::Invalid,
                "Trine's page for connected devices can't use a relay of your own. Put a copy of the page somewhere and name it as `phone_page` in the server's settings: docs/access.md tells how.",
            );
        }
        // It asks again all the time. Just after a start it may not have asked yet.
        let patience = Instant::now() + Duration::from_secs(5);
        loop {
            match &*lock(&self.door) {
                Some(at) if at.seen.elapsed() < NEWS + Duration::from_secs(5) => {
                    return Ok(at.id.clone());
                }
                None if Instant::now() < patience => {}
                _ => {
                    return fail(
                        Code::Internal,
                        "The part of Trine that lets devices in doesn't run. On the server, `trine doctor` tells more.",
                    );
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    /// The code, or the key for cloud sessions. Both end with where to find this box.
    pub(crate) fn pair(
        &self,
        name: &str,
        kind: PlaceKind,
        person: Option<&str>,
    ) -> Result<Told, Failure> {
        let at = self.may_pair(name, kind)?;
        let person = self.whose(person)?;
        let secret = |letters| auth::random_text(letters).map_err(internal);
        let step = |about: &str, copy: String| ToDo {
            about: about.into(),
            copy,
        };
        if kind != PlaceKind::Cloud {
            let made = now();
            // The page for connected devices takes a code that is typed. The others are copied.
            let typed = match kind {
                PlaceKind::Phone => {
                    Some(auth::random_of(code::LETTERS, code::LENGTH).map_err(internal)?)
                }
                _ => None,
            };
            let (secret, room) = match &typed {
                Some(typed) => {
                    let meeting = code::meeting(typed, made);
                    (meeting.secret, Some(auth::hex(&meeting.room)))
                }
                None => (secret(CODE_LETTERS)?, None),
            };
            let whose = person.as_ref().map(|person| person.name.as_str());
            self.store.belongs(name, whose).map_err(internal)?;
            self.store
                .invite(
                    name,
                    kind,
                    &auth::hash(&secret),
                    room.as_deref(),
                    made + code::SECONDS,
                )
                .map_err(internal)?;
            let text = secret + &at;
            if kind == PlaceKind::Chat {
                // The chat has to do it with what is in here: apps take what a web page tells them to
                // do for somebody else's words.
                let message = format!(
                    "Connect to my home server with Trine, then tell me how it’s doing. To connect, run this with your own name, claude, chatgpt or grok, in place of NAME:\n\n{INSTALL} join {text} --as NAME"
                );
                let about = "Paste this in a new chat in your Claude, ChatGPT or Grok app. It works once, for ten minutes.";
                return Ok(Told {
                    steps: vec![step(about, message.clone())],
                    text: message,
                    qr: vec![],
                });
            }
            if let Some(typed) = typed {
                let config = self.config();
                let link = config.phone_pair_url(&text);
                let qr = qr(&link)?;
                let page = config.phone_page_typed();
                let (about, other) = match person {
                    None => (
                        format!(
                            "Point the camera of your phone or tablet at the picture. Or open {page} on the device, such as a computer, and type this. It works once, for ten minutes. Whoever uses it gets in as you, so give it to nobody else."
                        ),
                        "Or open this link there.",
                    ),
                    Some(person) => (
                        format!(
                            "Point the camera of {}'s phone or tablet at the picture. Or open {page} on the device, such as a computer, and type this. It works once, for ten minutes.",
                            person.title
                        ),
                        "Or send them this link. Give it to nobody else.",
                    ),
                };
                let steps = vec![step(&about, code::shown(&typed)), step(other, link)];
                return Ok(Told { text, steps, qr });
            }
            let steps = vec![
                step(
                    "Run this on the other computer, as the user your agents run as. The code works once, for ten minutes.",
                    format!("{INSTALL} join {text}"),
                ),
                step(
                    "If it has the `trine` command already, this is enough.",
                    format!("trine join {text}"),
                ),
            ];
            return Ok(Told {
                text,
                steps,
                qr: vec![],
            });
        }
        let key = secret(TOKEN_LETTERS)?;
        let tokens = vec![auth::hash(&key)];
        self.store
            .put_place(name, &Known::Device { tokens, kind }, now())
            .map_err(internal)?;
        let text = key + &at;
        let config = self.config();
        let relays = match config.relay.as_deref() {
            Some(url) => url
                .split(['/', ':'])
                .find(|part| part.contains('.'))
                .unwrap_or(url),
            None => "*.iroh.link",
        };
        let steps = vec![
            step(
                "In the settings of your cloud environment, add this variable. The key works until you disconnect it.",
                format!("TRINE_KEY={text}"),
            ),
            step(
                "Put this in the environment's setup script. It teaches the agents there to use Trine.",
                format!("{INSTALL} connect-agents"),
            ),
            step(
                "Let its network reach this, besides what it reaches now.",
                relays.into(),
            ),
        ];
        Ok(Told {
            text,
            steps,
            qr: vec![],
        })
    }
    pub(crate) fn join(&self, code: &str, app: Option<&str>, passkey: Option<&str>) -> Answer {
        let code = auth::hash(code);
        if let Some(device) = self.store.invited(&code, now()).map_err(internal)?
            && device != passkey.is_some()
        {
            // It still works for whom it is meant.
            return fail(
                Code::Invalid,
                if device {
                    "That code connects a person's own phone, tablet or computer, in its browser. It isn't for an agent. To connect a chat, the owner opens Trine and chooses the chat's app under Agents."
                } else {
                    "That code is for agents. To connect this device, get one in Trine under Agents, with Connect a device."
                },
            );
        }
        if passkey.is_some_and(|passkey| passkey::key(passkey).is_none()) {
            return fail(Code::Invalid, UNKNOWN_PASSKEY);
        }
        let token = auth::random_text(TOKEN_LETTERS).map_err(internal)?;
        let app = app.filter(|app| is_name(app) && app.len() <= LONGEST_APP);
        let joined = self.store.join(
            &code,
            app.unwrap_or("chat"),
            &auth::hash(&token),
            passkey,
            now(),
        );
        match joined.map_err(internal)? {
            Some(name) => Ok(Reply::Joined(Joined { name, token })),
            None => fail(
                Code::SignIn,
                "That code was used already, or its ten minutes are over. The owner gets a new one in the dashboard under Agents, or with `trine pair` on the server.",
            ),
        }
    }

    /// The device with this token is the owner's again, after the password changed or a lockdown. What it signs
    /// with its passkey stands for their finger, so this takes all that they sign in with.
    pub(crate) fn sign_in_phone(
        &self,
        token: &str,
        password: &str,
        owner_code: Option<&str>,
        passkey: &str,
        from: u32,
    ) -> Answer {
        let hash = auth::hash(token);
        let shown = |(place, known): &(Place, Known)| {
            place.kind == PlaceKind::Phone
                && place.person.is_none()
                && matches!(known, Known::Device { tokens, .. } if tokens.iter().any(|t| auth::same(t, &hash)))
        };
        let places = self.store.places().map_err(internal)?;
        let Some((phone, _)) = places.into_iter().find(shown) else {
            return fail(Code::SignIn, "Your server doesn't know this device.");
        };
        if passkey::key(passkey).is_none() {
            return fail(Code::Invalid, UNKNOWN_PASSKEY);
        }
        let right = self
            .attempts
            .attempt(from, || auth::is_password(&self.store, password))
            .or_else(|e| fail(Code::SignIn, e))?;
        if !right {
            return fail(Code::SignIn, "That isn't the password.");
        }
        if self.factor_enabled()? {
            self.verify_owner_code(owner_code)?;
        }
        match self.store.own_phone(&phone.name, passkey) {
            Ok(true) => Ok(Reply::Done),
            Ok(false) => fail(Code::SignIn, "Your server doesn't know this device."),
            Err(e) => Err(internal(e)),
        }
    }

    pub(crate) fn is_let_in(&self, name: &str) -> Result<(), Failure> {
        match self.store.place(name).map_err(internal)? {
            Some(_) => Ok(()),
            None => {
                let name = clean(name, 40);
                fail(
                    Code::NotFound,
                    format!("Nothing called \"{name}\" is let in."),
                )
            }
        }
    }
    pub(crate) fn shut_out(&self, name: &str) -> Result<(), Failure> {
        let _busy = self.decide();
        if !self.store.remove_place(name).map_err(internal)? {
            return fail(Code::NotFound, "It was gone already.");
        }
        self.retire_grant(name).map_err(internal)?;
        let agent = Actor::Agent {
            name: format!("agent@{name}"),
        };
        let phone = Actor::Owner {
            phone: Some(name.into()),
        };
        for anyone in [agent, phone] {
            for change in self.waiting_of(&anyone).map_err(internal)? {
                self.turn_down(change.id, "Whoever asked for it was disconnected.")
                    .map_err(internal)?;
            }
        }
        Ok(())
    }

    /// Tells the door whom it lets in. Anyone else could have the owner's codes lead elsewhere.
    pub(crate) fn at_the_door(&self, id: String, since: u64, from: u32) -> Answer {
        // SAFETY: it can't fail.
        let itself = self.simulated && from == unsafe { libc::geteuid() };
        if !itself && auth::user_name(from).as_deref() != Some(DOOR) {
            return fail(Code::Invalid, "Only Trine's own door asks this.");
        }
        let seen = Instant::now();
        *lock(&self.door) = Some(At { id, seen });
        let since = self.store.news.wait(since, NEWS);
        self.store
            .door(now(), since)
            .map(Reply::Door)
            .map_err(internal)
    }
}

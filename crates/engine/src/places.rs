//! From where agents are let in: the box's users, known by their number, and paired devices, known
//! by a token. A device gets its token for a code that works once, and brings both through the door.
use crate::{
    auth,
    engine::{Answer, Engine, NEWS, fail, internal, lock},
    now,
    store::Known,
    text::clean,
};
use std::time::{Duration, Instant};
use trine_core::{
    api::{Actor, Code, Door, Failure, Joined, PlaceKind, Reply},
    manifest::is_name,
    paths::DOOR,
};

const CODE_SECONDS: i64 = 600;
/// Nobody guesses either.
const CODE_LETTERS: usize = 24;
const TOKEN_LETTERS: usize = 48;

/// Where devices find the door, and when it last asked.
pub(crate) struct At {
    id: String,
    seen: Instant,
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
        let Some(user) = auth::user_name(uid) else {
            return fail(Code::Invalid, "The user you run as has no name here.");
        };
        let there = self.store.place(&user).map_err(internal)?;
        if there.is_some_and(|place| place.kind != PlaceKind::User) {
            return fail(
                Code::Invalid,
                format!(
                    "A paired device is called `{user}` already. Shut it out first, and pair it again under another name."
                ),
            );
        }
        self.store
            .put_place(&user, &Known::User(uid), now())
            .map_err(internal)?;
        Ok(Reply::Done)
    }

    pub(crate) fn may_pair(&self, name: &str) -> Result<String, Failure> {
        if !is_name(name) {
            return fail(
                Code::Invalid,
                "Use up to 32 lowercase letters, digits and dashes for the name, starting with a letter.",
            );
        }
        if self.store.place(name).map_err(internal)?.is_some() {
            return fail(
                Code::Invalid,
                format!("`{name}` is let in already. Shut it out first, or choose another name."),
            );
        }
        // It asks again all the time.
        let door = lock(&self.door);
        match &*door {
            Some(at) if at.seen.elapsed() < NEWS + Duration::from_secs(5) => Ok(at.id.clone()),
            _ => fail(
                Code::Internal,
                "The part of Trine that lets devices in doesn't run. On the server, `trine doctor` tells more.",
            ),
        }
    }
    /// The code, or the key for cloud sessions. Both begin with where to find this box.
    pub(crate) fn pair(&self, name: &str, cloud: bool) -> Result<String, Failure> {
        let at = self.may_pair(name)?;
        let secret = |letters| auth::random_text(letters).map_err(internal);
        if !cloud {
            let code = secret(CODE_LETTERS)?;
            self.store
                .put_code(name, &auth::hash(&code), now() + CODE_SECONDS)
                .map_err(internal)?;
            return Ok(at + &code);
        }
        let key = secret(TOKEN_LETTERS)?;
        self.let_in_device(name, &key, true)?;
        Ok(at + &key)
    }
    fn let_in_device(&self, name: &str, key: &str, cloud: bool) -> Result<(), Failure> {
        let token = auth::hash(key);
        self.store
            .put_place(name, &Known::Device { token, cloud }, now())
            .map_err(internal)
    }
    pub(crate) fn join(&self, code: &str) -> Answer {
        let _busy = self.decide();
        let name = self
            .store
            .use_code(&auth::hash(code), now())
            .map_err(internal)?;
        // The name may have been taken since.
        let free = |name: &String| self.may_pair(name).is_ok();
        let Some(name) = name.filter(free) else {
            return fail(
                Code::SignIn,
                "That code was used already, or its ten minutes are over. The owner makes a new one, in the dashboard under Agents or with `trine pair NAME` on the server.",
            );
        };
        let token = auth::random_text(TOKEN_LETTERS).map_err(internal)?;
        self.let_in_device(&name, &token, false)?;
        Ok(Reply::Joined(Joined { name, token }))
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
        let anyone = Actor::Agent {
            name: format!("agent@{name}"),
        };
        for change in self.waiting_of(&anyone).map_err(internal)? {
            self.turn_down(change.id, "Its agent was shut out.")
                .map_err(internal)?;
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
        let places = self.store.places().map_err(internal)?;
        let devices = places.into_iter().filter_map(|(place, known)| match known {
            Known::Device { token, .. } => Some((token, place)),
            Known::User(_) => None,
        });
        Ok(Reply::Door(Door {
            devices: devices.collect(),
            expects: self.store.has_codes(now()).map_err(internal)?,
            since,
        }))
    }
}

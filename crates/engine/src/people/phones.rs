//! Whose connected device it is, and so what opens on it. Nobody signs in there: Trine vouches for them.
use crate::{
    auth,
    engine::{Answer, Engine, fail, internal},
    now,
    record::App,
    store::Known,
};
use std::collections::BTreeMap;
use trine_core::{
    api::{Code, Failure, MyApp, Person, PlaceKind, Reply},
    gateway::Phone,
    manifest::{PEOPLE, Role},
};

/// The web server uses it at once.
const VOUCHED: &str = "1m";

impl Engine {
    /// The devices that are somebody's, by the hash of each one's token. The owner is who was an admin
    /// first, and has the apps that nobody signs in to with Trine's one sign-in besides.
    pub(crate) fn phones(
        &self,
        apps: &BTreeMap<String, App>,
    ) -> Result<BTreeMap<String, Phone>, String> {
        let people = self.known()?.unwrap_or_default();
        let mut phones = BTreeMap::new();
        for (place, known) in self.store.places()? {
            let Known::Device { tokens, .. } = known else {
                continue;
            };
            // Whoever has only the code of the owner's device isn't the owner yet.
            let owners = place.person.is_none();
            if place.kind != PlaceKind::Phone
                || owners && self.store.passkey(&place.name)?.is_none()
            {
                continue;
            }
            let person = people.iter().find(|person| match &place.person {
                Some(name) => person.name == *name,
                None => person.role == Role::Admin,
            });
            let opens = |(name, app): &(&String, &App)| {
                let may = match &app.manifest.sign_in {
                    Some(sign_in) => person.is_some_and(|p| sign_in.who.contains(&p.role)),
                    None => owners,
                };
                may && !app.removed && app.manifest.web.is_some() && *name != PEOPLE
            };
            let phone = Phone {
                person: person.map(|person| person.id.clone()),
                apps: apps
                    .iter()
                    .filter(opens)
                    .map(|(name, _)| name.clone())
                    .collect(),
            };
            phones.extend(tokens.into_iter().map(|token| (token, phone.clone())));
        }
        Ok(phones)
    }
    /// Whose device is to be connected, unless it is the owner's.
    pub(crate) fn whose(&self, person: Option<&str>) -> Result<Option<Person>, Failure> {
        if person.is_some() && self.config().phone_window.is_none() {
            return fail(
                Code::Invalid,
                "Trine's page for connected devices can't show apps yet, so a device of theirs would be of no use. It needs a second website, `phone_window` in the server's settings: docs/access.md tells how.",
            );
        }
        person.map(|person| self.person(person)).transpose()
    }
    /// All that someone else's device gets to know of this server.
    pub(crate) fn mine(&self, token: &str) -> Answer {
        let hash = auth::hash(token);
        let places = self.store.places().map_err(internal)?;
        let person = places.into_iter().find_map(|(place, known)| match known {
            Known::Device { tokens, .. } if tokens.iter().any(|t| auth::same(t, &hash)) => {
                self.store.saw(&place.name, now()).ok()?;
                place.person
            }
            _ => None,
        });
        let Some(person) = person else {
            return fail(
                Code::SignIn,
                "This is for the device of someone in the household.",
            );
        };
        let apps = self.store.apps().map_err(internal)?;
        let phone = self.phones(&apps).map_err(internal)?.remove(&hash);
        let opens = phone.map(|phone| phone.apps).unwrap_or_default();
        let shown = |name: String| {
            let called = apps.get(&name)?.called().into();
            Some(MyApp { name, called })
        };
        Ok(Reply::Mine {
            called: self.person(&person).map_or(person, |person| person.title),
            apps: opens.into_iter().filter_map(shown).collect(),
        })
    }
    /// For whoever has the device with this token. A device that could ask for it could make itself a
    /// passkey with it, which would outlast the pairing.
    pub(crate) fn vouch(&self, token: &str, from: u32) -> Answer {
        self.is_web(from)?;
        let apps = self.store.apps().map_err(internal)?;
        let mut phones = self.phones(&apps).map_err(internal)?;
        let Some(phone) = phones.remove(&auth::hash(token)) else {
            return fail(Code::SignIn, "Your server doesn't know this device.");
        };
        let Some(person) = phone.person else {
            return fail(
                Code::NotFound,
                "Whoever has this device isn't among the people here.",
            );
        };
        let directory = self.directory().or_else(|e| fail(Code::Invalid, e))?;
        let token = directory.one_time(&person, VOUCHED);
        let token = token.or_else(|e| fail(Code::Internal, e))?;
        Ok(Reply::Token { token })
    }
}

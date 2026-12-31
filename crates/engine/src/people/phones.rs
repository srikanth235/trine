//! Whose phone it is, and so what opens on it. Nobody signs in there: Trine vouches for them.
use crate::{
    auth,
    engine::{Answer, Engine, fail, internal},
    record::App,
    store::Known,
};
use std::collections::BTreeMap;
use trine_core::{
    api::{Code, PlaceKind, Reply},
    gateway::Phone,
    manifest::{PEOPLE, Role},
};

/// The web server uses it at once.
const VOUCHED: &str = "1m";

impl Engine {
    /// The phones that are somebody's, by the hash of each one's token. The owner is who was an admin
    /// first, and has the apps that nobody signs in to with Trine's one sign-in besides.
    pub(crate) fn phones(
        &self,
        apps: &BTreeMap<String, App>,
    ) -> Result<BTreeMap<String, Phone>, String> {
        let people = self.known()?.unwrap_or_default();
        let owner = people.iter().find(|person| person.role == Role::Admin);
        let opens = |(name, app): &(&String, &App)| {
            let sign_in = app.manifest.sign_in.as_ref();
            let may = sign_in.is_none_or(|s| owner.is_some_and(|p| s.who.contains(&p.role)));
            may && !app.removed && app.manifest.web.is_some() && *name != PEOPLE
        };
        let mut phones = BTreeMap::new();
        for (place, known) in self.store.places()? {
            // Whoever has only the code of a phone isn't the owner yet.
            if let Known::Device { token, .. } = known
                && place.kind == PlaceKind::Phone
                && self.store.passkey(&place.name)?.is_some()
            {
                let apps = apps.iter().filter(opens).map(|(name, _)| name.clone());
                let phone = Phone {
                    person: owner.map(|person| person.id.clone()),
                    apps: apps.collect(),
                };
                phones.insert(token, phone);
            }
        }
        Ok(phones)
    }
    /// For whoever has the phone with this token. A phone that could ask for it could make itself a
    /// passkey with it, which would outlast the phone.
    pub(crate) fn vouch(&self, token: &str, from: u32) -> Answer {
        self.is_web(from)?;
        let apps = self.store.apps().map_err(internal)?;
        let mut phones = self.phones(&apps).map_err(internal)?;
        let Some(phone) = phones.remove(&auth::hash(token)) else {
            return fail(Code::SignIn, "Your server doesn't know this phone.");
        };
        let Some(person) = phone.person else {
            return fail(Code::NotFound, "The owner isn't among the people here yet.");
        };
        let directory = self.directory().or_else(|e| fail(Code::Invalid, e))?;
        let token = directory.one_time(&person, VOUCHED);
        let token = token.or_else(|e| fail(Code::Internal, e))?;
        Ok(Reply::Token { token })
    }
}

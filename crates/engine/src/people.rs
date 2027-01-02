//! The people of this server and which apps they open. They have one sign-in for all of it, which
//! an app like the others keeps: Pocket ID. This is the only place that alters anything there, so
//! whom an app lets in is always what its file says.
mod directory;
mod phones;

use crate::{
    auth,
    engine::{Answer, Engine, fail, internal, lock},
    factor::qr,
    now,
    policy::{self, Plan, Target},
    record::App,
    text::clean,
};
pub(crate) use directory::{Client, Directory};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Mutex, time::Instant};
use trine_core::{
    api::{Action, Actor, Code, Envelope, Failure, Person, Problem, Reply, Request, ToDo, Told},
    gateway::{GATE_BACK, Gate},
    manifest::{Manifest, PEOPLE, Role, SIGN_IN, is_name},
};

const CLIENTS: &str = "sign_in_clients";
const KNOWN: &str = "people";
/// How long a link for making a passkey works. Someone may get it in the evening.
const LINK_HOURS: u32 = 24;
/// Without one, Pocket ID is at an address that only browsers on this server can open.
const ADDRESS_FIRST: &str = "For someone's own phone or computer, get an address for your home first: `trine address NAME.duckdns.org`, or \"Open it to everyone at home\" under The server in the dashboard. A passkey made before that won't work afterwards.";
/// Apps give these names to accounts that they come with.
const TAKEN: [&str; 6] = ["trine", "admin", "administrator", "owner", "root", "system"];
const NOT_YET: &str = "Nobody has a sign-in on this server yet. Install `pocket-id` from the catalog first: every person's sign-in is kept there.";

#[derive(Default)]
pub(crate) struct People {
    /// As they were when last seen. Deciding about one takes no asking while others wait.
    seen: Mutex<Vec<Person>>,
    /// One at a time, so that none undoes what another did.
    registering: Mutex<()>,
    next: Mutex<Option<Instant>>,
    problem: Mutex<Option<(String, i64)>>,
}
impl People {
    pub fn soon(&self) {
        *lock(&self.next) = None;
    }
}
/// Someone by their id at Pocket ID, for the web server. These are on record, so that nobody is put
/// out when Pocket ID is down. Whoever was there first is first.
#[derive(Serialize, Deserialize, PartialEq)]
struct Known {
    id: String,
    name: String,
    role: Role,
}
/// What Pocket ID was told about an app.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Registered {
    born: u64,
    /// Which secret it has there, and the hash of that.
    secret: Option<(String, String)>,
    /// An admin was the first to sign in to it.
    opened: bool,
}
impl Registered {
    fn waits(&self, app: &App) -> bool {
        let first = |s: &trine_core::manifest::SignIn| s.first_is_admin;
        !self.opened && app.manifest.sign_in.as_ref().is_some_and(first)
    }
}
/// Pocket ID, as an app that runs.
fn directory_of(host: &dyn trine_core::host::Host, app: &App) -> Result<Directory, String> {
    let key = app.secrets.get("api").ok_or(
        "`pocket-id` has no secret `api`, which Trine needs. Apply its file from the catalog.",
    )?;
    Ok(Directory {
        socket: host.web_socket(PEOPLE),
        key: key.value.clone(),
    })
}
/// Whether this app needs Pocket ID to be there.
pub(crate) fn signs_in(app: &App) -> bool {
    app.manifest.sign_in.is_some() && !app.removed
}

impl Engine {
    pub(crate) fn directory(&self) -> Result<Directory, String> {
        match self.store.app(PEOPLE)?.filter(|app| !app.removed) {
            None => Err(NOT_YET.into()),
            Some(app) if !app.wanted => Err("`pocket-id` is stopped. Start it first.".into()),
            Some(app) => directory_of(&*self.host, &app),
        }
    }
    /// Runs before anyone but Trine can reach a new Pocket ID.
    pub(crate) fn prepare_people(&self, app: &App) -> Result<(), String> {
        directory_of(&*self.host, app)?.prepare()
    }
    fn registered(&self) -> Result<BTreeMap<String, Registered>, String> {
        let text = self.store.get(CLIENTS)?.unwrap_or_else(|| "{}".into());
        serde_json::from_str(&text).map_err(|_| "Unreadable record of who signs in where.".into())
    }
    fn save_registered(&self, all: &BTreeMap<String, Registered>) -> Result<(), String> {
        let text = serde_json::to_string(all).map_err(|e| e.to_string())?;
        self.store.set(CLIENTS, Some(&text))
    }
    /// Makes Pocket ID know the app the way its file says. It can be done again, and puts right what
    /// differs. Says whether an admin still has to be the first to sign in.
    pub(crate) fn register(&self, app: &App) -> Result<bool, String> {
        let _one = lock(&self.people.registering);
        self.make_known(app)
    }
    /// The same for the app as it is by now. Whoever is changing it makes it known afterwards, so this
    /// leaves it alone then.
    fn register_again(&self, name: &str) -> Result<bool, String> {
        let _one = lock(&self.people.registering);
        if self.is_busy(name) {
            return Ok(false);
        }
        match self.store.app(name)? {
            Some(app) if signs_in(&app) => self.make_known(&app),
            _ => Ok(false),
        }
    }
    fn make_known(&self, app: &App) -> Result<bool, String> {
        let Some(sign_in) = &app.manifest.sign_in else {
            return Ok(false);
        };
        let directory = self.directory()?;
        let name = app.manifest.name.as_str();
        let mut all = self.registered()?;
        let mut mine = match all.get(name) {
            Some(known) if known.born == app.born => known.clone(),
            known => {
                // Another app had this name. Who signed in to that one says nothing about this one.
                if known.is_some() {
                    directory.forget(name)?;
                }
                Registered {
                    born: app.born,
                    ..Registered::default()
                }
            }
        };
        if mine.waits(app) {
            for user in directory
                .users()?
                .iter()
                .filter(|u| u.role() == Role::Admin)
            {
                mine.opened |= directory.has_used(&user.id, name)?;
            }
        }
        let waits = mine.waits(app);
        let who = if waits {
            &[Role::Admin][..]
        } else {
            &sign_in.who
        };
        let url = self.config().app_url(name);
        let at = |path: &str| match path.starts_with('/') {
            true => format!("{url}{path}"),
            false => path.to_owned(),
        };
        let own = sign_in.is_its_own();
        let secret = app.secrets.get(SIGN_IN).filter(|_| own);
        let client = Client {
            name: app.manifest.title.clone(),
            callbacks: match own {
                true => sign_in.callbacks.iter().map(|path| at(path)).collect(),
                false => vec![at(GATE_BACK)],
            },
            logout_callbacks: vec![],
            launch: url.clone(),
            is_public: secret.is_none(),
            pkce: true,
            is_group_restricted: true,
            skip_consent: true,
        };
        directory.register(name, &client, who)?;
        mine.secret = match secret {
            Some(secret) => {
                let print = auth::hash(&secret.value);
                let there = mine.secret.as_ref().filter(|(_, had)| *had == print);
                let held = there.map(|(id, _)| id.as_str());
                let id = directory.give_secret(name, &secret.value, held)?;
                Some((id, print))
            }
            None => None,
        };
        all.insert(name.into(), mine);
        self.save_registered(&all)?;
        Ok(waits)
    }
    /// Puts right what differs, and notices who has signed in.
    pub(crate) fn people_tick(&self) -> Result<(), String> {
        if lock(&self.people.next).is_some_and(|next| next > Instant::now()) {
            return Ok(());
        }
        let apps = self.store.apps()?;
        let runs = apps
            .get(PEOPLE)
            .is_some_and(|app| app.wanted && !app.removed);
        if !runs || self.is_busy(PEOPLE) || !self.host.state(PEOPLE)?.up {
            return Ok(());
        }
        let (mut waits, mut wrong) = (false, None);
        for (name, _) in apps.iter().filter(|(_, app)| signs_in(app)) {
            match self.register_again(name) {
                Ok(waiting) => waits |= waiting,
                Err(e) => wrong = Some(format!("Signing in to `{name}` may not work. {e}")),
            }
        }
        if let Err(e) = self.forget_erased().and_then(|()| self.look_up_people()) {
            wrong.get_or_insert(e);
        }
        let mut problem = lock(&self.people.problem);
        let since = problem.as_ref().map_or_else(now, |(_, since)| *since);
        *problem = wrong.map(|why| (self.cut(&why), since));
        let often = if waits || problem.is_some() { 2 } else { 12 };
        *lock(&self.people.next) = Some(Instant::now() + self.timing.watch * often);
        Ok(())
    }
    fn forget_erased(&self) -> Result<(), String> {
        let _one = lock(&self.people.registering);
        let mut all = self.registered()?;
        let mut gone: Vec<_> = all.keys().filter(|n| !self.is_busy(n)).cloned().collect();
        // An app is known before it is on record. One that isn't busy any more is there by now.
        let apps = self.store.apps()?;
        gone.retain(|name| !apps.contains_key(name));
        for name in gone {
            self.directory()?.forget(&name)?;
            all.remove(&name);
            self.save_registered(&all)?;
        }
        Ok(())
    }
    pub(crate) fn people_problem(&self) -> Option<Problem> {
        let problem = lock(&self.people.problem).clone();
        problem.map(|(text, since)| Problem {
            app: Some(PEOPLE.into()),
            text,
            since,
        })
    }

    /// Asks who there is.
    fn look_up_people(&self) -> Result<(), String> {
        let directory = self.directory()?;
        let before = self.known()?;
        let (mut people, mut known) = (vec![], vec![]);
        for user in directory.users()? {
            known.push(Known {
                id: user.id.clone(),
                name: clean(&user.username, 64),
                role: user.role(),
            });
            people.push(Person {
                role: user.role(),
                ready: directory.has_passkey(&user.id)?,
                title: clean(&user.display_name, 48),
                name: clean(&user.username, 64),
            });
        }
        people.sort_by(|a, b| (a.role, &a.name).cmp(&(b.role, &b.name)));
        let old = before.as_deref().unwrap_or_default();
        known.sort_by_key(|one| {
            let was = old.iter().position(|had| had.id == one.id);
            was.unwrap_or(old.len())
        });
        if before.as_ref() != Some(&known) {
            let text = serde_json::to_string(&known).map_err(|e| e.to_string())?;
            self.store.set(KNOWN, Some(&text))?;
        }
        let mut seen = lock(&self.people.seen);
        if *seen != people {
            *seen = people;
            drop(seen);
            self.store.news.tell();
        }
        Ok(())
    }
    /// `None` when nobody ever asked.
    fn known(&self) -> Result<Option<Vec<Known>>, String> {
        let text = self.store.get(KNOWN)?;
        let read = |text: String| serde_json::from_str(&text);
        text.map(read)
            .transpose()
            .map_err(|_| "Unreadable record of the people here.".into())
    }
    pub(crate) fn nobody_signs_in(&self) -> bool {
        self.look_up_people().is_ok() && !lock(&self.people.seen).iter().any(|p| p.ready)
    }
    /// The changes with Pocket ID first, when one of them is an app that needs it and it isn't
    /// here. So nobody has to know about it to install an app.
    pub(crate) fn with_pocket_id(
        &self,
        actions: &[Action],
    ) -> Result<Option<Vec<Action>>, Failure> {
        let manifests = actions.iter().filter_map(|action| match action {
            // The plan says what is wrong with a file.
            Action::Apply { file } => Manifest::parse(file).ok(),
            _ => None,
        });
        let (mut needed, mut comes) = (false, false);
        for app in manifests {
            needed |= app.sign_in.is_some();
            comes |= app.name == PEOPLE;
        }
        if !needed || comes {
            return Ok(None);
        }
        match self.store.app(PEOPLE).map_err(internal)? {
            Some(app) if !app.removed && app.wanted => return Ok(None),
            Some(app) if !app.removed => {
                return fail(
                    Code::Invalid,
                    "People sign in to this app with Pocket ID, which is stopped. Start `pocket-id` first.",
                );
            }
            _ => {}
        }
        let catalog = crate::catalog::read(&self.paths.apps);
        let Some((_, file)) = catalog.into_iter().find(|(app, _)| app.name == PEOPLE) else {
            return fail(Code::Invalid, NOT_YET);
        };
        let mut all = vec![Action::Apply { file }];
        all.extend_from_slice(actions);
        Ok(Some(all))
    }
    /// Before anyone holds a lock that others wait for: what is to be decided about a person needs
    /// to know who there is.
    pub(crate) fn meet_people(&self, envelope: &Envelope) {
        let about = |action: &Action| {
            matches!(
                action,
                Action::Invite { .. }
                    | Action::SetRole { .. }
                    | Action::RemovePerson { .. }
                    | Action::Pair {
                        person: Some(_),
                        ..
                    }
            )
        };
        let asks = match &envelope.request {
            Request::Preview { action }
            | Request::Propose { action, .. }
            | Request::Submit { action, .. } => about(action),
            Request::Approve { id, .. } => {
                let change = self.store.shown_change(*id).ok().flatten();
                change.is_some_and(|change| about(&change.action))
            }
            _ => false,
        };
        // The plan says what is wrong.
        if asks && let Err(e) = self.look_up_people() {
            lock(&self.people.seen).clear();
            eprintln!("People: {}", self.cut(&e));
        }
    }
    pub(crate) fn people(&self) -> Answer {
        let apps = self.store.apps().map_err(internal)?;
        let there = apps.get(PEOPLE).is_some_and(|app| !app.removed);
        let people = match there {
            false => vec![],
            true => {
                self.look_up_people().map_err(internal)?;
                lock(&self.people.seen).clone()
            }
        };
        let opens = |app: &App| Some(app.manifest.sign_in.as_ref()?.who.clone());
        Ok(Reply::People {
            people,
            there,
            opens: apps
                .iter()
                .filter(|(_, app)| !app.removed)
                .filter_map(|(name, app)| Some((name.clone(), opens(app)?)))
                .collect(),
            phones: self.config().phone_window.is_some(),
        })
    }

    /// What the web server asks for in front of this app.
    pub(crate) fn gate(&self, app: &App) -> Result<Option<Gate>, String> {
        let sign_in = app.manifest.sign_in.as_ref();
        let Some(sign_in) = sign_in.filter(|sign_in| !sign_in.is_its_own()) else {
            return Ok(None);
        };
        let of = |people: Vec<Known>| {
            let may = people.into_iter().filter(|p| sign_in.who.contains(&p.role));
            may.map(|person| person.id).collect()
        };
        Ok(Some(Gate {
            issuer: self.config().app_url(PEOPLE),
            back: self.config().app_url(&app.manifest.name) + GATE_BACK,
            people: self.known()?.map(of),
        }))
    }

    // What the owner decides.

    pub(crate) fn person(&self, name: &str) -> Result<Person, Failure> {
        let seen = lock(&self.people.seen);
        match seen.iter().find(|person| person.name == name) {
            Some(person) => Ok(person.clone()),
            None => fail(
                Code::NotFound,
                format!(
                    "There is nobody called \"{}\". `people` lists who there is.",
                    clean(name, 40)
                ),
            ),
        }
    }
    /// Otherwise nobody could run the apps any more.
    fn spare_admin(&self, person: &Person) -> Result<(), Failure> {
        let seen = lock(&self.people.seen);
        let admins = seen.iter().filter(|p| p.role == Role::Admin).count();
        if person.role == Role::Admin && admins < 2 {
            return fail(
                Code::Invalid,
                format!(
                    "{} is the only admin. Make someone else one first.",
                    person.title
                ),
            );
        }
        Ok(())
    }
    fn what_opens(&self, role: Role) -> Result<String, Failure> {
        let apps = self.store.apps().map_err(internal)?;
        let opens = |app: &&App| {
            let who = app.manifest.sign_in.as_ref().map(|s| &s.who);
            !app.removed && who.is_some_and(|who| who.contains(&role))
        };
        let names: Vec<_> = apps
            .values()
            .filter(opens)
            .map(|app| app.called())
            .collect();
        Ok(match names.as_slice() {
            [] => "no app yet".into(),
            names => names.join(", "),
        })
    }
    pub(crate) fn plan_person(&self, action: &Action, by: &Actor) -> Result<Plan, Failure> {
        self.directory().or_else(|e| fail(Code::Invalid, e))?;
        let plain = |effects: Vec<String>, need: &str| {
            let mut plan = policy::plain(action, Target::Nothing, by, "", &[need]);
            plan.preview.effects = effects;
            Ok(plan)
        };
        match action {
            Action::Invite { person, .. } => {
                let (title, role, new) = self.guest(action)?;
                let mut effects = vec![format!(
                    "Shows you a private link for {title}, which works once within {LINK_HOURS} hours. It signs them in and lets them make a passkey."
                )];
                if new {
                    effects.push(format!(
                        "Adds {title} as `{person}`, {}. They can open: {}.",
                        role.with_article(),
                        self.what_opens(role)?
                    ));
                }
                if self.only_here() {
                    effects.push("The link opens only on this server itself, and on a computer that runs `trine connect`. It doesn't open on a phone.".into());
                    effects.push(ADDRESS_FIRST.into());
                }
                plain(
                    effects,
                    &format!("Whoever opens the link first is {title} here from then on."),
                )
            }
            Action::SetRole { person, role } => {
                let person = self.person(person)?;
                if person.role == *role {
                    let is = role.with_article();
                    return fail(Code::Invalid, format!("{} is {is} already.", person.title));
                }
                self.spare_admin(&person)?;
                plain(
                    vec![
                        format!("Makes {} {}.", person.title, role.with_article()),
                        format!("They can open: {}.", self.what_opens(*role)?),
                        "An app that signs people in itself goes by the new role when they next sign in to it.".into(),
                    ],
                    "It changes what someone can do here.",
                )
            }
            Action::RemovePerson { person } => {
                let person = self.person(person)?;
                self.spare_admin(&person)?;
                plain(
                    vec![
                        format!("{} can't sign in any more.", person.title),
                        "What they have in the apps stays there.".into(),
                        "An app that signs people in itself may keep them in until it next asks for their sign-in.".into(),
                    ],
                    "It takes away someone's sign-in and their passkeys.",
                )
            }
            _ => unreachable!("the others aren't about a person"),
        }
    }
    /// Pocket ID has an address that only browsers on this server can open.
    fn only_here(&self) -> bool {
        self.config()
            .app_host_port(PEOPLE)
            .0
            .ends_with(".localhost")
    }
    /// Who gets a link: what to call them, their role, and whether they are new.
    fn guest(&self, action: &Action) -> Result<(String, Role, bool), Failure> {
        let Action::Invite {
            person,
            title,
            email,
            role,
        } = action
        else {
            unreachable!("only an invitation has a guest")
        };
        let seen = lock(&self.people.seen);
        if let Some(there) = seen.iter().find(|p| p.name == *person) {
            if role.is_some_and(|role| role != there.role) {
                return fail(
                    Code::Invalid,
                    format!(
                        "{} is there already. Use `set_role` to change what they can do.",
                        there.title
                    ),
                );
            }
            if email.is_some() || title.as_ref().is_some_and(|title| *title != there.title) {
                return fail(
                    Code::Invalid,
                    format!(
                        "{} is there already. Leave out `title` and `email` for a new link.",
                        there.title
                    ),
                );
            }
            return Ok((there.title.clone(), there.role, false));
        }
        if !is_name(person) || person.len() < 2 || TAKEN.contains(&person.as_str()) {
            return fail(
                Code::Invalid,
                "Use the person's own name for `person`: 2 to 32 lowercase letters, digits and dashes, starting with a letter.",
            );
        }
        let title = match title {
            None => {
                let (first, rest) = person.split_at(1);
                first.to_uppercase() + rest
            }
            Some(title) if clean(title, 48) == *title && !title.trim().is_empty() => title.clone(),
            Some(_) => {
                return fail(
                    Code::Invalid,
                    "`title` must be one line of up to 48 characters.",
                );
            }
        };
        let is_email = |email: &String| {
            let parts = email.split_once('@');
            email.len() <= 200
                && email.bytes().all(|b| b.is_ascii_graphic())
                && parts.is_some_and(|(name, host)| !name.is_empty() && host.contains('.'))
        };
        if email.as_ref().is_some_and(|email| !is_email(email)) {
            return fail(Code::Invalid, "`email` isn't an email address.");
        }
        let admin = seen.iter().any(|p| p.role == Role::Admin);
        match role {
            _ if !admin && role.is_none_or(|role| role == Role::Admin) => {
                Ok((title, Role::Admin, true))
            }
            _ if !admin => fail(
                Code::Invalid,
                "The first person is the owner, so make them an admin.",
            ),
            role => Ok((title, role.unwrap_or(Role::Member), true)),
        }
    }
    /// Nobody holds `busy`.
    pub(crate) fn do_to_person(&self, action: &Action) -> Result<Option<Told>, Failure> {
        let refused = |message| Failure {
            code: Code::Invalid,
            message,
        };
        let directory = self.directory().map_err(refused)?;
        let user = |name: &str| -> Result<directory::User, Failure> {
            let users = directory.users().map_err(refused)?;
            let found = users.into_iter().find(|user| user.username == name);
            found.ok_or_else(|| Failure {
                code: Code::NotFound,
                message: "They aren't there any more.".into(),
            })
        };
        match action {
            Action::Invite { person, email, .. } => {
                let (title, role, new) = self.guest(action)?;
                let id = if new {
                    // Apps want an address. Nothing is ever sent to this one.
                    let made_up = || format!("{person}@home.example");
                    let email = email.clone().unwrap_or_else(made_up);
                    let added = directory.add_user(person, &title, &email, role);
                    added.map_err(refused)?
                } else {
                    user(person)?.id
                };
                let token = directory
                    .one_time(&id, &format!("{LINK_HOURS}h"))
                    .map_err(refused)?;
                self.look_up_people().map_err(internal)?;
                let link = format!("{}/lc/{token}", self.config().app_url(PEOPLE));
                // A phone's camera would lead it to an address that only this server has.
                let (where_to, qr, later) = if self.only_here() {
                    let here = "on this server, or on a computer that runs `trine connect`";
                    (here.into(), vec![], format!(" {ADDRESS_FIRST}"))
                } else {
                    let own = format!(
                        "on {title}'s own phone or computer, or point their camera at the picture"
                    );
                    (own, qr(&link)?, String::new())
                };
                Ok(Some(Told {
                    qr,
                    steps: vec![ToDo {
                        about: format!(
                            "Open this {where_to}. Send it to nobody else. It works once, within {LINK_HOURS} hours.{later}"
                        ),
                        copy: link.clone(),
                    }],
                    text: link,
                }))
            }
            Action::SetRole { person, role } => {
                let id = user(person)?.id;
                directory.set_role(&id, *role).map_err(refused)?;
                self.look_up_people().map_err(internal)?;
                Ok(None)
            }
            Action::RemovePerson { person } => {
                let id = user(person)?.id;
                directory.remove_user(&id).map_err(refused)?;
                self.look_up_people().map_err(internal)?;
                let places = self.store.places().map_err(internal)?;
                for (place, _) in places {
                    if place.person.as_ref() == Some(person) {
                        self.shut_out(&place.name)?;
                    }
                }
                Ok(None)
            }
            _ => unreachable!("the others aren't about a person"),
        }
    }
}

//! Answers requests. Every decision is made while holding `busy`, so two requests can't each be
//! fine alone and wrong together.
mod batches;

use crate::{
    auth::{self, Attempts},
    catalog, chat, now,
    outside::Outside,
    people::People,
    places::At,
    policy::{self, Past, Plan, Target, World},
    quotas::{Reading, VaultCache},
    record::{App, Saved, copy_id},
    settings::{self, Kind, Settings},
    sharing,
    store::{Hidden, Origin, Store, place_of},
    text::{Redactor, clean},
    wake::Memory,
    watch::Seen,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, RwLock},
    time::{Duration, Instant},
};
use trine_core::{
    api::{
        self, Action, Actor, AppDetail, CatalogEntry, Change, Code, Envelope, Failure, Health,
        LogLine, Reply, Request, Signed, State, Status, Step,
    },
    config::{Config, DRIVE},
    home::is_shared,
    host::{Host, Launch, Provided},
    manifest::PEOPLE,
    paths::Paths,
    vm::Alias,
    wake::AGENT,
};

/// Changes one agent may have waiting for the owner.
const WAITING_PER_AGENT: usize = 10;
/// Changes one agent may propose in an hour, over all apps and whatever becomes of them.
const PER_AGENT: u32 = 60;
/// How long a caller waits for news at most. A connection that is gone is noticed after that.
pub(crate) const NEWS: Duration = Duration::from_secs(8);

/// How long things take. Tests and `trine dev` are quicker.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    /// How long a new version has to become healthy.
    pub healthy: Duration,
    /// The same for a new version that may have to convert a lot of data first.
    pub healthy_big: Duration,
    /// Between two looks while waiting for that.
    pub look: Duration,
    /// Between two looks at apps that should run.
    pub watch: Duration,
    /// Before an app that is down is started again. It doubles each time, up to `retry_most`.
    pub retry: Duration,
    pub retry_most: Duration,
    /// How long a new address has to work. A name can take minutes to get around.
    pub served: Duration,
    /// After the engine started, before an overdue backup runs.
    pub catch_up: Duration,
    /// How long a backup waits for an app that is being changed.
    pub lock_wait: Duration,
    /// How long a problem lasts before an agent is woken for it.
    pub patience: Duration,
    /// How long an app has to be well for its problem to be over.
    pub settled: Duration,
    /// Between two runs of an agent for one problem.
    pub pause: Duration,
}
impl Default for Timing {
    fn default() -> Self {
        Self {
            healthy: Duration::from_secs(180),
            healthy_big: Duration::from_secs(900),
            look: Duration::from_secs(1),
            watch: Duration::from_secs(5),
            retry: Duration::from_secs(10),
            retry_most: Duration::from_secs(900),
            served: Duration::from_secs(900),
            catch_up: Duration::from_secs(crate::backup::CATCH_UP_GRACE as u64),
            lock_wait: Duration::from_secs(1800),
            patience: Duration::from_secs(180),
            settled: Duration::from_secs(300),
            pause: Duration::from_secs(1800),
        }
    }
}
impl Timing {
    pub fn dev() -> Self {
        Self {
            healthy: Duration::from_secs(15),
            healthy_big: Duration::from_secs(15),
            look: Duration::from_millis(250),
            watch: Duration::from_secs(1),
            retry: Duration::from_secs(4),
            retry_most: Duration::from_secs(60),
            served: Duration::from_secs(900),
            // The demo asks for one itself.
            catch_up: Duration::from_secs(3600),
            lock_wait: Duration::from_secs(60),
            patience: Duration::from_secs(8),
            settled: Duration::from_secs(10),
            pause: Duration::from_secs(30),
        }
    }
}

pub(crate) struct Engine {
    pub(crate) store: Store,
    pub(crate) host: Arc<dyn Host>,
    /// Read through [`Engine::config`].
    pub(crate) settings: RwLock<Settings>,
    pub(crate) paths: Paths,
    pub(crate) started: Instant,
    pub(crate) simulated: bool,
    pub(crate) timing: Timing,
    pub(crate) door: Mutex<Option<At>>,
    pub(crate) traffic: Mutex<crate::traffic::Traffic>,
    pub(crate) attempts: Attempts,
    // Keep authorization and immediate writes on one side of an emergency
    // cutover. Background workers and read-only requests don't take this lock.
    access_changes: Mutex<()>,
    /// The lock of each app that is being worked on.
    busy: Mutex<BTreeMap<String, Work>>,
    pub(crate) seen: Mutex<BTreeMap<String, Seen>>,
    /// Held for reading while a change needs images that no record names yet.
    pub(crate) images: RwLock<()>,
    pub(crate) vault_status: VaultCache,
    pub(crate) storage_checks: crate::reports::StorageChecks,
    pub(crate) outside: Arc<dyn Outside>,
    pub(crate) people: People,
    pub(crate) drive: Mutex<Option<FoundDrive>>,
    /// What `wake` remembers.
    pub(crate) memory: Mutex<Memory>,
}
/// When Trine looked for a drive last, which one, and where its folder for backups is.
type FoundDrive = (Instant, String, Result<String, String>);
#[derive(Default)]
struct Work {
    /// Absent when Trine starts the app again by itself.
    change: Option<u64>,
    /// Names the app will provide when this works.
    provides: Vec<String>,
}
/// An app's lock. Dropping it lets go.
pub(crate) struct Held {
    engine: Arc<Engine>,
    app: String,
}
/// A change that is on record and can begin.
struct Ready {
    /// Absent for what touches no app.
    held: Option<Held>,
    plan: Plan,
}
/// What the owner typed, by the names that the change asks for.
pub(crate) type Typed = BTreeMap<String, String>;

struct Proof {
    allows: Option<String>,
    confirm_text: Option<String>,
    owner_code: Option<String>,
    signed: Option<Signed>,
    digest: Option<String>,
}
impl Drop for Held {
    fn drop(&mut self) {
        lock(&self.engine.busy).remove(&self.app);
        self.engine.store.news.tell();
    }
}
/// A panic in another request doesn't make the data wrong: it is replaced, never half edited.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) type Answer = Result<Reply, Failure>;

pub(crate) fn fail<T>(code: Code, message: impl Into<String>) -> Result<T, Failure> {
    Err(Failure {
        code,
        message: message.into(),
    })
}
pub(crate) fn internal(message: String) -> Failure {
    Failure {
        code: Code::Internal,
        message,
    }
}
/// From where an agent is let in.
pub(crate) fn place(actor: &Actor) -> Option<&str> {
    match actor {
        Actor::Agent { name } => place_of(name),
        _ => None,
    }
}
/// The app of a plan's last step.
fn ends_with(action: &Action) -> Option<String> {
    let Action::Plan { actions } = action else {
        return None;
    };
    match actions.last()? {
        Action::Apply { file } => trine_core::manifest::Manifest::parse(file)
            .ok()
            .map(|app| app.name),
        last => last.app().map(Into::into),
    }
}
fn no_change<T>(id: u64) -> Result<T, Failure> {
    fail(Code::NotFound, format!("There is no change {id}."))
}

pub(crate) const DRILL_WARNING: &str =
    "Uses disk space and reads the backup. This tests stored bytes only.";
impl Engine {
    pub(crate) fn new(
        store: Store,
        paths: &Paths,
        config: &Config,
        host: Arc<dyn Host>,
        outside: Arc<dyn Outside>,
        simulated: bool,
        timing: Timing,
    ) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            settings: RwLock::new(Settings::load(&store, config)?),
            memory: Mutex::new(Memory::load(&store)),
            outside,
            store,
            host,
            paths: paths.clone(),
            started: Instant::now(),
            simulated,
            timing,
            door: Mutex::default(),
            traffic: Mutex::default(),
            attempts: Attempts::default(),
            access_changes: Mutex::default(),
            busy: Mutex::default(),
            seen: Mutex::default(),
            images: RwLock::default(),
            vault_status: VaultCache::default(),
            storage_checks: Default::default(),
            people: People::default(),
            drive: Mutex::default(),
        }))
    }
    /// Answers one request of the box's user `from`.
    pub fn handle(self: &Arc<Self>, envelope: Envelope, from: u32) -> Reply {
        self.answer(envelope, from).unwrap_or_else(|failure| {
            Reply::Error(Failure {
                message: self.cut(&failure.message),
                ..failure
            })
        })
    }
    fn answer(self: &Arc<Self>, envelope: Envelope, from: u32) -> Answer {
        // Remote probes must finish before either decision lock. Authenticate
        // again below, in case access changed while the network was slow.
        let quota = self.probe_for(&envelope, from);
        self.meet_people(&envelope);
        self.weigh_images(&envelope, from);
        let Envelope {
            token,
            agent,
            request,
        } = envelope;
        let _access = matches!(
            &request,
            Request::PlanCancel { .. }
                | Request::PlanRollback { .. }
                | Request::OwnerFactor { .. }
                | Request::RecoverOwner { .. }
                | Request::Propose { .. }
                | Request::Submit { .. }
                | Request::Approve { .. }
                | Request::Reject { .. }
                | Request::LetIn { .. }
                | Request::Join { .. }
                | Request::SignInPhone { .. }
                | Request::SetUp { .. }
                | Request::TryOut
                | Request::SignOut
        )
        .then(|| lock(&self.access_changes));
        // Whoever has a token is known. So nothing here can come through the door.
        if token.is_empty() {
            match request {
                Request::RecoverOwner {
                    code,
                    password,
                    drill,
                } if agent.is_none() => return self.recover_owner(code, password, drill, from),
                Request::SignIn { password } => return self.sign_in(&password, from),
                Request::SetUp { code, password } => return self.set_up(&code, &password, from),
                Request::TryOut => return self.try_out(from),
                Request::Join {
                    code,
                    name,
                    passkey,
                } => return self.join(&code, name.as_deref(), passkey.as_deref()),
                Request::WebSample { sample } if agent.is_none() => {
                    return self.web_sample(sample, from);
                }
                Request::Door { id, since } => return self.at_the_door(id, since, from),
                _ => {}
            }
        }
        if let Request::SignInPhone {
            password,
            owner_code,
            passkey,
        } = &request
            && agent.is_none()
        {
            return self.sign_in_phone(&token, password, owner_code.as_deref(), passkey, from);
        }
        if matches!(request, Request::Vouch) && agent.is_none() {
            return self.vouch(&token, from);
        }
        if matches!(request, Request::Mine) && agent.is_none() {
            return self.mine(&token);
        }
        let Some(you) = auth::who(&self.store, &token, agent.as_deref(), from).map_err(internal)?
        else {
            return fail(
                Code::SignIn,
                if token.is_empty() && agent.is_some() {
                    "Trine doesn't know the user that this runs as."
                } else {
                    "Trine doesn't know who is asking, or doesn't let them in any more."
                },
            );
        };
        let owners = matches!(
            request,
            Request::OwnerFactor { .. }
                | Request::LetIn { .. }
                | Request::SignOut
                | Request::WakeTest
        );
        if owners && !you.is_owner() {
            return fail(Code::OwnerOnly, "Only the owner can do this. Ask them to.");
        }
        if let Request::Propose { secrets, .. } | Request::Approve { secrets, .. } = &request
            && !secrets.is_empty()
            && !you.is_owner()
        {
            return fail(
                Code::OwnerOnly,
                "The owner types secrets in the dashboard. They never go through an agent.",
            );
        }
        match request {
            Request::PlanCancel { id } => self.cancel_plan(&you, id),
            Request::PlanRollback { id, why } => self.undo_plan(you, id, &why),
            Request::Status => self.status(you).map_err(internal),
            Request::Readiness
            | Request::Permissions
            | Request::Objectives { .. }
            | Request::RecoveryKit
            | Request::EmergencyStatus
            | Request::Gateway { .. }
            | Request::Traffic { .. }
            | Request::Protection { .. }
            | Request::Monitoring { .. }
            | Request::Notifications
            | Request::Dependencies { .. }
            | Request::SecurityReview { .. }
            | Request::UpdatePlan { .. }
            | Request::Recovery { .. }
            | Request::VerifyApp { .. }
            | Request::Maintenance => self.report(&you, &request),
            Request::Drives => Ok(Reply::Drives {
                drives: self.drives().map_err(internal)?,
            }),
            Request::Submit {
                action,
                reason,
                request_id,
                expected_revision,
            } => self.submit(
                you,
                &action,
                &reason,
                &Typed::new(),
                (request_id.as_deref(), expected_revision),
                quota,
            ),
            Request::App { app } => self.app(&app),
            Request::Logs {
                app,
                service,
                lines,
            } => self.logs(&app, service.as_deref(), lines),
            Request::Catalog { name } => self.catalog(name.as_deref()),
            Request::Changes { app, before, limit } => {
                let changes = self
                    .store
                    .changes(app.as_deref(), before, limit.clamp(1, 200))
                    .and_then(|changes| self.shown(changes))
                    .map_err(internal)?;
                Ok(Reply::Changes { changes })
            }
            Request::Change { id } => self.change(id),
            Request::Preview { action } => {
                let busy = lock(&self.busy);
                let plan = self.plan(&busy, &action, &you, &Typed::new(), quota)?;
                Ok(Reply::Preview(plan.preview))
            }
            Request::Propose {
                action,
                reason,
                secrets,
            } => self.submit(you, &action, &reason, &secrets, (None, None), quota),
            Request::OwnerFactor {
                mode,
                password,
                code,
            } => self.owner_factor(&mode, &password, &code, from),
            Request::Approve {
                id,
                allows,
                confirm_text,
                owner_code,
                signed,
                digest,
                secrets,
            } => self.approve(
                &you,
                id,
                Proof {
                    allows,
                    confirm_text,
                    owner_code,
                    signed,
                    digest,
                },
                &secrets,
                quota,
            ),
            Request::Reject { id, why } => self.reject(&you, id, &why),
            Request::News { since } => Ok(Reply::News {
                since: self.store.news.wait(since, NEWS),
            }),
            Request::Agents => {
                let places = self.store.places().map_err(internal)?;
                let places = places.into_iter().map(|(place, _)| place).collect();
                Ok(Reply::Agents { places })
            }
            Request::People => self.people(),
            // From the web server, this would let in everyone who reaches it.
            Request::LetIn { .. } if agent.is_none() => fail(
                Code::Invalid,
                "Run `trine connect-agents` on the server, as the user your agents run as.",
            ),
            Request::LetIn { owner_code } => {
                if self.factor_enabled()? {
                    self.verify_owner_code(owner_code.as_deref())?;
                }
                self.let_in(from)
            }
            Request::SignOut => {
                match you.phone() {
                    Some(phone) => self.shut_out(phone)?,
                    None => self
                        .store
                        .end_session(&auth::hash(&token))
                        .map_err(internal)?,
                }
                Ok(Reply::Done)
            }
            Request::WakeTest => match self.wake_test().map_err(internal)? {
                Ok(()) => Ok(Reply::Done),
                Err(why) => fail(Code::Invalid, why),
            },
            Request::WakeReport { ok, words } => {
                let woken =
                    matches!(&you,Actor::Agent{name} if name==AGENT || name==crate::wake::OBSERVER);
                if woken && self.wake_report(ok, &words).map_err(internal)? {
                    return Ok(Reply::Done);
                }
                fail(
                    Code::Invalid,
                    "Only the agent that Trine woke reports, while it runs.",
                )
            }
            Request::Fault { app, fault } => {
                self.authorize(&you, None)?;
                if !self.simulated {
                    return fail(Code::Invalid, "Only `trine dev` can make things go wrong.");
                }
                self.present(&app)?;
                self.host
                    .fault(&app, fault)
                    .or_else(|e| fail(Code::Invalid, e))?;
                Ok(Reply::Done)
            }
            Request::RecoverOwner { .. }
            | Request::SignIn { .. }
            | Request::SignInPhone { .. }
            | Request::Vouch
            | Request::Mine
            | Request::SetUp { .. }
            | Request::TryOut
            | Request::Join { .. }
            | Request::WebSample { .. }
            | Request::Door { .. } => fail(Code::Invalid, "This is for who has no token yet."),
        }
    }

    // Who.

    fn sign_in(&self, password: &str, from: u32) -> Answer {
        if !auth::has_password(&self.store).map_err(internal)? {
            return fail(
                Code::SignIn,
                "No password is set yet. Set one with the code the installer printed.",
            );
        }
        let mut token = String::new();
        let right = self
            .attempts
            .attempt(from, || {
                let valid = auth::is_password(&self.store, password)?;
                if valid {
                    token = auth::new_session(&self.store)?;
                }
                Ok(valid)
            })
            .or_else(|e| fail(Code::SignIn, e))?;
        if !right {
            return fail(Code::SignIn, "That isn't the password.");
        }
        Ok(Reply::Token { token })
    }
    fn set_up(&self, code: &str, password: &str, from: u32) -> Answer {
        if !auth::is_long_enough(password) {
            return fail(
                Code::Invalid,
                "Choose a password of at least 10 characters.",
            );
        }
        let mut token = String::new();
        let right = self
            .attempts
            .attempt(from, || {
                // Using the code up comes first, so that it can't work twice.
                let right = auth::is_setup_code(&self.store, code)?;
                if right {
                    auth::end_setup_code(&self.store)?;
                    auth::set_password(&self.store, password)?;
                    token = auth::new_session(&self.store)?;
                }
                Ok(right)
            })
            .or_else(|e| fail(Code::SignIn, e))?;
        if !right {
            return fail(
                Code::SignIn,
                "That isn't the code, or it was used already. Run `sudo trine setup-code` on the box for a new one.",
            );
        }
        Ok(Reply::Token { token })
    }

    // What is there.

    pub(crate) fn present(&self, name: &str) -> Result<App, Failure> {
        match self.store.app(name).map_err(internal)? {
            Some(app) => Ok(app),
            None => fail(
                Code::NotFound,
                format!("There is no app called \"{}\".", clean(name, 40)),
            ),
        }
    }
    pub(crate) fn status(&self, you: Actor) -> Result<Reply, String> {
        let facts = self.host.facts()?;
        let waiting = self.store.changes_in(State::Waiting)?;
        let apps = self.store.apps()?;
        let mut problems = self.problems(&apps, facts.disk);
        let checks = self.store.status_checks()?;
        problems.extend(self.backup_problems(&apps, &checks)?);
        problems.extend(self.traffic_alerts());
        problems.extend(self.gateway_problems(&apps, &checks)?);
        problems.extend(self.objective_problems(&apps, &checks)?);
        problems.extend(self.people_problem());
        problems.extend(self.address_problem());
        Ok(Reply::Status(Status {
            runs: self.runs()?,
            host: facts.name,
            version: env!("CARGO_PKG_VERSION").into(),
            simulated: self.simulated,
            you,
            memory: facts.memory,
            disk: facts.disk,
            waiting: self.decorate(waiting, &apps)?,
            problems,
            apps: apps.values().map(|app| self.summary(app)).collect(),
            address: self.address_state(),
            backup: self.backup_state()?,
            folders: self.shared_folders(&apps)?,
        }))
    }
    pub(crate) fn summary(&self, app: &App) -> api::App {
        let manifest = &app.manifest;
        let change = lock(&self.busy)
            .get(&manifest.name)
            .and_then(|work| work.change);
        let seen = lock(&self.seen).get(&manifest.name).cloned();
        let seen = seen.unwrap_or_default();
        let health = match (app.removed, app.wanted) {
            (true, _) => Health::Removed,
            (false, false) => Health::Stopped,
            (false, true) => seen.health,
        };
        let disk = seen.disk(app.wanted);
        let vitals = seen.vitals.filter(|_| app.wanted);
        api::App {
            revision: app.last,
            name: manifest.name.clone(),
            title: manifest.title.clone(),
            called: app.called().into(),
            about: manifest.about.clone(),
            health,
            url: manifest
                .web
                .as_ref()
                .filter(|_| !app.removed)
                .map(|_| self.config().app_url(&manifest.name)),
            page_problem: match app.removed {
                true => None,
                false => self.config().page_problem(manifest),
            },
            at_home: match app.removed {
                true => None,
                false => sharing::at_home(manifest, trine_core::address::here()),
            },
            version: app.version(),
            memory: vitals.as_ref().map(|v| api::Usage {
                total_mib: v.memory_total_kib / 1024,
                used_mib: v.memory_total_kib.saturating_sub(v.memory_available_kib) / 1024,
            }),
            requested_disk_mib: Some(manifest.disk.mib),
            disk,
            change,
        }
    }
    fn app(&self, name: &str) -> Answer {
        let app = self.present(name)?;
        let mut copies = self.store.copies(name).map_err(internal)?;
        copies.extend(self.in_backup(&app)?);
        copies.sort_by_key(|copy| std::cmp::Reverse(copy.at));
        let seen = lock(&self.seen).get(name).cloned().unwrap_or_default();
        let vitals = seen.vitals.filter(|_| app.wanted);
        // The guest says these. Only the services that the app has are passed on, by their names.
        let services = vitals.map_or_else(Vec::new, |vitals| {
            let names = app.manifest.order().unwrap_or_default().into_iter();
            names
                .filter_map(|name| vitals.services.iter().find(|s| s.name == name).cloned())
                .collect()
        });
        Ok(Reply::App(AppDetail {
            app: self.summary(&app),
            services,
            secrets: app
                .manifest
                .secrets
                .keys()
                .map(|name| (name.clone(), app.secrets.contains_key(name)))
                .collect(),
            copies: copies
                .into_iter()
                .map(|copy| api::Copy {
                    id: copy.id,
                    at: copy.at,
                    change: copy.change,
                    version: copy.app.version(),
                    kept: match copy.from {
                        None => api::Kept::Here,
                        Some(_) => api::Kept::Backup,
                    },
                })
                .collect(),
            file: app.file,
            manifest: app.manifest,
        }))
    }
    /// What the backup has of this app, and not of one that had its name before.
    pub(crate) fn in_backup(&self, app: &App) -> Result<Vec<Saved>, Failure> {
        if self.config().backup.is_none() {
            return Ok(vec![]);
        }
        let mut copies = self.store.remote(&app.manifest.name).map_err(internal)?;
        copies.retain(|copy| copy.app.born == app.born);
        Ok(copies)
    }
    fn logs(&self, name: &str, service: Option<&str>, lines: u32) -> Answer {
        let born = self.present(name)?.born;
        let logs = self
            .logs_since(born, name, lines.clamp(1, 1000))
            .map_err(internal)?;
        let cut = self.redactor().map_err(internal)?;
        let lines = logs
            .into_iter()
            .filter(|line| service.is_none() || line.service.as_deref() == service)
            .map(|line| LogLine {
                // First as it is, then without what could be hidden in between.
                text: cut.cut(&clean(&cut.cut(&line.text), 2000)),
                ..line
            })
            .collect();
        Ok(Reply::Logs { lines })
    }
    /// What the app wrote since that change. The journal also holds what an app that had its name
    /// before wrote, and Trine has forgotten that one's secrets when it was erased.
    pub(crate) fn logs_since(
        &self,
        change: u64,
        app: &str,
        lines: u32,
    ) -> Result<Vec<LogLine>, String> {
        let since = self.store.change(change)?.map_or(0, |c| c.0.created);
        let mut logs = self.host.logs(app, lines)?;
        logs.retain(|line| line.at >= since);
        Ok(logs)
    }
    fn catalog(&self, name: Option<&str>) -> Answer {
        let installed = self.store.apps().map_err(internal)?;
        let apps: Vec<_> = catalog::read(&self.paths.apps)
            .into_iter()
            .filter(|(manifest, _)| name.is_none_or(|name| manifest.name == name))
            .map(|(manifest, file)| CatalogEntry {
                installed: installed.get(&manifest.name).is_some_and(|a| !a.removed),
                page_problem: self.config().page_problem(&manifest),
                manifest,
                file,
            })
            .collect();
        match name {
            Some(name) if apps.is_empty() => fail(
                Code::NotFound,
                format!(
                    "The catalog has no \"{}\". You can still preview and apply a custom app.toml. Read the projects and app-files guides for the project's published deployment instructions.",
                    clean(name, 40)
                ),
            ),
            _ => Ok(Reply::Catalog { apps }),
        }
    }

    // Changes.

    pub(crate) fn change(&self, id: u64) -> Answer {
        match self.store.shown_change(id).map_err(internal)? {
            Some(change) => {
                let mut shown = self.shown(vec![change]).map_err(internal)?;
                Ok(Reply::Change(shown.remove(0)))
            }
            None => no_change(id),
        }
    }
    /// Fills in what depends on the present. Nobody may hold `busy` here.
    fn shown(&self, changes: Vec<Change>) -> Result<Vec<Change>, String> {
        let apps = match changes.as_slice() {
            [] => return Ok(changes),
            [change] => {
                let mut apps = BTreeMap::new();
                if let Some(name) = change.app.as_deref().or(change.action.app())
                    && let Some(app) = self.store.app(name)?
                {
                    apps.insert(name.to_owned(), app);
                }
                apps
            }
            _ => self.store.apps()?,
        };
        self.decorate(changes, &apps)
    }
    fn decorate(
        &self,
        mut changes: Vec<Change>,
        apps: &BTreeMap<String, App>,
    ) -> Result<Vec<Change>, String> {
        if changes.is_empty() {
            return Ok(changes);
        }
        let phone = self.store.has_phone()?;
        // Read after the changes were, so that one that ended meanwhile isn't missed.
        let held: Vec<_> = lock(&self.busy).values().filter_map(|w| w.change).collect();
        for change in &mut changes {
            // Until its app is free again, it isn't over: whoever hears that it is may want to
            // make the next change at once.
            if held.contains(&change.id) {
                change.state = State::Running;
                change.finished = None;
            }
            let app = change.app.as_ref().and_then(|name| apps.get(name));
            change.can_undo = self.can_undo(change, app);
            let name = change.app.as_deref().or(change.action.app());
            let name = name.unwrap_or_default();
            change.title = match (apps.get(name), change.state) {
                // Until the owner agreed, a title is only what someone claims. A name can't mislead.
                (_, State::Waiting | State::Rejected) | (None, _) => change.title(name),
                (Some(app), _) => change.title(app.called()),
            };
            self.link(change, phone);
            change.allows = self.allows(change);
        }
        Ok(changes)
    }
    /// Where the owner decides about it.
    fn link(&self, change: &mut Change, phone: bool) {
        change.link = self.config().change_url(change.id);
        change.phone_link = phone.then(|| self.config().phone_change_url(change.id));
    }
    fn plan(
        &self,
        busy: &BTreeMap<String, Work>,
        action: &Action,
        by: &Actor,
        given: &Typed,
        quota: Option<Reading>,
    ) -> Result<Plan, Failure> {
        self.authorize(by, Some(action))?;
        if let Action::Schedule { task, app, .. } = action
            && task != "cancel"
        {
            self.objective_permits(task, app.as_deref())?;
        }
        self.check_recovery(action)?;
        if let Action::Plan { actions } = action {
            if !given.is_empty() {
                return fail(Code::Invalid, "Enter credentials separately.");
            }
            let more = self.with_pocket_id(actions)?;
            return self.batch(busy, by, more.as_deref().unwrap_or(actions));
        }
        if let Some(both) = self.with_pocket_id(std::slice::from_ref(action))? {
            if !given.is_empty() {
                return fail(
                    Code::Invalid,
                    "Install `pocket-id` from the catalog first. Then this app, with its secret.",
                );
            }
            return self.batch(busy, by, &both);
        }
        let mut plan = if matches!(action, Action::StorageQuota { .. }) {
            free(busy, "")?;
            self.plan_quota(action, by, quota)?
        } else {
            self.unchecked_plan(busy, action, by, given)?
        };
        self.enforce(&mut plan, by)?;
        self.check_staging(&plan)?;
        self.classify(&mut plan, by, &self.store.apps().map_err(internal)?)?;
        if let (Action::Apply { .. }, Target::App(target)) = (action, &plan.target) {
            plan.preview.warning = self.check_images(&[target])?;
        }
        Ok(plan)
    }
    fn unchecked_plan(
        &self,
        busy: &BTreeMap<String, Work>,
        action: &Action,
        by: &Actor,
        given: &Typed,
    ) -> Result<Plan, Failure> {
        let name = match action {
            Action::RestoreDrill { app, copy } => {
                free(busy, "")?;
                free(busy, app)?;
                let saved = self.drill_copy(app, copy)?;
                let mut plan = policy::plain(
                    action,
                    Target::Nothing,
                    by,
                    &format!(
                        "Reads backup {copy} of {app} into temporary storage, verifies it and deletes the test data. The live app stays in place."
                    ),
                    &[DRILL_WARNING],
                );
                plan.app = app.clone();
                plan.fetch = saved.from;
                return Ok(plan);
            }
            Action::Apply { file } => trine_core::manifest::Manifest::parse(file)
                .map(|m| m.name)
                .unwrap_or_default(),
            Action::Backup => return self.plan_backup(by),
            Action::RestoreBox { to } | Action::RestoreIsolated { to } => {
                return self.plan_restore_box(action, to, by, given);
            }
            Action::Undo { id } => return self.plan_undo(busy, *id, by),
            _ if action.at_once() => return self.plan_at_once(action, by),
            _ if Kind::of(action).is_some() => return self.plan_setting(action, by, given),
            _ => action.app().unwrap_or_default().to_owned(),
        };
        if let Some(folder) = is_shared(&name) {
            // A running backup may just be reading it.
            free(busy, "")?;
            return self.plan_folder(action, folder, &coming(busy), by);
        }
        let apps = self.store.apps().map_err(internal)?;
        let copy = match action {
            Action::Restore { copy, .. } => {
                let here = self.store.copies(&name).map_err(internal)?;
                let here = here
                    .into_iter()
                    .find(|c| c.id == *copy && self.host.has_copy(&name, copy));
                match (here, apps.get(&name)) {
                    (None, Some(app)) => self.in_backup(app)?.into_iter().find(|c| c.id == *copy),
                    (here, _) => here,
                }
            }
            _ => None,
        };
        let config = self.config();
        let world = World {
            config: &config,
            apps: &apps,
            coming: &coming(busy),
            copy: copy.as_ref(),
            in_backup: matches!(action, Action::Erase { .. })
                && config.backup.is_some()
                && !self.store.remote(&name).map_err(internal)?.is_empty(),
            recent: self.recent(&name)?,
            pages: &self.https_pages(&apps),
            folders: &self.folders()?,
            drives: &self.called_drives([action_file(action), file_of(&apps, &name)]),
        };
        if let Action::Reconnect { app, revision } = action {
            return self.plan_reconnect(&world, app, *revision, by, given);
        }
        let plan = policy::plan(&world, action, by, given)?;
        // Preview and apply share the same admission check. The worker checks
        // again after downloads and while allocating space, since free space changes.
        if matches!(action, Action::Apply { .. } | Action::Start { .. })
            && let Target::App(target) = &plan.target
            && let Err(why) = self.host.admit(&target.manifest)
        {
            return fail(Code::Invalid, why);
        }
        // A running backup may just be sending it there.
        if matches!(action, Action::Erase { backup: true, .. }) {
            free(busy, "")?;
        }
        Ok(plan)
    }
    fn plan_backup(&self, by: &Actor) -> Result<Plan, Failure> {
        if self.config().backup.is_none() {
            return fail(
                Code::Invalid,
                "Backups aren't set up. Look at `drives`, then use `backup_to`.",
            );
        }
        // A reconnect can finish between the timer's check and admission.
        if *by == Actor::Trine && self.ledger().map_err(internal)?.next > now() {
            return fail(Code::Busy, "Automatic backup is not due yet.");
        }
        let recent = self.store.count_agent_backups(now() - 3600);
        if matches!(by, Actor::Agent { .. }) && recent.map_err(internal)? > 0 {
            return fail(
                Code::Invalid,
                "An agent asked for a backup within the last hour. Wait a while, then ask again.",
            );
        }
        let effect = "Copies every app into your backup. Each one is stopped for a moment.";
        Ok(policy::plain(
            &Action::Backup,
            Target::Backup,
            by,
            effect,
            &[],
        ))
    }
    fn plan_restore_box(
        &self,
        action: &Action,
        to: &str,
        by: &Actor,
        given: &Typed,
    ) -> Result<Plan, Failure> {
        let from = self.new_place(to, false, false)?;
        let empty = self.store.apps().map_err(internal)?.is_empty();
        if !empty && self.ledger().map_err(internal)?.owed.is_empty() {
            return fail(
                Code::Invalid,
                "This only works on a server without apps. Single apps are restored from their page.",
            );
        }
        let called = from.called.clone();
        let mut target = Target::RestoreBox(Box::new((from, String::new())));
        for (name, value) in given {
            type_in(&mut target, name, value)?;
        }
        let mut asks = match &target {
            Target::RestoreBox(from) => settings::still_asked(&from.0),
            _ => unreachable!("it was made above"),
        };
        let mut plan = policy::plain(
            action,
            target,
            by,
            &format!("Brings back every app from the backup in {called}. Backups go on there."),
            &["Whoever wrote that backup chose what the apps run."],
        );
        if matches!(action, Action::RestoreIsolated { .. }) {
            plan.preview.effects.push("Boot on this private replacement without outbound network or shared services. Leave backups paused. Verify the data before approving reconnection for each app.".into());
        } else {
            plan.preview.effects.push("Apps may reconnect and resume external jobs immediately. Prefer restore_isolated to verify data first.".into());
        }
        if !given.contains_key(BACKUP_PASSWORD) {
            let about = "The backup password, which the old server's dashboard showed.";
            asks.insert(BACKUP_PASSWORD.into(), about.into());
        }
        plan.preview.asks = asks;
        Ok(plan)
    }
    fn plan_undo(
        &self,
        busy: &BTreeMap<String, Work>,
        id: u64,
        by: &Actor,
    ) -> Result<Plan, Failure> {
        let Some((change, hidden)) = self.store.change(id).map_err(internal)? else {
            return no_change(id);
        };
        let apps = self.store.apps().map_err(internal)?;
        let name = change.app.clone().unwrap_or_default();
        if let (Some(kind), State::Done) = (Kind::of(&change.action), change.state) {
            let newest = self.setting_made_by(kind);
            let Some(was) = hidden.was.filter(|_| newest == id) else {
                return fail(
                    Code::Invalid,
                    format!(
                        "Only the newest change to this can be undone, which is change {newest}."
                    ),
                );
            };
            return self.plan_setting_undo(id, was, by);
        }
        if !self.can_undo(&change, apps.get(&name)) {
            let why = if change.state != State::Done {
                "Only a change that is done can be undone.".into()
            } else if !change.preview.undoable {
                "This kind of change can't be undone.".into()
            } else if let Some(app) = apps.get(&name) {
                self.other_way_back(&change, app).map_err(internal)?
            } else {
                format!("`{name}` was erased, so this can't be undone.")
            };
            return fail(Code::Invalid, why);
        }
        if hidden.data_back && !self.host.has_copy(&name, &copy_id(id)) {
            return fail(
                Code::Invalid,
                "The copy of the data from before this change is gone, so it can't be undone.",
            );
        }
        let past = Past {
            id,
            by: change.by,
            action: change.action,
            app: name.clone(),
            before: hidden.before,
            data_back: hidden.data_back,
            at: change.created,
        };
        let world = World {
            config: &self.config(),
            apps: &apps,
            coming: &coming(busy),
            copy: None,
            in_backup: false,
            recent: self.recent(&name)?,
            pages: &self.https_pages(&apps),
            folders: &self.folders()?,
            drives: &self.called_drives([
                past.before.as_ref().map_or("", |app| &app.file),
                file_of(&apps, &past.app),
            ]),
        };
        policy::plan_undo(&world, &past, by)
    }
    /// Only the newest change to an app, or to a setting, can be undone. Each says which made it.
    fn can_undo(&self, change: &Change, app: Option<&App>) -> bool {
        let newest = match Kind::of(&change.action) {
            Some(kind) => self.setting_made_by(kind) == change.id,
            None => app.is_some_and(|app| app.last == change.id),
        };
        change.state == State::Done && change.preview.undoable && newest
    }
    /// What to do instead of undoing a change that isn't the app's newest.
    fn other_way_back(&self, change: &Change, app: &App) -> Result<String, String> {
        let (id, name) = (change.id, &app.manifest.name);
        let copy = copy_id(id);
        let copied = self.store.copies(name)?.iter().any(|c| c.id == copy);
        let instead = if app.removed {
            format!("`{name}` was removed since. Bring it back first.")
        } else if copied {
            format!("To go back to before change {id}, restore the copy `{copy}`.")
        } else if change.before.is_some() {
            format!("The app file from before it is in `before` of change {id}. Apply that.")
        } else {
            "Make a new change that does the opposite.".into()
        };
        Ok(format!(
            "Only an app's newest change can be undone, which is change {}. {instead}",
            app.last
        ))
    }
    /// The shared folders on this server, with their room in MiB.
    pub(crate) fn folders(&self) -> Result<BTreeMap<String, u64>, Failure> {
        let folders = self.host.folders().map_err(internal)?;
        let room = folders.into_iter().map(|(name, has)| (name, has.size_mib));
        Ok(room.collect())
    }
    /// What people call the drives, when one of these app files has to do with any.
    pub(crate) fn called_drives<const N: usize>(
        &self,
        files: [&str; N],
    ) -> BTreeMap<String, String> {
        if !files.iter().any(|file| file.contains(DRIVE)) {
            return BTreeMap::new();
        }
        let drives = self.host.drives().unwrap_or_default().into_iter();
        drives.map(|drive| (drive.id, drive.name)).collect()
    }
    pub(crate) fn recent(&self, app: &str) -> Result<u32, Failure> {
        self.store
            .count_by_agents(app, now() - 3600)
            .map_err(internal)
    }
    pub(crate) fn propose(
        self: &Arc<Self>,
        you: Actor,
        action: &Action,
        reason: &str,
        given: &Typed,
    ) -> Answer {
        self.submit(you, action, reason, given, (None, None), None)
    }

    pub(crate) fn submit(
        self: &Arc<Self>,
        you: Actor,
        action: &Action,
        reason: &str,
        given: &Typed,
        (request_id, expected_revision): (Option<&str>, Option<u64>),
        quota: Option<Reading>,
    ) -> Answer {
        let mut busy = lock(&self.busy);
        let receipt = if let Some(key) = request_id {
            if !(1..=96).contains(&key.len())
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            {
                return fail(
                    Code::Invalid,
                    "Use 1 to 96 letters, digits, dashes, dots or underscores for request_id.",
                );
            }
            let (key, intent) = Self::receipt(&you, key, action, reason, expected_revision);
            if let Some((old, id)) = self.store.receipt(&key).map_err(internal)? {
                if old != intent {
                    return fail(
                        Code::Invalid,
                        "That request_id was used for a different request. Read the original change before trying again.",
                    );
                }
                drop(busy);
                return self.change(id);
            }
            Some((key, intent))
        } else {
            None
        };
        let empty = Typed::new();
        // What the owner has to confirm again asks for its secret then.
        let again = you.phone().is_some() || you.is_owner() && self.factor_enabled()?;
        let supplied = if again { &empty } else { given };
        let plan = self.plan(&busy, action, &you, supplied, quota)?;
        if !given.is_empty()
            && supplied.is_empty()
            && given
                .keys()
                .any(|name| !plan.preview.asks.contains_key(name))
        {
            return fail(
                Code::Invalid,
                "Change this secret separately in private review.",
            );
        }
        // With Pocket ID in front of it, it is new.
        let alone = !matches!(plan.action, Action::Plan { .. }) || plan.action == *action;
        let expected_revision = expected_revision.filter(|revision| alone || *revision != 0);
        self.check_revision(&plan.app, expected_revision)?;
        let reason = Redactor::new(given.values().map(String::as_str)).cut(&clean(reason, 300));
        let (id, ready) = self.record(
            &mut busy,
            &you,
            plan,
            &reason,
            Origin::Submitted(receipt),
            expected_revision,
        )?;
        drop(busy);
        self.begin(id, &you, ready)
    }
    fn check_revision(&self, app: &str, expected: Option<u64>) -> Result<(), Failure> {
        if let Some(expected) = expected {
            if app.is_empty() {
                return fail(Code::Invalid, "This action has no app revision.");
            }
            let current = self
                .store
                .app(app)
                .map_err(internal)?
                .map_or(0, |app| app.last);
            if current != expected {
                return fail(
                    Code::Conflict,
                    format!(
                        "Expected revision {expected} of {app}, found {current}. Read the current app and preview again."
                    ),
                );
            }
        }
        Ok(())
    }
    pub(crate) fn receipt(
        you: &Actor,
        key: &str,
        action: &Action,
        reason: &str,
        revision: Option<u64>,
    ) -> (String, String) {
        // A place is authenticated. The client prefix of its name is arbitrary.
        let identity = place(you).map_or_else(
            || serde_json::json!(you),
            |place| serde_json::json!({"place":place}),
        );
        (
            auth::hash(&serde_json::json!([identity, key]).to_string()),
            auth::hash(&serde_json::json!([action, reason, revision]).to_string()),
        )
    }

    /// Starting the child and consuming its window are a single transaction.
    pub(crate) fn run_window(
        self: &Arc<Self>,
        window: &Change,
        action: &Action,
        end: i64,
    ) -> Result<(), Failure> {
        let mut busy = lock(&self.busy);
        if now() >= end {
            return fail(Code::Invalid, "Missed the approved window.");
        }
        self.authorize(&window.by, Some(&window.action))?;
        if let Action::Schedule { task, app, .. } = &window.action {
            self.objective_permits(task, app.as_deref())?;
        }
        let revision = self.window_revision(window, action)?;
        self.check_revision(window.app.as_deref().unwrap_or_default(), revision)?;
        let mut plan = self.plan(&busy, action, &window.by, &Typed::new(), None)?;
        if let Some(review) = &mut plan.preview.review {
            if review.risk_tier == api::RiskTier::T3 {
                return fail(
                    Code::OwnerOnly,
                    "This maintenance task now requires owner approval.",
                );
            }
            // A window already binds its task and revision. Do not discard independent policy warnings.
            if plan.preview.needs_approval == review.reasons {
                plan.preview.needs_approval.clear();
            }
            review.delegated_by = Some(format!("Maintenance change {}", window.id));
        }
        let approved_drill = matches!(&window.action,Action::Recurring{task,..} if task=="drill")
            && matches!(action, Action::RestoreDrill { .. })
            && plan.preview.needs_approval.as_slice() == [DRILL_WARNING];
        if approved_drill {
            plan.preview.needs_approval.clear();
        }
        if !plan.preview.needs_approval.is_empty() || !plan.preview.asks.is_empty() {
            return fail(
                Code::Invalid,
                "The work needs another review. Request a fresh change.",
            );
        }
        if self
            .store
            .changes_in(State::Waiting)
            .map_err(internal)?
            .iter()
            .any(|c| c.app == window.app || window.app.is_none())
        {
            return fail(Code::Busy, "A decision is pending.");
        }
        let reason = format!("Maintenance approved in change {}.", window.id);
        let (id, ready) = self.record(
            &mut busy,
            &window.by,
            plan,
            &reason,
            Origin::Window(window.id),
            revision,
        )?;
        drop(busy);
        self.begin(id, &window.by, ready)?;
        Ok(())
    }

    /// Puts a change on record. It is ready to begin unless the owner has to have a look.
    fn record(
        self: &Arc<Self>,
        busy: &mut BTreeMap<String, Work>,
        by: &Actor,
        plan: Plan,
        reason: &str,
        origin: Origin,
        expected_revision: Option<u64>,
    ) -> Result<(u64, Option<Ready>), Failure> {
        let waits = !plan.preview.needs_approval.is_empty() || !plan.preview.asks.is_empty();
        // The owner can be asked about the server while a first backup runs, which takes hours.
        if !plan.action.at_once() && !(waits && plan.app.is_empty()) {
            free(busy, &plan.app)?;
        }
        let reason = self.cut(reason);
        if reason.is_empty() {
            return fail(Code::Invalid, "Say why in one sentence, in `reason`.");
        }
        if let Actor::Agent { name } = by {
            let made = self.store.count_of_agent(name, now() - 3600);
            if made.map_err(internal)? >= PER_AGENT {
                return fail(
                    Code::Invalid,
                    format!(
                        "You proposed {PER_AGENT} changes in the last hour. Wait a while, and tell the owner what is going on."
                    ),
                );
            }
        }
        let current = self.store.app(&plan.app).map_err(internal)?;
        let app = Some(plan.app.clone()).filter(|app| !app.is_empty());
        let mut change = Change {
            id: 0,
            app,
            title: String::new(),
            link: String::new(),
            phone_link: None,
            by: by.clone(),
            before: match &plan.action {
                Action::Apply { .. } => current.as_ref().map(|app| app.file.clone()),
                _ => None,
            },
            action: plan.action.clone(),
            reason,
            preview: plan.preview.clone(),
            state: if waits {
                State::Waiting
            } else {
                State::Running
            },
            steps: vec![],
            created: now(),
            finished: None,
            undoes: plan.undoes,
            undone_by: None,
            can_undo: false,
            children: vec![],
            allows: None,
            told: None,
        };
        let replaced = if waits {
            self.make_room(&change)?
        } else {
            vec![]
        };
        // Preserve the approved revision even if erasure scrubs the previous app record.
        let revision = if matches!(
            change.action,
            Action::Schedule { .. } | Action::Recurring { .. }
        ) {
            current.as_ref().map(|a| a.last)
        } else {
            expected_revision
        };
        let hidden = Hidden {
            expected_revision: revision,
            before: current,
            ..Hidden::default()
        };
        self.store
            .add_change(&mut change, &hidden, origin)
            .map_err(internal)?;
        for old in replaced {
            self.turn_down(old, &format!("Change {} replaces it.", change.id))
                .map_err(internal)?;
        }
        let ready = (!waits).then(|| self.ready(busy, change.id, plan));
        Ok((change.id, ready))
    }
    /// Waiting changes by the same agent, or the owner, that a new one replaces. Refuses when an
    /// agent has too many others.
    fn make_room(&self, new: &Change) -> Result<Vec<u64>, Failure> {
        let mut waiting = self.waiting_of(&new.by).map_err(internal)?;
        let cutoff = now() - crate::approval::TTL;
        for old in waiting.iter().filter(|c| c.created < cutoff) {
            self.turn_down(old.id, "Review expired. Request a fresh preview.")
                .map_err(internal)?;
        }
        waiting.retain(|c| c.created >= cutoff);
        let (same, others): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|c| {
            let kind = |change: &Change| std::mem::discriminant(&change.action);
            // A plan has no app of its own. Two of them are about the same when they end with the
            // same app: what comes before, such as Pocket ID, is only there for it.
            let app = |change: &Change| change.app.clone().or_else(|| ends_with(&change.action));
            c.by == new.by
                && if new.action.at_once() {
                    c.action == new.action
                } else {
                    app(c) == app(new) && kind(c) == kind(new)
                }
        });
        if !new.by.is_owner() && others.len() >= WAITING_PER_AGENT {
            return fail(
                Code::Invalid,
                format!(
                    "{WAITING_PER_AGENT} of your changes wait for the owner already. Ask them to decide on those first."
                ),
            );
        }
        Ok(same.iter().map(|c| c.id).collect())
    }
    /// Those of its place's other agents too.
    pub(crate) fn waiting_of(&self, by: &Actor) -> Result<Vec<Change>, String> {
        let mine = place(by);
        let mut waiting = self.store.changes_in(State::Waiting)?;
        waiting.retain(|c| c.by == *by || mine.is_some() && place(&c.by) == mine);
        Ok(waiting)
    }
    /// Nothing is decided while this is held.
    pub(crate) fn decide(&self) -> impl Drop + '_ {
        lock(&self.busy)
    }
    pub(crate) fn turn_down(&self, id: u64, why: &str) -> Result<(), String> {
        let step = self.step(why);
        self.store.edit_change(id, |change, _| {
            change.state = State::Rejected;
            change.finished = Some(now());
            change.steps.push(step);
        })
    }
    /// Takes the app's lock.
    fn ready(self: &Arc<Self>, busy: &mut BTreeMap<String, Work>, id: u64, plan: Plan) -> Ready {
        let provides = match &plan.target {
            Target::App(app) if !app.removed => {
                let provides = app.manifest.network.provides.keys().cloned();
                provides.chain(sharing::has(&app.manifest)).collect()
            }
            _ if is_shared(&plan.app).is_some() => vec![plan.app.clone()],
            _ => vec![],
        };
        let app = !plan.action.at_once();
        let held = app.then(|| self.take(busy, &plan.app, Some(id), provides));
        Ready { held, plan }
    }
    /// Carries a change out in a thread of its own, unless it is done at once. Nobody may hold `busy` here: when there can't
    /// be a thread, the app's lock is let go at once.
    fn begin(self: &Arc<Self>, id: u64, by: &Actor, ready: Option<Ready>) -> Answer {
        let Some(Ready { held, plan }) = ready else {
            return self.change(id);
        };
        let Some(held) = held else {
            return self.do_at_once(id, &plan.action, by);
        };
        {
            let (app, action) = (plan.app.clone(), plan.action.clone());
            let engine = self.clone();
            let thread =
                std::thread::Builder::new().spawn(move || engine.carry_out(held, id, plan));
            if thread.is_err() {
                self.settle(id, &app, &action);
            }
        }
        self.change(id)
    }
    fn take(
        self: &Arc<Self>,
        busy: &mut BTreeMap<String, Work>,
        app: &str,
        change: Option<u64>,
        provides: Vec<String>,
    ) -> Held {
        busy.insert(app.into(), Work { change, provides });
        self.store.news.tell();
        Held {
            engine: self.clone(),
            app: app.into(),
        }
    }
    /// An app's lock, for Trine itself. `None` while something else has it.
    pub(crate) fn try_hold(self: &Arc<Self>, app: &str, change: Option<u64>) -> Option<Held> {
        let mut busy = lock(&self.busy);
        (!busy.contains_key(app)).then(|| self.take(&mut busy, app, change, vec![]))
    }
    pub(crate) fn is_busy(&self, app: &str) -> bool {
        lock(&self.busy).contains_key(app)
    }
    fn waiting(&self, id: u64) -> Result<(Change, Hidden), Failure> {
        match self.store.change(id).map_err(internal)? {
            Some(found) if found.0.state == State::Waiting => Ok(found),
            Some(_) => fail(
                Code::Invalid,
                format!("Change {id} isn't waiting any more."),
            ),
            None => no_change(id),
        }
    }
    /// Begins a waiting change, if it still does what the owner saw. Otherwise it is updated and
    /// goes on waiting.
    /// An agent only passes on that the owner approved it in the agent's own app. `allows` then has
    /// to be what Trine says about the change, so that the owner saw that and not the agent's words.
    fn approve(
        self: &Arc<Self>,
        you: &Actor,
        id: u64,
        proof: Proof,
        given: &Typed,
        quota: Option<Reading>,
    ) -> Answer {
        let agent = match you {
            Actor::Owner { .. } => None,
            _ => Some(chat::asker(you)?),
        };
        let mut busy = lock(&self.busy);
        let (mut change, hidden) = self.waiting(id)?;
        self.authorize(you, None)?;
        self.authorize(&change.by, Some(&change.action))?;
        self.check_revision(
            change.app.as_deref().unwrap_or_default(),
            hidden.expected_revision,
        )?;
        if now().saturating_sub(change.created) > crate::approval::TTL {
            return fail(
                Code::Conflict,
                "This review expired. Preview a fresh change.",
            );
        }
        if agent.is_some() {
            if you != &change.by || proof.owner_code.is_some() || proof.signed.is_some() {
                return fail(
                    Code::OwnerOnly,
                    "Only the requesting client or owner can decide.",
                );
            }
            let right = self.allows(&change);
            let Some(right) = right else {
                let how = match change.preview.asks.is_empty() {
                    true => "The owner decides it",
                    false => "The owner types a secret for it",
                };
                self.link(&mut change, self.store.has_phone().map_err(internal)?);
                let place = change.where_to_decide();
                return fail(
                    Code::OwnerOnly,
                    format!(
                        "Change {id} can't be approved in the chat. {how} at {place}. Give them that."
                    ),
                );
            };
            if !proof
                .allows
                .as_deref()
                .is_some_and(|allows| chat::same(allows, &right))
            {
                return fail(
                    Code::Invalid,
                    format!(
                        "Nothing was approved. `allows` must be these words, for the owner to see: {right}"
                    ),
                );
            }
        }
        if !change.action.at_once() {
            free(&busy, change.app.as_deref().unwrap_or_default())?;
        }
        let mut plan = match change.undoes {
            Some(past) => self.plan(
                &busy,
                &Action::Undo { id: past },
                &change.by,
                &Typed::new(),
                None,
            ),
            None => self.plan(&busy, &change.action, &change.by, &Typed::new(), quota),
        }
        .map_err(|e| Failure {
            message: format!(
                "This can't be done any more: {} Reject it, or ask for a new one.",
                e.message
            ),
            ..e
        })?;
        // How many changes there were lately was settled when it was proposed.
        let shown = &change.preview;
        let new = &plan.preview;
        // The data to erase must be the data that the owner had in mind.
        let last = |app: Option<&App>| app.map(|app| app.last);
        let current = self.store.app(&plan.app).map_err(internal)?;
        let other = matches!(plan.target, Target::Erased)
            && last(hidden.before.as_ref()) != last(current.as_ref());
        let changed_review = new.review != shown.review;
        let grew = changed_review
            || other
            || new.effects.iter().any(|e| !shown.effects.contains(e))
            || new.needs_approval.iter().any(|n| {
                !shown.needs_approval.contains(n) && !n.starts_with("Agents changed this app")
            })
            || new.asks != shown.asks;
        if grew {
            let step = self.step("The app changed since this was proposed, so it now does something else. Look at it again.");
            self.store
                .edit_change(id, |change, hidden| {
                    change.before = change
                        .before
                        .is_some()
                        .then(|| current.as_ref().map(|app| app.file.clone()))
                        .flatten();
                    change.preview = plan.preview;
                    change.steps.push(step);
                    hidden.before = current;
                })
                .map_err(internal)?;
            drop(busy);
            return self.change(id);
        }
        let review = plan
            .preview
            .review
            .as_ref()
            .ok_or_else(|| internal("Missing review.".into()))?;
        if proof.digest.as_ref() != Some(&review.digest) {
            return fail(Code::Conflict, "Review changed. Reload this change.");
        }
        if agent.is_some() && (review.private || review.risk_tier >= api::RiskTier::T3) {
            return fail(Code::OwnerOnly, "Only the owner can approve this change.");
        }
        let typed = proof.confirm_text.as_deref();
        if !crate::approval::confirms(review.confirm_text.as_deref(), typed) {
            let phrase = review.confirm_text.as_deref().unwrap_or_default();
            return fail(
                Code::Invalid,
                format!(
                    "What was typed isn't \"{phrase}\". Nothing has changed, and change {id} still waits."
                ),
            );
        }
        for (name, value) in given {
            if !plan.preview.asks.contains_key(name) {
                return fail(
                    Code::Invalid,
                    format!(
                        "This change doesn't ask for a secret called \"{}\".",
                        clean(name, 48)
                    ),
                );
            }
            type_in(&mut plan.target, name, value)?;
        }
        let missing = plan
            .preview
            .asks
            .keys()
            .find(|name| !given.contains_key(*name));
        if let Some(name) = missing {
            return fail(Code::Invalid, format!("Type in the secret `{name}` too."));
        }
        let step = match (agent, you.phone()) {
            (Some(agent), _) => format!("{agent} confirmed the reviewed change in the client."),
            // Their finger is on this change, so it says more than a code from the same device.
            (None, Some(phone)) if review.risk_tier >= api::RiskTier::T3 => {
                self.verify_signed(phone, id, &review.digest, proof.signed.as_ref())?;
                format!(
                    "The owner approved the reviewed change on {}, with their fingerprint, face or screen lock.",
                    api::their_phone(phone)
                )
            }
            (None, Some(phone)) => format!(
                "The owner approved the reviewed change on {}.",
                api::their_phone(phone)
            ),
            (None, None) => {
                if review.requires_totp {
                    self.verify_owner_code(proof.owner_code.as_deref())?;
                }
                "The owner approved the reviewed change privately.".into()
            }
        };
        let step = self.step(&step);
        self.store
            .edit_change(id, |change, hidden| {
                change.steps.push(step);
                change.state = State::Running;
                change.preview = plan.preview.clone();
                hidden.before = current;
            })
            .map_err(internal)?;
        let ready = self.ready(&mut busy, id, plan);
        drop(busy);
        self.begin(id, &change.by, Some(ready))
    }
    fn reject(&self, you: &Actor, id: u64, reason: &str) -> Answer {
        let busy = lock(&self.busy);
        self.authorize(you, None)?;
        let (change, _) = self.waiting(id)?;
        let who = match you {
            Actor::Owner { .. } => "The owner",
            // What waits is for the owner to see, and not for an agent that nobody watches.
            _ if *you != change.by => {
                return fail(Code::OwnerOnly, "Only the owner can turn this down.");
            }
            _ => chat::asker(you)?,
        };
        let reason = self.cut(&clean(reason, 300));
        let why = if reason.is_empty() {
            format!("{who} turned it down.")
        } else {
            format!("{who} turned it down: {reason}")
        };
        self.turn_down(id, &why).map_err(internal)?;
        drop(busy);
        self.change(id)
    }

    // For the other modules.

    /// Everything it takes to start an app as its record says.
    pub(crate) fn launch(&self, app: &App) -> Result<Launch, String> {
        let apps = self.store.apps()?;
        let config = self.config();
        let uses = app
            .links
            .iter()
            .filter_map(|(name, link)| {
                let provider = apps
                    .get(&link.app)
                    .filter(|p| p.born == link.born && !p.removed)?;
                let port = *provider.manifest.network.provides.get(name)?;
                let alias = provider.manifest.web.as_ref().map(|_| {
                    let (host, port) = config.app_host_port(&link.app);
                    let tls = config.address.is_some();
                    Alias { host, port, tls }
                });
                Some((
                    name.clone(),
                    Provided {
                        app: link.app.clone(),
                        port,
                        alias,
                    },
                ))
            })
            .collect();
        Ok(Launch {
            manifest: app.manifest.clone(),
            images: app.images.clone(),
            secrets: app
                .secrets
                .iter()
                .map(|(name, held)| (name.clone(), held.value.clone()))
                .collect(),
            url: config.app_url(&app.manifest.name),
            sign_in: config.app_url(PEOPLE),
            uses,
        })
    }
    pub(crate) fn redactor(&self) -> Result<Redactor, String> {
        let values = self.store.secrets()?;
        Ok(Redactor::new(values.iter().map(String::as_str)))
    }
    /// Without the values it is not known what to cut, so nothing is shown.
    pub(crate) fn cut(&self, text: &str) -> String {
        self.redactor().map_or_else(|e| e, |cut| cut.cut(text))
    }
    pub(crate) fn step(&self, text: &str) -> Step {
        Step {
            at: now(),
            text: self.cut(&clean(&self.cut(text), 600)),
        }
    }
}
/// What the owner types to bring every app back.
const BACKUP_PASSWORD: &str = "password";
/// Puts in what the owner typed.
fn type_in(target: &mut Target, name: &str, value: &str) -> Result<(), Failure> {
    match target {
        Target::App(app) => policy::type_in(app, name, value),
        Target::Setting(new) => settings::type_in(new, name, value),
        Target::RestoreBox(from) if name != BACKUP_PASSWORD => {
            settings::type_key(&mut from.0, name, value)
        }
        Target::RestoreBox(from) if !value.trim().is_empty() => {
            from.1 = value.trim().into();
            Ok(())
        }
        _ => fail(Code::Invalid, "Type the backup password."),
    }
}
fn free(busy: &BTreeMap<String, Work>, app: &str) -> Result<(), Failure> {
    match busy.get(app) {
        None => Ok(()),
        Some(Work {
            change: Some(id), ..
        }) if app.is_empty() => fail(
            Code::Busy,
            format!(
                "Change {id} is about the whole server, such as a backup. Wait until it is finished."
            ),
        ),
        Some(Work {
            change: Some(id), ..
        }) => fail(
            Code::Busy,
            format!(
                "Change {id} is being made to `{app}`. Wait until it is finished, then try again."
            ),
        ),
        Some(_) => fail(
            Code::Busy,
            format!("Trine is starting `{app}` again. Try again in a moment."),
        ),
    }
}
/// The file it applies, if it does.
pub(crate) fn action_file(action: &Action) -> &str {
    match action {
        Action::Apply { file } => file,
        _ => "",
    }
}
pub(crate) fn file_of<'a>(apps: &'a BTreeMap<String, App>, name: &str) -> &'a str {
    apps.get(name).map_or("", |app| &app.file)
}
fn coming(busy: &BTreeMap<String, Work>) -> BTreeMap<String, String> {
    busy.iter()
        .flat_map(|(app, work)| work.provides.iter().map(|p| (p.clone(), app.clone())))
        .collect()
}

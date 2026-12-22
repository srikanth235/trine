//! Answers requests. Every decision is made while holding `busy`, so two requests can't each be
//! fine alone and wrong together.
use crate::{
    auth::{self, Attempts},
    catalog,
    codes::{Codes, new_address, print_of},
    now,
    outside::Outside,
    policy::{self, Past, Plan, Target, World},
    record::{App, Saved, copy_id},
    store::{Hidden, Store, account_of},
    text::{Redactor, clean},
    wake::Memory,
    watch::Seen,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, RwLock, atomic::AtomicBool},
    time::{Duration, Instant},
};
use trine_core::{
    api::{
        self, Action, Actor, AppDetail, CatalogEntry, Change, Code, Envelope, Failure, Health,
        LogLine, Reply, Request, SendTo, State, Status, Step,
    },
    config::Config,
    config::is_address,
    host::{Host, Launch, Provided},
    manifest::is_name,
    paths::Paths,
    wake::AGENT,
};

/// Changes one agent may have waiting for the owner.
const WAITING_PER_AGENT: usize = 10;
/// Changes one agent may propose in an hour, over all apps and whatever becomes of them.
const PER_AGENT: u32 = 60;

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
    /// After the engine started, before an overdue backup runs.
    pub catch_up: Duration,
    /// How long a backup waits for an app that is being changed.
    pub lock_wait: Duration,
    /// How long a problem lasts before an agent or the owner hears of it.
    pub patience: Duration,
    /// How long an app has to be well for its problem to be over.
    pub settled: Duration,
    /// Between two runs of an agent for one problem.
    pub pause: Duration,
    /// After a run, before saying that it didn't help.
    pub grace: Duration,
    /// After a problem that was told of, before the same app's next is.
    pub quiet: Duration,
    /// Before a message that didn't go out is sent again. Then longer.
    pub resend: Duration,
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
            catch_up: Duration::from_secs(300),
            lock_wait: Duration::from_secs(1800),
            patience: Duration::from_secs(180),
            settled: Duration::from_secs(300),
            pause: Duration::from_secs(1800),
            grace: Duration::from_secs(60),
            quiet: Duration::from_secs(3600),
            resend: Duration::from_secs(60),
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
            // The demo asks for one itself.
            catch_up: Duration::from_secs(3600),
            lock_wait: Duration::from_secs(60),
            patience: Duration::from_secs(8),
            settled: Duration::from_secs(10),
            pause: Duration::from_secs(30),
            grace: Duration::from_secs(5),
            quiet: Duration::from_secs(30),
            resend: Duration::from_secs(5),
        }
    }
}

pub(crate) struct Engine {
    pub(crate) store: Store,
    pub(crate) host: Arc<dyn Host>,
    pub(crate) config: Config,
    pub(crate) paths: Paths,
    pub(crate) started: Instant,
    simulated: bool,
    pub(crate) timing: Timing,
    attempts: Attempts,
    /// The lock of each app that is being worked on.
    busy: Mutex<BTreeMap<String, Work>>,
    pub(crate) seen: Mutex<BTreeMap<String, Seen>>,
    /// Held for reading while a change needs images that no record names yet.
    pub(crate) images: RwLock<()>,
    pub(crate) outside: Arc<dyn Outside>,
    /// What `wake` remembers.
    pub(crate) memory: Mutex<Memory>,
    /// Nothing else is locked while this is, so it can be taken at any time.
    pub(crate) codes: Mutex<Codes>,
    /// Whether messages are being sent.
    pub(crate) sending: AtomicBool,
}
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
    held: Held,
    plan: Plan,
}
impl Drop for Held {
    fn drop(&mut self) {
        lock(&self.engine.busy).remove(&self.app);
    }
}
/// A panic in another request doesn't make the data wrong: it is replaced, never half edited.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

type Answer = Result<Reply, Failure>;

fn fail<T>(code: Code, message: impl Into<String>) -> Result<T, Failure> {
    Err(Failure {
        code,
        message: message.into(),
    })
}
fn internal(message: String) -> Failure {
    Failure {
        code: Code::Internal,
        message,
    }
}
fn no_change<T>(id: u64) -> Result<T, Failure> {
    fail(Code::NotFound, format!("There is no change {id}."))
}

impl Engine {
    pub(crate) fn new(
        store: Store,
        paths: &Paths,
        config: &Config,
        host: Arc<dyn Host>,
        outside: Arc<dyn Outside>,
        simulated: bool,
        timing: Timing,
    ) -> Arc<Self> {
        Arc::new(Self {
            memory: Mutex::new(Memory::load(&store)),
            codes: Mutex::new(Codes::load(&store)),
            sending: AtomicBool::new(false),
            outside,
            store,
            host,
            config: config.clone(),
            paths: paths.clone(),
            started: Instant::now(),
            simulated,
            timing,
            attempts: Attempts::default(),
            busy: Mutex::default(),
            seen: Mutex::default(),
            images: RwLock::default(),
        })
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
        let Envelope {
            token,
            agent,
            request,
        } = envelope;
        match request {
            Request::SignIn { password } => return self.sign_in(&password, from),
            Request::SetUp { code, password } => return self.set_up(&code, &password, from),
            _ => {}
        }
        let Some(you) = auth::who(&self.store, &token, agent.as_deref(), from).map_err(internal)?
        else {
            return fail(
                Code::SignIn,
                if token.is_empty() && agent.is_some() {
                    "Trine doesn't know the user that this runs as."
                } else {
                    "This needs a token. The owner signs in with the password; an agent uses the token the owner made for it."
                },
            );
        };
        let owners = matches!(
            request,
            Request::Approve { .. }
                | Request::Reject { .. }
                | Request::Reveal { .. }
                | Request::Agents
                | Request::AddAgent { .. }
                | Request::RemoveAgent { .. }
                | Request::LetIn
                | Request::RemoveAccount { .. }
                | Request::Messages
                | Request::SendMessages { .. }
                | Request::SignOut
                | Request::BackupPassword
                | Request::SavedBackupPassword
                | Request::RestoreBox { .. }
                | Request::WakeTest
        );
        if owners && you != Actor::Owner {
            return fail(
                Code::OwnerOnly,
                "Only the owner can do this, in the dashboard. Ask them to.",
            );
        }
        match request {
            Request::Status => self.status(you).map_err(internal),
            Request::App { app } => self.app(&app),
            Request::Logs { app, lines } => self.logs(&app, lines),
            Request::Catalog => self.catalog().map_err(internal),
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
                Ok(Reply::Preview(self.plan(&busy, &action, &you)?.preview))
            }
            Request::Propose { action, reason } => self.propose(you, action, &reason),
            Request::Undo { id, reason } => self.undo(you, id, &reason),
            Request::Approve { id, secrets } => self.approve(id, secrets, None),
            Request::ApproveWithCode { id, code } => {
                self.waiting(id)?;
                let seen = self.check_code(id, &code)?;
                self.approve(id, BTreeMap::new(), Some(&seen))
            }
            Request::Reject { id, reason } => self.reject(id, &reason),
            Request::Reveal { app, secret } => self.reveal(&app, &secret),
            Request::Agents => {
                let agents = self.store.agents().map_err(internal)?;
                let accounts = self.store.accounts().map_err(internal)?;
                Ok(Reply::Agents { agents, accounts })
            }
            Request::AddAgent { name } => self.add_agent(&name),
            Request::RemoveAgent { name } => self.remove_agent(&name),
            // From the web server, this would let in everyone who reaches it.
            Request::LetIn if agent.is_none() => fail(
                Code::Invalid,
                "Run `trine connect-agents` on the server, as the user your agents run as.",
            ),
            Request::LetIn => self.let_in(from),
            Request::RemoveAccount { user } => self.remove_account(&user),
            Request::Messages => {
                let url = self.address().map_err(internal)?;
                Ok(Reply::Messages { url })
            }
            Request::SendMessages { to } => self.send_messages_to(to),
            Request::SignOut => {
                self.store
                    .end_session(&auth::hash(&token))
                    .map_err(internal)?;
                Ok(Reply::Done)
            }
            Request::BackupPassword => {
                let value = self.backup_password().map_err(internal)?;
                Ok(Reply::Secret { value })
            }
            Request::SavedBackupPassword => {
                self.password_saved().map_err(internal)?;
                Ok(Reply::Done)
            }
            Request::RestoreBox { to, password } => self.restore_box(you, &to, password.trim()),
            Request::WakeTest => match self.wake_test().map_err(internal)? {
                Ok(()) => Ok(Reply::Done),
                Err(why) => fail(Code::Invalid, why),
            },
            Request::WakeReport { ok, words } => {
                let woken = you == Actor::Agent { name: AGENT.into() };
                if woken && self.wake_report(ok, &words).map_err(internal)? {
                    return Ok(Reply::Done);
                }
                fail(
                    Code::Invalid,
                    "Only the agent that Trine woke reports, while it runs.",
                )
            }
            Request::Fault { app, fault } => {
                if !self.simulated {
                    return fail(Code::Invalid, "Only `trine dev` can make things go wrong.");
                }
                self.present(&app)?;
                self.host
                    .fault(&app, fault)
                    .or_else(|e| fail(Code::Invalid, e))?;
                Ok(Reply::Done)
            }
            Request::SignIn { .. } | Request::SetUp { .. } => unreachable!("answered above"),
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
        let right = self
            .attempts
            .attempt(from, || auth::is_password(&self.store, password))
            .or_else(|e| fail(Code::SignIn, e))?;
        if !right {
            return fail(Code::SignIn, "That isn't the password.");
        }
        let token = auth::new_session(&self.store).map_err(internal)?;
        Ok(Reply::Token { token })
    }
    fn set_up(&self, code: &str, password: &str, from: u32) -> Answer {
        if !(10..=1024).contains(&password.chars().count()) {
            return fail(
                Code::Invalid,
                "Choose a password of at least 10 characters.",
            );
        }
        let right = self
            .attempts
            .attempt(from, || {
                // Using the code up comes first, so that it can't work twice.
                let right = auth::is_setup_code(&self.store, code)?;
                if right {
                    auth::end_setup_code(&self.store)?;
                    auth::set_password(&self.store, password)?;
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
        let token = auth::new_session(&self.store).map_err(internal)?;
        Ok(Reply::Token { token })
    }
    fn add_agent(&self, name: &str) -> Answer {
        if name == AGENT {
            return fail(
                Code::Invalid,
                "`wake` is the agent that Trine starts itself. Choose another name.",
            );
        }
        if !is_name(name) {
            return fail(
                Code::Invalid,
                "Use up to 32 lowercase letters, digits and dashes for an agent's name, starting with a letter.",
            );
        }
        let agents = self.store.agents().map_err(internal)?;
        if agents.iter().any(|agent| agent.name == name) {
            return fail(
                Code::Invalid,
                format!(
                    "There is an agent called `{name}` already. Remove it first, or choose another name."
                ),
            );
        }
        let token = auth::new_token().map_err(internal)?;
        self.store
            .put_agent(name, &auth::hash(&token), now())
            .map_err(internal)?;
        Ok(Reply::Token { token })
    }
    fn remove_agent(&self, name: &str) -> Answer {
        let _busy = lock(&self.busy);
        if !self.store.remove_agent(name).map_err(internal)? {
            return fail(
                Code::NotFound,
                format!("There is no agent called \"{}\".", clean(name, 40)),
            );
        }
        self.turn_down_all_of(name)
    }
    /// `name` may also be `@ana`, for all agents of that account.
    fn turn_down_all_of(&self, name: &str) -> Answer {
        let agent = Actor::Agent { name: name.into() };
        for change in self.waiting_of(&agent).map_err(internal)? {
            self.turn_down(change.id, "Its agent was removed.")
                .map_err(internal)?;
        }
        Ok(Reply::Done)
    }
    fn let_in(&self, uid: u32) -> Answer {
        if uid == 0 && !self.simulated {
            return fail(
                Code::Invalid,
                "Agents don't run as root. Do this as the user yours run as, without sudo.",
            );
        }
        let Some(user) = auth::user_name(uid) else {
            return fail(Code::Invalid, "The user you run as has no name here.");
        };
        self.store
            .put_account(&user, uid, now())
            .map_err(internal)?;
        Ok(Reply::Done)
    }
    fn remove_account(&self, user: &str) -> Answer {
        let _busy = lock(&self.busy);
        if !self.store.remove_account(user).map_err(internal)? {
            return fail(
                Code::NotFound,
                format!("Agents of \"{}\" weren't let in.", clean(user, 40)),
            );
        }
        self.turn_down_all_of(&format!("@{user}"))
    }
    fn send_messages_to(self: &Arc<Self>, to: SendTo) -> Answer {
        let url = match to {
            SendTo::Nowhere => None,
            SendTo::New => Some(new_address().map_err(internal)?),
            SendTo::Url(url) => {
                let url = url.trim().to_owned();
                let host = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"));
                if host.is_none_or(|h| h.is_empty() || h.starts_with('/'))
                    || url.len() > 1000
                    || !url.bytes().all(|b| b.is_ascii_graphic())
                {
                    return fail(
                        Code::Invalid,
                        "The address must look like https://ntfy.sh/a-long-name-nobody-guesses.",
                    );
                }
                Some(url)
            }
        };
        self.change_address(url.as_deref()).map_err(internal)?;
        Ok(Reply::Messages { url })
    }

    // What is there.

    fn present(&self, name: &str) -> Result<App, Failure> {
        match self.store.app(name).map_err(internal)? {
            Some(app) => Ok(app),
            None => fail(
                Code::NotFound,
                format!("There is no app called \"{}\".", clean(name, 40)),
            ),
        }
    }
    fn status(&self, you: Actor) -> Result<Reply, String> {
        let facts = self.host.facts()?;
        let apps = self.store.apps()?;
        let waiting = self.store.changes_in(State::Waiting)?;
        let mut problems = self.problems(&apps, facts.disk);
        problems.extend(self.backup_problems(&apps)?);
        let (runs, notify_failed) = self.runs()?;
        Ok(Reply::Status(Status {
            runs,
            notify_failed,
            host: facts.name,
            version: env!("CARGO_PKG_VERSION").into(),
            simulated: self.simulated,
            you,
            memory: facts.memory,
            disk: facts.disk,
            waiting: self.shown(waiting)?,
            problems,
            apps: apps.values().map(|app| self.summary(app)).collect(),
            backup: self.backup_state()?,
        }))
    }
    fn summary(&self, app: &App) -> api::App {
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
        let vitals = seen.vitals.filter(|_| app.wanted);
        api::App {
            name: manifest.name.clone(),
            title: manifest.title.clone(),
            about: manifest.about.clone(),
            health,
            url: manifest
                .web
                .as_ref()
                .filter(|_| !app.removed)
                .map(|_| self.config.app_url(&manifest.name)),
            version: app.version(),
            memory: vitals.as_ref().map(|v| api::Usage {
                total_mib: v.memory_total_kib / 1024,
                used_mib: v.memory_total_kib.saturating_sub(v.memory_available_kib) / 1024,
            }),
            disk: vitals.as_ref().map(|v| api::Usage {
                total_mib: v.disk_total_mib,
                used_mib: v.disk_total_mib.saturating_sub(v.disk_free_mib),
            }),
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
    fn in_backup(&self, app: &App) -> Result<Vec<Saved>, Failure> {
        if self.config.backup.is_none() {
            return Ok(vec![]);
        }
        let mut copies = self.store.remote(&app.manifest.name).map_err(internal)?;
        copies.retain(|copy| copy.app.born == app.born);
        Ok(copies)
    }
    fn logs(&self, name: &str, lines: u32) -> Answer {
        let born = self.present(name)?.born;
        let logs = self
            .logs_since(born, name, lines.clamp(1, 1000))
            .map_err(internal)?;
        let cut = self.redactor().map_err(internal)?;
        let lines = logs
            .into_iter()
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
    fn catalog(&self) -> Result<Reply, String> {
        let installed = self.store.apps()?;
        let apps = catalog::read(&self.paths.apps)
            .into_iter()
            .map(|(manifest, file)| CatalogEntry {
                installed: installed.get(&manifest.name).is_some_and(|a| !a.removed),
                manifest,
                file,
            })
            .collect();
        Ok(Reply::Catalog { apps })
    }
    fn reveal(&self, app: &str, secret: &str) -> Answer {
        match self.present(app)?.secrets.get(secret) {
            Some(held) => Ok(Reply::Secret {
                value: held.value.clone(),
            }),
            None => fail(
                Code::NotFound,
                format!(
                    "`{app}` has no value for a secret called \"{}\".",
                    clean(secret, 48)
                ),
            ),
        }
    }

    // Changes.

    fn change(&self, id: u64) -> Answer {
        match self.store.change(id).map_err(internal)? {
            Some((change, _)) => {
                let mut shown = self.shown(vec![change]).map_err(internal)?;
                Ok(Reply::Change(shown.remove(0)))
            }
            None => no_change(id),
        }
    }
    /// Fills in whether each can be undone now.
    fn shown(&self, mut changes: Vec<Change>) -> Result<Vec<Change>, String> {
        let apps = self.store.apps()?;
        for change in &mut changes {
            let app = change.app.as_ref().and_then(|name| apps.get(name));
            change.can_undo = can_undo(change, app);
            change.code = self.takes_code(change)?;
        }
        Ok(changes)
    }
    fn plan(
        &self,
        busy: &BTreeMap<String, Work>,
        action: &Action,
        by: &Actor,
    ) -> Result<Plan, Failure> {
        let apps = self.store.apps().map_err(internal)?;
        let name = match action {
            Action::Apply { file } => trine_core::manifest::Manifest::parse(file)
                .map(|m| m.name)
                .unwrap_or_default(),
            Action::Start { app }
            | Action::Stop { app }
            | Action::Restart { app }
            | Action::SetSecret { app, .. }
            | Action::Restore { app, .. }
            | Action::Remove { app }
            | Action::Erase { app, .. } => app.clone(),
            Action::Backup => return self.plan_backup(by),
            Action::RestoreBox => String::new(),
        };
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
        let world = World {
            apps: &apps,
            coming: &coming(busy),
            copy: copy.as_ref(),
            in_backup: self.config.backup.is_some()
                && !self.store.remote(&name).map_err(internal)?.is_empty(),
            recent: self.recent(&name)?,
        };
        let plan = policy::plan(&world, action, by)?;
        // A running backup may just be sending it there.
        if matches!(action, Action::Erase { backup: true, .. }) {
            free(busy, "")?;
        }
        Ok(plan)
    }
    fn plan_backup(&self, by: &Actor) -> Result<Plan, Failure> {
        if self.config.backup.is_none() {
            return fail(
                Code::Invalid,
                "Backups aren't set up. The owner adds `[backup]` with `to` to /etc/trine/config.toml.",
            );
        }
        let recent = self.store.count_agent_backups(now() - 3600);
        if matches!(by, Actor::Agent { .. }) && recent.map_err(internal)? > 0 {
            return fail(
                Code::Invalid,
                "An agent asked for a backup within the last hour. Wait a while, then ask again.",
            );
        }
        let apps = BTreeMap::new();
        let world = World {
            apps: &apps,
            coming: &BTreeMap::new(),
            copy: None,
            in_backup: false,
            recent: 0,
        };
        policy::plan(&world, &Action::Backup, by)
    }
    fn restore_box(self: &Arc<Self>, you: Actor, to: &str, password: &str) -> Answer {
        if !is_address(to) {
            return fail(
                Code::Invalid,
                "The backup is a full path such as /mnt/usb/trine, or an address such as sftp:user@host:/backups.",
            );
        }
        if password.is_empty() {
            return fail(Code::Invalid, "Type the backup password.");
        }
        let repository = self
            .repository_at(to, password.into())
            .or_else(|e| fail(Code::Invalid, e))?;
        let mut busy = lock(&self.busy);
        let empty = self.store.apps().map_err(internal)?.is_empty();
        if !empty && self.ledger().map_err(internal)?.owed.is_empty() {
            return fail(
                Code::Invalid,
                "This only works on a server without apps. Single apps are restored from their page.",
            );
        }
        let plan = policy::plain(
            Action::RestoreBox,
            Target::RestoreBox(Box::new(repository)),
            "Brings back every app from the backup.",
        );
        let why = "Bringing the apps back from a backup.";
        let (id, ready) = self.record(&mut busy, you, plan, why, None, None)?;
        drop(busy);
        self.begin(id, ready)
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
        if !can_undo(&change, apps.get(&name)) {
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
            apps: &apps,
            coming: &coming(busy),
            copy: None,
            in_backup: false,
            recent: self.recent(&name)?,
        };
        policy::plan_undo(&world, &past, by)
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
    fn recent(&self, app: &str) -> Result<u32, Failure> {
        self.store
            .count_by_agents(app, now() - 3600)
            .map_err(internal)
    }
    pub(crate) fn propose(self: &Arc<Self>, you: Actor, action: Action, reason: &str) -> Answer {
        let mut busy = lock(&self.busy);
        let plan = self.plan(&busy, &action, &you)?;
        let given = match action {
            Action::SetSecret { value, .. } => value,
            _ => None,
        };
        let (id, ready) = self.record(&mut busy, you, plan, reason, None, given)?;
        drop(busy);
        self.begin(id, ready)
    }
    fn undo(self: &Arc<Self>, you: Actor, id: u64, reason: &str) -> Answer {
        let mut busy = lock(&self.busy);
        let plan = self.plan_undo(&busy, id, &you)?;
        let (id, ready) = self.record(&mut busy, you, plan, reason, Some(id), None)?;
        drop(busy);
        self.begin(id, ready)
    }
    /// Puts a change on record. It is ready to begin unless the owner has to have a look.
    fn record(
        self: &Arc<Self>,
        busy: &mut BTreeMap<String, Work>,
        by: Actor,
        plan: Plan,
        reason: &str,
        undoes: Option<u64>,
        given: Option<String>,
    ) -> Result<(u64, Option<Ready>), Failure> {
        free(busy, &plan.app)?;
        let mut reason = clean(reason, 300);
        if let Some(value) = &given {
            reason = Redactor::new([value.as_str()]).cut(&reason);
        }
        reason = self.cut(&reason);
        if reason.is_empty() {
            return fail(Code::Invalid, "Say why in one sentence, in `reason`.");
        }
        if let Actor::Agent { name } = &by {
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
        let waits = !plan.preview.needs_approval.is_empty() || !plan.preview.asks.is_empty();
        let mut change = Change {
            id: 0,
            app,
            by,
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
            undoes,
            undone_by: None,
            can_undo: false,
            code: false,
        };
        let replaced = if waits {
            self.make_room(&change)?
        } else {
            vec![]
        };
        let hidden = Hidden {
            before: current,
            given,
            ..Hidden::default()
        };
        self.store
            .add_change(&mut change, &hidden)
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
        let waiting = self.waiting_of(&new.by).map_err(internal)?;
        let (same, others): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|c| {
            c.by == new.by && c.app == new.app && c.action.kind() == new.action.kind()
        });
        if new.by != Actor::Owner && others.len() >= WAITING_PER_AGENT {
            return fail(
                Code::Invalid,
                format!(
                    "{WAITING_PER_AGENT} of your changes wait for the owner already. Ask them to decide on those first."
                ),
            );
        }
        Ok(same.iter().map(|c| c.id).collect())
    }
    /// Those of an account's other agents too.
    fn waiting_of(&self, by: &Actor) -> Result<Vec<Change>, String> {
        let account = |by: &Actor| match by {
            Actor::Agent { name } => account_of(name).to_owned(),
            _ => String::new(),
        };
        let mine = account(by);
        let mut waiting = self.store.changes_in(State::Waiting)?;
        waiting.retain(|c| c.by == *by || !mine.is_empty() && account(&c.by) == mine);
        Ok(waiting)
    }
    fn turn_down(&self, id: u64, why: &str) -> Result<(), String> {
        let step = self.step(why);
        self.store.edit_change(id, |change, hidden| {
            change.state = State::Rejected;
            change.finished = Some(now());
            change.steps.push(step);
            hidden.given = None;
        })
    }
    /// Takes the app's lock.
    fn ready(self: &Arc<Self>, busy: &mut BTreeMap<String, Work>, id: u64, plan: Plan) -> Ready {
        let provides = match &plan.target {
            Target::App(app) if !app.removed => {
                app.manifest.network.provides.keys().cloned().collect()
            }
            _ => vec![],
        };
        let held = self.take(busy, &plan.app, Some(id), provides);
        Ready { held, plan }
    }
    /// Carries a change out in a thread of its own. Nobody may hold `busy` here: when there can't
    /// be a thread, the app's lock is let go at once.
    fn begin(self: &Arc<Self>, id: u64, ready: Option<Ready>) -> Answer {
        if let Some(Ready { held, plan }) = ready {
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
    /// With a code, `seen` is what the change was in the message.
    fn approve(
        self: &Arc<Self>,
        id: u64,
        given: BTreeMap<String, String>,
        seen: Option<&str>,
    ) -> Answer {
        let mut busy = lock(&self.busy);
        let (change, hidden) = self.waiting(id)?;
        if seen.is_some_and(|seen| *seen != print_of(&change)) {
            return fail(
                Code::Invalid,
                "The change isn't what it was when the owner got that code. They get a new message about it.",
            );
        }
        free(&busy, change.app.as_deref().unwrap_or_default())?;
        let mut plan = match change.undoes {
            Some(past) => self.plan_undo(&busy, past, &change.by),
            None => {
                let mut action = change.action.clone();
                if let Action::SetSecret { value, .. } = &mut action {
                    value.clone_from(&hidden.given);
                }
                self.plan(&busy, &action, &change.by)
            }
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
        let grew = other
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
            return self.change(id);
        }
        for name in given.keys() {
            if !plan.preview.asks.contains_key(name) {
                return fail(
                    Code::Invalid,
                    format!(
                        "This change doesn't ask for a secret called \"{}\".",
                        clean(name, 48)
                    ),
                );
            }
        }
        if let Target::App(target) = &mut plan.target {
            for name in plan.preview.asks.keys() {
                let Some(value) = given.get(name) else {
                    return fail(Code::Invalid, format!("Type in the secret `{name}` too."));
                };
                policy::check_value(value)?;
                let held = crate::record::Held {
                    value: value.clone(),
                    typed: true,
                };
                target.secrets.insert(name.clone(), held);
            }
        }
        let step = seen.map(|_| self.step("The owner approved it with the code from their phone."));
        self.store
            .edit_change(id, |change, hidden| {
                change.steps.extend(step);
                change.state = State::Running;
                change.preview = plan.preview.clone();
                hidden.before = current;
            })
            .map_err(internal)?;
        let ready = self.ready(&mut busy, id, plan);
        drop(busy);
        self.begin(id, Some(ready))
    }
    fn reject(&self, id: u64, reason: &str) -> Answer {
        let _busy = lock(&self.busy);
        self.waiting(id)?;
        let reason = clean(reason, 300);
        let why = if reason.is_empty() {
            "The owner turned it down.".into()
        } else {
            format!("The owner turned it down: {reason}")
        };
        self.turn_down(id, &why).map_err(internal)?;
        self.change(id)
    }

    // For the other modules.

    /// Everything it takes to start an app as its record says.
    pub(crate) fn launch(&self, app: &App) -> Result<Launch, String> {
        let apps = self.store.apps()?;
        let uses = app
            .links
            .iter()
            .filter_map(|(name, link)| {
                let provider = apps
                    .get(&link.app)
                    .filter(|p| p.born == link.born && !p.removed)?;
                let port = *provider.manifest.network.provides.get(name)?;
                Some((
                    name.clone(),
                    Provided {
                        app: link.app.clone(),
                        port,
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
            url: self.config.app_url(&app.manifest.name),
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
fn free(busy: &BTreeMap<String, Work>, app: &str) -> Result<(), Failure> {
    match busy.get(app) {
        None => Ok(()),
        Some(Work {
            change: Some(id), ..
        }) if app.is_empty() => fail(
            Code::Busy,
            format!("Change {id} is backing up or restoring already. Wait until it is finished."),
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
fn coming(busy: &BTreeMap<String, Work>) -> BTreeMap<String, String> {
    busy.iter()
        .flat_map(|(app, work)| work.provides.iter().map(|p| (p.clone(), app.clone())))
        .collect()
}
/// Only an app's newest change can be undone: the app's record says which one made it.
fn can_undo(change: &Change, app: Option<&App>) -> bool {
    change.state == State::Done
        && change.preview.undoable
        && app.is_some_and(|app| app.last == change.id)
}

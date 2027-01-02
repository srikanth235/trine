//! Tests of the whole engine on the simulated machine.
mod alerts;
mod approvals;
mod backup;
mod chat;
mod crash;
mod emergency;
mod folders;
mod gateway;
mod images;
mod objectives;
mod ops;
mod people;
mod phone;
mod places;
mod policy;
mod recurring;
mod rules;
mod settings;
mod wake;

use crate::{
    auth,
    engine::{Engine, Timing},
    server,
    simulated::Simulated,
    store::Store,
};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use trine_core::{
    address::Address,
    api::{
        Action, AppDetail, Change, Code, Envelope, Fault, Health, Reply, Request, State, Status,
    },
    config::{Backup, Config},
    host::Host,
    paths::Paths,
};

const NOTES: &str = r#"
name = "notes"
title = "Notes"
about = "Keeps notes."
memory = "256M"
disk = "1G"
[web]
port = 8080
[secrets]
session = { generate = 32 }
[services.app]
image = "docker.io/example/notes:1.0"
data = ["/data"]
[services.app.env]
KEY = "{{secret.session}}"
"#;

pub struct Home {
    dir: PathBuf,
    pub engine: Arc<Engine>,
    owner: String,
    agent: String,
    config: Config,
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
fn quick() -> Timing {
    Timing {
        healthy: Duration::from_millis(80),
        healthy_big: Duration::from_millis(80),
        look: Duration::from_millis(4),
        watch: Duration::from_millis(10),
        retry: Duration::from_millis(20),
        retry_most: Duration::from_millis(100),
        catch_up: Duration::from_secs(3600),
        lock_wait: Duration::from_millis(200),
        patience: Duration::from_millis(150),
        settled: Duration::from_millis(200),
        pause: Duration::from_millis(200),
        served: Duration::from_millis(400),
    }
}
fn new_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("trine-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}
fn engine_in(dir: &std::path::Path, host: Arc<dyn Host>, config: &Config) -> Arc<Engine> {
    engine_parts(dir, host, config, Arc::default())
}
fn engine_parts(
    dir: &std::path::Path,
    host: Arc<dyn Host>,
    config: &Config,
    outside: Arc<wake::Fake>,
) -> Arc<Engine> {
    let mut paths = Paths::inside(dir);
    paths.apps = dir.join("apps");
    let store = Store::open(&paths).unwrap();
    Engine::new(store, &paths, config, host, outside, true, quick()).unwrap()
}
/// Where a web proxy of the owner's answers.
fn behind_a_proxy(name: &str, port: Option<u16>) -> Config {
    Config {
        address: Address::read(name, true, port).unwrap(),
        ..Config::default()
    }
}
/// Backups in this folder, as if the owner had set that up before.
fn backup_in(to: &std::path::Path) -> Option<Backup> {
    Some(Backup {
        to: to.to_str().unwrap().into(),
        ..Backup::default()
    })
}
impl Home {
    pub fn new() -> Self {
        let dir = new_dir();
        let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
        Self::with(dir, Arc::new(host))
    }
    fn with(dir: PathBuf, host: Arc<dyn Host>) -> Self {
        Self::configured(dir, host, Config::default())
    }
    fn configured(dir: PathBuf, host: Arc<dyn Host>, config: Config) -> Self {
        let engine = engine_in(&dir, host, &config);
        let owner = auth::new_session(&engine.store).unwrap();
        let agent = auth::new_token().unwrap();
        engine
            .store
            .put_agent("helper", &auth::hash(&agent))
            .unwrap();
        engine.wake().unwrap();
        Self {
            dir,
            engine,
            owner,
            agent,
            config,
        }
    }
    /// Another engine on the same folder, as after a crash. The owner stays signed in.
    fn restart(&mut self, host: Arc<dyn Host>) {
        self.engine = engine_in(&self.dir, host, &self.config);
        self.engine.wake().unwrap();
    }
    fn restart_with(&mut self, host: Arc<dyn Host>, config: &Config, fake: Arc<wake::Fake>) {
        // Nothing of the old engine goes on, as if its process had ended. An idle one stands in
        // until its threads have let go.
        let idle = new_dir();
        let stand_in = engine_in(&idle, host.clone(), &Config::default());
        let gone = Arc::downgrade(&std::mem::replace(&mut self.engine, stand_in));
        while gone.strong_count() > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.engine = engine_parts(&self.dir, host, config, fake);
        let _ = std::fs::remove_dir_all(idle);
        self.engine.wake().unwrap();
    }
    /// As many runs as a day allows, all of them over.
    fn fill_the_days_runs(&self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let runs: Vec<_> = (1..=6)
            .map(|id| {
                serde_json::json!({
                    "run": {"id": id, "started": 0, "ended": 0, "app": null, "why": "", "outcome": null, "words": null, "changes": []},
                    "about": "app:other", "after": 0, "started": now, "ok": true,
                })
            })
            .collect();
        let memory = serde_json::json!({"troubles": {}, "runs": runs, "failed": [], "notes": []});
        *crate::engine::lock(&self.engine.memory) = serde_json::from_value(memory).unwrap();
    }
    fn fail_on_record(&self, id: u64) {
        self.engine
            .store
            .edit_change(id, |change, _| change.state = State::Failed)
            .unwrap();
    }
    fn newest(&self) -> u64 {
        self.engine.store.changes(None, None, 1).unwrap()[0].id
    }
    fn ask(&self, token: &str, request: Request) -> Reply {
        let token = token.into();
        let envelope = Envelope {
            token,
            agent: None,
            request,
        };
        self.engine.handle(envelope, 1000)
    }
    /// A program on the engine's own socket, without a token.
    fn as_user(&self, uid: u32, agent: &str, request: Request) -> Reply {
        let envelope = Envelope {
            token: String::new(),
            agent: Some(agent.into()),
            request,
        };
        self.engine.handle(envelope, uid)
    }
    pub fn owner(&self, request: Request) -> Reply {
        self.ask(&self.owner, request)
    }
    pub fn agent(&self, request: Request) -> Reply {
        self.ask(&self.agent, request)
    }
    pub fn status(&self) -> Status {
        match self.agent(Request::Status) {
            Reply::Status(status) => status,
            other => panic!("{other:?}"),
        }
    }
    pub fn app(&self, app: &str) -> AppDetail {
        match self.agent(Request::App { app: app.into() }) {
            Reply::App(app) => app,
            other => panic!("{other:?}"),
        }
    }
    fn change(&self, id: u64) -> Change {
        change(self.agent(Request::Change { id }))
    }
    /// Follows a change to where it stops.
    fn follow(&self, reply: Reply) -> Change {
        let mut change = change(reply);
        let start = Instant::now();
        let app = change.app.clone().unwrap_or_default();
        while change.state == State::Running || self.engine.is_busy(&app) {
            // A backup runs restic, which works on the password for a second each time.
            assert!(start.elapsed() < Duration::from_secs(120), "{change:#?}");
            std::thread::sleep(Duration::from_millis(3));
            change = self.change(change.id);
        }
        change
    }
    /// Trine may just be starting the app again.
    fn when_free(&self, token: &str, request: Request) -> Change {
        loop {
            match self.ask(token, request.clone()) {
                Reply::Error(e) if e.code == Code::Busy => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                reply => return self.follow(reply),
            }
        }
    }
    pub fn agent_does(&self, action: Action) -> Change {
        self.when_free(&self.agent, propose(action))
    }
    /// Exercise the agent proposal and the separate owner decision for fixture work.
    fn reviewed(&self, action: Action) -> Change {
        let next = self.agent_does(action);
        if next.state == State::Waiting {
            assert!(next.preview.asks.is_empty());
            self.approve(next.id, &[])
        } else {
            next
        }
    }
    pub fn owner_does(&self, action: Action) -> Change {
        self.when_free(&self.owner, propose(action))
    }
    pub fn agent_undoes(&self, id: u64) -> Change {
        self.reviewed(Action::Undo { id })
    }
    fn approve(&self, id: u64, secrets: &[(&str, &str)]) -> Change {
        self.follow(self.owner(approve(&self.change(id), secrets)))
    }
    /// What the owner gets to see when they ask for a secret or a token.
    fn told(&self, action: Action) -> String {
        let told = change(self.owner(propose(action))).told;
        told.expect("told").text
    }
    fn wait_for(&self, app: &str, health: Health) {
        let start = Instant::now();
        while self.app(app).app.health != health {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{app} should be {health:?}, but is {:?}",
                self.app(app).app.health
            );
            std::thread::sleep(Duration::from_millis(3));
        }
    }
    fn fault(&self, app: &str, fault: Fault) {
        let app = app.into();
        assert_eq!(self.agent(Request::Fault { app, fault }), Reply::Done);
    }
    /// Opens the app's page, which adds an entry to its data, and says how many there are.
    fn visit(&self, app: &str) -> u64 {
        let socket = Paths::inside(&self.dir).web().join(format!("{app}.sock"));
        let mut stream = UnixStream::connect(socket).unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut page = String::new();
        stream.read_to_string(&mut page).unwrap();
        let entries = page
            .split("Entries</dt><dd>")
            .nth(1)
            .unwrap_or_else(|| panic!("{page}"));
        entries.split('<').next().unwrap().parse().unwrap()
    }
}
fn change(reply: Reply) -> Change {
    match reply {
        Reply::Change(change) => change,
        other => panic!("{other:?}"),
    }
}
fn error(reply: Reply) -> (Code, String) {
    match reply {
        Reply::Error(e) => (e.code, e.message),
        other => panic!("{other:?}"),
    }
}
fn propose(action: Action) -> Request {
    typing(action, &[])
}
fn undo(id: u64) -> Request {
    propose(Action::Undo { id })
}
fn typed(secrets: &[(&str, &str)]) -> BTreeMap<String, String> {
    secrets
        .iter()
        .map(|(name, value)| ((*name).into(), (*value).into()))
        .collect()
}
/// What the owner does when they type a secret at once.
fn typing(action: Action, secrets: &[(&str, &str)]) -> Request {
    Request::Propose {
        action,
        reason: "A test.".into(),
        secrets: typed(secrets),
    }
}
fn approve(change: &Change, secrets: &[(&str, &str)]) -> Request {
    let review = change.preview.review.as_ref().unwrap();
    Request::Approve {
        signed: None,
        digest: Some(review.digest.clone()),
        confirm_text: review.confirm_text.clone(),
        owner_code: None,
        id: change.id,
        allows: None,
        secrets: typed(secrets),
    }
}
fn show(app: &str, secret: &str) -> Action {
    let (app, secret) = (app.into(), secret.into());
    Action::ShowSecret { app, secret }
}
pub fn apply(file: &str) -> Action {
    Action::Apply { file: file.into() }
}
/// An app that reaches this host, which is for the owner to allow.
fn online(host: &str) -> Action {
    let network = format!("[network]\noutbound = [\"{host}:443\"]\n[secrets]");
    apply(&swap(NOTES, "[secrets]", &network))
}
fn swap(file: &str, from: &str, to: &str) -> String {
    assert!(file.contains(from), "{from}");
    file.replacen(from, to, 1)
}

#[test]
fn a_day_with_an_agent_through_the_socket() {
    let dir = new_dir();
    let mut paths = Paths::inside(&dir);
    paths.apps = dir.join("apps");
    std::fs::create_dir_all(&paths.apps).unwrap();
    std::fs::write(paths.apps.join("notes.toml"), NOTES).unwrap();
    std::fs::write(paths.apps.join("broken.toml"), "name = 1").unwrap();
    let access = crate::prepare_dev(&paths).unwrap();
    let again = crate::prepare_dev(&paths).unwrap();
    assert_eq!(access.agent_token, again.agent_token);

    let host = Arc::new(Simulated::with_pace(&paths, 0.0));
    let store = Store::open(&paths).unwrap();
    let outside = Arc::new(wake::Fake::default());
    let engine = Engine::new(
        store,
        &paths,
        &Config::default(),
        host,
        outside,
        true,
        quick(),
    )
    .unwrap();
    let listener = server::listen(&paths).unwrap();
    engine.wake().unwrap();
    std::thread::spawn(move || server::serve(&engine, &listener));

    let mode = |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(paths.engine()), 0o666);
    assert_eq!(mode(paths.state.clone()), crate::store::STATE);
    assert_eq!(mode(paths.state.join("trine.db")), 0o600);

    let mut stream = BufReader::new(UnixStream::connect(paths.engine()).unwrap());
    let mut ask = |token: &str, request: Request| -> Reply {
        let token = token.to_owned();
        let mut line = serde_json::to_string(&Envelope {
            token,
            agent: None,
            request,
        })
        .unwrap();
        line.push('\n');
        stream.get_mut().write_all(line.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    };
    let password = access.password;
    let Reply::Token { token: owner } = ask("", Request::SignIn { password }) else {
        panic!("no token");
    };
    let agent = access.agent_token.as_str();
    assert_eq!(error(ask("wrong", Request::Status)).0, Code::SignIn);
    assert_eq!(error(ask(agent, Request::WakeTest)).0, Code::OwnerOnly);
    match ask(agent, Request::Catalog { name: None }) {
        Reply::Catalog { apps } => {
            assert_eq!(apps.len(), 1);
            assert!(!apps[0].installed);
        }
        other => panic!("{other:?}"),
    }
    let Reply::Preview(preview) = ask(
        agent,
        Request::Preview {
            action: apply(NOTES),
        },
    ) else {
        panic!("no preview");
    };
    assert!(!preview.needs_approval.is_empty());
    let pending = change(ask(agent, propose(apply(NOTES))));
    assert_eq!(pending.state, State::Waiting);
    let mut installed = change(ask(&owner, approve(&pending, &[])));
    while !installed.state.is_final() {
        installed = change(ask(agent, Request::Change { id: installed.id }));
    }
    assert_eq!(installed.state, State::Done, "{installed:#?}");
    assert!(installed.can_undo);
    let Reply::Logs { lines } = ask(
        agent,
        Request::Logs {
            app: "notes".into(),
            service: None,
            lines: 50,
        },
    ) else {
        panic!("no logs");
    };
    assert!(lines.iter().any(|line| line.text.contains("8080")));
    let Reply::Status(status) = ask(&owner, Request::Status) else {
        panic!("no status");
    };
    assert_eq!(status.apps[0].health, Health::Healthy);
    assert_eq!(status.apps[0].version, "1.0");
    let Reply::Changes { changes } = ask(
        agent,
        Request::Changes {
            app: None,
            before: None,
            limit: 10,
        },
    ) else {
        panic!("no changes");
    };
    assert_eq!(changes, [installed]);

    // Leave the original connection open while short calls reuse other workers.
    check_fresh_connections(&paths, &owner, agent);

    // Nonsense gets an answer, and the connection goes on.
    let mut other = UnixStream::connect(paths.engine()).unwrap();
    other.write_all(b"nonsense\n").unwrap();
    let mut reply = String::new();
    BufReader::new(other).read_line(&mut reply).unwrap();
    assert!(reply.contains("isn't a request"), "{reply}");
    assert_eq!(ask(&owner, Request::SignOut), Reply::Done);
    assert_eq!(error(ask(&owner, Request::Status)).0, Code::SignIn);
    let _ = std::fs::remove_dir_all(&dir);
}

fn check_fresh_connections(paths: &Paths, owner: &str, agent: &str) {
    use trine_core::api::Actor;

    let status = |token: &str| {
        let request = serde_json::json!({"token":token,"request":{"op":"status"}});
        format!("{request}\n")
    };
    let fresh = |input: &str| -> Reply {
        let mut stream = UnixStream::connect(paths.engine()).unwrap();
        let limit = Some(Duration::from_secs(3));
        stream.set_read_timeout(limit).unwrap();
        stream.set_write_timeout(limit).unwrap();
        stream.write_all(input.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    };
    assert!(matches!(fresh(&status(owner)), Reply::Status(s) if s.you == Actor::OWNER));
    assert_eq!(error(fresh("bad request\n{\"token\":")).0, Code::Invalid);
    assert_eq!(error(fresh(&status("wrong"))).0, Code::SignIn);
    assert!(
        matches!(fresh(&status(agent)), Reply::Status(s) if matches!(s.you, Actor::Agent { .. }))
    );
}

#[test]
fn an_update_can_be_undone_and_the_undo_undone() {
    let home = Home::new();
    assert_eq!(home.reviewed(apply(NOTES)).state, State::Done);
    assert_eq!(home.visit("notes"), 1);
    let update = home.reviewed(apply(&swap(NOTES, ":1.0", ":1.1")));
    assert_eq!(update.state, State::Done, "{update:#?}");
    assert_eq!(update.before.as_deref(), Some(NOTES));
    assert_eq!(home.visit("notes"), 2);

    let undone = home.agent_undoes(update.id);
    assert_eq!(undone.state, State::Done, "{undone:#?}");
    assert_eq!(home.app("notes").app.version, "1.0");
    assert_eq!(home.visit("notes"), 2, "the data is from before the update");
    let update = home.change(update.id);
    assert_eq!(update.undone_by, Some(undone.id));
    assert!(!update.can_undo);

    let redone = home.agent_undoes(undone.id);
    assert_eq!(redone.state, State::Done, "{redone:#?}");
    assert_eq!(home.app("notes").app.version, "1.1");
    assert_eq!(home.visit("notes"), 3, "the newer data was in a copy");
}

/// Reaches the internet and has a secret that the owner types.
const MAIL: &str = r#"
name = "mail"
title = "Mail"
about = "Sends mail."
memory = "256M"
disk = "1G"
[web]
port = 80
[network]
outbound = ["smtp.example.com:587"]
[network.provides]
smtp = 25
[secrets]
password = { about = "Password of the mail account" }
[services.app]
image = "docker.io/example/mail:2.0"
[services.app.env]
PASSWORD = "{{secret.password}}"
"#;

#[test]
fn the_owner_approves_reach_and_types_secrets() {
    let home = Home::new();
    let waiting = home.agent_does(apply(MAIL));
    assert_eq!(waiting.state, State::Waiting);
    assert_eq!(home.status().waiting, std::slice::from_ref(&waiting));
    assert_eq!(home.status().apps, []);
    assert!(waiting.preview.asks.contains_key("password"));

    let id = waiting.id;
    assert_eq!(error(home.agent(approve(&waiting, &[]))).0, Code::OwnerOnly);
    let typed = &[("password", "known to the agent")];
    assert_eq!(
        error(home.agent(approve(&waiting, typed))).0,
        Code::OwnerOnly
    );
    let (code, message) = error(home.owner(approve(&waiting, &[])));
    assert_eq!(code, Code::Invalid);
    assert!(message.contains("`password`"), "{message}");
    let done = home.approve(id, &[("password", "correct horse")]);
    assert_eq!(done.state, State::Done, "{done:#?}");

    let reveal = show("mail", "password");
    assert_eq!(
        error(home.agent(propose(reveal.clone()))).0,
        Code::OwnerOnly
    );
    assert_eq!(home.told(reveal), "correct horse");
}

#[test]
fn what_goes_wrong_is_put_right() {
    let home = Home::new();
    home.owner_does(apply(NOTES));
    home.visit("notes");

    home.fault("notes", Fault::Crash);
    while !home.engine.host.state("notes").unwrap().up {
        std::thread::sleep(Duration::from_millis(1));
    }
    home.wait_for("notes", Health::Healthy);

    home.fault("notes", Fault::Unwell);
    home.wait_for("notes", Health::Unwell);
    let app = String::from("notes");
    let restart = home.agent_does(Action::Restart { app: app.clone() });
    assert_eq!(restart.state, State::Done, "{restart:#?}");

    home.fault("notes", Fault::BadUpdate);
    let bad = home.reviewed(apply(&swap(NOTES, ":1.0", ":1.1")));
    assert_eq!(bad.state, State::RolledBack, "{bad:#?}");
    assert_eq!(home.app("notes").app.version, "1.0");
    assert_eq!(home.app("notes").copies, []);
    assert_eq!(home.visit("notes"), 2);

    home.reviewed(apply(&swap(NOTES, "1G", "2G")));
    home.fault("notes", Fault::DamagedData);
    home.wait_for("notes", Health::Unwell);
    assert_eq!(home.status().problems[0].app, Some(app.clone()));
    let copy = home.app("notes").copies[0].id.clone();
    let restored = home.reviewed(Action::Restore { app, copy });
    assert_eq!(restored.state, State::Done, "{restored:#?}");
    assert_eq!(home.visit("notes"), 3);

    home.fault("notes", Fault::OutOfMemory);
    home.wait_for("notes", Health::Down);
    let installed = home.app("notes");
    assert_eq!(installed.manifest.disk.mib, 2048);
    let more = home.reviewed(apply(&swap(&installed.file, "256M", "512M")));
    assert_eq!(more.state, State::Done, "{more:#?}");
}

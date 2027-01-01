//! The owner gives the server an address and a place for backups, and can take either back.
use super::{
    crash::{How, Mortal},
    people::{install, invite},
    *,
};
use crate::simulated::DRIVE as PLUGGED;
use serde_json::{Value, json};
use trine_core::{
    address::Served,
    api::{Actor, WebSample},
    config::NOWHERE,
    host::Drive,
    manifest::PEOPLE,
};

const TOKEN: &str = "a7c4d0ad-114e-40ef-ba1d-d217904a50f2";
const FREE: &str = "https://ana.duckdns.org";

fn back_up_to(to: &str) -> Action {
    Action::BackupTo {
        to: to.into(),
        append_only: false,
        vault: false,
    }
}
fn drive() -> Action {
    back_up_to(&format!("drive:{PLUGGED}"))
}
fn address(name: &str) -> Action {
    Action::Address {
        name: name.into(),
        proxy: false,
        port: None,
    }
}
fn free() -> Action {
    address("ana.duckdns.org")
}
fn proxied(name: &str) -> Action {
    Action::Address {
        name: name.into(),
        proxy: true,
        port: None,
    }
}
/// An app that is told where it can be found.
fn linked() -> String {
    swap(
        NOTES,
        "KEY = \"{{secret.session}}\"",
        "KEY = \"{{secret.session}}\"\nURL = \"{{url}}\"",
    )
}

impl Home {
    fn on_mortal(how: How) -> (Self, Arc<Mortal>) {
        let dir = new_dir();
        let host = Mortal::new(&dir, i64::MAX, how);
        (Self::with(dir, host.clone()), host)
    }
    fn gives(&self, action: Action) -> Change {
        let done = self.owner_does(action);
        assert_eq!(done.state, State::Done, "{done:#?}");
        done
    }
    fn refuses(&self, action: &Action) -> String {
        let (code, why) = error(self.agent(Request::Preview {
            action: action.clone(),
        }));
        assert_eq!(code, Code::Invalid, "{action:?}: {why}");
        why
    }
    fn backup_place(&self) -> Option<String> {
        self.engine.config().backup.as_ref().map(|b| b.to.clone())
    }
    /// The same server with an engine that asks the real web server, and really looks at disks.
    fn for_real(&mut self) {
        let paths = Paths::inside(&self.dir);
        self.engine = Engine::new(
            Store::open(&paths).unwrap(),
            &paths,
            &self.config,
            self.engine.host.clone(),
            Arc::<wake::Fake>::default(),
            false,
            quick(),
        )
        .unwrap();
    }
    /// Everything that an agent can read about it.
    fn all_said(&self, id: u64) -> String {
        let detail = self.agent(Request::Change { id });
        let status = self.status();
        format!("{}{}", json!(detail), json!(status))
    }
    /// The change that Trine makes by itself after another.
    fn next_by_trine(&self, id: u64) -> Change {
        let start = Instant::now();
        loop {
            let changes = self.engine.store.changes(None, None, 10).unwrap();
            let mut newer = changes.iter().filter(|c| c.id > id && c.by == Actor::Trine);
            if let Some(next) = newer.next() {
                return self.follow(self.agent(Request::Change { id: next.id }));
            }
            assert!(start.elapsed() < Duration::from_secs(5), "nothing came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[test]
fn backups_go_to_a_drive_once_the_owner_agrees_and_the_first_follows_at_once() {
    let mut home = Home::new();
    home.gives(apply(NOTES));
    home.visit("notes");
    let Reply::Drives { drives } = home.agent(Request::Drives) else {
        panic!("expected a list")
    };
    let to = drives[0].backup_to.as_deref().unwrap();
    assert_eq!(drives[0].name, "Seagate Expansion");

    let asked = home.agent_does(back_up_to(to));
    assert_eq!(asked.state, State::Waiting);
    assert!(asked.allows.is_none(), "a chat can't approve it");
    assert!(
        asked.preview.effects[0].contains("the drive `Seagate Expansion` each night, encrypted"),
        "{asked:#?}"
    );
    assert_eq!(home.backup_place(), None);
    let done = home.approve(asked.id, &[]);
    assert_eq!(done.state, State::Done, "{done:#?}");
    let first = home.next_by_trine(done.id);
    assert_eq!(first.state, State::Done, "{first:#?}");
    assert_eq!(first.action, Action::Backup);
    let backup = home.status().backup.expect("it is set up");
    assert!(backup.last_good.is_some(), "{backup:#?}");
    assert!(
        home.dir
            .join("state/drives")
            .join(PLUGGED)
            .join("trine-backup/config")
            .is_file()
    );

    home.restart(home.engine.host.clone());
    assert_eq!(home.backup_place().as_deref(), Some(to));
    assert!(home.refuses(&drive()).contains("Backups go there already."));

    // And back again, where nothing that was kept is lost.
    let undone = home.agent_undoes(done.id);
    assert_eq!(undone.state, State::Done, "{undone:#?}");
    assert!(home.status().backup.is_none());
    assert!(
        home.refuses(&back_up_to(NOWHERE))
            .contains("nowhere already")
    );
    let again = home.gives(drive());
    assert!(
        again
            .steps
            .last()
            .unwrap()
            .text
            .contains("has backups from before"),
        "{again:#?}"
    );
}

#[test]
fn only_the_newest_change_to_a_setting_can_be_undone() {
    let home = Home::new();
    let first = home.gives(drive());
    home.next_by_trine(first.id);
    let second = home.gives(back_up_to(NOWHERE));
    home.gives(free_with_a_proxy());
    assert_eq!(error(home.owner(undo(first.id))).0, Code::Invalid);
    let back = home.owner_does(Action::Undo { id: second.id });
    assert_eq!(back.state, State::Done, "{back:#?}");
    assert_eq!(home.backup_place(), Some(format!("drive:{PLUGGED}")));
    assert!(
        home.engine.config().address.is_some(),
        "the other setting stays"
    );
}
fn free_with_a_proxy() -> Action {
    proxied("ana.duckdns.org")
}

#[test]
fn a_place_that_would_not_survive_or_gives_a_password_away_is_refused() {
    let (home, host) = Home::on_mortal(How::Fails);
    let plug = |drive: Drive| {
        *host.plugged.lock().unwrap() = Some(vec![Drive {
            id: PLUGGED.into(),
            name: "Old disk".into(),
            ..drive
        }]);
    };
    plug(Drive {
        same_disk: true,
        ..Drive::default()
    });
    assert!(
        home.refuses(&drive())
            .contains("both would be lost together")
    );
    plug(Drive {
        problem: Some("It has no files yet.".into()),
        ..Drive::default()
    });
    assert_eq!(home.refuses(&drive()), "It has no files yet.");
    *host.plugged.lock().unwrap() = Some(vec![]);
    for to in [
        &format!("drive:{PLUGGED}"),
        "drive:",
        "backups",
        "",
        "/mnt/usb/../../var",
        "rest:https://ana:hunter2@nas.home/trine",
        "s3:https://s3.example.org/bucket\nx",
    ] {
        home.refuses(&back_up_to(to));
    }
    let vault = |to: &str| Action::BackupTo {
        to: to.into(),
        append_only: false,
        vault: true,
    };
    home.refuses(&vault("rest:http://nas.home/"));
    // Through a tunnel, and with a proxy in front of it.
    for to in ["rest:http://127.0.0.1:8473/", "rest:https://nas.home/"] {
        let asked = home.agent_does(vault(to));
        let asks: Vec<_> = asked.preview.asks.keys().collect();
        assert_eq!(asks, ["login_password"]);
        home.owner(Request::Reject {
            id: asked.id,
            why: String::new(),
        });
    }
    assert_eq!(home.backup_place(), None);
}

#[test]
fn a_place_that_doesnt_open_changes_nothing_and_its_password_shows_up_nowhere() {
    let home = Home::new();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let to = format!("rest:http://{}/", silent.local_addr().unwrap());
    drop(silent);
    let asked = home.agent_does(back_up_to(&to));
    assert_eq!(asked.state, State::Waiting);
    let asks: Vec<_> = asked.preview.asks.keys().cloned().collect();
    assert_eq!(asks, ["login_name", "login_password"]);
    assert_eq!(error(home.owner(approve(&asked, &[]))).0, Code::Invalid);
    let typed = [
        ("login_name", "trine"),
        ("login_password", "hunter2-and-more"),
    ];
    let failed = home.approve(asked.id, &typed);
    assert_eq!(failed.state, State::Failed, "{failed:#?}");
    assert!(
        failed
            .steps
            .last()
            .unwrap()
            .text
            .contains("Nothing was changed.")
    );
    assert!(!home.all_said(asked.id).contains("hunter2"));
    assert_eq!(home.backup_place(), None);
    // The agent can't send along what only the owner types.
    let (code, _) = error(home.agent(typing(back_up_to(&to), &typed)));
    assert_ne!(code, Code::Busy);
}

#[test]
fn undoing_goes_back_to_what_opened_the_place_before() {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let key = ("B2_ACCOUNT_KEY".to_string(), "typed-long-ago".to_string());
    let before = Some(Backup {
        env: [key].into(),
        ..backup_in(&dir.join("first")).unwrap()
    });
    let config = Config {
        backup: before.clone(),
        ..Config::default()
    };
    let home = Home::configured(dir, Arc::new(host), config);
    let done = home.gives(drive());
    home.next_by_trine(done.id);
    home.gives(Action::Undo { id: done.id });
    assert_eq!(home.engine.config().backup, before);
    assert!(!home.all_said(done.id).contains("typed-long-ago"));
}

#[test]
fn a_drive_that_isnt_plugged_in_is_reported_and_nothing_is_written_elsewhere() {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let config = Config {
        backup: Some(Backup {
            to: "drive:0000-0000".into(),
            called: "the drive `Old disk`".into(),
            ..Backup::default()
        }),
        ..Config::default()
    };
    let mut home = Home::configured(dir, Arc::new(host), config);
    let failed = home.owner_does(Action::Backup);
    assert_eq!(failed.state, State::Failed, "{failed:#?}");
    let why = home.status().backup.unwrap().failed.unwrap();
    assert!(why.contains("plugged in"), "{why}");
    home.for_real();
    let problems = home.status().problems;
    assert!(
        problems.iter().any(|p| p.text.contains("plugged in")),
        "{problems:#?}"
    );
    assert!(!home.dir.join("state/drives/0000-0000").exists());
}

#[test]
fn a_free_address_needs_the_owner_and_a_token_that_nobody_sees_again() {
    let mut home = Home::new();
    home.gives(apply(NOTES));
    let asked = home.agent_does(free());
    assert_eq!(asked.state, State::Waiting);
    assert!(asked.allows.is_none(), "a chat can't approve it");
    assert!(asked.preview.asks["token"].contains("Add `ana` on that page first."));
    let effects = asked.preview.effects.join(" ");
    for part in [
        "https://notes.ana.duckdns.org",
        "Nobody away from home gets an answer",
        "before they open `notes`. Whoever",
        "letsencrypt.org/repository",
    ] {
        assert!(effects.contains(part), "{part}: {effects}");
    }
    for wrong in [&[][..], &[("token", "no token!")], &[("token", "x")]] {
        assert_eq!(error(home.owner(approve(&asked, wrong))).0, Code::Invalid);
    }
    let done = home.approve(asked.id, &[("token", TOKEN)]);
    assert_eq!(done.state, State::Done, "{done:#?}");
    assert_eq!(home.status().address.url, FREE);
    assert_eq!(
        home.app("notes").app.url.as_deref(),
        Some("https://notes.ana.duckdns.org")
    );
    assert!(!home.all_said(asked.id).contains(TOKEN));

    home.restart(home.engine.host.clone());
    assert_eq!(home.status().address.url, FREE);
    // The same one again is how to type a new token.
    let same = home.agent_does(free());
    assert_eq!(same.preview.effects.len(), 1, "{same:#?}");
    assert!(same.preview.effects[0].contains("Replaces the token"));

    let undone = home.owner_does(Action::Undo { id: done.id });
    assert_eq!(undone.state, State::Done, "{undone:#?}");
    assert_eq!(home.status().address.url, "http://localhost:7474");
    assert!(home.refuses(&address("localhost")).contains("already"));
}

#[test]
fn an_address_that_cant_work_is_refused() {
    let home = Home::new();
    for name in ["home.example.org", "ana", "192.168.1.20", "a.b.duckdns.org"] {
        home.refuses(&address(name));
    }
    let port = |name: &str, port| Action::Address {
        name: name.into(),
        proxy: false,
        port: Some(port),
    };
    assert!(
        home.refuses(&port("ana.duckdns.org", 7474))
            .contains("for itself already")
    );
    home.refuses(&port("localhost", 443));
    home.gives(proxied("home.example.org"));
    home.refuses(&proxied("home.example.org"));
}

#[test]
fn apps_that_know_the_address_hear_of_a_new_one() {
    let home = Home::new();
    install(&home, &linked());
    let other = swap(NOTES, "name = \"notes\"", "name = \"other\"");
    install(&home, &other);
    install(&home, people::BUDGET);
    home.gives(invite("alex", None));
    let asked = home.agent_does(proxied("home.example.org"));
    let effects = asked.preview.effects.join(" ");
    assert!(
        effects.contains("Starts `pocket-id`, `budget`, `notes` again"),
        "{effects}"
    );
    assert!(
        effects.contains("A passkey only works at the address"),
        "{effects}"
    );
    let done = home.approve(asked.id, &[]);
    assert_eq!(done.state, State::Done, "{done:#?}");
    let steps: Vec<_> = done.steps.iter().map(|s| s.text.as_str()).collect();
    assert!(!steps.iter().any(|s| s.contains("other")), "{steps:?}");
    let apps = home.engine.store.apps().unwrap();
    let told = home.engine.launch(&apps["notes"]).unwrap().url;
    assert_eq!(told, "https://notes.home.example.org");
    home.wait_for("budget", Health::Healthy);
    home.wait_for(PEOPLE, Health::Healthy);
}

/// An engine whose web server is played by the test.
struct WebServer {
    home: Home,
}
impl WebServer {
    fn new() -> Self {
        let mut home = Home::new();
        home.gives(apply(NOTES));
        home.for_real();
        Self { home }
    }
    /// Says this, and hears what to do.
    fn says(&self, served: Vec<Served>) -> Value {
        let sample = WebSample {
            seconds: 1,
            served,
            ..WebSample::default()
        };
        match self.home.engine.web_sample_at(sample, crate::now()) {
            Ok(Reply::Report { data }) => data["serve"].clone(),
            other => panic!("{other:?}"),
        }
    }
    fn begins(&self, action: Action) -> u64 {
        change(self.home.owner(typing(action, &[("token", TOKEN)]))).id
    }
    fn state(&self, id: u64) -> State {
        self.home.change(id).state
    }
}
fn at(name: &str, ready: bool) -> Served {
    Served {
        name: name.into(),
        port: 443,
        ready,
        ..Served::default()
    }
}

#[test]
fn a_new_address_counts_once_the_web_server_answers_there_and_the_old_one_works_until_then() {
    let web = WebServer::new();
    let (ana, bob) = ("ana.duckdns.org", "bob.duckdns.org");
    let names = |serve: &Value| {
        let serve = serve.as_array().unwrap().iter();
        serve
            .map(|a| a["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&web.says(vec![])), [""; 0]);
    let first = web.begins(free());
    // What it said before it heard of the address says nothing about it.
    while names(&web.says(vec![at(ana, true)])) != [ana] {}
    assert_eq!(web.home.engine.config().address, None);
    web.says(vec![at(ana, false)]);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(web.state(first), State::Running);
    web.says(vec![at(ana, true)]);
    assert_eq!(
        web.home
            .follow(web.home.agent(Request::Change { id: first }))
            .state,
        State::Done
    );
    assert_eq!(web.home.status().address.url, FREE);

    let second = web.begins(address(bob));
    while names(&web.says(vec![at(ana, true)])) != [ana, bob] {}
    web.says(vec![at(ana, true)]);
    let broken = Served {
        problem: Some("DuckDNS doesn't know\u{202e} this\nname with that token.".into()),
        ..at(bob, false)
    };
    web.says(vec![at(ana, true), broken]);
    let failed = web
        .home
        .follow(web.home.agent(Request::Change { id: second }));
    assert_eq!(failed.state, State::Failed, "{failed:#?}");
    assert_eq!(
        failed.steps.last().unwrap().text,
        "DuckDNS doesn't know this name with that token. Nothing was changed."
    );
    assert_eq!(names(&web.says(vec![at(ana, true)])), [ana]);
    assert_eq!(web.home.status().address.url, FREE);

    // Later on, trouble there is told.
    let hidden = Served {
        found: Some(false),
        ..at(ana, true)
    };
    web.says(vec![hidden]);
    let problems = web.home.status().problems;
    assert!(
        problems
            .iter()
            .any(|p| p.text.contains("DNS rebind protection")),
        "{problems:#?}"
    );
}

#[test]
fn an_address_that_never_gets_ready_is_given_up() {
    let web = WebServer::new();
    let id = web.begins(free());
    let failed = web.home.follow(web.home.agent(Request::Change { id }));
    assert_eq!(failed.state, State::Failed, "{failed:#?}");
    let why = &failed.steps.last().unwrap().text;
    assert!(
        why.contains("It took too long") && why.contains("Nothing was changed."),
        "{why}"
    );
    assert_eq!(web.home.engine.config().address, None);
    assert_eq!(web.says(vec![]), json!([]));
}

#[test]
fn the_apps_proxy_hears_where_the_web_server_answers_whenever_that_changes() {
    let home = Home::new();
    home.gives(apply(NOTES));
    let file = home.dir.join("run/proxy/https.json");
    let told = || {
        home.engine
            .show_listener(&home.engine.store.apps().unwrap());
        let text = std::fs::read(&file).ok()?;
        Some(serde_json::from_slice::<Value>(&text).unwrap())
    };
    assert_eq!(told(), None);
    let given = change(home.owner(typing(free(), &[("token", TOKEN)])));
    home.follow(home.owner(Request::Change { id: given.id }));
    let both = json!({"port":443,"names":["ana.duckdns.org","notes.ana.duckdns.org"]});
    assert_eq!(told(), Some(both));
    home.gives(Action::Remove {
        app: "notes".into(),
    });
    assert_eq!(
        told(),
        Some(json!({"port":443,"names":["ana.duckdns.org"]}))
    );
    // A proxy of the owner's is somewhere else.
    home.gives(free_with_a_proxy());
    assert_eq!(told(), None);
}

/// Kills the engine at every moment of a change to a setting, or has that step fail.
fn hit_a_setting(action: fn() -> Action, secrets: &[(&str, &str)]) {
    for moment in 0.. {
        let ways = [How::KilledBefore, How::KilledAfter, How::Fails];
        let happened = std::thread::scope(|scope| {
            let hits = ways.map(|how| scope.spawn(move || hit_once(action, secrets, moment, how)));
            hits.map(|hit| hit.join().unwrap())
        });
        if happened.contains(&false) {
            return;
        }
    }
}
/// Whether the change got as far as that moment.
fn hit_once(action: fn() -> Action, secrets: &[(&str, &str)], moment: i64, how: How) -> bool {
    let at = format!("{how:?} at step {moment}");
    let (mut home, first) = Home::on_mortal(how);
    install(&home, &linked());
    first.dead.store(true, Ordering::SeqCst);
    let mortal = Mortal::new(&home.dir, moment + 1, how);
    home.restart(mortal.clone());
    let was = (*home.engine.config()).clone();
    let id = change(home.owner(typing(action(), secrets))).id;
    let ended = || {
        let settled = home.change(id).state.is_final() && !home.engine.is_busy("notes");
        settled || mortal.dead.load(Ordering::SeqCst)
    };
    while !ended() {
        std::thread::sleep(Duration::from_millis(1));
    }
    let happened = mortal.happened();
    mortal.dead.store(true, Ordering::SeqCst);

    let last = Mortal::new(&home.dir, i64::MAX, how);
    home.restart(last.clone());
    let change = home.follow(home.owner(Request::Change { id }));
    let now = (*home.engine.config()).clone();
    let moved = (&now.address, &now.backup) != (&was.address, &was.backup);
    match change.state {
        State::Done => assert!(moved, "{at}: {change:#?}"),
        State::Failed => assert!(!moved, "{at}: {change:#?}"),
        state => panic!("{at}: {state:?} {change:#?}"),
    }
    home.wait_for("notes", Health::Healthy);
    let apps = home.engine.store.apps().unwrap();
    let told = home.engine.launch(&apps["notes"]).unwrap().url;
    assert_eq!(told, now.app_url("notes"), "{at}");
    // And life goes on.
    if moved {
        home.gives(Action::Undo { id });
    }
    home.gives(action_again(&action()));
    last.dead.store(true, Ordering::SeqCst);
    happened
}
/// The same without anything to type.
fn action_again(action: &Action) -> Action {
    match action {
        Action::Address { .. } => proxied("home.example.org"),
        other => other.clone(),
    }
}
#[test]
fn during_a_change_of_address() {
    hit_a_setting(free, &[("token", TOKEN)]);
}
#[test]
fn during_a_change_of_where_backups_go() {
    hit_a_setting(drive, &[]);
}

#[test]
fn the_owner_can_be_asked_while_a_long_backup_runs() {
    let home = Home::new();
    let backup = home.engine.try_hold("", None).unwrap();
    let asked = change(home.agent(propose(free())));
    assert_eq!(asked.state, State::Waiting);
    let (code, _) = error(home.owner(approve(&asked, &[("token", TOKEN)])));
    assert_eq!(code, Code::Busy);
    assert_eq!(home.change(asked.id).state, State::Waiting);
    drop(backup);
}
#[test]
fn trine_leaves_an_apps_port_at_home_alone() {
    let home = Home::new();
    home.owner_does(apply(&format!("{NOTES}[home]\nanswer = [\"443\"]\n")));
    let why = home.refuses(&free());
    assert!(why.contains("`notes` answers on port 443"), "{why}");
}

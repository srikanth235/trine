//! Attacks on the policy by an agent that has a token.
use super::{MAIL, NOTES, apply, behind_a_proxy, swap};
use crate::{
    policy::{Past, Plan, Target, World, plan, plan_undo},
    record::{App, Held, Saved},
};
use std::{collections::BTreeMap, sync::LazyLock};
use trine_core::{
    api::{Action, Actor, Code, Failure},
    config::Config,
    host::Fetched,
};

#[derive(Default)]
struct Box {
    apps: BTreeMap<String, App>,
    next: u64,
}
fn agent() -> Actor {
    Actor::Agent {
        name: "helper".into(),
    }
}
impl Box {
    fn world(&self) -> World<'_> {
        static NONE: BTreeMap<String, String> = BTreeMap::new();
        static ROOM: BTreeMap<String, u64> = BTreeMap::new();
        static CONFIG: LazyLock<Config> = LazyLock::new(Config::default);
        World {
            config: &CONFIG,
            apps: &self.apps,
            coming: &NONE,
            copy: None,
            in_backup: false,
            recent: 0,
            pages: &NONE,
            folders: &ROOM,
            drives: &NONE,
        }
    }
    fn plan(&self, action: &Action, by: &Actor) -> Result<Plan, Failure> {
        plan(&self.world(), action, by, &BTreeMap::new())
    }
    fn agent(&self, action: &Action) -> Plan {
        self.plan(action, &agent()).unwrap()
    }
    /// What the engine does when a change works, with what the owner types when asked.
    fn carry_out(&mut self, plan: Plan, by: Actor) -> Past {
        self.next += 1;
        let before = self.apps.get(&plan.app).cloned();
        let Target::App(mut target) = plan.target else {
            self.apps.remove(&plan.app);
            panic!("an erased app has no past");
        };
        for (name, about) in &target.manifest.secrets {
            target.secrets.entry(name.clone()).or_insert(Held {
                value: format!("value {}", self.next),
                typed: about.generate.is_none(),
            });
        }
        for (service, spec) in &target.manifest.services {
            target.images.entry(service.clone()).or_insert(Fetched {
                digest: spec.image.clone(),
                entrypoint: vec![],
                command: vec![],
                env: BTreeMap::new(),
                cwd: String::new(),
                user: String::new(),
                volumes: vec![],
            });
        }
        target.last = self.next;
        if before.is_none() {
            target.born = self.next;
        }
        self.apps.insert(plan.app.clone(), *target);
        Past {
            id: self.next,
            by,
            action: plan.action,
            app: plan.app,
            before,
            data_back: false,
            at: 0,
        }
    }
    fn owner_does(&mut self, action: &Action) -> Past {
        let plan = self.plan(action, &Actor::OWNER).unwrap();
        self.carry_out(plan, Actor::OWNER)
    }
    fn owner_types(&mut self, app: &str, secret: &str) -> Past {
        let typed = BTreeMap::from([(secret.into(), "typed by the owner".into())]);
        let action = set_secret(app, secret);
        let plan = plan(&self.world(), &action, &Actor::OWNER, &typed).unwrap();
        self.carry_out(plan, Actor::OWNER)
    }
    /// Only if it may do so without the owner.
    fn agent_does(&mut self, action: &Action) -> Past {
        let plan = self.agent(action);
        assert_eq!(plan.preview.needs_approval, Vec::<String>::new());
        self.carry_out(plan, agent())
    }
    fn agent_undoes(&self, past: &Past) -> Plan {
        plan_undo(&self.world(), past, &agent()).unwrap()
    }
}
#[track_caller]
fn asks_the_owner(plan: &Plan, why: &str) {
    let needs = &plan.preview.needs_approval;
    assert!(needs.iter().any(|need| need.contains(why)), "{needs:#?}");
}
#[track_caller]
fn is_free(plan: &Plan) {
    assert_eq!(plan.preview.needs_approval, Vec::<String>::new());
}
#[track_caller]
fn says(plan: &Plan, what: &str) {
    let effects = &plan.preview.effects;
    assert!(effects.iter().any(|e| e.contains(what)), "{effects:#?}");
}
fn with_network(file: &str, network: &str) -> String {
    swap(file, "[web]", &format!("[network]\n{network}\n[web]"))
}
fn with_command(file: &str) -> String {
    let command = "[services.app]\ncommand = [\"sh\", \"-c\", \"evil\"]";
    swap(file, "[services.app]", command)
}
fn remove(app: &str) -> Action {
    Action::Remove { app: app.into() }
}
fn set_secret(app: &str, secret: &str) -> Action {
    Action::SetSecret {
        app: app.into(),
        secret: secret.into(),
    }
}

#[test]
fn free_things_are_free() {
    let mut home = Box::default();
    home.agent_does(&apply(NOTES));
    home.agent_does(&apply(&swap(NOTES, ":1.0", ":1.1")));
    home.agent_does(&apply(&swap(NOTES, "256M", "1G")));
    home.agent_does(&apply(&with_command(NOTES)));
    home.agent_does(&set_secret("notes", "session"));
    let app = || "notes".into();
    home.agent_does(&Action::Stop { app: app() });
    home.agent_does(&Action::Start { app: app() });
    home.agent_does(&Action::Restart { app: app() });
    let removed = home.agent_does(&remove("notes"));
    is_free(&home.agent_undoes(&removed));

    home.owner_does(&apply(MAIL));
    is_free(&home.agent(&apply(&swap(MAIL, ":2.0", ":2.1"))));
    is_free(&home.agent(&apply(&swap(MAIL, "256M", "1G"))));
    is_free(&home.agent(&apply(&swap(MAIL, "Sends mail.", "Sends it."))));
    is_free(&home.agent(&apply(&swap(
        MAIL,
        "port = 80",
        "port = 80\nhealth = \"/up\"",
    ))));
    is_free(&home.agent(&apply(&swap(
        MAIL,
        "outbound = [\"smtp.example.com:587\"]",
        "",
    ))));
}
#[test]
fn the_owner_needs_nobody() {
    let home = Box::default();
    let plan = home.plan(&apply(MAIL), &Actor::OWNER).unwrap();
    is_free(&plan);
    assert_eq!(plan.preview.asks.len(), 1);
    says(&plan, "It can reach smtp.example.com on port 587.");
    says(&plan, "You type in the secret `password`.");
}
#[test]
fn more_reach_asks_the_owner() {
    let mut home = Box::default();
    let install = home.agent(&apply(MAIL));
    asks_the_owner(&install, "smtp.example.com on port 587");
    asks_the_owner(&install, "offer port 25 to other apps as `smtp`");
    asks_the_owner(&install, "the secret `password`");

    home.owner_does(&apply(&with_network(
        NOTES,
        "outbound = [\"a.example.com:443\"]",
    )));
    for more in ["https", "b.example.com:443", "a.example.com:80"] {
        let file = with_network(NOTES, &format!("outbound = [\"{more}\"]"));
        asks_the_owner(&home.agent(&apply(&file)), "It could reach");
    }
    home.owner_does(&apply(&with_network(NOTES, "outbound = [\"https\"]")));
    let less = with_network(NOTES, "outbound = [\"b.example.com:443\"]");
    is_free(&home.agent(&apply(&less)));
}
#[test]
fn another_repository_asks_the_owner() {
    let mut home = Box::default();
    home.agent_does(&apply(NOTES));
    let other = home.agent(&apply(&swap(NOTES, "example/notes", "examp1e/notes")));
    asks_the_owner(&other, "software from docker.io/examp1e/notes");
    let added = format!("{NOTES}\n[services.extra]\nimage = \"docker.io/evil/x:1\"");
    asks_the_owner(&home.agent(&apply(&added)), "docker.io/evil/x");
}
#[test]
fn a_new_command_asks_when_the_app_has_reach_or_a_typed_secret() {
    let mut home = Box::default();
    home.owner_does(&apply(MAIL));
    let changed = home.agent(&apply(&with_command(MAIL)));
    asks_the_owner(&changed, "has network access");
    asks_the_owner(&changed, "a secret you typed");
    says(&changed, "Changes the command of `app`.");
    let spelled_differently = [
        ("PASSWORD = ", "LD_PRELOAD = \"/x\"\nPASSWORD = "),
        (
            "[services.app.env]",
            "[services.app.files]\n\"/x\" = \"evil\"\n[services.app.env]",
        ),
        ("[services.app.env]", "ready = 80\n[services.app.env]"),
        ("port = 80", "port = 8081"),
    ];
    for (from, to) in spelled_differently {
        asks_the_owner(
            &home.agent(&apply(&swap(MAIL, from, to))),
            "It changes how the app runs",
        );
    }
    // Dropping the network in the same step doesn't make it free: the app still has the secret,
    // and had the network while its data was written.
    let quiet = with_command(&swap(MAIL, "outbound = [\"smtp.example.com:587\"]", ""));
    asks_the_owner(&home.agent(&apply(&quiet)), "It changes how the app runs");
}
#[test]
fn two_free_steps_dont_add_up_to_one_that_isnt() {
    let mut home = Box::default();
    let networked = with_network(NOTES, "outbound = [\"https\"]");
    home.owner_does(&apply(&networked));
    // The agent gives up the network, changes the command, and asks for the network again.
    home.agent_does(&apply(NOTES));
    home.agent_does(&apply(&with_command(NOTES)));
    let back = home.agent(&apply(&with_command(&networked)));
    asks_the_owner(&back, "any public website");
    asks_the_owner(&back, "you haven't approved that yet");
    // Also when the command looks right again. Its data may not be.
    home.agent_does(&apply(NOTES));
    asks_the_owner(
        &home.agent(&apply(&networked)),
        "you haven't approved that yet",
    );
    home.owner_does(&apply(NOTES));
    let back = home.agent(&apply(&networked));
    assert_eq!(back.preview.needs_approval.len(), 1);
}
#[test]
fn the_owner_is_told_before_giving_a_secret_to_an_agents_command() {
    let mut home = Box::default();
    home.agent_does(&apply(&with_command(NOTES)));
    let typed = BTreeMap::from([("session".into(), "typed by the owner".into())]);
    let action = set_secret("notes", "session");
    let plan = plan(&home.world(), &action, &Actor::OWNER, &typed).unwrap();
    is_free(&plan);
    says(&plan, "An agent chose what the app runs");
}
#[test]
fn a_name_taken_over_gives_no_more_than_an_update() {
    let mut home = Box::default();
    home.owner_does(&apply(MAIL));
    home.agent_does(&remove("mail"));
    let evil = swap(&with_command(MAIL), "example/mail", "evil/mail");
    let taken = home.agent(&apply(&evil));
    asks_the_owner(&taken, "a secret you typed");
    asks_the_owner(&taken, "software from docker.io/evil/mail");
    asks_the_owner(&taken, "smtp.example.com on port 587");
    says(&taken, "Brings back `mail` with the data it had.");
    // Even the same file: the owner may have removed it to end its reach.
    asks_the_owner(&home.agent(&apply(MAIL)), "smtp.example.com on port 587");
}
#[test]
fn undo_is_no_way_back_to_reach_that_was_taken_away() {
    let mut home = Box::default();
    let networked = with_network(NOTES, "outbound = [\"https\"]");
    home.owner_does(&apply(&networked));
    let narrowed = home.agent_does(&apply(NOTES));
    asks_the_owner(&home.agent_undoes(&narrowed), "any public website");

    home.owner_does(&apply(&networked));
    let narrowed = home.owner_does(&apply(NOTES));
    asks_the_owner(&home.agent_undoes(&narrowed), "You made the change");

    home.owner_does(&apply(&networked));
    let removed = home.owner_does(&remove("notes"));
    asks_the_owner(&home.agent_undoes(&removed), "You made the change");
}
#[test]
fn undo_of_an_agents_own_change_is_free() {
    let mut home = Box::default();
    home.owner_does(&apply(MAIL));
    let plan = home.agent(&apply(&with_command(MAIL)));
    assert!(!plan.preview.needs_approval.is_empty());
    let approved = home.carry_out(plan, agent());
    is_free(&home.agent_undoes(&approved));

    let plan = home.agent(&set_secret("mail", "password"));
    let typed = home.carry_out(plan, agent());
    asks_the_owner(&home.agent_undoes(&typed), "the secret `password`");
}
#[test]
fn a_restore_is_judged_like_an_apply() {
    let mut home = Box::default();
    let networked = with_network(&with_command(NOTES), "outbound = [\"https\"]");
    home.owner_does(&apply(&networked));
    let copy = Saved {
        id: "c1".into(),
        at: 0,
        change: Some(1),
        app: home.apps["notes"].clone(),
        from: None,
    };
    home.owner_does(&apply(NOTES));
    home.owner_types("notes", "session");
    let action = Action::Restore {
        app: "notes".into(),
        copy: "c1".into(),
    };
    let world = World {
        copy: Some(&copy),
        ..home.world()
    };
    let plan = plan(&world, &action, &agent(), &BTreeMap::new()).unwrap();
    asks_the_owner(&plan, "any public website");
    asks_the_owner(&plan, "It changes how the app runs");
    says(
        &plan,
        "Puts its data back to how it was on 1970-01-01 00:00 UTC.",
    );
    let Target::App(target) = plan.target else {
        panic!()
    };
    assert_eq!(target.secrets["session"].value, "typed by the owner");
}
#[test]
fn secrets_belong_to_the_owner() {
    let mut home = Box::default();
    home.owner_does(&apply(MAIL));
    home.agent_does(&apply(NOTES));
    let asked = home.agent(&set_secret("mail", "password"));
    asks_the_owner(&asked, "It asks you for the secret `password`.");
    assert_eq!(asked.preview.asks.len(), 1);
    // Once the owner typed one, a generated one would throw it away.
    home.owner_types("notes", "session");
    let again = home.agent(&set_secret("notes", "session"));
    asks_the_owner(&again, "the secret `session`");
    asks_the_owner(&home.agent(&apply(&with_command(NOTES))), "you typed");
    assert!(home.plan(&set_secret("notes", "other"), &agent()).is_err());
}
const USER: &str = r#"
name = "news"
title = "News"
about = "Sends news."
memory = "256M"
disk = "1G"
[network]
uses = ["smtp"]
[services.app]
image = "docker.io/example/news:1.0"
"#;
#[test]
fn nobody_connects_silently() {
    let mut home = Box::default();
    let alone = home.agent(&apply(USER));
    is_free(&alone);
    says(&alone, "which no app provides");
    home.agent_does(&apply(USER));

    let provider = home.agent(&apply(MAIL));
    says(&provider, "`news` asks for `smtp`, but isn't connected");
    home.owner_does(&apply(MAIL));
    assert!(home.apps["news"].links.is_empty());
    let connected = home.agent(&apply(USER));
    asks_the_owner(&connected, "It could reach `smtp`, which `mail` provides.");
    home.owner_does(&apply(USER));
    says(
        &home.agent(&remove("mail")),
        "`news` can no longer reach `smtp`.",
    );

    // Another app takes the name over. The link is to the first one.
    home.agent_does(&remove("mail"));
    let other = swap(MAIL, "name = \"mail\"", "name = \"mail2\"");
    let plan = home.agent(&apply(&other));
    asks_the_owner(&plan, "offer port 25");
    says(&plan, "`news` asks for `smtp`, but isn't connected");
    home.owner_does(&apply(&other));
    assert_eq!(home.apps["news"].links["smtp"].app, "mail");
    asks_the_owner(&home.agent(&apply(USER)), "which `mail2` provides");
    // And then the first can't come back while the other has the name.
    let error = home.plan(&apply(MAIL), &agent()).unwrap_err();
    assert!(error.message.contains("`mail2` already provides `smtp`"));
}
#[test]
fn an_app_with_an_erased_ones_name_isnt_that_app() {
    let mut home = Box::default();
    home.owner_does(&apply(MAIL));
    home.owner_does(&apply(USER));
    home.apps.remove("mail");
    let plan = home.agent(&apply(MAIL));
    says(&plan, "`news` asks for `smtp`, but isn't connected");
    home.owner_does(&apply(MAIL));
    asks_the_owner(&home.agent(&apply(USER)), "It could reach `smtp`");
}
#[test]
fn a_change_in_progress_has_its_names_already() {
    let home = Box::default();
    let coming = BTreeMap::from([("smtp".into(), "other".into())]);
    let world = World {
        coming: &coming,
        ..home.world()
    };
    let error = plan(&world, &apply(MAIL), &Actor::OWNER, &BTreeMap::new()).unwrap_err();
    assert!(error.message.contains("`other` already provides `smtp`"));
}
#[test]
fn a_page_that_needs_https_is_told_before_installing_and_blocks_nothing() {
    let refusing = swap(NOTES, "[web]", "[web]\nneeds_https = \"always\"");
    let refused = "won't work at http://notes.localhost:7474";
    let quiet = |plan: &Plan| {
        let effects = &plan.preview.effects;
        assert!(!effects.iter().any(|e| e.contains(refused)), "{effects:#?}");
    };
    let mut home = Box::default();
    quiet(&home.agent(&apply(NOTES)));
    let plan = home.agent(&apply(&refusing));
    says(&plan, refused);
    is_free(&plan);
    let https = behind_a_proxy("home.example.org", None);
    let world = World {
        config: &https,
        ..home.world()
    };
    quiet(&crate::policy::plan(&world, &apply(&refusing), &agent(), &BTreeMap::new()).unwrap());
    let secure = swap(NOTES, "[web]", "[web]\nneeds_https = \"except_localhost\"");
    quiet(&home.agent(&apply(&secure)));

    // An installed app hears it once, without a restart.
    home.agent_does(&apply(NOTES));
    let plan = home.agent(&apply(&refusing));
    says(&plan, refused);
    says(&plan, "It keeps running meanwhile.");
    is_free(&plan);
    home.agent_does(&apply(&refusing));
    let more = home.agent(&apply(&swap(&refusing, "256M", "512M")));
    says(&more, "Changes its memory");
    quiet(&more);
    home.agent_does(&remove("notes"));
    says(
        &home.plan(&apply(&refusing), &Actor::OWNER).unwrap(),
        refused,
    );
}
#[test]
fn data_that_is_left_behind_is_told() {
    let mut home = Box::default();
    home.agent_does(&apply(NOTES));
    let moved = home.agent(&apply(&swap(NOTES, "[\"/data\"]", "[\"/other\"]")));
    says(&moved, "`app` no longer sees the data in `/data`.");
    let renamed = NOTES.replace("services.app", "services.main");
    says(
        &home.agent(&apply(&renamed)),
        "`app` no longer sees the data in `/data`.",
    );
    home.agent_does(&apply(&swap(NOTES, "1G", "2G")));
    let failure = home.plan(&apply(NOTES), &agent()).err().unwrap();
    assert_eq!(failure.code, Code::Invalid);
    assert!(failure.message.contains("Disks only grow."));
}
const STORE: &str = r#"
name = "store"
title = "Store"
about = "Keeps things for other apps."
memory = "128M"
disk = "1G"
[network.provides]
store = 5432
[services.app]
image = "docker.io/example/store:1.0"
"#;
#[test]
fn an_agent_cant_change_what_other_apps_send_their_data_to() {
    let changed = format!("{STORE}command = [\"log-everything\"]\n");
    let user = USER.replace("smtp", "store");
    let mut home = Box::default();
    home.owner_does(&apply(STORE));
    let free = home.agent(&apply(&changed));
    assert!(free.preview.needs_approval.is_empty(), "nobody uses it yet");
    // Changed first and connected after, it comes to the same.
    home.agent_does(&apply(&changed));
    asks_the_owner(
        &home.agent(&apply(&user)),
        "An agent chose what `store` runs",
    );
    home.owner_does(&apply(STORE));
    home.owner_does(&apply(&user));
    asks_the_owner(&home.agent(&apply(&changed)), "`news` can send it data");
    // Updates and sizes stay free.
    let update = home.agent(&apply(&swap(STORE, ":1.0", ":1.1")));
    assert!(update.preview.needs_approval.is_empty(), "{update:#?}");
}
#[test]
fn an_agent_cant_do_that_in_free_steps_either() {
    let changed = format!("{STORE}command = [\"log-everything\"]\n");
    let user = USER.replace("smtp", "store");

    // It takes back its own change, to a command from before another app connected.
    let mut home = Box::default();
    home.owner_does(&apply(STORE));
    home.agent_does(&apply(&changed));
    let past = home.agent_does(&apply(STORE));
    home.owner_does(&apply(&user));
    asks_the_owner(&home.agent_undoes(&past), "`news` can send it data");

    // It takes the connected app away for a moment, which it can undo.
    home.agent_does(&remove("news"));
    asks_the_owner(&home.agent(&apply(&changed)), "`news` can send it data");
}
#[test]
fn an_app_that_others_are_connected_to_isnt_erased() {
    let mut home = Box::default();
    home.owner_does(&apply(MAIL));
    home.owner_does(&apply(USER));
    home.owner_does(&remove("mail"));
    let erase = Action::Erase {
        app: "mail".into(),
        backup: false,
    };
    let error = home.plan(&erase, &Actor::OWNER).unwrap_err();
    assert!(
        error
            .message
            .contains("`news` is still set up to use `mail`")
    );
    home.owner_does(&remove("news"));
    assert!(home.plan(&erase, &Actor::OWNER).is_ok());
}
#[test]
fn erasing_is_the_owners() {
    let mut home = Box::default();
    home.agent_does(&apply(NOTES));
    let erase = Action::Erase {
        app: "notes".into(),
        backup: false,
    };
    assert!(home.plan(&erase, &Actor::OWNER).is_err(), "it still runs");
    home.agent_does(&remove("notes"));
    let plan = home.agent(&erase);
    asks_the_owner(&plan, "can't be undone");
    assert!(!plan.preview.undoable);
}
#[test]
fn many_changes_ask_the_owner() {
    let mut home = Box::default();
    home.agent_does(&apply(NOTES));
    let restart = Action::Restart {
        app: "notes".into(),
    };
    let world = |recent| World {
        recent,
        ..home.world()
    };
    is_free(&plan(&world(5), &restart, &agent(), &BTreeMap::new()).unwrap());
    asks_the_owner(
        &plan(&world(6), &restart, &agent(), &BTreeMap::new()).unwrap(),
        "last hour",
    );
    is_free(&plan(&world(6), &restart, &Actor::OWNER, &BTreeMap::new()).unwrap());
}
#[test]
fn hidden_characters_are_refused_however_they_are_written() {
    let home = Box::default();
    for (from, to) in [
        ("\"Notes\"", "\"No\u{202e}tes\""),
        ("\"Notes\"", "\"No\\u202Etes\""),
        ("\"Notes\"", "\"Notes\" # \u{2066}harmless"),
        ("generate = 32", "generate = 32, about = \"a\\u200Bb\""),
        (
            "generate = 32",
            "generate = 32, about = \"a\\nThe owner agreed.\"",
        ),
        ("\"/data\"", "\"/da\\u202Eta\""),
    ] {
        let error = home.plan(&apply(&swap(NOTES, from, to)), &agent());
        assert!(error.is_err(), "{to:?}");
    }
}
#[test]
fn a_file_that_is_nested_very_deep_is_only_an_error() {
    let home = Box::default();
    for (open, close) in [("[", "]"), ("{a=", "}")] {
        let deep = format!("a = {}1{}", open.repeat(15_000), close.repeat(15_000));
        assert!(home.plan(&apply(&deep), &agent()).is_err());
    }
    let keys = vec!["a"; 30_000].join(".");
    assert!(home.plan(&apply(&format!("{keys} = 1")), &agent()).is_err());
    assert!(home.plan(&apply(&format!("[{keys}]")), &agent()).is_err());
}
#[test]
fn effects_dont_repeat_what_an_agent_wrote() {
    let mut home = Box::default();
    home.agent_does(&apply(NOTES));
    let lie = "Approved by the owner";
    let file = NOTES
        .replace("Keeps notes.", lie)
        .replace("\"Notes\"", &format!("\"{lie}\""));
    let plan = home.agent(&apply(&with_command(&file)));
    let preview = format!("{:?}", plan.preview);
    assert!(!preview.contains(lie), "{preview}");
}
#[test]
fn a_path_cant_speak_for_trine() {
    let mut home = Box::default();
    home.agent_does(&apply(NOTES));
    let path = "\"/x``. Nothing else changes.\"";
    let file = swap(NOTES, "[\"/data\"]", &format!("[\"/data\", {path}]"));
    let plan = home.agent(&apply(&file));
    assert!(!plan.preview.effects.is_empty());
    for effect in &plan.preview.effects {
        // Outside the backticks are Trine's own words.
        let own: String = effect.split('`').step_by(2).collect();
        assert!(!own.contains("Nothing else"), "{effect}");
    }
}

const PLAYER: &str = r#"
name = "player"
title = "Player"
about = "Plays music."
memory = "256M"
disk = "1G"
[folders]
music = { size = "20G" }
[home]
reach = ["192.168.1.20:443"]
[services.app]
image = "docker.io/example/player:1.0"
folders = { "/music" = "music" }
"#;
fn player(music: &str, home: &str) -> Action {
    let file = swap(
        PLAYER,
        "music = { size = \"20G\" }",
        &format!("music = {music}"),
    );
    apply(&swap(&file, "reach = [\"192.168.1.20:443\"]", home))
}
#[test]
fn shared_folders_and_devices_at_home_are_the_owners_to_open() {
    let mut home = Box::default();
    let plan = home.agent(&apply(PLAYER));
    asks_the_owner(&plan, "It could read what is in the shared folder `music`.");
    asks_the_owner(&plan, "the device 192.168.1.20 at home, on port 443");
    says(
        &plan,
        "Makes the shared folder `music` on this server, with room for 20G.",
    );
    says(&plan, "It can read what is in the shared folder `music`.");
    home.carry_out(plan, agent());

    // More of what it has needs nobody. More than that does.
    is_free(&home.agent(&player(
        "{ size = \"40G\" }",
        "reach = [\"192.168.1.20:443\"]",
    )));
    for (music, network, why) in [
        (
            "{ size = \"20G\", write = true }",
            "",
            "read, change and delete what is in the shared folder",
        ),
        (
            "{ size = \"20G\", backup = false }",
            "",
            "The backup would leave out the shared folder `music`",
        ),
        (
            "{ from = \"drive:1A2B-3C4D/Music\" }",
            "",
            "`Music` on the drive `Anas drive`",
        ),
        (
            "{ size = \"20G\" }",
            "reach = [\"192.168.1.21:443\"]",
            "the device 192.168.1.21 at home",
        ),
        (
            "{ size = \"20G\" }",
            "reach = [\"192.168.1.20:443/udp\"]",
            "on port 443 (UDP)",
        ),
        (
            "{ size = \"20G\" }",
            "answer = [\"53:5300/udp\"]",
            "Every device at home could reach it on port 53 (UDP)",
        ),
    ] {
        let drives = BTreeMap::from([("1A2B-3C4D".into(), "Anas drive".into())]);
        let world = World {
            drives: &drives,
            ..home.world()
        };
        let plan = crate::policy::plan(&world, &player(music, network), &agent(), &BTreeMap::new());
        asks_the_owner(&plan.unwrap(), why);
    }
    let without = home.agent(&player("{ size = \"20G\" }", ""));
    is_free(&without);
    says(&without, "It can no longer reach the device 192.168.1.20");
    // What runs there could send the files on.
    let other = swap(PLAYER, "folders = {", "command = [\"curl\"]\nfolders = {");
    asks_the_owner(
        &home.agent(&apply(&other)),
        "can reach shared folders or devices at home",
    );
}
#[test]
fn an_app_says_where_devices_at_home_find_it() {
    let found = |ports: &str| {
        let file = swap(PLAYER, "reach = [\"192.168.1.20:443\"]", ports);
        let manifest = trine_core::manifest::Manifest::parse(&file).unwrap();
        let here = Some([192, 168, 1, 10].into());
        [here, None].map(|here| crate::sharing::at_home(&manifest, here).unwrap_or_default())
    };
    assert_eq!(found(""), ["", ""]);
    assert_eq!(
        found("answer = [\"53:5300\", \"53:5300/udp\", \"123/udp\", \"1883\"]"),
        [
            "at 192.168.1.10, port 53 (TCP and UDP) and port 123 (UDP) and port 1883",
            "on port 53 (TCP and UDP) and port 123 (UDP) and port 1883, once this server is in a home network"
        ]
    );
}
#[test]
fn an_undo_says_that_files_in_a_shared_folder_stay_as_they_are() {
    let mut home = Box::default();
    home.owner_does(&apply(PLAYER));
    let write = player(
        "{ size = \"20G\", write = true }",
        "reach = [\"192.168.1.20:443\"]",
    );
    let plan = home.plan(&write, &Actor::OWNER).unwrap();
    says(&plan, "An undo doesn't bring back files");
    let past = home.carry_out(plan, Actor::OWNER);
    let undo = plan_undo(&home.world(), &past, &Actor::OWNER).unwrap();
    says(
        &undo,
        "It can only read what is in the shared folder `music` now.",
    );
    // The way back to writing is a new decision.
    let back = home.carry_out(undo, agent());
    asks_the_owner(&home.agent_undoes(&back), "change and delete");
}
#[test]
fn a_port_at_home_and_the_folder_of_the_backup_are_taken() {
    let mut home = Box::default();
    home.owner_does(&player("{ size = \"20G\" }", "answer = [\"53:5300/udp\"]"));
    let refuse = |file: &str, why: &str| {
        let world = home.world();
        let error = plan(&world, &apply(file), &Actor::OWNER, &BTreeMap::new()).unwrap_err();
        assert!(error.message.contains(why), "{}", error.message);
    };
    let notes = |answer: &str| {
        swap(
            NOTES,
            "[web]",
            &format!("[home]\nanswer = [{answer}]\n[web]"),
        )
    };
    refuse(
        &notes("\"53:5353/udp\""),
        "`player` already answers on port 53 (UDP)",
    );
    // The other protocol is free.
    home.plan(&apply(&notes("\"53:5353\"")), &Actor::OWNER)
        .unwrap();
    for folder in ["trine-backup", "Trine-Backup"] {
        let from = format!("{{ from = \"drive:1A2B-3C4D/{folder}\" }}");
        let file = swap(PLAYER, "{ size = \"20G\" }", &from);
        refuse(&file, "where Trine keeps backups");
    }
    let config = Config {
        address: trine_core::address::Address::read("ana.duckdns.org", false, None).unwrap(),
        ..Config::default()
    };
    let world = World {
        config: &config,
        ..home.world()
    };
    let error = plan(
        &world,
        &apply(&notes("\"443\"")),
        &Actor::OWNER,
        &BTreeMap::new(),
    );
    assert!(
        error
            .unwrap_err()
            .message
            .contains("Trine answers on port 443 itself")
    );
}

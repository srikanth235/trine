//! Shared folders on the simulated machine, whose files and backups are real.
use super::{
    crash::{How, Mortal},
    *,
};
use std::fs;
use trine_core::api::SharedFolder;

const PLAYER: &str = r#"
name = "player"
title = "Player"
about = "Plays music."
memory = "256M"
disk = "1G"
[folders]
music = { size = "20G", write = true }
[services.app]
image = "docker.io/example/player:1.0"
folders = { "/music" = "music" }
"#;
const MUSIC: &str = "folder:music";

fn home() -> Home {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    let config = Config {
        backup: backup_in(&dir.join("backup")),
        ..Config::default()
    };
    let home = Home::configured(dir, Arc::new(host), config);
    home.owner_does(apply(PLAYER));
    home
}
fn restore(copy: &str) -> Action {
    Action::Restore {
        app: MUSIC.into(),
        copy: copy.into(),
    }
}
fn erase(app: &str, backup: bool) -> Action {
    let app = app.into();
    Action::Erase { app, backup }
}
impl Home {
    fn file(&self, name: &str) -> PathBuf {
        let state = Paths::inside(&self.dir).state;
        state.join("folders/music/data/files").join(name)
    }
    fn music(&self) -> SharedFolder {
        let mut all = self.status().folders;
        assert_eq!(all.len(), 1, "{all:#?}");
        all.remove(0)
    }
    fn said(&self, change: &Change) -> String {
        change.steps.last().unwrap().text.clone()
    }
    fn refused(&self, action: Action) -> String {
        error(self.owner(propose(action))).1
    }
}

#[test]
fn a_shared_folder_outlives_its_apps_and_goes_when_none_has_it() {
    let home = home();
    fs::write(home.file("song"), "la").unwrap();
    let music = home.music();
    assert_eq!((music.name.as_str(), music.size_mib), (MUSIC, 20 << 10));
    assert_eq!(music.apps, BTreeMap::from([("player".into(), true)]));

    let why = home.refused(erase(MUSIC, false));
    assert!(why.contains("`player` has the shared folder"), "{why}");
    home.owner_does(Action::Remove {
        app: "player".into(),
    });
    let why = home.refused(erase(MUSIC, false));
    assert!(why.contains("can come back. Erase it first"), "{why}");
    home.owner_does(erase("player", false));
    assert_eq!(home.music().apps, BTreeMap::new());
    assert_eq!(fs::read_to_string(home.file("song")).unwrap(), "la");

    // While that goes on, no app gets it.
    let asked = home.agent_does(erase(MUSIC, true));
    assert_eq!(asked.state, State::Waiting);
    assert_eq!(asked.title, "Erase the shared folder music");
    let held = home.engine.try_hold(MUSIC, Some(asked.id)).unwrap();
    let why = home.refused(erase(MUSIC, false));
    assert!(why.contains("Wait until it is finished"), "{why}");
    drop(held);
    let erased = home.approve(asked.id, &[]);
    assert_eq!(erased.state, State::Done, "{erased:#?}");
    assert_eq!(home.status().folders, []);
    assert!(!home.file("song").exists());
    let why = home.refused(erase(MUSIC, false));
    assert!(why.contains("There is no shared folder `music`"), "{why}");
}

#[test]
fn an_app_says_that_its_drive_is_gone_until_it_is_plugged_in_again() {
    let dir = new_dir();
    let host = Mortal::new(&dir, i64::MAX, How::Fails);
    let home = Home::with(dir, host.clone());
    let drive = host.drives().unwrap()[0].id.clone();
    let from = format!("{{ from = \"drive:{drive}/Music\" }}");
    let player = swap(PLAYER, "{ size = \"20G\", write = true }", &from);
    home.owner_does(apply(&player));
    let gone = || {
        let problems = home.status().problems;
        problems
            .iter()
            .any(|p| p.text == "It doesn't start: That drive isn't plugged in.")
    };

    *host.plugged.lock().unwrap() = Some(vec![]);
    home.fault("player", Fault::Crash);
    let start = Instant::now();
    while !gone() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:#?}",
            home.status()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // Several more attempts.
    for _ in 0..50 {
        assert!(gone(), "{:#?}", home.status().problems);
        std::thread::sleep(Duration::from_millis(10));
    }
    *host.plugged.lock().unwrap() = None;
    home.wait_for("player", Health::Healthy);
    assert_eq!(home.status().problems, []);
}

#[test]
fn a_shared_folder_that_is_almost_full_is_a_problem_until_it_grows() {
    let home = Home::new();
    let sized = |size: &str| apply(&swap(PLAYER, "20G", size));
    home.owner_does(sized("64M"));
    let said = |home: &Home| {
        let problems = home.status().problems;
        problems
            .iter()
            .any(|p| p.text.contains("`music` is almost full"))
    };
    assert!(!said(&home));
    fs::write(home.file("long song"), vec![1; 62 << 20]).unwrap();
    assert!(said(&home));
    home.owner_does(sized("128M"));
    assert!(!said(&home));
}
#[test]
fn deleted_files_come_back_from_the_backup_and_nothing_else_changes() {
    let home = home();
    fs::create_dir(home.file("album")).unwrap();
    for name in ["album/one", "album/two", "three"] {
        fs::write(home.file(name), name).unwrap();
    }
    let run = home.owner_does(Action::Backup);
    assert_eq!(home.said(&run), "Backed up 1 app and 1 shared folder.");
    assert!(home.status().backup.unwrap().copied.contains_key(MUSIC));
    let copy = home.music().copies[0].id.clone();

    fs::remove_dir_all(home.file("album")).unwrap();
    fs::remove_file(home.file("three")).unwrap();
    fs::create_dir(home.file("album")).unwrap();
    fs::write(home.file("album/two"), "changed").unwrap();
    let asked = home.agent_does(restore(&format!("{copy}/album")));
    assert_eq!(asked.state, State::Waiting, "{asked:#?}");
    assert!(!asked.preview.undoable);
    let done = home.approve(asked.id, &[]);
    assert_eq!(home.said(&done), "What was missing is back.");
    let read = |name: &str| fs::read_to_string(home.file(name)).unwrap_or_default();
    assert_eq!(read("album/one"), "album/one");
    assert_eq!(read("album/two"), "changed");
    assert_eq!(read("three"), "", "only what was asked for");
    for said in ["What was missing is back.", "Nothing was missing."] {
        assert_eq!(home.said(&home.owner_does(restore(&copy))), said);
    }
    assert_eq!(read("three"), "three");

    let failed = home.owner_does(restore(&format!("{copy}/videos")));
    assert_eq!(failed.state, State::Failed);
    assert!(home.said(&failed).contains("nothing called \"videos\""));
    let why = home.refused(restore("b123"));
    assert!(why.contains("`status` lists them"), "{why}");
    let why = home.refused(Action::Stop { app: MUSIC.into() });
    assert!(why.contains("only be restored or erased"), "{why}");

    // The backup can keep it longer than the server.
    home.owner_does(Action::Remove {
        app: "player".into(),
    });
    home.owner_does(erase("player", true));
    home.owner_does(erase(MUSIC, false));
    assert_eq!(home.status().folders, []);
    let back = home.owner_does(restore(&copy));
    assert_eq!(back.state, State::Done, "{back:#?}");
    assert_eq!(
        (read("three"), home.music().size_mib),
        ("three".into(), 20 << 10)
    );
    home.owner_does(erase(MUSIC, true));
    let why = home.refused(restore(&copy));
    assert!(why.contains("no copy"), "{why}");
}

#[test]
fn an_app_can_have_the_backup_leave_a_folder_out() {
    let home = home();
    let file = swap(PLAYER, "write = true", "backup = false");
    home.owner_does(apply(&file));
    let run = home.owner_does(Action::Backup);
    assert_eq!(home.said(&run), "Backed up 1 app.");
    let music = home.music();
    assert!(music.left_out && music.copies.is_empty(), "{music:#?}");
    home.owner_does(Action::Remove {
        app: "player".into(),
    });
    assert!(!home.music().left_out, "nobody says so any more");
}

#[test]
fn a_new_box_gets_the_folders_back_before_the_apps() {
    let old = home();
    fs::write(old.file("song"), "la").unwrap();
    old.owner_does(Action::Backup);
    let password = old.told(Action::ShowBackupPassword);
    let to = old.dir.join("backup");
    let restore = |home: &Home| {
        let to = to.to_str().unwrap().into();
        let action = Action::RestoreBox { to };
        home.follow(home.owner(typing(action, &[("password", &password)])))
    };
    let new = Home::new();
    let done = restore(&new);
    assert_eq!(
        new.said(&done),
        "Brought back 1 of 1 apps. And 1 of 1 shared folder."
    );
    assert_eq!(fs::read_to_string(new.file("song")).unwrap(), "la");
    assert_eq!(new.app("player").app.health, Health::Healthy);

    // Without its files an app would forget what it knows of them.
    let repository = old.engine.repository().unwrap().unwrap();
    old.engine.host.forget_backups(&repository, MUSIC).unwrap();
    let new = Home::new();
    let failed = restore(&new);
    assert_eq!(failed.state, State::Failed);
    let said = new.said(&failed);
    for part in [
        "Brought back 0 of 1 apps. And 0 of 1 shared folder.",
        "the shared folder music: there is no backup of it",
        "player: it needs the shared folder music",
    ] {
        assert!(said.contains(part), "{said}");
    }
    old.owner_does(Action::Backup);
    let done = restore(&new);
    assert_eq!(done.state, State::Done, "{done:#?}");
    assert_eq!(fs::read_to_string(new.file("song")).unwrap(), "la");
}

#[test]
fn an_erasure_of_a_folder_that_was_cut_short_goes_on() {
    for how in [How::KilledBefore, How::KilledAfter] {
        let dir = new_dir();
        let first = Mortal::new(&dir, i64::MAX, how);
        let mut home = Home::with(dir, first.clone());
        home.owner_does(apply(PLAYER));
        home.owner_does(Action::Remove {
            app: "player".into(),
        });
        home.owner_does(erase("player", false));
        first.dead.store(true, Ordering::SeqCst);
        // `wake` itself does one thing.
        let second = Mortal::new(&home.dir, 1, how);
        home.restart(second.clone());
        let id = change(home.owner(propose(erase(MUSIC, false)))).id;
        while !second.dead.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        home.restart(Mortal::new(&home.dir, i64::MAX, how));
        let done = home.follow(home.owner(Request::Change { id }));
        assert_eq!(done.state, State::Done, "{done:#?}");
        assert_eq!(home.status().folders, []);
    }
}

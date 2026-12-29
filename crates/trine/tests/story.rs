//! The real command against the real engine, on a pretend machine.
mod common;
use common::{Folder, Mcp, in_terminal, said, trine};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    thread,
    time::Duration,
};
use trine_core::{config::Config, paths::Paths};
use trine_engine::{DevAccess, simulated::Simulated};

const NOTES: &str = r#"name = "notes"
title = "Notes"
about = "Keeps notes."
first_use = "Sign in as admin."
memory = "256M"
disk = "1G"
[web]
port = 8080
[secrets]
database = { generate = 32 }
[services.app]
image = "docker.io/example/notes:1.2"
after = ["db"]
env = { DB_PASSWORD = "{{secret.database}}" }
[services.db]
image = "docker.io/library/postgres:17.5"
data = ["/var/lib/postgresql/data"]
ready = 5432
env = { POSTGRES_PASSWORD = "{{secret.database}}" }
"#;

struct Server {
    folder: Folder,
    paths: Paths,
    access: DevAccess,
}
impl Server {
    fn start() -> Self {
        let folder = Folder::new();
        let mut paths = Paths::inside(&folder.0);
        paths.apps = folder.0.join("apps");
        fs::create_dir_all(&paths.apps).unwrap();
        folder.write("apps/notes.toml", NOTES);
        let access = trine_engine::prepare_dev(&paths).unwrap();
        let mine = paths.clone();
        thread::spawn(move || {
            let host = Simulated::with_pace(&mine, 0.0);
            trine_engine::run(&mine, &Config::default(), Box::new(host), true).unwrap();
        });
        while UnixStream::connect(paths.engine()).is_err() {
            thread::sleep(Duration::from_millis(20));
        }
        Self {
            folder,
            paths,
            access,
        }
    }
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let mut command = trine(&self.paths.engine(), &self.access.agent_token);
        said(command.args(args).output().unwrap())
    }
    /// Runs it, wants this exit code, and gives what it said.
    fn wants(&self, exit: i32, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, exit, "{args:?}\n{out}{err}");
        out
    }
    fn approve(&self, id: &str) {
        let change = self.json(&["change", id, "--json"]);
        let mut command = trine(&self.paths.engine(), &self.access.agent_token);
        command.args(["approve", id]);
        let mut answers = vec![
            ("password: ", self.access.password.as_str()),
            ("[y/N] ", "y"),
        ];
        if let Some(text) = change["preview"]["review"]["confirm_text"].as_str() {
            answers.push(("to confirm: ", text));
        }
        let (exit, screen) = in_terminal(command, &answers);
        assert!(matches!(exit, 0 | 4), "{screen}");
    }
    fn reviewed(&self, exit: i32, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        if code != 3 {
            assert_eq!(code, exit, "{args:?}\n{out}{err}");
            return out;
        }
        let id = self.json(&["changes", "--json"])["changes"][0]["id"].to_string();
        self.approve(&id);
        self.wants(exit, &["wait", &id])
    }
    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.run(args).1).unwrap()
    }
    fn break_it(&self, fault: &str) {
        let mut stream = UnixStream::connect(self.paths.engine()).unwrap();
        let request = json!({"op": "fault", "app": "notes", "fault": fault});
        let ask = json!({"token": self.access.agent_token, "request": request});
        writeln!(stream, "{ask}").unwrap();
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).unwrap();
        assert!(reply.contains("done"), "{reply}");
    }
    /// Saves the app's file with one thing different, as an agent would.
    fn edited(&self, from: &str, to: &str) -> String {
        let file = self.wants(0, &["app", "notes", "--file"]);
        assert!(file.contains(from), "{file}");
        self.folder.write("notes.toml", &file.replacen(from, to, 1))
    }
    fn install(&self) {
        let file = self.folder.write("new.toml", NOTES);
        let out = self.reviewed(0, &["apply", &file, "--why", "The owner wants notes"]);
        assert!(out.contains("notes is healthy at http://notes.localhost:7474."));
        assert!(out.contains("Tell the owner: Sign in as admin."), "{out}");
    }
}

#[test]
fn from_the_catalog_to_a_working_app_and_away_again() {
    let a = Server::start();
    assert!(a.wants(0, &["status"]).contains("No apps yet."));
    assert!(a.wants(0, &["catalog"]).contains("Keeps notes."));
    assert_eq!(a.wants(0, &["catalog", "notes"]), NOTES);
    a.install();
    assert!(a.wants(0, &["status"]).contains("notes  healthy  1.2"));
    assert!(a.wants(0, &["catalog"]).contains("installed"));
    assert!(a.wants(0, &["logs", "notes"]).contains("listening on"));
    let db = a.wants(0, &["logs", "notes", "--service", "db"]);
    assert!(db.contains("db: ") && !db.contains("app: "), "{db}");

    a.reviewed(0, &["remove", "notes", "--why", "No longer used"]);
    a.reviewed(0, &["undo", "2", "--why", "Used after all"]);
    assert!(a.wants(0, &["status"]).contains("notes  healthy"));
    a.reviewed(0, &["remove", "notes", "--why", "No longer used"]);
    let out = a.wants(3, &["erase", "notes", "--why", "Asked for the space"]);
    assert!(out.contains("can't be undone") && out.contains("trine wait 5"));
}
#[test]
fn a_broken_update_goes_back_by_itself() {
    let a = Server::start();
    a.install();
    a.break_it("bad_update");
    let file = a.edited("notes:1.2", "notes:1.3");
    let preview = a.wants(0, &["apply", &file, "--preview"]);
    assert!(preview.contains("from version 1.2 to 1.3") && preview.contains("Review T3"));
    let out = a.reviewed(4, &["apply", &file, "--why", "Update to 1.3"]);
    assert!(
        out.contains("as it was before the change: healthy") && out.contains("trine logs notes")
    );
    assert!(
        a.wants(0, &["logs", "notes"])
            .contains("migration 118 failed")
    );
    assert!(a.wants(0, &["status"]).contains("healthy  1.2"));
}
#[test]
fn out_of_memory_is_seen_and_more_memory_fixes_it() {
    let a = Server::start();
    a.install();
    a.break_it("out_of_memory");
    thread::sleep(Duration::from_secs(2));
    assert!(a.wants(0, &["status"]).contains("Problems"));
    assert!(a.wants(0, &["logs", "notes"]).contains("Out of memory"));
    let file = a.edited("256M", "512M");
    a.reviewed(0, &["apply", &file, "--why", "It runs out of memory"]);
    let status = a.wants(0, &["status"]);
    assert!(
        status.contains("healthy") && !status.contains("Problems"),
        "{status}"
    );
}
#[test]
fn damaged_data_comes_back_from_a_copy_and_a_change_can_be_undone() {
    let a = Server::start();
    a.install();
    let file = a.edited("notes:1.2", "notes:1.3");
    a.reviewed(0, &["apply", &file, "--why", "Update to 1.3"]);
    a.reviewed(0, &["undo", "2", "--why", "The owner liked 1.2 better"]);
    assert!(a.wants(0, &["status"]).contains("healthy  1.2"));

    a.break_it("damaged_data");
    a.reviewed(4, &["restart", "notes", "--why", "It hangs"]);
    assert!(a.wants(0, &["logs", "notes"]).contains("checksum mismatch"));
    let copy = a.json(&["app", "notes", "--json"])["copies"][0]["id"].clone();
    let copy = copy.as_str().unwrap();
    a.reviewed(
        0,
        &["restore", "notes", copy, "--why", "Its data is damaged"],
    );
    assert!(a.wants(0, &["status"]).contains("notes  healthy"));
}
#[test]
fn what_reaches_further_waits_for_the_owner() {
    let a = Server::start();
    a.install();
    let file = a.edited("[secrets]", "[network]\noutbound = [\"https\"]\n[secrets]");
    let out = a.wants(3, &["apply", &file, "--why", "Fetch link titles"]);
    assert!(out.contains("any public website") && out.contains("trine wait 2"));
    assert_eq!(a.json(&["change", "2", "--json"])["state"], "waiting");

    let mut command = trine(&a.paths.engine(), &a.access.agent_token);
    command.args(["approve", "2"]);
    let (exit, screen) = in_terminal(
        command,
        &[("password: ", &a.access.password), ("[y/N] ", "y")],
    );
    assert_eq!(exit, 0, "{screen}");
    assert!(screen.contains("Fetch link titles") && screen.contains("healthy"));
    assert!(a.wants(0, &["wait", "2"]).contains("Done."));
}
#[test]
fn the_owner_does_everything_from_a_terminal_too() {
    let a = Server::start();
    a.install();
    let by_hand = |args: &[&str], more: &[(&str, &str)]| {
        let mut command = trine(&a.paths.engine(), "");
        command.args(args).arg("--owner");
        let mut answers = vec![("password: ", a.access.password.as_str())];
        answers.extend(more);
        let (exit, screen) = in_terminal(command, &answers);
        assert_eq!(exit, 0, "{screen}");
        screen
    };
    let screen = by_hand(&["show-secret", "notes", "database"], &[]);
    assert!(screen.lines().any(|l| l.trim().len() == 32), "{screen}");
    // Nobody has to allow what the owner does.
    by_hand(&["remove", "notes"], &[]);
    let screen = by_hand(&["erase", "notes"], &[]);
    assert!(screen.contains("Done."), "{screen}");
    let mail = "[secrets]\nmail = { about = \"The mail password\" }";
    let file = a
        .folder
        .write("mail.toml", &NOTES.replace("[secrets]", mail));
    let typed = [("The mail password: ", "typed by the owner")];
    let screen = by_hand(&["apply", &file], &typed);
    assert!(!screen.contains("typed by the owner"), "{screen}");
    let screen = by_hand(&["show-secret", "notes", "mail"], &[]);
    assert!(screen.contains("typed by the owner"), "{screen}");
}
#[test]
fn an_owner_and_an_agent_hear_that_a_page_needs_https_before_and_after_installing() {
    let a = Server::start();
    let file = NOTES.replace("[web]", "[web]\nneeds_https = \"always\"");
    let path = a.folder.write("apps/notes.toml", &file);
    let refused = "won't work at http://notes.localhost:7474, because it needs an https:// address";
    assert!(a.wants(0, &["catalog"]).contains(refused));
    assert_eq!(a.wants(0, &["catalog", "notes"]), file);
    assert!(a.wants(0, &["apply", &path, "--preview"]).contains(refused));
    let mut mcp = Mcp::start(trine(&a.paths.engine(), &a.access.agent_token), &[]);
    let (_, text, list) = mcp.call("catalog", json!({}));
    let (_, _, entry) = mcp.call("catalog", json!({"name": "notes"}));
    for said in [&list["apps"][0]["page_problem"], &entry["page_problem"]] {
        assert!(said.as_str().unwrap().contains(refused), "{said}");
    }
    assert!(text.contains(refused), "{text}");
    let (_, text, _) = mcp.call("preview", json!({"file": file}));
    assert!(text.contains(refused), "{text}");

    mcp.call("apply", json!({"file": file, "why": "Wanted"}));
    a.approve("1");
    let (_, text, data) = mcp.call("wait", json!({"id": 1}));
    assert_eq!(data["state"], "done");
    assert!(text.contains("healthy") && text.contains(refused), "{text}");
    for (tool, with) in [("status", json!({})), ("app", json!({"app": "notes"}))] {
        let (_, text, _) = mcp.call(tool, with);
        assert!(text.contains(refused), "{tool}: {text}");
    }
    mcp.end();
}
#[test]
fn the_same_over_mcp() {
    let a = Server::start();
    let mut mcp = Mcp::start(trine(&a.paths.engine(), &a.access.agent_token), &[]);
    let (_, list, data) = mcp.call("catalog", json!({}));
    assert!(list.contains("Keeps notes.") && data["apps"][0]["name"] == "notes");
    assert!(data.get("file").is_none());
    let (_, file, entry) = mcp.call("catalog", json!({"name": "notes"}));
    assert_eq!(entry["file"], NOTES);
    let (_, text, _) = mcp.call("preview", json!({"file": file}));
    assert!(text.contains("Review T3"), "{text}");
    let (error, text, data) = mcp.call("apply", json!({"file": file, "why": "Wanted"}));
    assert!(!error && data["state"] == "waiting", "{text}");
    a.approve("1");
    let (error, text, data) = mcp.call("wait", json!({"id": 1}));
    assert!(!error && data["state"] == "done", "{text}");
    assert!(text.contains("Tell the owner: Sign in as admin."), "{text}");
    assert!(
        text.contains("/apps/notes") && text.contains("Secrets are available"),
        "{text}"
    );
    assert!(data.get("told").is_none_or(Value::is_null));
    let (_, _, data) = mcp.call("changes", json!({"app": "notes"}));
    assert!(data["changes"][0]["action"].get("file").is_none());
    let (_, text, data) = mcp.call("status", json!({}));
    assert!(text.contains("notes  healthy") && data["apps"][0]["health"] == "healthy");
    let (_, _, data) = mcp.call("app", json!({"app": "notes"}));
    assert!(data["file"] == file && data.get("manifest").is_none());
    let (_, text, _) = mcp.call("remove", json!({"app": "notes", "why": "Asked"}));
    assert!(text.contains("wait"), "{text}");
    a.approve("2");
    let (_, text, _) = mcp.call("wait", json!({"id": 2}));
    assert!(text.contains("is done"), "{text}");
    let (error, text, data) = mcp.call("preview", json!({"do":"undo", "id":"2"}));
    assert!(!error && data["reply"] == "preview", "{text}");
    let (error, text, _) = mcp.call("preview", json!({"app":"notes"}));
    assert!(
        error && text.contains("`do`") && text.contains("`file`"),
        "{text}"
    );
    let (error, text, _) = mcp.call(
        "preview",
        json!({"do":"restore", "app":"notes", "backup":true}),
    );
    assert!(
        error && text.contains("copy") && text.contains("backup"),
        "{text}"
    );
    let (error, text, data) = mcp.call("preview", json!({"do":"erase", "app":"notes"}));
    assert!(
        !error && data["undoable"] == false && data["needs_approval"][0].is_string(),
        "{text}"
    );
    for bad in [
        json!({"do":"approve","id":2}),
        json!({"do":"undo"}),
        json!({"do":"erase","app":"notes","copy":"x"}),
    ] {
        assert!(mcp.call("preview", bad).0);
    }
    let (_, _, data) = mcp.call("changes", json!({}));
    assert_eq!(data["changes"].as_array().unwrap().len(), 2);
    let (_, text, data) = mcp.call("erase", json!({"app": "notes", "why": "Asked"}));
    assert!(
        data["state"] == "waiting" && text.contains("`wait` with id 3"),
        "{text}"
    );
    // Whoever asks for it later learns the same: another agent may have proposed it.
    let (_, later, _) = mcp.call("change", json!({"id": 3}));
    assert_eq!(later.lines().last(), text.lines().last());
    mcp.end();
}

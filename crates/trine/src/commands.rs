//! What an agent does from a shell, and the owner too with `--owner`.
use crate::{
    advice,
    args::{Args, Command},
    client::{Client, internal, token_file, unexpected},
    owner::Owner,
    show,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    process::ExitCode,
    time::Duration,
};
use trine_core::{
    api::{Action, Change, Code, Failure, Health, Reply, Request, State},
    manifest::Manifest,
};

/// Shells that agents use often end a command after two minutes, so this ends before that.
const FOLLOW: Duration = Duration::from_secs(100);
/// A person ends it when they like.
const FOLLOW_OWNER: Duration = Duration::from_secs(86400);

pub enum Problem {
    /// Typed wrong. The command's usage is shown too.
    Usage(String),
    Failed(Failure),
}
impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}
impl From<String> for Problem {
    fn from(text: String) -> Self {
        Self::Usage(text)
    }
}
pub type Result<T = ExitCode> = std::result::Result<T, Problem>;

pub fn run(command: &Command, args: &Args) -> Result {
    let json = args.has("json");
    if command.name == "check" {
        return check(json, &args.words[0]);
    }
    let for_owner = args.has("owner") || command.name == "approve";
    let request = match command.tool {
        Some(tool) => {
            let mut given = command.given(tool, args)?;
            if tool.is_action && (for_owner || args.has("preview")) {
                given.entry("why").or_insert("By hand.".into());
            }
            if let Some(file) = given.get_mut("file") {
                let text = read(file.as_str().unwrap_or_default())?;
                advise(&text);
                *file = text.into();
            }
            tool.request(given).map_err(|e| Problem::Usage(e.message))?
        }
        // `wait` and `approve`.
        None => Request::Change {
            id: args.words[0].parse().map_err(|_| {
                Problem::Usage("ID is the number of a change. `trine changes` lists them.".into())
            })?,
        },
    };
    // Before anything is done, so that no token is made without a place for it.
    let save = args.has("save").then(new_token_file).transpose()?;
    // Mistakes were found before the password is asked for.
    let mut owner = for_owner.then(Owner::sign_in).transpose()?;
    let client = match &owner {
        Some(owner) => owner.client.clone(),
        None => Client::agent()?,
    };
    let mut change = match request {
        Request::Propose { action, .. } if args.has("preview") => {
            return answer(json, false, &client.send(Request::Preview { action })?);
        }
        Request::Propose { .. } => client.expect_change(request)?,
        _ if command.tool.is_none() => {
            let change = client.expect_change(request)?;
            match &mut owner {
                Some(owner) if command.name == "approve" => {
                    owner.look_at(&change)?;
                    owner.approve(change)?
                }
                _ => change,
            }
        }
        request => {
            let file = args.has("file") || matches!(request, Request::Catalog { name: Some(_) });
            let reply = client.send(request)?;
            answer(json, file, &reply)?;
            if let (false, Reply::Change(change)) = (json, &reply)
                && change.state == State::Waiting
            {
                print(&next(&client, change, Way::Shell));
            }
            return Ok(ExitCode::SUCCESS);
        }
    };
    if let Some(owner) = &mut owner
        && change.state == State::Waiting
        && change.preview.needs_approval.is_empty()
    {
        change = owner.approve(change)?;
    }
    if let (Some(token), Some(mut file)) = (&change.told, save) {
        writeln!(file, "{token}").map_err(|e| internal(format!("Couldn't save it: {e}")))?;
        change.told = None;
        println!("Saved. An agent that runs as you can use `trine` now, with TRINE_URL set.");
    }
    if args.has("no-wait") {
        return answer(json, false, &Reply::Change(change));
    }
    let limit = if owner.is_some() {
        FOLLOW_OWNER
    } else {
        FOLLOW
    };
    follow(json, &client, change, limit)
}
/// Tells each step, then how it ended and what comes next.
fn follow(json: bool, client: &Client, change: Change, limit: Duration) -> Result {
    // One that waits is shown as a whole below.
    let quiet = json || change.state == State::Waiting;
    if !quiet {
        println!("Change {}: {}", change.id, show::clean(&change.title));
    }
    let created = change.created;
    let change = client.follow(change, limit, |step| {
        if !quiet {
            println!("{}", show::step(created, step));
        }
    })?;
    if json {
        print_json(&Reply::Change(change.clone()));
    } else {
        if change.state == State::Waiting {
            print(&show::change(&change));
        }
        print(&next(client, &change, Way::Shell));
    }
    Ok(ExitCode::from(match change.state {
        State::Done => 0,
        State::Waiting => 3,
        State::RolledBack | State::Failed | State::Rejected => 4,
        State::Running => 5,
    }))
}
/// Who reads what comes next: an agent that types commands, or one that calls tools.
#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Shell,
    Tools {
        /// Its app asks the user before `approve` runs.
        asks: bool,
    },
}
/// What comes next for an agent, after this change.
pub fn next(client: &Client, change: &Change, way: Way) -> String {
    let id = change.id;
    let app = change.app.as_deref().unwrap_or("the app");
    let link = &change.link;
    let (wait, status, logs) = match way {
        Way::Shell => (
            format!("`trine wait {id}`"),
            "`trine status`".into(),
            format!("`trine logs {app}`"),
        ),
        Way::Tools { .. } => (
            format!("`wait` with id {id}"),
            "`status`".into(),
            String::from("`logs`"),
        ),
    };
    let status: String = status;
    match change.state {
        State::Done => done(client, change),
        State::Waiting => {
            let how = match &change.allows {
                Some(allows) if way == Way::Tools { asks: true } => format!(
                    "Say in a sentence what you want and why, and go on at once: call `approve` with id {id} and these words, exactly, as `allows`. It is this call that asks the owner, so don't wait for a yes before it:\n{}\nThey can also decide at {link}. If they say no, call `reject`.",
                    show::clean(allows)
                ),
                _ if !change.preview.asks.is_empty() => format!(
                    "The owner has to type a secret for this, and that never goes through the chat. Give them this link, where they type it and approve: {link}\nThen: {wait}."
                ),
                _ => format!(
                    "Tell the owner what you want and why, and to decide at {link}. Don't look for a way around it. Then: {wait}."
                ),
            };
            format!("Nothing has happened yet. {how}")
        }
        State::Running => format!("Still going. Follow it with {wait}."),
        State::RolledBack => format!(
            "It didn't work. {} The steps say why, and {logs} may say more. Know the reason before you try again.",
            as_before(client, app)
        ),
        State::Failed if change.app.is_none() => {
            format!("It didn't work. The steps say why. Then: {status}.")
        }
        State::Failed => format!(
            "It didn't work, and {app} needs a look now. The steps say why. Then: {status} and {logs}."
        ),
        State::Rejected => {
            "Turned down. Leave it, unless the owner asks for something else.".into()
        }
    }
}
/// How things are after a change that was put back. The app may have been unwell before it too.
fn as_before(client: &Client, app: &str) -> String {
    match client.send(Request::App { app: app.into() }) {
        Ok(Reply::App(detail)) => format!(
            "{app} is as it was before the change: {}.",
            show::health(detail.app.health)
        ),
        _ => format!("{app} isn't installed, as before."),
    }
}
/// Saves the caller from asking for the app right after.
fn done(client: &Client, change: &Change) -> String {
    let mut out = String::from("Done.");
    if let Some(told) = &change.told {
        out = format!(
            "{told}\n\nFor the owner alone: tell it to them once, and don't use it or write it anywhere."
        );
        if matches!(change.action, Action::AddAgent { .. }) {
            out.push_str(" It isn't shown again. On the other computer it goes into ~/.config/trine/token, readable only by the user that the agent runs as.");
        }
    }
    let app = change
        .app
        .clone()
        .map(|app| client.send(Request::App { app }));
    if let Some(Ok(Reply::App(detail))) = app {
        let a = &detail.app;
        out.push_str(&format!(" {} is {}", a.name, show::health(a.health)));
        if let (Health::Healthy, Some(url)) = (a.health, &a.url) {
            out.push_str(&format!(" at {url}"));
        }
        out.push('.');
        let installed = matches!(change.action, Action::Apply { .. }) && change.before.is_none();
        if let (true, Some(text)) = (installed, &detail.manifest.first_use) {
            out.push_str(&format!("\nTell the owner: {}", show::clean(text)));
        }
    }
    out
}

/// As text for a person or a model, unless `json`. With `file`, only the app's file.
fn answer(json: bool, file: bool, reply: &Reply) -> Result {
    match reply {
        _ if json => print_json(reply),
        Reply::App(detail) if file => print(&detail.file),
        Reply::Catalog { apps } if file => apps.iter().for_each(|a| print(&a.file)),
        _ => print(&show::reply(reply).ok_or_else(unexpected)?),
    }
    Ok(ExitCode::SUCCESS)
}
fn check(json: bool, path: &str) -> Result {
    let file = read(path)?;
    let app = Manifest::parse(&file).map_err(|message| Failure {
        code: Code::Invalid,
        message,
    })?;
    if json {
        advise(&file);
        print_json(&Reply::Done);
    } else {
        let advice = advice::on(&app);
        for text in &advice {
            println!("Consider: {text}");
        }
        println!(
            "{} is a valid app file. `trine apply {path} --preview` tells what it would do.",
            if path == "-" { "This" } else { path }
        );
    }
    Ok(ExitCode::SUCCESS)
}
/// The engine is the one that refuses a wrong file.
fn advise(file: &str) {
    if let Ok(app) = Manifest::parse(file) {
        for text in advice::on(&app) {
            eprintln!("Consider: {text}");
        }
    }
}
fn read(path: &str) -> Result<String> {
    if path == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("Standard input: {e}."))?;
        return Ok(text);
    }
    fs::read_to_string(path)
        .map_err(|e| Problem::Usage(format!("Can't read {path}: {e}. FILE is the path of an app file. For one from the catalog: trine catalog NAME > NAME.toml")))
}
fn new_token_file() -> Result<File> {
    let path = token_file().ok_or_else(|| internal("HOME isn't set, so --save can't.".into()))?;
    let failed = |e| internal(format!("Can't write {}: {e}", path.display()));
    if fs::read_to_string(&path).is_ok_and(|text| !text.trim().is_empty()) {
        return Err(internal(format!(
            "There is a token in {} already. Remove that file first if it should be replaced.",
            path.display()
        ))
        .into());
    }
    let _ = fs::remove_file(&path);
    fs::create_dir_all(path.parent().expect("it has a folder")).map_err(failed)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(failed)?;
    Ok(file)
}
pub fn print(text: &str) {
    // A closed pipe, as with `| head`, is no reason to fail.
    let _ = std::io::stdout().write_all(text.as_bytes());
    if !text.ends_with('\n') {
        let _ = std::io::stdout().write_all(b"\n");
    }
}
pub fn print_json(reply: &Reply) {
    print(&serde_json::to_string(reply).expect("replies are plain data"));
}

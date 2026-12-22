//! What an agent does from a shell.
use crate::{
    advice,
    args::{Args, Command},
    client::{Client, dashboard, unexpected},
    show,
};
use std::{
    fs,
    io::{Read, Write},
    process::ExitCode,
    time::Duration,
};
use trine_core::{
    api::{Action, Change, Code, Failure, Health, Reply, Request, State},
    manifest::Manifest,
};

/// Shells that agents use often end a command after two minutes, so this ends before that.
const FOLLOW: Duration = Duration::from_secs(100);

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
    let word = |i: usize| args.words[i].clone();
    let json = args.has("json");
    match command.name {
        "status" => look(json, Request::Status),
        "app" if args.has("file") && !json => {
            match Client::agent()?.send(Request::App { app: word(0) })? {
                Reply::App(detail) => print(&detail.file),
                _ => return Err(unexpected().into()),
            }
            Ok(ExitCode::SUCCESS)
        }
        "app" => look(json, Request::App { app: word(0) }),
        "logs" => {
            let lines = args.number("lines")?.unwrap_or(100);
            let mut reply = Client::agent()?.send(Request::Logs {
                app: word(0),
                lines,
            })?;
            if let (Reply::Logs { lines }, Some(service)) = (&mut reply, args.get("service")) {
                lines.retain(|l| l.service.as_deref() == Some(service));
            }
            answer(json, &reply)
        }
        "catalog" => catalog(json, args.words.first()),
        "changes" => {
            let request = Request::Changes {
                app: args.words.first().cloned(),
                before: args.number("before")?,
                limit: args.number("limit")?.unwrap_or(20),
            };
            look(json, request)
        }
        "change" => look(json, Request::Change { id: id(args)? }),
        "check" => check(json, &word(0)),
        "wait" => {
            let client = Client::agent()?;
            let change = client.change(id(args)?)?;
            follow(json, &client, change)
        }
        "approve" => {
            let client = Client::agent()?;
            let change = client.expect_change(Request::ApproveWithCode {
                id: id(args)?,
                code: args.get("code").unwrap_or_default().into(),
            })?;
            follow(json, &client, change)
        }
        "undo" => {
            let request = Request::Undo {
                id: id(args)?,
                reason: why(args)?,
            };
            let client = Client::agent()?;
            let change = client.expect_change(request)?;
            proposed(args, &client, change)
        }
        _ => propose(args, action(command.name, args)?),
    }
}
fn action(name: &str, args: &Args) -> Result<Action> {
    if name == "backup" {
        return Ok(Action::Backup);
    }
    let app = args.words[0].clone();
    Ok(match name {
        "apply" => {
            let file = read(&app)?;
            advise(&file);
            Action::Apply { file }
        }
        "start" => Action::Start { app },
        "stop" => Action::Stop { app },
        "restart" => Action::Restart { app },
        "remove" => Action::Remove { app },
        "erase" => Action::Erase {
            app,
            backup: args.has("backup"),
        },
        "restore" => Action::Restore {
            app,
            copy: args.words[1].clone(),
        },
        "secret" if args.has("new") => Action::SetSecret {
            app,
            secret: args.words[1].clone(),
            value: None,
        },
        "secret" => {
            return Err(Problem::Usage(
                "Add --new to have a value made. A value is never typed here: the owner types it in the dashboard.".into(),
            ));
        }
        _ => unreachable!("every command in the list is handled"),
    })
}
fn propose(args: &Args, action: Action) -> Result {
    if args.has("preview") {
        return look(args.has("json"), Request::Preview { action });
    }
    let reason = match action {
        Action::Backup if !args.has("why") => "Asked for a backup now.".into(),
        _ => why(args)?,
    };
    let client = Client::agent()?;
    let change = client.propose(action, reason)?;
    proposed(args, &client, change)
}
fn proposed(args: &Args, client: &Client, change: Change) -> Result {
    if !args.has("no-wait") {
        return follow(args.has("json"), client, change);
    }
    if args.has("json") {
        print_json(&Reply::Change(change));
    } else {
        print(&show::change(&change));
    }
    Ok(ExitCode::SUCCESS)
}
/// Tells each step, then how it ended and what comes next.
pub fn follow(json: bool, client: &Client, change: Change) -> Result {
    follow_for(json, client, change, FOLLOW)
}
pub fn follow_for(json: bool, client: &Client, change: Change, time: Duration) -> Result {
    let first = change.clone();
    if !json {
        println!("Change {}: {}", change.id, show::what(&change));
    }
    let change = client.follow(change, time, |step| {
        if !json {
            println!("{}", show::step(&first, step.at, &step.text));
        }
    })?;
    if json {
        print_json(&Reply::Change(change.clone()));
    } else {
        print(&ending(client, &change));
    }
    Ok(ExitCode::from(match change.state {
        State::Done => 0,
        State::Waiting => 3,
        State::RolledBack | State::Failed | State::Rejected => 4,
        State::Running => 5,
    }))
}
fn ending(client: &Client, change: &Change) -> String {
    let id = change.id;
    let app = change.app.as_deref().unwrap_or_default();
    match change.state {
        State::Done => done(client, change),
        State::Waiting => {
            format!(
                "Waiting for the owner (\"you\" below). Nothing has happened yet.\n{}Tell the owner what you want and why. {}Don't look for a way around it.\n",
                change
                    .preview
                    .needs_approval
                    .iter()
                    .map(|w| format!("  {}\n", show::clean(w)))
                    .collect::<String>(),
                if change.code {
                    format!(
                        "Trine is sending a code for this to their phone. Ask them for it, then: trine approve {id} --code CODE\nWithout the code they decide at {}. Then: trine wait {id}\n",
                        dashboard()
                    )
                } else {
                    format!("They decide at {}. Then: trine wait {id}\n", dashboard())
                },
            )
        }
        State::Running => format!("Still going. Follow it with: trine wait {id}\n"),
        State::Failed if change.app.is_none() => {
            "It didn't work. The steps above say why. Then: trine status\n".into()
        }
        State::RolledBack => format!(
            "It didn't work. {}\nThe steps above say why, and `trine logs {app}` may say more. Know the reason before you try again.\n",
            as_before(client, app)
        ),
        State::Failed => format!(
            "It didn't work, and {app} needs a look now. The steps above say why. Then: trine app {app}\n"
        ),
        State::Rejected => {
            "Turned down. Leave it, unless the owner asks for something else.\n".into()
        }
    }
}
/// How things are after a change that was put back. The app may have been unwell before it too.
pub fn as_before(client: &Client, app: &str) -> String {
    match client.send(Request::App { app: app.into() }) {
        Ok(Reply::App(detail)) => format!(
            "{app} is as it was before the change: {}.",
            show::health(detail.app.health)
        ),
        _ => format!("{app} isn't installed, as before."),
    }
}
/// Saves the caller from asking for the app right after.
pub fn done(client: &Client, change: &Change) -> String {
    let mut out = String::from("Done.");
    let app = change.app.clone().unwrap_or_default();
    if let Ok(Reply::App(detail)) = client.send(Request::App { app }) {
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
    out.push('\n');
    out
}

fn look(json: bool, request: Request) -> Result {
    answer(json, &Client::agent()?.send(request)?)
}
fn answer(json: bool, reply: &Reply) -> Result {
    if json {
        print_json(reply);
        return Ok(ExitCode::SUCCESS);
    }
    print(&match reply {
        Reply::Status(status) => show::status(status),
        Reply::App(detail) => show::app(detail),
        Reply::Logs { lines } => show::logs(lines),
        Reply::Changes { changes } => show::changes(changes),
        Reply::Change(change) => show::change(change),
        Reply::Preview(preview) => show::preview(preview),
        Reply::Catalog { apps } => show::catalog(apps),
        _ => return Err(unexpected().into()),
    });
    Ok(ExitCode::SUCCESS)
}
fn catalog(json: bool, name: Option<&String>) -> Result {
    let reply = Client::agent()?.send(Request::Catalog)?;
    let Some(name) = name else {
        return answer(json, &reply);
    };
    let Reply::Catalog { mut apps } = reply else {
        return Err(unexpected().into());
    };
    apps.retain(|a| a.manifest.name == *name);
    let Some(entry) = apps.first() else {
        return Err(not_in_catalog(name).into());
    };
    if json {
        print_json(&Reply::Catalog { apps });
    } else {
        print(&entry.file);
    }
    Ok(ExitCode::SUCCESS)
}
pub fn not_in_catalog(name: &str) -> Failure {
    Failure {
        code: Code::NotFound,
        message: format!(
            "The catalog has no \"{name}\". Write an app file for it instead, from its official compose file."
        ),
    }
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
fn id(args: &Args) -> Result<u64> {
    let text = &args.words[0];
    text.parse().map_err(|_| {
        Problem::Usage(format!(
            "\"{text}\" is not the number of a change. `trine changes` lists them."
        ))
    })
}
fn why(args: &Args) -> Result<String> {
    args.get("why")
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(String::from)
        .ok_or(Problem::Usage(
            "Say why in one sentence, with --why \"…\". The owner reads it.".into(),
        ))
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

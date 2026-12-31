//! What an agent does from a shell, and the owner too with `--owner`.
use crate::{
    advice,
    args::{Args, Command},
    chat,
    client::{Client, unexpected},
    owner::Owner,
    show,
};
use std::{
    fs,
    io::{IsTerminal, Read, Write},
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
    let passes_on = command.name == "approve" && args.has("digest") && !args.has("owner");
    let for_owner = args.has("owner") || command.name == "approve" && !passes_on;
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
        Request::Change { id } if passes_on => chat::approve(&client, id, args)?,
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
            let code = answer(json, file, &reply)?;
            if let (false, Reply::Change(change)) = (json, &reply)
                && change.state == State::Waiting
            {
                print(&next(&client, change, Way::Shell));
            }
            return Ok(code);
        }
    };
    if let Some(owner) = &mut owner
        && change.state == State::Waiting
        && change.preview.needs_approval.is_empty()
    {
        change = owner.approve(change)?;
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
    let place = change.where_to_decide();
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
                _ if way == Way::Shell && client.in_a_chat() => chat::asks(change),
                Some(allows)
                    if way == Way::Tools { asks: true }
                        && change
                            .preview
                            .review
                            .as_ref()
                            .is_some_and(|r| r.confirm_text.is_some()) =>
                {
                    format!(
                        "Request an interactive typed review with `approve` with id {id}, the review digest, exact confirm_text and these words as allows. If the host cannot ask, use {place}. Never request a password or code.\n{}",
                        show::clean(allows)
                    )
                }
                Some(allows) if way == Way::Tools { asks: true } => format!(
                    "Say in a sentence what you want and why, and go on at once: call `approve` with id {id}, the review digest as `digest`, and these exact words as `allows`. It is this call that asks the owner, so don't wait for a yes before it:\n{}\nThey can also decide at {place}. If they say no, call `reject`.",
                    show::clean(allows)
                ),
                _ if !change.preview.asks.is_empty() => format!(
                    "The owner has to type a secret for this, and that never goes through the chat. Give them this link, where they type it and approve: {place}\nThen: {wait}."
                ),
                _ if change
                    .preview
                    .review
                    .as_ref()
                    .is_some_and(|r| r.requires_totp) =>
                {
                    format!(
                        "The owner confirms privately at {place}. Never ask for a code in chat. Then {wait}."
                    )
                }
                Some(_) if way != Way::Shell => format!(
                    "Tell the owner what you want and why. They can decide at {place}. Don't look for a way around it. When they are ready: {wait}, which also asks them in the chat if this client can show a form."
                ),
                _ => format!(
                    "Tell the owner what you want and why, and to decide at {place}. Don't look for a way around it. Then: {wait}."
                ),
            };
            // A phone can't scan its own screen.
            let screen = match &change.action {
                Action::Pair { phone: true, .. } => {
                    " Trine shows them a picture there, which they scan with the new phone. So they open the link on another screen."
                }
                Action::Pair { name: None, .. } => {
                    " Trine shows them a message there, which they paste in a new chat of that app."
                }
                _ => "",
            };
            format!("Nothing has happened yet. {how}{screen}")
        }
        State::Running => format!("Still going. Follow it with {wait}."),
        State::RolledBack => format!(
            "It didn't work. {} Check the steps and {logs}, verify recovery with {status} and report the rollback. Stop here. Ask the owner before trying another change.",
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
    if change.can_undo
        && change
            .preview
            .review
            .as_ref()
            .is_some_and(|r| r.risk_tier == trine_core::api::RiskTier::T0)
    {
        out.push_str(&format!(
            " To undo, run trine undo {} --why \"Reverse this change\".",
            change.id
        ));
    }
    if matches!(change.action, Action::Remove { .. }) {
        out.push_str(" Removal keeps the app's data and existing backups. Even a later erase keeps repository backups unless the owner explicitly includes them.");
    }
    if let Some(told) = &change.told {
        if client.is_agent {
            return out;
        }
        out.clear();
        if !told.qr.is_empty() {
            out.push_str(&show::picture(&told.qr, std::io::stdout().is_terminal()));
        }
        if told.steps.is_empty() {
            out.push_str(&format!("\n{}\n", told.text));
        }
        for step in &told.steps {
            out.push_str(&format!("\n{}\n\n  {}\n", step.about, step.copy));
        }
    }
    if matches!(change.action, Action::Plan { .. }) {
        for id in &change.children {
            if let Ok(Reply::Change(step)) = client.send(Request::Change { id: *id }) {
                out.push_str(&now(client, &step).replacen(' ', "\n", 1));
            }
        }
    } else {
        out.push_str(&now(client, change));
    }
    if puts_in(change).any(|app| app.sign_in.is_some())
        && let Ok(Reply::People { people, .. }) = client.send(Request::People)
        && !people.iter().any(|person| person.ready)
    {
        let base = change.link.split("/changes/").next().unwrap_or_default();
        out.push_str(&format!(
            "\nNobody can sign in yet. The owner makes their own sign-in first, at {base}/people."
        ));
    }
    out
}
fn puts_in(change: &Change) -> impl Iterator<Item = Manifest> {
    let actions = match &change.action {
        Action::Plan { actions } => actions.as_slice(),
        action => std::slice::from_ref(action),
    };
    actions.iter().filter_map(|action| match action {
        Action::Apply { file } => Manifest::parse(file).ok(),
        _ => None,
    })
}
/// How the app is after a change to it, and what the owner needs to know about a new one.
fn now(client: &Client, change: &Change) -> String {
    let app = change
        .app
        .clone()
        .map(|app| client.send(Request::App { app }));
    let Some(Ok(Reply::App(detail))) = app else {
        return String::new();
    };
    let a = &detail.app;
    let mut out = format!(" {} is {}", a.name, show::health(a.health));
    if let (Health::Healthy, Some(url)) = (a.health, &a.url) {
        out.push_str(&format!(" at {url}"));
    }
    out.push('.');
    if let Some(problem) = &a.page_problem {
        out.push_str(&format!(" {}", show::clean(problem)));
    }
    let installed = matches!(change.action, Action::Apply { .. }) && change.before.is_none();
    let mut secrets = detail.manifest.secrets.values();
    let generated = secrets.any(|s| s.generate.is_some());
    if let (true, Some(text)) = (installed, &detail.manifest.first_use) {
        out.push_str(&format!("\nTell the owner: {}", show::clean(text)));
        if client.is_agent && generated {
            if let Some((base, _)) = change.link.rsplit_once("/changes/") {
                out.push_str(&format!(
                    "\nPrivate access for the owner: {base}/apps/{} under Secrets.",
                    a.name
                ));
            }
            out.push_str("\nSecrets are available only to the owner in Trine.");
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

//! What an agent gets to read that uses the `trine` command: in a chat of the owner's Claude, ChatGPT or
//! Grok app, where it has a shell on a computer of the app's maker, or on a computer of the owner's.
//! The owner answers in the chat, where Trine can't see who typed: only what may be decided in a chat
//! goes that way.
use crate::{
    args::Args,
    client::{At, Client},
    commands::{self, Problem, print},
    show, skill,
};
use std::{env, path::Path, process::ExitCode};
use trine_core::api::{Change, Reply, Request, State};

/// Right after the chat was let in: how the server is, and how to go on.
pub fn begin(name: &str) -> commands::Result {
    let status = Client::agent()?.send(Request::Status)?;
    let status = show::reply(&status).ok_or_else(crate::client::unexpected)?;
    print(&format!(
        "Connected. The server knows this chat as {name}.\n\n{status}\n{}",
        how(&itself())
    ));
    Ok(ExitCode::SUCCESS)
}
/// What to type for this program here.
fn itself() -> String {
    let found = |dir: &Path| dir.join("trine").is_file();
    let path = env::var_os("PATH").unwrap_or_default();
    match env::current_exe() {
        Ok(program) if !env::split_paths(&path).any(|dir| found(&dir)) => {
            program.display().to_string()
        }
        _ => "trine".into(),
    }
}
fn how(trine: &str) -> String {
    format!(
        "How to look after it from this chat:
- Tell the owner how it is doing, in a sentence or two. They are new to servers, so use plain words.
- Everything goes through the command `{trine}`. `{trine} --help` lists what it does.
- Read `{trine} guide overview` before the first change, and `{trine} guide projects` to install something.
- Each change says what comes next: it is done, the owner answers here, or they decide in Trine
  itself with a link.
- An address with localhost in it opens only on the server itself. Say so when you give one.
- Never ask for a password, a code or a key here.
- To connect another chat, they copy a new message in Trine, under Agents.
"
    )
}
pub fn guide(args: &Args) -> commands::Result {
    let topic = args.words.first().map_or("index", String::as_str);
    let text = skill::guide(topic).ok_or_else(|| {
        Problem::Usage(format!(
            "There is no guide \"{topic}\". `trine guide` lists them."
        ))
    })?;
    print(&text);
    Ok(ExitCode::SUCCESS)
}

/// How the owner decides about it: with an answer here, or in Trine itself.
pub fn asks(client: &Client, change: &Change) -> String {
    let (Some(allows), Some(review)) = (&change.allows, &change.preview.review) else {
        let link = change.phone_link.as_ref().unwrap_or(&change.link);
        let secret = match change.preview.asks.is_empty() {
            true => "",
            false => " They type a secret there. It never goes through this chat.",
        };
        return format!(
            "The owner decides this in Trine itself, not here. Tell them in a sentence what it does and why, and give them this link: [Decide in Trine]({link}).{}{secret} Never open it yourself, and don't look for a way around it. Then: `trine wait {}`.",
            opens(client, link),
            change.id
        );
    };
    let command = format!("trine approve {} --digest {}", change.id, review.digest);
    let how = match &review.confirm_text {
        Some(words) => format!(
            "Tell the owner here what it does, and that they agree by typing: {words}\nOnce they typed it, pass on their own words: `{command} --words \"…\"`"
        ),
        None => format!(
            "Ask the owner here whether to go ahead, and say what it does. Only once they say yes: `{command}`"
        ),
    };
    format!(
        "{how}\nIf they say no: `trine reject {}`. What it does, in Trine's words: {}",
        change.id,
        show::clean(allows)
    )
}
/// Where the link opens, when that isn't everywhere.
fn opens(client: &Client, link: &str) -> &'static str {
    let host = link.split("://").nth(1).unwrap_or_default();
    if !host.starts_with("localhost") && !host.starts_with("127.0.0.1") {
        return "";
    }
    match client.runs_at() {
        At::Server => {
            " It opens on this server. For a link that opens anywhere, they connect a phone, tablet or computer once: in Trine, under Agents."
        }
        At::PairedComputer => {
            " It opens on the server, and on this computer while they run `trine connect`. For a link that opens anywhere, they connect a phone, tablet or computer once: in Trine, under Agents."
        }
        At::Elsewhere => {
            " It opens only on the server itself. For a link that opens anywhere, they connect a phone, tablet or computer once: in Trine, under Agents."
        }
    }
}
/// Passes on what the owner answered here.
pub fn approve(client: &Client, id: u64, args: &Args) -> Result<Change, Problem> {
    let change = client.change(id)?;
    if change.state != State::Waiting {
        return Ok(change);
    }
    let Reply::Change(change) = client.send(Request::Approve {
        id,
        allows: change.allows,
        confirm_text: args.get("words").map(Into::into),
        digest: args.get("digest").map(Into::into),
        owner_code: None,
        signed: None,
        secrets: Default::default(),
    })?
    else {
        return Err(crate::client::unexpected().into());
    };
    Ok(change)
}

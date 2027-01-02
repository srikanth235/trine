//! `trine connect-agents`: lets in what runs as this user, and teaches the agents found here to use the
//! `trine` command. It only writes Trine's own files, in the folders where they read skills.
use crate::{
    client::{Client, HOW_TO_BE_LET_IN, Home, internal, not_paired},
    commands::{Problem, Result, print},
    owner::{Owner, Terminal},
    skill,
};
use std::{
    env,
    ffi::OsString,
    io::IsTerminal,
    path::{Path, PathBuf},
    process::ExitCode,
};
use trine_core::api::{Code, Request};

/// The program, and what people call it.
const AGENTS: [(&str, &str); 5] = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("grok", "Grok Build"),
    ("opencode", "OpenCode"),
    ("pi", "Pi"),
];
const ANY_OTHER: &str =
    "Any other agent with a shell can use Trine too. Have it read this first: trine guide overview";

/// Those that are named, or all that are found. When none is found, `must` still lets this user in on
/// the server, for an agent that Trine doesn't know.
pub fn connect(names: &[String], must: bool) -> Result {
    let mut chosen = vec![];
    for word in names {
        let known = AGENTS.iter().find(|(id, _)| id == word);
        chosen.push(known.ok_or_else(|| {
            Problem::Usage(format!(
                "Trine doesn't know the agent \"{word}\". {ANY_OTHER}"
            ))
        })?);
    }
    if names.is_empty() {
        let path = search_path();
        chosen.extend(AGENTS.iter().filter(|(id, _)| is_there(id, &path)));
    }
    let home = Home::find()?;
    if chosen.is_empty() && !must {
        print("Found no agent here yet. Once there is one: trine connect-agents");
        return Ok(ExitCode::SUCCESS);
    }
    if names.is_empty() && !chosen.is_empty() && std::io::stdin().is_terminal() {
        let found: Vec<_> = chosen.iter().map(|(_, name)| *name).collect();
        let answer = Terminal::open()?.ask(&format!(
            "Found {}. Teach {} to use Trine? [Y/n] ",
            found.join(", "),
            if found.len() == 1 { "it" } else { "them" }
        ))?;
        if !matches!(answer.trim(), "" | "y" | "Y" | "yes") {
            return Err(internal(
                "Nothing was changed. To choose: trine connect-agents claude".into(),
            )
            .into());
        }
    }
    // Elsewhere, that it is paired is enough. That may still come: a cloud environment is set up
    // before its key is there.
    if matches!(home, Home::Here(_)) {
        let_in()?;
    }
    let mut failed = false;
    for (id, name) in &chosen {
        match skill::install(id) {
            Ok(folder) => print(&format!(
                "{name}: connected. What it reads about Trine is in {}.",
                folder.display()
            )),
            Err(why) => {
                failed = true;
                eprintln!("{name}: couldn't be connected. {why}");
            }
        }
    }
    print(&match home {
        Home::Nowhere => not_paired().message,
        _ if chosen.is_empty() => format!("Found none of the agents that Trine knows. {ANY_OTHER}"),
        _ => "Start your agents again, then ask one: How is my Trine server doing?".into(),
    });
    Ok(ExitCode::from(u8::from(
        failed || chosen.is_empty() && matches!(home, Home::Nowhere),
    )))
}

/// Has the owner let in what runs as this user, unless they did before.
fn let_in() -> Result<()> {
    let without_token = Client::here()?;
    match without_token.send(Request::Status) {
        Ok(_) => return Ok(()),
        Err(e) if e.code == Code::SignIn => {}
        Err(e) => return Err(e.into()),
    }
    let mut terminal = Terminal::open().map_err(|_| {
        internal(format!(
            "Agents of this user aren't let in yet, and only the owner can do that. {HOW_TO_BE_LET_IN}"
        ))
    })?;
    terminal.say("What runs as this user may then use Trine as an agent: look after apps, and ask you for the rest.\n");
    Owner::with(terminal)?.let_in()?;
    Ok(())
}

/// Where the agents' installers put them, besides the usual folders.
pub fn search_path() -> OsString {
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
    let mine = [".local/bin", ".npm-global/bin", ".bun/bin", ".opencode/bin"].map(|f| home.join(f));
    let usual = env::var_os("PATH").unwrap_or("/usr/local/bin:/usr/bin:/bin".into());
    env::join_paths(mine.into_iter().chain(env::split_paths(&usual))).unwrap_or(usual)
}
fn is_there(program: &str, path: &OsString) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |file: &Path| {
        file.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    env::split_paths(path).any(|dir| dir.is_absolute() && runs(&dir.join(program)))
}

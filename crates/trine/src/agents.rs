//! `trine connect-agents`: finds the agents of whoever runs it, and adds Trine to each as an MCP
//! server with the agent's own command. Its files are never edited here.
use crate::{
    args::Args,
    client::{Client, how_to_get_in, internal},
    commands::{Problem, Result, print},
    owner::{Terminal, sign_in},
};
use std::{
    env,
    ffi::OsString,
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};
use trine_core::api::{Code, Request};

struct Agent {
    /// The program, and what it is called in Trine's record.
    id: &'static str,
    name: &'static str,
    /// Its command that adds an MCP server for this user. The server's command follows `--`.
    add: &'static [&'static str],
    /// First, for one that doesn't replace a server that is there.
    remove: &'static [&'static str],
}
const AGENTS: [Agent; 4] = [
    Agent {
        id: "claude",
        name: "Claude Code",
        add: &["mcp", "add", "--scope", "user", "trine"],
        remove: &["mcp", "remove", "--scope", "user", "trine"],
    },
    Agent {
        id: "codex",
        name: "Codex",
        add: &["mcp", "add", "trine"],
        remove: &[],
    },
    Agent {
        id: "opencode",
        name: "OpenCode",
        add: &["mcp", "add", "trine"],
        remove: &[],
    },
    Agent {
        id: "pi",
        name: "Pi",
        // Its tools as tools, and not as functions for code it writes.
        add: &["mcp", "add", "trine", "--exposure", "direct"],
        remove: &[],
    },
];

pub fn connect(args: &Args) -> Result {
    if Client::nobody().is_elsewhere() {
        return Err(internal(
            "This is for agents on the computer that Trine runs on. For this one, see \"Agents on another computer\" in docs/access.md.".into(),
        )
        .into());
    }
    let path = search_path();
    let mut chosen = vec![];
    for word in &args.words {
        let agent = AGENTS.iter().find(|a| a.id == word).ok_or_else(|| {
            Problem::Usage(format!(
                "Trine doesn't know the agent \"{word}\". For another one that speaks MCP, add the command `trine mcp --as NAME` in its settings."
            ))
        })?;
        let program = find(agent.id, &path).ok_or_else(|| {
            internal(format!(
                "{} isn't here: there is no `{}` that this user can run.",
                agent.name, agent.id
            ))
        })?;
        chosen.push((agent, program));
    }
    if args.words.is_empty() {
        chosen.extend(AGENTS.iter().filter_map(|a| Some((a, find(a.id, &path)?))));
        if chosen.is_empty() {
            return Err(internal(
                "Found none of Claude Code, Codex, OpenCode and Pi for this user. Install one, or add the command `trine mcp --as NAME` to an agent of yours that speaks MCP.".into(),
            )
            .into());
        }
        if std::io::stdin().is_terminal() {
            let names: Vec<_> = chosen.iter().map(|(a, _)| a.name).collect();
            let answer = Terminal::open()?.ask(&format!(
                "Found {}. Give Trine's tools to {}? [Y/n] ",
                names.join(", "),
                if names.len() == 1 { "it" } else { "them" }
            ))?;
            if !matches!(answer.trim(), "" | "y" | "Y" | "yes") {
                return Err(internal(
                    "Nothing was changed. To choose: trine connect-agents claude".into(),
                )
                .into());
            }
        }
    }
    let_in()?;
    let server = server()?;
    let mut failed = false;
    for (agent, program) in chosen {
        match add(agent, &program, &path, &server) {
            Ok(()) => print(&format!("{}: connected.", agent.name)),
            Err(why) => {
                failed = true;
                eprintln!("{}: couldn't be connected. {why}", agent.name);
            }
        }
    }
    print("Start your agents again, then ask one: How is my Trine server doing?");
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Has the owner let in what runs as this user, unless they did before.
fn let_in() -> Result<()> {
    let without_token = Client::nobody();
    match without_token.send(Request::Status) {
        Ok(_) => return Ok(()),
        Err(e) if e.code == Code::SignIn => {}
        Err(e) => return Err(e.into()),
    }
    let mut terminal = Terminal::open().map_err(|_| {
        internal(format!(
            "Agents of this user aren't let in yet, and only the owner can do that. {}",
            how_to_get_in()
        ))
    })?;
    terminal.say("What runs as this user may then use Trine as an agent: look after apps, and ask you for the rest.\n");
    let owner = sign_in(&mut terminal)?;
    let done = owner.send(Request::LetIn);
    let _ = owner.send(Request::SignOut);
    done?;
    Ok(())
}

/// The command an agent starts, without what tells the agents apart.
fn server() -> Result<Vec<OsString>> {
    let trine = env::current_exe().map_err(|e| internal(format!("Where is `trine`: {e}")))?;
    Ok(match env::var_os("TRINE_SOCKET") {
        // `trine dev`, or a test.
        Some(socket) => {
            let mut set = OsString::from("TRINE_SOCKET=");
            set.push(socket);
            vec!["env".into(), set, trine.into(), "mcp".into()]
        }
        None => vec![trine.into(), "mcp".into()],
    })
}
fn add(
    agent: &Agent,
    program: &Path,
    path: &OsString,
    server: &[OsString],
) -> std::result::Result<(), String> {
    let run = |args: &[&str], server: &[OsString]| {
        let mut command = Command::new(program);
        command
            .args(args)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !server.is_empty() {
            command.arg("--").args(server).args(["--as", agent.id]);
        }
        command.output().map_err(|e| e.to_string())
    };
    if !agent.remove.is_empty() {
        // It fails when there is none, which is fine.
        let _ = run(agent.remove, &[]);
    }
    let out = run(agent.add, server)?;
    if out.status.success() {
        return Ok(());
    }
    let said = [out.stderr, out.stdout].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    Err(format!(
        "`{} {}` said: {}",
        agent.id,
        agent.add.join(" "),
        crate::show::clean(said.trim())
    ))
}

/// Where the agents' installers put them, besides the usual folders.
pub fn search_path() -> OsString {
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
    let mine = [".local/bin", ".npm-global/bin", ".bun/bin", ".opencode/bin"].map(|f| home.join(f));
    let usual = env::var_os("PATH").unwrap_or("/usr/local/bin:/usr/bin:/bin".into());
    env::join_paths(mine.into_iter().chain(env::split_paths(&usual))).unwrap_or(usual)
}
fn find(program: &str, path: &OsString) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

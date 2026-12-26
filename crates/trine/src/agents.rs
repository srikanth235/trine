//! `trine connect-agents`: finds the agents of whoever runs it, and adds Trine to each as an MCP
//! server. Files that aren't Trine's own are never edited here.
use crate::{
    client::{Client, HOW_TO_BE_LET_IN, Home, internal, not_paired},
    commands::{Problem, Result, print},
    owner::{Owner, Terminal},
};
use std::{
    env,
    ffi::OsString,
    fs,
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};
use trine_core::api::{Code, Request};

mod codex;

// These clients filter the environment of MCP servers. Register names so the key and any
// proxy credentials stay out of settings and setup can run before the device is paired.
const PAIRED_ENV: &[&str] = &[
    "TRINE_KEY",
    "XDG_CONFIG_HOME",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
];

struct Agent {
    /// The program, and what it is called in Trine's record.
    id: &'static str,
    name: &'static str,
    how: How,
}
enum How {
    /// The agent has its own command to register an MCP server.
    Command {
        /// Whether the agent can ask the owner before calling Trine's approval tool.
        asks: bool,
        /// Adds an MCP server for this user. The server's command follows `--`.
        add: &'static [&'static str],
        /// First, for one that doesn't replace a server that is there.
        remove: &'static [&'static str],
    },
    /// It runs all tools without a question. A file of Trine's in its folder adds the server, and
    /// has it ask before the tool that approves. As one file, so that it never has only the first.
    AddOn {
        /// The variable for the folder of its settings, where that is in the home folder, and the
        /// file in there.
        folder: (&'static str, &'static str),
        file: &'static str,
        text: &'static str,
    },
}
const AGENTS: [Agent; 5] = [
    Agent {
        id: "claude",
        name: "Claude Code",
        how: How::Command {
            asks: true,
            add: &["mcp", "add", "--scope", "user", "trine"],
            remove: &["mcp", "remove", "--scope", "user", "trine"],
        },
    },
    Agent {
        id: "codex",
        name: "Codex",
        how: How::Command {
            asks: true,
            add: &["mcp", "add", "trine"],
            remove: &[],
        },
    },
    Agent {
        id: "grok",
        name: "Grok Build",
        how: How::Command {
            // Auto mode can allow a call without asking the owner. Leave consent to Trine.
            asks: false,
            add: &["mcp", "add", "--scope", "user", "trine"],
            remove: &[],
        },
    },
    Agent {
        id: "opencode",
        name: "OpenCode",
        how: How::AddOn {
            folder: ("XDG_CONFIG_HOME", ".config"),
            file: "opencode/plugin/trine.js",
            text: include_str!("addons/opencode.js"),
        },
    },
    Agent {
        id: "pi",
        name: "Pi",
        how: How::AddOn {
            folder: ("PI_CODING_AGENT_DIR", ".pi/agent"),
            file: "extensions/trine.js",
            text: include_str!("addons/pi.js"),
        },
    },
];

/// Those that are named, or all that are found. When none is found, `must` still lets this user in
/// on the server so a custom MCP client can run `trine mcp`.
pub fn connect(names: &[String], must: bool) -> Result {
    let path = search_path();
    let mut chosen = vec![];
    for word in names {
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
    if names.is_empty() {
        chosen.extend(AGENTS.iter().filter_map(|a| Some((a, find(a.id, &path)?))));
        if chosen.is_empty() {
            return admit_without_agent(must);
        }
        if std::io::stdin().is_terminal() {
            let found: Vec<_> = chosen.iter().map(|(a, _)| a.name).collect();
            let answer = Terminal::open()?.ask(&format!(
                "Found {}. Give Trine's tools to {}? [Y/n] ",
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
    }
    // Elsewhere, that it is paired is enough. That may still come: a cloud environment is set up
    // before its key is there.
    let home = Home::find()?;
    let local = matches!(home, Home::Here(_));
    if local {
        let_in()?;
    }
    let server = server()?;
    let mut failed = false;
    for (agent, program) in chosen {
        match add(agent, &program, &path, &server, local) {
            Ok(()) => print(&format!("{}: connected.", agent.name)),
            Err(why) => {
                failed = true;
                eprintln!("{}: couldn't be connected. {why}", agent.name);
            }
        }
    }
    print(&match home {
        Home::Nowhere => not_paired().message,
        _ => "Start your agents again, then ask one: How is my Trine server doing?".into(),
    });
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Lets this user in even when none of the known agent programs is installed.
/// A custom MCP client can then run `trine mcp` directly.
fn admit_without_agent(must: bool) -> Result {
    let home = Home::find()?;
    match &home {
        Home::Here(_) => {
            let_in()?;
            print(
                "This user may use Trine. For a custom MCP client, run `trine mcp --as NAME`. Once a known agent is installed: trine connect-agents",
            );
            Ok(std::process::ExitCode::SUCCESS)
        }
        Home::Paired(_) if !must => {
            print("Found no agent here yet. Once there is one: trine connect-agents");
            Ok(std::process::ExitCode::SUCCESS)
        }
        Home::Paired(_) => {
            print(
                "Found none of Claude Code, Codex, Grok Build, OpenCode and Pi. This computer is already paired. For a custom MCP client, run `trine mcp --as NAME`.",
            );
            Ok(std::process::ExitCode::SUCCESS)
        }
        Home::Nowhere if !must => {
            print("Found no agent here yet. Once there is one: trine connect-agents");
            Ok(std::process::ExitCode::SUCCESS)
        }
        Home::Nowhere => Err(internal(not_paired().message).into()),
    }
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
    Owner::with(terminal)?.client.send(Request::LetIn)?;
    Ok(())
}

/// The command an agent starts, without its name.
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
    local: bool,
) -> std::result::Result<(), String> {
    let mut server = server.to_vec();
    server.extend(["--as", agent.id].map(OsString::from));
    if !matches!(agent.how, How::Command { asks: false, .. }) {
        server.push("--approve".into());
    }
    if agent.id == "codex" && !local {
        return codex::remote(program, path, &server);
    }
    let (add, remove) = match &agent.how {
        How::Command { add, remove, .. } => (*add, *remove),
        How::AddOn { folder, file, text } => {
            let set = |name| env::var_os(name).filter(|v| !v.is_empty());
            let dir = match set(folder.0) {
                Some(dir) => PathBuf::from(dir),
                None => PathBuf::from(set("HOME").ok_or("HOME isn't set.")?).join(folder.1),
            };
            let file = dir.join(file);
            let server: Vec<_> = server.iter().map(|s| s.to_string_lossy()).collect();
            let text = text.replace("SERVER", &serde_json::json!(server).to_string());
            return fs::create_dir_all(file.parent().expect("it has a folder"))
                .and_then(|()| fs::write(&file, text))
                .map_err(|e| format!("Can't write {}: {e}.", file.display()));
        }
    };
    let run = |args: &[&str], server: &[OsString]| {
        let mut command = Command::new(program);
        command
            .args(args)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !server.is_empty() {
            if agent.id == "grok" {
                // Grok expands these at launch. An unset variable must have an empty default.
                for name in PAIRED_ENV {
                    command.arg("-e").arg(format!("{name}=${{{name}:-}}"));
                }
            }
            command.arg("--").args(server);
        }
        command.output().map_err(|e| e.to_string())
    };
    if !remove.is_empty() {
        // It fails when there is none, which is fine.
        let _ = run(remove, &[]);
    }
    let out = run(add, &server)?;
    if out.status.success() {
        return Ok(());
    }
    let said = [out.stderr, out.stdout].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    Err(format!(
        "`{} {}` said: {}",
        agent.id,
        add.join(" "),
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

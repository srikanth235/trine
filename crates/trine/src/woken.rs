//! `trine woken`: what Trine runs, as the owner's ordinary user, when it wakes their agent. It
//! starts the agent's program so that it can use Trine's tools and nothing else, and tells Trine
//! how it ended.
use crate::client::{Client, private_text};
use serde_json::json;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use trine_core::{
    api::Request,
    wake::{Job, Tool},
};

/// The same text that an agent with the skill installed reads.
const SKILL: &str = concat!(
    include_str!("../../../skill/trine/SKILL.md"),
    "\n",
    include_str!("../../../skill/trine/references/incidents.md"),
    "\n",
    include_str!("../../../skill/trine/references/fixing.md")
);
/// A repair takes a few dozen calls. More means it is going round in circles.
const TURNS: &str = "40";
/// It ends after this many seconds, whatever it is doing.
const LIMIT: u32 = 15 * 60;
/// How much of the end of what it said is kept.
const WORDS: usize = 600;

pub fn run(args: &[String]) -> Result<(), String> {
    let job: Job = args
        .first()
        .and_then(|job| serde_json::from_str(job).ok())
        .ok_or("Only Trine runs this.")?;
    #[cfg(target_os = "linux")]
    if let [encoded, flag, parent] = args
        && flag == "--parent"
    {
        return standalone::run(encoded, parent);
    }
    // The unit, launchd or our standalone supervisor stops any descendants.
    unsafe { libc::alarm(LIMIT) };
    let token_file = env::var_os("TRINE_TOKEN_FILE")
        .map(PathBuf::from)
        .or_else(|| Some(Path::new(&env::var_os("CREDENTIALS_DIRECTORY")?).join("trine-token")))
        .ok_or("There is no token. Only Trine runs this.")?;
    let token = private_text(&token_file).map_err(|e| format!("{}: {e}", token_file.display()))?;
    if token.trim().is_empty() {
        return Err("The wake token is empty.".into());
    }
    // Create a fresh empty folder exclusively. A predictable reused workspace
    // could bring along someone else's instructions or extension files.
    let folder = tempfile::Builder::new()
        .prefix("trine-woken-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|e| e.to_string())?;
    let outcome = start(&job, &token_file, folder.path(), token.trim());
    let (ok, words) = outcome.unwrap_or_else(|e| {
        eprintln!("{e}");
        (false, String::new())
    });
    Client::here()
        .map(|client| client.with(token.trim().into()))
        .and_then(|client| client.send(Request::WakeReport { ok, words }))
        .map(drop)
        .map_err(|e| e.message)
}

/// Runs the program. Says whether it ended well, and what it said last.
fn start(
    job: &Job,
    token_file: &Path,
    folder: &Path,
    secret: &str,
) -> Result<(bool, String), String> {
    let trine = env::current_exe().map_err(|e| format!("Where is `trine`: {e}"))?;
    let mut tools_env = vec![(
        "TRINE_TOKEN_FILE",
        token_file.to_string_lossy().into_owned(),
    )];
    if let Ok(socket) = env::var("TRINE_SOCKET") {
        tools_env.push(("TRINE_SOCKET", socket));
    }
    let mut command = command(job, &trine, &tools_env, folder)?;
    command
        .current_dir(folder)
        .env("PATH", crate::agents::search_path())
        .env("TRINE_TOKEN_FILE", token_file)
        .env_remove("TRINE_TOKEN")
        .env_remove("TRINE_KEY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|e| format!("`{program}` can't be run: {e}"))?;
    let said = child
        .stdout
        .take()
        .map(|out| {
            let mut output = std::io::stdout();
            transcript(BufReader::new(out), secret, |line| {
                let _ = writeln!(output, "{line}");
            })
        })
        .unwrap_or_default();
    let status = child.wait().map_err(|e| format!("`{program}`: {e}"))?;
    Ok((status.success(), last_words(&said)))
}
// Drain unusually long lines as a unit. Splitting one into separate messages
// could send a fragment of the wake token to a log or into the report.
fn transcript(mut input: impl BufRead, secret: &str, mut log: impl FnMut(&str)) -> String {
    const MAX: u64 = trine_core::host::APP_LOG_RECORD_BYTES;
    let mut said = String::new();
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let Ok(1..) = input.by_ref().take(MAX + 1).read_until(b'\n', &mut bytes) else {
            break;
        };
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        } else if bytes.len() as u64 > MAX {
            log("trine: omitted an oversized agent line");
            if input.skip_until(b'\n').is_err() {
                break;
            }
            continue;
        }
        let line = String::from_utf8_lossy(&bytes).replace(secret, "[private]");
        log(&line);
        said.push_str(&line);
        said.push('\n');
        if said.len() > 16 * WORDS {
            said = tail(&said, 8 * WORDS);
        }
    }
    said
}
#[cfg(test)]
#[test]
fn a_long_agent_line_never_exposes_a_partial_token() {
    let mut input = vec![b'x'; trine_core::host::APP_LOG_RECORD_BYTES as usize - 4];
    input.extend_from_slice(b"private-token\nnext private-token\n\nfinished");
    let mut lines = Vec::new();
    let summary = transcript(&input[..], "private-token", |line| {
        lines.push(line.to_owned())
    });
    assert!(lines[0].contains("omitted"));
    assert_eq!(lines[1], "next [private]");
    assert_eq!(last_words(&summary), "finished");
    assert!(!summary.contains("token"));
}
fn tail(text: &str, bytes: usize) -> String {
    let mut from = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    text[from..].into()
}
/// The last paragraph, which is where an agent sums up.
fn last_words(said: &str) -> String {
    let said = crate::show::clean_lines(said);
    let last = said.trim_end().rsplit("\n\n").next().unwrap_or_default();
    tail(last.trim(), WORDS)
}
/// The first number of OpenCode's version. The second takes other arguments than the first.
fn opencode_version() -> Result<u32, String> {
    let out = Command::new("opencode")
        .arg("--version")
        .env("PATH", crate::agents::search_path())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("`opencode` can't be run: {e}"))?;
    // 1.19.6, or opencode v2.6.7.
    let said = String::from_utf8_lossy(&out.stdout);
    said.split(|c: char| !c.is_ascii_digit())
        .find_map(|number| number.parse().ok())
        .ok_or_else(|| format!("`opencode --version` said: {}", said.trim()))
}
/// How each tool is run without anyone watching, with Trine's MCP tools as its only tools. None of
/// them gets a shell or can read or write files.
fn command(
    job: &Job,
    trine: &Path,
    tools_env: &[(&str, String)],
    folder: &Path,
) -> Result<Command, String> {
    let prompt = &job.prompt;
    let env: serde_json::Map<_, _> = tools_env
        .iter()
        .map(|(name, value)| ((*name).into(), value.clone().into()))
        .collect();
    Ok(match job.tool {
        None => {
            let (program, args) = job.command.split_first().ok_or("There is no command.")?;
            let mut command = Command::new(program);
            command.args(args).arg(format!("{prompt}\n\n{SKILL}"));
            command
        }
        Some(Tool::Claude) => {
            let servers =
                json!({"mcpServers": {"trine": {"command": trine, "args": ["mcp"], "env": env}}});
            let mut command = Command::new("claude");
            command
                .args(["-p", prompt])
                // No built-in tools at all, and no MCP server but this one.
                .args(["--tools", ""])
                .args(["--strict-mcp-config", "--mcp-config", &servers.to_string()])
                .args(["--allowedTools", "mcp__trine"])
                .args(["--permission-mode", "dontAsk"])
                .args(["--max-turns", TURNS])
                .args(["--disable-slash-commands", "--no-session-persistence"])
                .args(["--append-system-prompt", SKILL]);
            command
        }
        Some(Tool::Opencode) => {
            // An agent of its own, so that what the user allows elsewhere doesn't count here.
            let mut config = json!({
                "mcp": {"trine": {"type": "local", "command": [trine, "mcp"], "environment": env, "enabled": true}},
                "agent": {"trine-wake": {
                    "mode": "primary",
                    "steps": 40,
                    "prompt": SKILL,
                    "permission": {"*": "deny", "trine_*": "allow"},
                }},
            });
            // Each without what `connect-agents` made for when someone is there.
            let run: &[_] = if opencode_version()? < 2 {
                &["run", "--pure"]
            } else {
                config["plugins"] = json!(["-trine"]);
                // Not by the server that the user's own sessions share: that has settings of its own.
                &["run", "--standalone", "--archived"]
            };
            let mut command = Command::new("opencode");
            command
                .args(run)
                .args(["--agent", "trine-wake", prompt])
                .env("OPENCODE_CONFIG_CONTENT", config.to_string());
            command
        }
        Some(Tool::Pi) => {
            let server =
                json!({"command": trine, "args": ["mcp"], "env": env, "exposure": "direct"});
            let extension = folder.join("trine.js");
            fs::write(
                &extension,
                format!("export default (pi) => pi.registerMcpServer(\"trine\", {server});\n"),
            )
            .map_err(|e| format!("{}: {e}", extension.display()))?;
            let mut command = Command::new("pi");
            command
                .args(["-p", "--no-session", "--no-approve"])
                .args(["--no-context-files", "--no-skills", "--no-prompt-templates"])
                // Nor Trine's own, which `connect-agents` made for when someone is there.
                .args(["--no-extensions", "-e", "builtin:mcp", "-e"])
                .arg(extension)
                // Only the tools of this server.
                .args(["--tools", "mcp__trine__*"])
                .args(["--append-system-prompt", SKILL])
                .arg(prompt);
            command
        }
    })
}

/// Without a service manager, keep the credential and child lifetime tied to
/// this engine process. The engine may start a wake from a short-lived thread,
/// so a parent-death signal tied to that thread would end valid runs early.
#[cfg(target_os = "linux")]
mod standalone {
    use super::LIMIT;
    use std::{
        fs::{self, OpenOptions},
        io::{self, Read, Write},
        os::unix::{
            fs::{OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
        path::PathBuf,
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    fn credential(input: impl Read) -> io::Result<(tempfile::TempDir, PathBuf)> {
        let folder = tempfile::Builder::new()
            .prefix("trine-wake-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let file = folder.path().join("token");
        let mut token = String::new();
        if input.take(4097).read_to_string(&mut token)? > 4096 || token.trim().is_empty() {
            return Err(io::Error::other("Invalid wake credential."));
        }
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&file)?
            .write_all(token.as_bytes())?;
        Ok((folder, file))
    }

    fn parent_alive(parent: libc::pid_t) -> bool {
        parent > 0 && unsafe { libc::getppid() } == parent
    }

    fn monitor(mut child: Child, parent: libc::pid_t) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(u64::from(LIMIT) + 5);
        let pid = child.id() as libc::pid_t;
        loop {
            // Keep the leader unreaped until the group is closed. This
            // prevents the process group number from being reused.
            let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.id(),
                    &raw mut info,
                    libc::WNOHANG | libc::WEXITED | libc::WNOWAIT,
                )
            };
            if result != 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if unsafe { info.si_pid() } == pid
                || !parent_alive(parent)
                || Instant::now() >= deadline
            {
                // This is a dedicated group, created below from our direct child.
                unsafe { libc::killpg(pid, libc::SIGKILL) };
                let status = child.wait()?;
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(format!("The agent stopped ({status}).")))
                };
            }
            thread::sleep(Duration::from_millis(200));
        }
    }

    pub(super) fn run(job: &str, parent: &str) -> Result<(), String> {
        let parent = parent.parse().map_err(|_| "Invalid wake parent.")?;
        if !parent_alive(parent)
            || unsafe {
                libc::geteuid() == 0
                    || libc::getegid() == 0
                    || libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) != 1
            }
        {
            return Err(
                "A standalone wake needs a live engine and an unprivileged account.".into(),
            );
        }
        let (folder, token) = credential(io::stdin().lock()).map_err(|e| e.to_string())?;
        let child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .args(["woken", job])
            .env("TRINE_TOKEN_FILE", token)
            .env("TMPDIR", folder.path())
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| e.to_string())?;
        monitor(child, parent).map_err(|e| e.to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_wake_gets_an_exclusive_temporary_credential() {
            let (guard, token) = credential("sample".as_bytes()).unwrap();
            let (_other, second) = credential("other".as_bytes()).unwrap();
            assert_ne!(token, second);
            assert_eq!(
                fs::metadata(guard.path()).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&token).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(crate::client::private_text(&token).unwrap(), "sample");
            drop(guard);
            assert!(!token.exists());
            assert!(credential("".as_bytes()).is_err());
            assert!(credential(vec![b'x'; 4097].as_slice()).is_err());
        }

        #[test]
        fn a_standalone_job_is_reaped() {
            let child = Command::new("/bin/true").process_group(0).spawn().unwrap();
            monitor(child, unsafe { libc::getppid() }).unwrap();
        }
    }
}

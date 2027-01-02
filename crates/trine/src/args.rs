//! The commands, their help, and reading what was typed.
use crate::{
    looks::LOOKS,
    tools::{TOOLS, Tool},
};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, sync::LazyLock};

pub struct Command {
    pub name: String,
    /// What follows the name.
    pub usage: String,
    pub about: String,
    /// The rest of its help.
    more: String,
    /// The fewest and most words after the name.
    words: (usize, usize),
    /// Options without a value.
    switches: Vec<String>,
    /// Options with one.
    values: Vec<String>,
    /// What an agent can do too.
    pub tool: Option<&'static Tool>,
    part: Part,
}
#[derive(PartialEq, Clone, Copy)]
enum Part {
    Look,
    Change,
    Connect,
    Here,
}
const PARTS: [(Part, &str); 4] = [
    (Part::Look, "Look"),
    (Part::Change, "Change"),
    (Part::Connect, "Connect an agent"),
    (Part::Here, "The server itself"),
];
static COMMANDS: LazyLock<Vec<Command>> = LazyLock::new(|| {
    let tools = TOOLS.iter().chain(LOOKS.iter());
    tools.map(Command::of).chain(own()).collect()
});

/// Those that aren't something that an agent asks the engine or has it do.
fn own() -> impl Iterator<Item = Command> {
    let command = |part, name: &str, usage: &str, about: &str, more: &str| {
        let options = usage.split(['[', ']']).filter_map(|o| o.strip_prefix("--"));
        let (values, switches): (Vec<_>, _) = options.partition(|o| o.contains(' '));
        let name_of = |o: &str| o.split(' ').next().unwrap_or(o).to_owned();
        let required = usage.split('[').next().unwrap_or_default();
        let required = required.split_whitespace().count();
        Command {
            name: name.into(),
            usage: usage.into(),
            about: about.into(),
            more: more.into(),
            words: (
                required,
                required.max(match name {
                    "observe" => 2,
                    "recover-owner" | "guide" => 1,
                    _ if usage.contains('…') => 4,
                    _ => 0,
                }),
            ),
            switches: switches.into_iter().map(name_of).collect(),
            values: values.into_iter().map(name_of).collect(),
            tool: None,
            part,
        }
    };
    [
        command(
            Part::Look,
            "wait",
            "ID",
            "Follows a change until it is finished.",
            "",
        ),
        command(
            Part::Look,
            "guide",
            "[TOPIC]",
            "How to do a job here, such as installing or repairing an app.",
            "Without a topic it lists them all. Begin with `trine guide overview`.",
        ),
        command(
            Part::Look,
            "check",
            "FILE",
            "Looks for mistakes in an app file, without asking the server.",
            "`-` reads standard input.",
        ),
        command(
            Part::Change,
            "approve",
            "ID [--digest DIGEST] [--words WORDS]",
            "Shows you a waiting change and asks whether to go ahead.",
            "It asks for your Trine password. To turn one down: trine reject ID --owner

With --digest an agent passes on what you answered in its chat, for a change that says so. It gives
the digest of what you saw, and the words you typed if you had to.

To decide from anywhere instead, connect your phone, tablet or computer once:
trine pair NAME --phone --owner",
        ),
        command(
            Part::Connect,
            "connect-agents",
            "[claude|codex|grok|opencode|pi]…",
            "Teaches your agents on this computer to use Trine.",
            "Run it as the user your agents run as, without sudo. It finds Claude Code, Codex, Grok Build,
OpenCode and Pi, and puts what they need to know about Trine where each reads its skills. An older
copy is replaced. Start the agent again afterwards. If none of those is installed, it still lets this
user in, for any other agent with a shell.

On the server, this asks for your Trine password the first time, to let in what runs as this user.
No agent gets a password. Another computer is paired instead: see `trine join --help`.",
        ),
        command(
            Part::Connect,
            "join",
            "CODE [--as NAME]",
            "On another computer: pairs it with your server, and teaches its agents to use Trine.",
            "You get the code on the server with `trine pair NAME --owner`. It works once, for ten minutes. The two computers then find each other from anywhere, by a key that
only this one has: it stays in ~/.config/trine/key. No port is opened, and nobody in between can
read along.

A chat in the Claude, ChatGPT or Grok app runs this too. The message that you copy in the dashboard
under Agents, or get with `trine pair --owner`, has it all. There --as is what the app is called.

This is for a computer whose agents should use Trine. To open Trine yourself on a phone, tablet or
computer, connect it with a picture or a short code instead: trine pair NAME --phone --owner

To undo it: trine shut-out NAME",
        ),
        command(
            Part::Connect,
            "connect",
            "",
            "On a paired computer: opens your server's dashboard and apps in the browser there.",
            "Runs until you stop it, and connects again when the connection drops.

To look around and decide in any browser, without this, connect the phone, tablet or computer it is on:
trine pair NAME --phone --owner",
        ),
        command(Part::Here,"owner","totp setup|disable","Configure private offline owner authentication.","Use a trusted terminal. Save the recovery codes separately."),
        command(Part::Here,"recover-owner","[drill]","Use the emergency recovery key privately on this server.","Run as root. A drill verifies the key without resetting access."),
        command(Part::Connect,"observe","[once|check|test|status|disable|acknowledge ID]","Watch a paired server from this computer.","A private 'trine observe test' arms this paired computer and local receiver. Run independently of the server. Read guide operations first."),
        command(
            Part::Connect,
            "test-wake",
            "",
            "Starts the agent that Trine wakes, once, to see that it works.",
            "Trine wakes your agent when restarting doesn't cure a problem, if the server's config.toml says
who and how:

[wake]
user = \"ana\"      # an ordinary user, signed in to the tool. Never root
run = \"claude\"    # or \"opencode\", \"pi\", or command = [\"program\", \"argument\"]

It asks for your Trine password.",
        ),
        command(
            Part::Here,
            "doctor",
            "",
            "Checks this server, and says what is wrong and how to mend it.",
            "It needs no rights, but sees a little more as root.",
        ),
        command(
            Part::Here,
            "set-up",
            "[--try]",
            "Sets your password, then shows a picture and a code to connect your phone, tablet or computer.",
            "Without root it asks for the code from the installer. Also for a forgotten password.

`--try` is for a test drive where nobody has a terminal, such as in a cloud session. It needs root and a server without
a password. It shows the code for the owner's first device and asks for no password. What runs as root may use Trine as
an agent then. Root can get past every approval, so keep nothing on such a server that matters. Run it again for a new
code. That disconnects the device that used the one before.",
        ),
        command(
            Part::Here,
            "setup-code",
            "",
            "Makes a new code to set your password with in a browser on this server, as root.",
            "",
        ),
        command(
            Part::Here,
            "serve",
            "[--data-dir FOLDER] [--run-dir FOLDER] [--stop] [--apps]",
            "Runs Trine without systemd, in the foreground.",
            "Use this on a box that systemd doesn't run. `--data-dir` is where the database and apps are kept, `/var/lib/trine` unless said. `--stop` ends a daemon that is already running, and leaves its apps running. `--apps` ends those too.",
        ),
    ]
    .into_iter()
}

pub struct Args {
    pub words: Vec<String>,
    options: BTreeMap<String, String>,
}
impl Args {
    pub fn has(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.options.get(name).map(String::as_str)
    }
}
impl Command {
    /// What has to be given is a word, in order. So can the first text be that doesn't: `trine catalog miniflux`.
    /// The rest are options, as nobody would know which of two words was meant.
    fn is_word(tool: &Tool, name: &str) -> bool {
        let must = |name: &String| tool.needs.contains(name);
        let text = |(name, field): &(&String, &Value)| !must(name) && field["type"] == "string";
        name != "why"
            && (tool.needs.iter().any(|need| need == name)
                || tool
                    .takes
                    .iter()
                    .find(text)
                    .is_some_and(|(first, _)| first == name))
    }
    fn of(tool: &'static Tool) -> Self {
        let mut switches: Vec<String> = vec![];
        let mut values = vec![];
        // How each is typed, whether it has to be, and what it is.
        let mut takes = vec![];
        for (name, field) in &tool.takes {
            let must = tool.needs.contains(name);
            let shown = match field["type"].as_str() {
                _ if name == "why" => "--why \"…\"".into(),
                // Leaving it out says nothing, so no has to be said too.
                Some("boolean") if must => "true|false".into(),
                Some("boolean") => format!("--{}", name.replace('_', "-")),
                Some("integer") if !must => {
                    format!("--{} N", name.replace('_', "-"))
                }
                _ if Self::is_word(tool, name) => name.to_uppercase(),
                _ => format!("--{} …", name.replace('_', "-")),
            };
            let list = if field["type"] == "boolean" && !must {
                &mut switches
            } else {
                &mut values
            };
            list.push(name.clone());
            let mut about = String::from(field["description"].as_str().unwrap_or_default());
            if let Some(default) = field["default"].as_u64() {
                about = format!("{about} {default} if not given").trim().into();
            }
            if name == "file" {
                about = "The path of an app.toml, or `-` for standard input. What it leaves out is taken away".into();
            }
            takes.push((shown, must, about));
        }
        // What only makes sense in a shell.
        let mut option = |name: &str, about: &str| {
            switches.push(name.into());
            takes.push((format!("--{name}"), false, about.into()));
        };
        if tool.name == "app" {
            option("file", "Only its app.toml, to edit and apply again");
        }
        if tool.is_action {
            switches.extend(["preview".into(), "no-wait".into()]);
            values.extend(["request-id".into(), "expected-revision".into()]);
        }
        takes.sort_by_key(|(shown, must, _)| (shown.starts_with("--why"), !must));
        let mut usage = String::new();
        let mut more = String::new();
        for (shown, must, about) in takes {
            usage.push_str(&if must {
                format!(" {shown}")
            } else {
                format!(" [{shown}]")
            });
            if !about.is_empty() {
                more.push_str(&format!("{shown:11}  {about}\n"));
            }
        }
        Self {
            name: tool.name.replace('_', "-"),
            usage: usage.trim().into(),
            about: tool.about.clone(),
            more,
            words: (0, 0),
            switches,
            values,
            tool: Some(tool),
            part: if tool.destructive.is_some() {
                Part::Change
            } else {
                Part::Look
            },
        }
    }
    pub fn find(name: &str) -> Option<&'static Self> {
        COMMANDS.iter().find(|c| c.name == name)
    }
    pub fn line(&self) -> String {
        format!("trine {} {}", self.name, self.usage)
            .trim_end()
            .into()
    }
    pub fn help(&self) -> String {
        let help = format!("{}\n\n{}\n\n{}", self.line(), self.about, self.more);
        help.trim_end().into()
    }
    /// What was typed, by the names that the tool has for it.
    pub fn given(&self, tool: &Tool, args: &Args) -> Result<Map<String, Value>, String> {
        let mut words = args.words.iter();
        let mut given = Map::new();
        for (name, field) in &tool.takes {
            let must = tool.needs.contains(name);
            let value = match args.get(name) {
                Some(_) if field["type"] == "boolean" && !must => Some("true"),
                None if Self::is_word(tool, name) => words.next().map(String::as_str),
                value => value,
            };
            if let Some(value) = value {
                given.insert(name.clone(), value.into());
            }
        }
        match words.next() {
            Some(word) => Err(format!("\"{word}\" is one word too many.")),
            None => Ok(given),
        }
    }
    /// `--json` and `--owner` work everywhere. `--help` is dealt with before this.
    pub fn parse(&self, args: &[String]) -> Result<Args, String> {
        let mut words = vec![];
        let mut options = BTreeMap::new();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let Some(option) = arg.strip_prefix("--") else {
                if arg.starts_with('-') && arg != "-" {
                    return Err(format!("There is no option {arg}."));
                }
                words.push(arg.clone());
                continue;
            };
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (option, None),
            };
            // Typed with either, since the API has `_` and shells mostly `-`.
            let typed = name.replace('_', "-");
            let known = |names: &[String]| {
                let mut names = names.iter();
                names.find(|n| n.replace('_', "-") == typed).cloned()
            };
            let (name, value) = if let Some(known) = known(&self.values) {
                let value = value.or_else(|| args.next().cloned());
                (known, value.ok_or(format!("--{name} needs a value."))?)
            } else if let Some(known) = known(&self.switches)
                .or_else(|| matches!(name, "json" | "owner").then(|| name.to_owned()))
            {
                if value.is_some() {
                    return Err(format!("--{name} takes no value."));
                }
                (known, String::new())
            } else {
                return Err(format!("`trine {}` has no option --{name}.", self.name));
            };
            options.insert(name, value);
        }
        if self.tool.is_none() && !(self.words.0..=self.words.1).contains(&words.len()) {
            return Err(if words.len() < self.words.0 {
                "Something is missing.".into()
            } else {
                format!("\"{}\" is one word too many.", words[self.words.1])
            });
        }
        Ok(Args { words, options })
    }
}

/// `trine --help`.
pub fn front_page() -> String {
    let mut page = String::from(
        "Trine runs apps on this home server and lets an agent look after them.

Before a change the app is copied. After it, the app is checked, and put back when it's unwell.
What can't be undone, or reaches further than before, waits for the owner.
",
    );
    for (part, title) in PARTS {
        page.push_str(&format!("\n{title}\n"));
        for c in COMMANDS.iter().filter(|c| c.part == part) {
            let usage = c
                .usage
                .replace("[--why \"…\"]", "")
                .replace("--why \"…\"", "");
            let line = format!("{} {usage}", c.name);
            let line = line.trim_end();
            let about = c.about.split(". ").next().unwrap_or_default();
            let about = about.trim_end_matches('.');
            if line.len() > 31 {
                page.push_str(&format!("  {line}\n  {:31} {about}\n", ""));
            } else {
                page.push_str(&format!("  {line:31} {about}\n"));
            }
        }
    }
    page.push_str(
        "
Backup destination
  backup-vault --help              host a quota-limited restic repository

Everywhere
  --help    more about a command
  --json    the answer as one JSON object
  --owner   for you, not for an agent: asks for your Trine password, and goes ahead

On a change
  --why \"…\" why, in one sentence. The owner reads it
  --preview tell what it would do, and do nothing
  --no-wait don't follow it. Otherwise it is followed for up to 100 seconds
  --request-id KEY         the same key again after a lost answer changes nothing twice
  --expected-revision N    only if the app is still at that revision. 0 for a new one

Exit codes: 0 good, 1 error, 2 typed wrong, 3 waits for the owner,
            4 it didn't work or was turned down, 5 still going

TRINE_KEY    in a cloud session: the key to your server
TRINE_SOCKET the engine's socket, if it isn't the usual one
TRINE_TOKEN  who you are there, instead of the user that this runs as",
    );
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use trine_core::api::{Action, Request};

    fn parse(line: &[&str]) -> Result<Request, String> {
        let args: Vec<String> = line[1..].iter().map(|s| s.to_string()).collect();
        let command = Command::find(line[0]).unwrap();
        let (tool, args) = (command.tool.unwrap(), command.parse(&args)?);
        let given = command.given(tool, &args)?;
        tool.request(given).map_err(|e| e.message)
    }
    #[test]
    fn what_is_typed_becomes_a_request() {
        for line in [
            &["restore", "a", "b", "--why", "c d"][..],
            &["restore", "--why=c d", "a", "b"],
            &["restore", "--copy", "b", "a", "--why", "c d"],
        ] {
            let Request::Propose { action, reason, .. } = parse(line).unwrap() else {
                panic!("{line:?}");
            };
            let (app, copy) = ("a".into(), "b".into());
            assert_eq!(action, Action::Restore { app, copy });
            assert_eq!(reason, "c d");
        }
        let logs = json!({"op": "logs", "app": "a", "service": "db", "lines": 5});
        for line in [
            &["logs", "a", "db", "--lines", "5"][..],
            &["logs", "a", "--lines=5", "--service", "db"],
        ] {
            assert_eq!(json!(parse(line).unwrap()), logs);
        }
        let erase = parse(&["erase", "a", "--backup", "--why", "x"]).unwrap();
        assert_eq!(json!(erase)["action"]["backup"], true);
        for (line, on) in [
            (&["traffic-watch", "notes", "true", "--why", "x"][..], true),
            (
                &["traffic-watch", "notes", "--enabled=false", "--why", "x"],
                false,
            ),
        ] {
            assert_eq!(json!(parse(line).unwrap())["action"]["enabled"], on);
        }
    }
    #[test]
    fn typing_mistakes_are_explained() {
        for (line, says) in [
            (&["app"][..], "`app` is missing"),
            (&["app", "a", "b"], "\"b\" is one word too many"),
            (&["app", "a", "--why", "x"], "no option --why"),
            (&["start", "a"], "`why` is missing"),
            (&["start", "a", "--why"], "needs a value"),
            (&["start", "a", "--preview=yes"], "takes no value"),
            (&["start", "a", "-w"], "no option -w"),
            (&["logs", "a", "--lines", "many"], "a whole number"),
            (&["change", "last"], "`id` must be a whole number"),
            (
                &["traffic-watch", "notes", "--why", "x"],
                "`enabled` is missing",
            ),
        ] {
            let error = parse(line).err().unwrap();
            assert!(error.contains(says), "{line:?}: {error}");
        }
    }
}

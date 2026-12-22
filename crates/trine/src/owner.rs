//! What only the owner does. Each command asks for the password on the terminal, so an agent that
//! runs `trine` can't do it for them.
use crate::{
    args::{Args, Command},
    client::{Client, dashboard, internal, token_file, unexpected},
    commands::{Problem, Result, follow, follow_for, print, print_json},
    show,
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, IsTerminal, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    process::ExitCode,
    time::Duration,
};
use trine_core::{
    api::{Reply, Request, SendTo, State},
    paths::Paths,
};

pub fn run(command: &Command, args: &Args) -> Result {
    let json = args.has("json");
    if command.name == "setup-code" {
        // Reading the engine's own database takes root, which is what makes this the owner's.
        let code = trine_engine::setup_code(&Paths::default())
            .map_err(|e| internal(format!("{e} Run this as root: sudo trine setup-code")))?;
        print(&format!(
            "{code}\n\nOpen {}/set-up#{code} and choose your password.\nOr run `trine set-up` and type the code. It works once.",
            dashboard()
        ));
        return Ok(ExitCode::SUCCESS);
    }
    let mut terminal = Terminal::open()?;
    if command.name == "set-up" {
        return set_up(&mut terminal, json);
    }
    if command.name == "restore-box" {
        return restore_box(&mut terminal, json);
    }
    // Find mistakes before asking for the password.
    let request = match command.name {
        "agent" => Some(agent(args)?),
        "messages" => Some(messages(args)?),
        "wake" if args.has("test") => Some(Request::WakeTest),
        "wake" => return Err(Problem::Usage("Add --test.".into())),
        "reject" => Some(Request::Reject {
            id: id(args)?,
            reason: args.get("why").unwrap_or_default().into(),
        }),
        _ => None,
    };
    let save = match (&request, args.has("save")) {
        (Some(Request::AddAgent { .. }), true) => Some(new_token_file()?),
        (_, true) => return Err(Problem::Usage("--save goes with `agent add`.".into())),
        _ => None,
    };
    let client = sign_in(&mut terminal)?;
    let result = match request {
        Some(Request::WakeTest) => test(&client, json),
        Some(request) => send(&client, request, save, json),
        None => approve(&mut terminal, &client, id(args)?, json),
    };
    let _ = client.send(Request::SignOut);
    result
}
fn id(args: &Args) -> Result<u64> {
    args.words[0].parse().map_err(|_| {
        Problem::Usage(format!(
            "\"{}\" is not the number of a change.",
            args.words[0]
        ))
    })
}
fn agent(args: &Args) -> Result<Request> {
    let name = args.words.get(1).cloned();
    match (args.words[0].as_str(), name) {
        ("add", Some(name)) => Ok(Request::AddAgent { name }),
        ("remove", Some(name)) => Ok(match name.strip_prefix('@') {
            Some(user) => Request::RemoveAccount { user: user.into() },
            None => Request::RemoveAgent { name },
        }),
        ("list", None) => Ok(Request::Agents),
        _ => Err(Problem::Usage(
            "Say `add NAME`, `list` or `remove NAME`.".into(),
        )),
    }
}
fn messages(args: &Args) -> Result<Request> {
    let words: Vec<_> = args.words.iter().map(String::as_str).collect();
    let to = match words[..] {
        [] => return Ok(Request::Messages),
        ["new"] => SendTo::New,
        ["to", url] => SendTo::Url(url.into()),
        ["off"] => SendTo::Nowhere,
        _ => return Err(Problem::Usage("Say `new`, `to URL` or `off`.".into())),
    };
    Ok(Request::SendMessages { to })
}
fn test(client: &Client, json: bool) -> Result {
    client.send(Request::WakeTest)?;
    if json {
        print_json(&Reply::Done);
    } else {
        print(
            "Started. `trine status` shows what the agent says, and why a message didn't go out.\nIts whole output: journalctl -u trine-wake",
        );
    }
    Ok(ExitCode::SUCCESS)
}
fn send(client: &Client, request: Request, save: Option<File>, json: bool) -> Result {
    let reply = client.send(request)?;
    if let (Reply::Token { token }, Some(mut file)) = (&reply, save) {
        writeln!(file, "{token}").map_err(|e| internal(format!("Couldn't save the token: {e}")))?;
        print("Saved. An agent that runs as you can use `trine` now, with TRINE_URL set.");
    } else if json {
        print_json(&reply);
    } else {
        print(&match &reply {
            Reply::Token { token } => format!(
                "{token}\n\nThis is the only time it is shown. Put it in ~/.config/trine/token on the computer the agent runs on, readable only by that user."
            ),
            Reply::Agents { agents, accounts } => show::agents(agents, accounts),
            Reply::Messages { url: None } => {
                "No messages are sent. To start: trine messages new".into()
            }
            Reply::Messages { url: Some(url) } => format!(
                "{}\n\nMessages go here. In the ntfy app on your phone, subscribe to this topic and server.\nKeep it to yourself: whoever knows it can read the codes that approve changes.",
                show::clean(url)
            ),
            Reply::Change(change) => show::change(change),
            Reply::Done => "Done.".into(),
            _ => return Err(unexpected().into()),
        });
    }
    Ok(ExitCode::SUCCESS)
}
/// Made before the password is asked, so that a token is never made without a place for it.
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
fn approve(terminal: &mut Terminal, client: &Client, id: u64, json: bool) -> Result {
    let change = client.change(id)?;
    terminal.say(&show::change(&change));
    if change.state != State::Waiting {
        return Err(internal(format!(
            "Change {id} doesn't wait for you: it is {}.",
            show::state(change.state)
        ))
        .into());
    }
    if !matches!(
        terminal.ask("\nGo ahead? [y/N] ")?.as_str(),
        "y" | "Y" | "yes"
    ) {
        return Err(internal(format!(
            "Not approved. It still waits. To turn it down: trine reject {id}"
        ))
        .into());
    }
    let mut secrets = BTreeMap::new();
    for (name, about) in &change.preview.asks {
        let value =
            terminal.ask_hidden(&format!("{}: ", show::clean(about).trim_end_matches('.')))?;
        secrets.insert(name.clone(), value);
    }
    let change = client.expect_change(Request::Approve { id, secrets })?;
    if change.state == State::Waiting {
        terminal.say(&show::change(&change));
        return Err(internal(format!(
            "The app changed meanwhile, so this would now do something else. Look at it again, then: trine approve {id}"
        ))
        .into());
    }
    follow(json, client, change)
}
fn set_up(terminal: &mut Terminal, json: bool) -> Result {
    let code = terminal.ask("Code from the installer: ")?;
    let password = terminal.ask_hidden("New password for the dashboard: ")?;
    if terminal.ask_hidden("The same again: ")? != password {
        return Err(internal("Those two were different. Nothing was set.".into()).into());
    }
    let reply = Client::nobody().send(Request::SetUp { code, password })?;
    if let Reply::Token { token } = &reply {
        // It signs in too, which isn't needed here.
        let _ = Client::nobody().with(token.clone()).send(Request::SignOut);
    }
    if json {
        print_json(&Reply::Done);
    } else {
        print(
            "The password is set. To connect your agents, as the user they run as: trine connect-agents",
        );
    }
    Ok(ExitCode::SUCCESS)
}
fn restore_box(terminal: &mut Terminal, json: bool) -> Result {
    // A socket of one's own is `trine dev` or a test.
    // SAFETY: a plain call.
    if std::env::var_os("TRINE_SOCKET").is_none() && unsafe { libc::geteuid() } != 0 {
        return Err(internal("Run this as root: sudo trine restore-box".into()).into());
    }
    let client = sign_in(terminal)?;
    let to = terminal.ask("Where the backup is, such as /mnt/usb/trine: ")?;
    let password = terminal.ask_hidden("The backup password: ")?;
    let change = client.expect_change(Request::RestoreBox {
        to: to.clone(),
        password,
    });
    // It takes as long as the data takes to come.
    let result = change
        .map_err(Problem::from)
        .and_then(|change| follow_for(json, &client, change, Duration::from_secs(86400)));
    let _ = client.send(Request::SignOut);
    if result.is_ok() && !json {
        print(&format!(
            "To keep backing up there, put this in /etc/trine/config.toml and restart trine:\n\n[backup]\nto = \"{}\"",
            show::clean(&to)
        ));
    }
    result
}
pub fn sign_in(terminal: &mut Terminal) -> Result<Client> {
    let password = terminal.ask_hidden("Your Trine password: ")?;
    match Client::nobody().send(Request::SignIn { password })? {
        Reply::Token { token } => Ok(Client::nobody().with(token)),
        _ => Err(unexpected().into()),
    }
}

pub struct Terminal {
    read: BufReader<File>,
    write: File,
}
impl Terminal {
    pub fn open() -> Result<Self> {
        let no = || {
            Problem::Failed(internal(
                "Only the owner can do this, by hand, in a terminal or in the dashboard. An agent can't: ask the owner.".into(),
            ))
        };
        if !std::io::stdin().is_terminal() {
            return Err(no());
        }
        let write = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|_| no())?;
        let read = BufReader::new(write.try_clone().map_err(|_| no())?);
        Ok(Self { read, write })
    }
    pub fn say(&mut self, text: &str) {
        let _ = self.write.write_all(text.as_bytes());
    }
    pub fn ask(&mut self, question: &str) -> Result<String> {
        self.say(question);
        let mut line = String::new();
        let read = self.read.read_line(&mut line);
        if !matches!(read, Ok(n) if n > 0) || line.contains('\x03') {
            return Err(internal("Stopped.".into()).into());
        }
        Ok(line.trim_end_matches(['\n', '\r']).into())
    }
    fn ask_hidden(&mut self, question: &str) -> Result<String> {
        let fd = self.write.as_raw_fd();
        // SAFETY: `termios` is plain numbers, and `fd` is open for as long as `self`.
        let before = unsafe {
            let mut settings = std::mem::zeroed::<libc::termios>();
            if libc::tcgetattr(fd, &mut settings) != 0 {
                return Err(internal("This terminal can't hide what you type.".into()).into());
            }
            settings
        };
        let mut hidden = before;
        // Without signals, Ctrl-C can't end the program with the echo still off.
        hidden.c_lflag &= !(libc::ECHO | libc::ISIG);
        // SAFETY: as above.
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &hidden) } != 0 {
            return Err(internal("This terminal can't hide what you type.".into()).into());
        }
        let answer = self.ask(question);
        // SAFETY: as above.
        unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &before) };
        self.say("\n");
        answer
    }
}

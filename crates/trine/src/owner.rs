//! The owner at the keyboard. They type their password on the terminal, so an agent that runs
//! `trine` can't be them.
use crate::{
    client::{Client, internal, unexpected},
    commands::{Problem, Result, print, print_json},
    show,
};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, IsTerminal, Write},
    os::fd::AsRawFd,
    process::ExitCode,
};
use trine_core::{
    api::{Action, Change, Code, Reply, Request, State},
    config::Config,
    paths::{Paths, log_of},
};

/// Signed in until this is dropped.
pub struct Owner {
    pub client: Client,
    terminal: Terminal,
}
impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.client.send(Request::SignOut);
    }
}
impl Owner {
    pub fn sign_in() -> Result<Self> {
        Self::with(Terminal::open()?)
    }
    pub fn with(mut terminal: Terminal) -> Result<Self> {
        let nobody = Client::here()?;
        let password = terminal.ask_hidden("Your Trine password: ")?;
        let Reply::Token { token } = nobody.send(Request::SignIn { password })? else {
            return Err(unexpected().into());
        };
        let client = nobody.with(token);
        Ok(Self { client, terminal })
    }
    pub fn let_in(&mut self) -> Result<()> {
        let status = Request::OwnerFactor {
            mode: "status".into(),
            password: String::new(),
            code: String::new(),
        };
        let Reply::Report { data } = self.client.send(status)? else {
            return Err(unexpected().into());
        };
        let owner_code = (data["enabled"] == true)
            .then(|| self.terminal.ask_hidden("Authenticator or recovery code: "))
            .transpose()?;
        self.client.send(Request::LetIn { owner_code })?;
        Ok(())
    }
    /// Shows a waiting change and asks whether to go ahead.
    pub fn look_at(&mut self, change: &Change) -> Result<()> {
        let id = change.id;
        self.terminal.say(&show::change(change));
        if change.state != State::Waiting {
            return Err(internal(format!(
                "Change {id} doesn't wait for you: it is {}.",
                show::state(change.state)
            ))
            .into());
        }
        match self.terminal.ask("\nGo ahead? [y/N] ")?.as_str() {
            "y" | "Y" | "yes" => Ok(()),
            _ => Err(internal(format!(
                "Not approved. It still waits. To turn it down: trine reject {id}"
            ))
            .into()),
        }
    }
    /// Has them type the secrets that the change asks for, and begins it.
    pub fn approve(&mut self, change: Change) -> Result<Change> {
        let id = change.id;
        let mut secrets = BTreeMap::new();
        for (name, about) in &change.preview.asks {
            let question = format!("{}: ", show::clean(about).trim_end_matches('.'));
            secrets.insert(name.clone(), self.terminal.ask_hidden(&question)?);
        }
        let allows = None;
        let review = change.preview.review.as_ref();
        let confirm_text = review
            .and_then(|r| r.confirm_text.as_ref())
            .map(|phrase| {
                self.terminal
                    .ask(&format!("Type \"{phrase}\" to confirm: "))
            })
            .transpose()?;
        let owner_code = review
            .is_some_and(|r| r.requires_totp)
            .then(|| self.terminal.ask_hidden("Authenticator or recovery code: "))
            .transpose()?;
        let approve = Request::Approve {
            signed: None,
            digest: review.map(|r| r.digest.clone()),
            confirm_text,
            owner_code,
            id,
            allows,
            secrets,
        };
        let change = self.client.expect_change(approve)?;
        if change.state == State::Waiting {
            self.terminal.say(&show::change(&change));
            return Err(internal(format!(
                "The app changed meanwhile, so this would now do something else. Look at it again, then: trine approve {id}"
            ))
            .into());
        }
        Ok(change)
    }
}

pub fn factor(words: &[String]) -> Result {
    let [kind, mode] = words else {
        return Err(Problem::Usage(
            "Use trine owner totp setup or disable.".into(),
        ));
    };
    if kind != "totp" || !matches!(mode.as_str(), "setup" | "disable") {
        return Err(Problem::Usage(
            "Use trine owner totp setup or disable.".into(),
        ));
    }
    let mut terminal = Terminal::open()?;
    let client = Client::here()?;
    let password = terminal.ask_hidden("Your Trine password: ")?;
    let Reply::Token { token } = client.send(Request::SignIn {
        password: password.clone(),
    })?
    else {
        return Err(unexpected().into());
    };
    let mut owner = Owner {
        client: client.with(token),
        terminal,
    };
    let request = |mode: &str, code: String| Request::OwnerFactor {
        mode: mode.into(),
        password: password.clone(),
        code,
    };
    if mode == "setup" {
        let Reply::Report { data } = owner.client.send(request("setup", String::new()))? else {
            return Err(unexpected().into());
        };
        owner.terminal.say(
            "Keep the next key private. Scan or use manual entry (SHA1, 6 digits, 30 seconds).\n",
        );
        let qr = serde_json::from_value::<Vec<String>>(data["qr"].clone());
        let qr = show::picture(&qr.map_err(|_| unexpected())?, true);
        let key = data["key"].as_str().ok_or_else(unexpected)?;
        owner.terminal.say(&format!("{qr}\n{key}\n"));
    }
    let code = owner
        .terminal
        .ask_hidden("Authenticator code (or recovery code to disable): ")?;
    if mode == "disable" {
        owner.client.send(request("disable", code))?;
        owner.terminal.say("Authenticator disabled.\n");
    } else {
        let Reply::Report { data } = owner.client.send(request("enable", code))? else {
            return Err(unexpected().into());
        };
        owner
            .terminal
            .say("Enabled. Save these single-use codes privately.\n");
        for value in data["recovery"].as_array().ok_or_else(unexpected)? {
            owner
                .terminal
                .say(&format!("{}\n", value.as_str().ok_or_else(unexpected)?));
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn setup_code() -> Result {
    // Reading the engine's own database takes root, which is what makes this the owner's.
    let paths = Paths::default();
    let code = trine_engine::setup_code(&paths)
        .map_err(|e| internal(format!("{e} Run this as root: sudo trine setup-code")))?;
    let url = Config::load(&paths.config).unwrap_or_default().url();
    print(&format!(
        "{code}\n\nOpen {url}/set-up#{code} on this server and choose your password.\nWithout a screen here, run `sudo trine set-up` instead. The code works once."
    ));
    Ok(ExitCode::SUCCESS)
}
pub fn test_wake(json: bool) -> Result {
    Owner::sign_in()?.client.send(Request::WakeTest)?;
    if json {
        print_json(&Reply::Done);
    } else {
        print(&format!(
            "Started. `trine status` shows what the agent says.\nIts whole output: {}",
            log_of("wake")
        ));
    }
    Ok(ExitCode::SUCCESS)
}
/// For who has no terminal. So nobody types a password here: the owner's first device needs only the code.
pub fn try_out(json: bool) -> Result {
    let reply = Client::here()?.send(Request::TryOut)?;
    let Reply::Told(told) = &reply else {
        return Err(unexpected().into());
    };
    if json {
        print_json(&reply);
        return Ok(ExitCode::SUCCESS);
    }
    print(&format!(
        "{}\nFor a new code: trine set-up --try\nIt takes the place of this one, and of the device that connected with it.\n\nWhat runs as root here may use Trine as an agent now. Root can get past every approval, so this is for a test drive: keep nothing here that matters.",
        show::told(told, std::io::stdout().is_terminal())
    ));
    Ok(ExitCode::SUCCESS)
}
pub fn set_up(json: bool) -> Result {
    let nobody = Client::here()?;
    let mut terminal = Terminal::open()?;
    // SAFETY: it can't fail.
    let root = unsafe { libc::geteuid() } == 0 && std::env::var_os("TRINE_SOCKET").is_none();
    // Root could make itself a code, as with `trine setup-code`, so there is nothing to ask.
    let code = match root.then(|| trine_engine::setup_code(&Paths::default())) {
        Some(Ok(code)) => code,
        _ => terminal.ask("Code from the installer: ")?,
    };
    // The installer ends here, so a slip doesn't.
    let token = loop {
        let password = terminal.ask_hidden("New password for the dashboard: ")?;
        if terminal.ask_hidden("The same again: ")?.trim() != password.trim() {
            terminal.say("Those two were different. Try again.\n");
            continue;
        }
        let code = code.clone();
        match nobody.send(Request::SetUp { code, password }) {
            Ok(Reply::Token { token }) => break token,
            Ok(_) => return Err(unexpected().into()),
            Err(e) if e.code == Code::Invalid => terminal.say(&format!("{}\n", e.message)),
            Err(e) => return Err(e.into()),
        }
    };
    let owner = Owner {
        client: nobody.with(token),
        terminal,
    };
    if json {
        print_json(&Reply::Done);
        return Ok(ExitCode::SUCCESS);
    }
    // A server often has no screen of its own, so this is where the owner's first device gets in.
    let pair = Request::Propose {
        action: Action::Pair {
            name: Some("device".into()),
            cloud: false,
            phone: true,
            person: None,
        },
        reason: "The owner sets this server up.".into(),
        secrets: BTreeMap::new(),
    };
    let next = match owner.client.expect_change(pair) {
        Ok(Change {
            told: Some(told), ..
        }) => format!(
            "Now connect your phone, tablet or computer to it.\n{}\nFor another one, or later:",
            show::told(&told, std::io::stdout().is_terminal())
        ),
        Ok(_) => "To connect your phone, tablet or computer:".into(),
        Err(e) => format!("{}\nTo connect your phone, tablet or computer:", e.message),
    };
    print(&format!(
        "\nThe password is set. {next} trine pair NAME --phone --owner\nFor the agents on this server, as the user they run as: trine connect-agents"
    ));
    Ok(ExitCode::SUCCESS)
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
    pub(crate) fn ask_hidden(&mut self, question: &str) -> Result<String> {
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

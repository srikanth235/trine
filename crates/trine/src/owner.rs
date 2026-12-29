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
    api::{Change, Reply, Request, State},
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
        for row in data["qr"].as_array().ok_or_else(unexpected)? {
            owner.terminal.say(&format!(
                "{}\n",
                row.as_str()
                    .ok_or_else(unexpected)?
                    .replace('0', "██")
                    .replace('1', "  ")
            ));
        }
        owner.terminal.say(&format!(
            "{}\n",
            data["key"].as_str().ok_or_else(unexpected)?
        ));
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
    let url = Config::load(&paths.config).unwrap_or_default().url;
    print(&format!(
        "{code}\n\nOpen {url}/set-up#{code} and choose your password.\nOr run `trine set-up` and type the code. It works once."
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
pub fn set_up(json: bool) -> Result {
    let nobody = Client::here()?;
    let mut terminal = Terminal::open()?;
    let code = terminal.ask("Code from the installer: ")?;
    let password = terminal.ask_hidden("New password for the dashboard: ")?;
    if terminal.ask_hidden("The same again: ")? != password {
        return Err(internal("Those two were different. Nothing was set.".into()).into());
    }
    let reply = nobody.send(Request::SetUp { code, password })?;
    if let Reply::Token { token } = &reply {
        // It signs in too, which isn't needed here.
        let _ = nobody.with(token.clone()).send(Request::SignOut);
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

pub fn identity(words: &[String], enroll: bool) -> Result<ExitCode> {
    let [name] = words else {
        return Err(Problem::Usage("Give one gateway user name.".into()));
    };
    if !trine_core::manifest::is_name(name) {
        return Err(Problem::Usage(
            "Use a lowercase user name like alex.".into(),
        ));
    }
    let mut terminal = Terminal::open()?;
    let paths = Paths::default();
    if enroll {
        let password = terminal.ask_hidden("New gateway password (at least 12 characters): ")?;
        if password != terminal.ask_hidden("The same again: ")? {
            return Err(internal("The passwords differ. Nothing was changed.".into()).into());
        }
        let secret = trine_web::identity::enroll(&paths, name, &password).map_err(internal)?;
        terminal.say(&format!("Add {name} to your authenticator with this private TOTP seed. Keep it out of chat and logs.\n{secret}\n"));
    } else {
        if terminal.ask(&format!(
            "Type {name} to remove their gateway credentials from every app: "
        ))? != *name
        {
            return Err(internal("No credentials were removed.".into()).into());
        }
        trine_web::identity::remove(&paths, name).map_err(internal)?;
        terminal.say("Gateway credentials removed.\n");
    }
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

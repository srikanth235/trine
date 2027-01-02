//! Only a private terminal on the server receives recovery credentials.
use crate::{
    client::{Client, internal, unexpected},
    commands::Result,
    owner::Terminal,
};
use std::process::ExitCode;
use trine_core::{
    api::{Reply, Request},
    paths::Paths,
};

pub fn recover(drill: bool) -> Result {
    let mut terminal = Terminal::open()?;
    // SAFETY: geteuid takes no arguments and cannot fail. Under sudo, never
    // send a recovery key to a socket chosen through an environment variable.
    let client = if unsafe { libc::geteuid() } == 0 {
        Client::at(Paths::default().engine())
    } else {
        Client::here()?
    };
    if drill {
        terminal.say("This checks the offline key and records the time. It keeps your access and key unchanged.\n");
    } else {
        terminal.say("Recovery replaces your dashboard password and signs out all sessions. It disconnects every connected device, paired computer and agent, freezes agent writes and cancels pending requests and maintenance. Running work may finish. Apps stay online. The key can be used once.\n");
        if terminal.ask("Type recover to continue: ")? != "recover" {
            return Err(internal("Stopped before recovery.".into()).into());
        }
    }
    let code = terminal.ask_hidden("Offline recovery key: ")?;
    let password = if drill {
        String::new()
    } else {
        let password = terminal.ask_hidden("New dashboard password (at least 10 characters): ")?;
        if password.trim() != terminal.ask_hidden("The same again: ")?.trim() {
            return Err(internal("Passwords differ. No recovery was attempted.".into()).into());
        }
        password
    };
    if client.send(Request::RecoverOwner {
        code,
        password,
        drill,
    })? != Reply::Done
    {
        return Err(unexpected().into());
    }
    terminal.say(if drill {
        "The key is valid. Put it back in private storage.\n"
    } else {
        "Recovery complete. Sign in to the dashboard with the new password. Prepare a new offline key, review changes and reconnect trusted devices. Keep agent writes frozen until you are ready.\n"
    });
    Ok(ExitCode::SUCCESS)
}

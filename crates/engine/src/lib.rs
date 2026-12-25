//! The only part of Trine that decides anything.
//!
//! - `policy`: what a change would do, and whether the owner has to approve it. Pure.
//! - `engine`: answers requests.
//! - `at_once`: what touches no app, such as showing the owner a secret.
//! - `auth`: who is asking.
//! - `places`: from where agents are let in: this server's users, and paired devices.
//! - `work`: carries a change out, and puts things back when it doesn't work.
//! - `watch`: keeps apps running without an AI.
//! - `backup`: the nightly backup, and bringing a box back from it.
//! - `wake`: hands what restarting can't cure to the owner's agent.
//! - `outside`: starts that agent.
//! - `chat`: approving a change in the app that the owner chats with their agent in.
//! - `news`: tells whoever asks as soon as something is different.
//! - `store`: the database. It always describes the last state that worked.
use engine::{Engine, Timing};
use std::{
    fs::{self, File},
    os::fd::AsRawFd,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use trine_core::{config::Config, host::Host, paths::Paths};

pub mod alerts;
mod at_once;
mod auth;
mod backup;
mod catalog;
mod chat;
mod emergency;
mod engine;
mod gateway;
mod news;
mod objectives;
mod ops;
mod outside;
mod places;
mod policy;
mod protection;
mod record;
mod recovery_kit;
mod recurring;
mod reports;
mod server;
pub mod simulated;
mod store;
#[cfg(test)]
mod tests;
mod text;
mod traffic;
mod wake;
mod watch;
mod work;

/// Serves the engine's socket until the process is told to stop.
pub fn run(
    paths: &Paths,
    config: &Config,
    host: Box<dyn Host>,
    simulated: bool,
) -> Result<(), String> {
    let store = store::Store::open(paths)?;
    let lock = File::create(paths.state.join("lock")).map_err(|e| format!("Lock file: {e}"))?;
    // SAFETY: plain call on a descriptor that is open.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("Trine's engine already runs with this folder.".into());
    }
    let timing = if simulated {
        Timing::dev()
    } else {
        Timing::default()
    };
    let outside: Arc<dyn outside::Outside> = if simulated {
        Arc::new(outside::Process::new(paths))
    } else {
        Arc::new(outside::System)
    };
    let engine = Engine::new(
        store,
        paths,
        config,
        Arc::from(host),
        outside,
        simulated,
        timing,
    );
    let listener = server::listen(paths)?;
    engine.wake()?;
    server::serve(&engine, &listener);
    Ok(())
}

/// A code that sets the owner's password once. Each call makes a new one and ends the previous.
/// Whoever can run this is root, so it also helps an owner who forgot the password.
pub fn setup_code(paths: &Paths) -> Result<String, String> {
    auth::new_setup_code(&store::Store::open(paths)?)
}

/// How to get into `trine dev`.
pub struct DevAccess {
    pub password: String,
    pub agent_token: String,
}
/// Sets the password `trine`, and an agent whose token stays the same in this folder.
pub fn prepare_dev(paths: &Paths) -> Result<DevAccess, String> {
    let store = store::Store::open(paths)?;
    let password = "trine".to_owned();
    if !auth::is_password(&store, &password)? {
        auth::set_password(&store, &password)?;
    }
    let file = paths.state.join("dev-agent-token");
    let agent_token = match fs::read_to_string(&file) {
        Ok(token) => token,
        Err(_) => {
            let token = auth::new_token()?;
            fs::write(&file, &token).map_err(|e| format!("{}: {e}", file.display()))?;
            token
        }
    };
    store.put_agent("dev", &auth::hash(&agent_token))?;
    Ok(DevAccess {
        password,
        agent_token,
    })
}

/// Unix seconds.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

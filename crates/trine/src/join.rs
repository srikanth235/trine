//! `trine join CODE`, and the tool `join`: makes this computer one of the owner's devices, or lets in
//! the chat that this runs in.
use crate::client::{Home, Result, internal, key_file, link};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
use trine_core::api::{Code, Failure};
use trine_door::{Key, Link, Welcome};

/// Gives what the server says of this computer. Takes a lasting key too, for where TRINE_KEY doesn't
/// reach the agent. For a chat, `app` is what its app calls itself.
pub fn join(text: &str, app: Option<&str>) -> Result<Welcome> {
    let key: Key = text.parse().map_err(|()| Failure {
        code: Code::Invalid,
        message: "That isn't a whole code. Copy it again.".into(),
    })?;
    let known = match Home::find()? {
        Home::Here(_) => {
            return Err(internal(
                "This is the server itself, so its agents need no code. The owner lets them in with: trine connect-agents".into(),
            ));
        }
        Home::Paired(known) => Some(known),
        Home::Nowhere => None,
    };
    let file = key_file().ok_or_else(|| internal("HOME isn't set.".into()))?;
    if let Some(known) = known
        && known.to_string() != key.to_string()
    {
        // Its app may have kept the computer of an earlier chat.
        if app.is_some()
            && known.leads_where(&key)
            && let Ok(welcome) = link(known.clone())?.welcome()
            && welcome.chat
        {
            return Ok(welcome);
        }
        may_be_replaced(known, &file)?;
    }
    let new = file.with_extension("new");
    let failed = |e| internal(format!("Can't write {}: {e}.", new.display()));
    // A code works once, so first comes what can go wrong here.
    let write = private(&new).map_err(failed)?;
    let joined = if key.is_code() {
        Link::join(&key, app)
    } else {
        let welcome = link(key.clone()).and_then(|link| link.welcome());
        welcome.map(|welcome| (key, welcome))
    };
    let saved = joined.and_then(|(key, welcome)| {
        save(write, &key)
            .and_then(|()| fs::rename(&new, &file))
            .map_err(failed)?;
        Ok(welcome)
    });
    if saved.is_err() {
        let _ = fs::remove_file(&new);
    }
    saved
}
/// Not one that still works, or may work again.
fn may_be_replaced(known: Key, file: &Path) -> Result<()> {
    if env::var_os("TRINE_KEY").is_some() {
        return Err(internal(
            "TRINE_KEY in the settings of this environment says which server it is paired with. The owner changes it there.".into(),
        ));
    }
    let file = file.display();
    match link(known)?.welcome() {
        Err(e) if e.code == Code::SignIn => Ok(()),
        Err(e) => Err(internal(format!(
            "This computer is paired already, but can't reach that server now. {} To pair it with another one, first delete {file}.",
            e.message
        ))),
        Ok(welcome) => Err(internal(format!(
            "This computer is paired already, as `{}`. To pair it with another server, first delete {file}.",
            welcome.name
        ))),
    }
}
fn private(path: &Path) -> std::io::Result<File> {
    fs::create_dir_all(path.parent().expect("it has a folder"))?;
    let _ = fs::remove_file(path);
    let mut file = OpenOptions::new();
    file.write(true).create_new(true).mode(0o600).open(path)
}
fn save(mut file: File, key: &Key) -> std::io::Result<()> {
    writeln!(file, "{key}")?;
    file.sync_all()
}

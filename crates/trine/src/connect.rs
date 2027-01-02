//! `trine connect`, on a paired computer: the server's dashboard and apps in the browser here, though
//! the server offers them to no network.
use crate::client::{Home, Result, internal, link, not_paired};

/// Runs until it is stopped, or the server doesn't let this computer in any more.
pub fn run() -> Result<()> {
    let key = match Home::find()? {
        Home::Paired(key) => key,
        Home::Nowhere => return Err(not_paired()),
        Home::Here(_) => {
            return Err(internal(
                "This is the server itself. `trine doctor` tells where its dashboard is. On another computer that is paired, this command opens it.".into(),
            ));
        }
    };
    let link = link(key)?;
    let Some(port) = link.welcome()?.port else {
        return Err(internal(
            "A chat, or a key for cloud sessions, doesn't open the dashboard. Pair this computer with a code instead: trine join CODE".into(),
        ));
    };
    link.serve_web(port, |broken| match broken {
        None => println!("Connected. Open http://localhost:{port}  (Ctrl-C ends it)"),
        Some(failure) => {
            eprintln!(
                "{} It is tried again when you load a page.",
                failure.message
            );
        }
    })
}

//! `trine connect USER@BOX`, on the owner's own computer: an SSH tunnel to the dashboard and the
//! apps, so that the box doesn't have to offer them to any network.
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::{
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

/// The port is the same on both ends, because the box only answers to its own address.
fn ssh(target: &str, port: u16) -> Command {
    let mut command = Command::new("ssh");
    command.args([
        "-N",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        "-L",
        &format!("{port}:127.0.0.1:{port}"),
        target,
    ]);
    // Ctrl-C reaches both. This also ends the tunnel when only `trine` is killed, on Linux.
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        })
    };
    command
}
/// Whether the tunnel got as far as listening, before `ssh` ended.
fn opened(ssh: &mut Child, port: u16) -> bool {
    while matches!(ssh.try_wait(), Ok(None)) {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(200));
    }
    false
}
fn trine_answers(url: &str) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .proxy(None)
        .build()
        .into();
    agent.get(url).call().is_ok()
}

/// Runs until it is stopped. Ends with an error only when the first try fails.
pub fn run(target: &str, port: u16) -> Result<(), String> {
    let url = format!("http://localhost:{port}");
    let mut connected = false;
    let mut wait = 1;
    loop {
        if TcpListener::bind(("127.0.0.1", port)).is_err() {
            return Err(format!(
                "Something on this computer already uses port {port}. Stop it, then try again."
            ));
        }
        let mut tunnel = ssh(target, port)
            .spawn()
            .map_err(|e| format!("Can't run ssh: {e}. Install an SSH client."))?;
        let since = Instant::now();
        if opened(&mut tunnel, port) {
            connected = true;
            if trine_answers(&url) {
                println!("Connected. Open {url}  (Ctrl-C ends it)");
            } else {
                println!(
                    "Connected to {target}, but Trine doesn't answer there. On the box, run: trine doctor"
                );
            }
        }
        let _ = tunnel.wait();
        if !connected {
            return Err(format!(
                "Couldn't open the tunnel. Check that `ssh {target}` works by itself."
            ));
        }
        if since.elapsed() > Duration::from_secs(60) {
            wait = 1;
        }
        eprintln!("The connection ended. Trying again in {wait} seconds.");
        thread::sleep(Duration::from_secs(wait));
        wait = (wait * 2).min(30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tunnel_only_listens_on_this_computer() {
        let command = ssh("me@box", 7474);
        let args: Vec<_> = command.get_args().filter_map(|a| a.to_str()).collect();
        // Without an address before the port, ssh binds the loopback only.
        assert!(args.contains(&"7474:127.0.0.1:7474"), "{args:?}");
        assert!(!args.contains(&"-g"));
        assert_eq!(args.last(), Some(&"me@box"));
    }
}

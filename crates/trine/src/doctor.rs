//! `trine doctor`: what is wrong with this box, in plain words, and how to mend it. It only looks,
//! and needs no rights.
use crate::{
    client::{Client, Home, link, not_paired},
    commands::print,
};
use serde::Serialize;
use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, ExitCode},
    time::Duration,
};
use trine_core::{
    api::{Code, Request, Usage},
    config::Config,
    paths::{Paths, log_of},
};

#[cfg(target_os = "linux")]
#[path = "doctor/linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "doctor/mac.rs"]
mod system;

#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum State {
    Ok,
    Warn,
    Fail,
}
#[derive(Serialize, Debug)]
struct Check {
    name: &'static str,
    state: State,
    text: String,
}
fn good(name: &'static str, text: impl Into<String>) -> Check {
    check(name, State::Ok, text)
}
fn warn(name: &'static str, text: impl Into<String>) -> Check {
    check(name, State::Warn, text)
}
fn bad(name: &'static str, text: impl Into<String>) -> Check {
    check(name, State::Fail, text)
}
fn check(name: &'static str, state: State, text: impl Into<String>) -> Check {
    Check {
        name,
        state,
        text: text.into(),
    }
}

/// Exits with 1 when something is broken. Warnings don't count.
pub fn run(json: bool) -> ExitCode {
    let checks = match Home::find() {
        Ok(Home::Here(socket)) => checks(&Paths::default(), &socket),
        elsewhere => vec![paired(elsewhere)],
    };
    let broken = checks.iter().filter(|c| c.state == State::Fail).count();
    let doubts = checks.iter().filter(|c| c.state == State::Warn).count();
    if json {
        print(&serde_json::json!({ "checks": checks }).to_string());
    } else {
        for c in &checks {
            let mark = match c.state {
                State::Ok => "ok  ",
                State::Warn => "warn",
                State::Fail => "FAIL",
            };
            print(&format!("{mark}  {:9} {}", c.name, c.text));
        }
        print(&match (broken, doubts) {
            (0, 0) => "\nEverything looks right.".into(),
            (0, n) => format!("\nNothing is broken. Look at the {n} marked warn."),
            (n, _) => format!("\n{n} to mend, marked FAIL."),
        });
    }
    ExitCode::from(u8::from(broken > 0))
}

/// All there is to look at on another computer.
fn paired(home: crate::client::Result<Home>) -> Check {
    let welcome = home.and_then(|home| match home {
        Home::Paired(key) => link(key)?.welcome(),
        _ => Err(not_paired()),
    });
    match welcome {
        Ok(welcome) => good(
            "paired",
            format!(
                "Your Trine server is another computer. It answers, and knows this one as {}. Run `trine doctor` there to look at it.",
                welcome.name
            ),
        ),
        Err(e) => bad("paired", e.message),
    }
}
fn checks(paths: &Paths, socket: &Path) -> Vec<Check> {
    let (config, config_check) = match Config::load(&paths.config) {
        Ok(config) => {
            let at = format!("Trine listens on {} as {}.", config.listen, config.url);
            (config, good("config", at))
        }
        Err(e) => {
            let text = format!("{e} Correct it. {}", restart());
            (Config::default(), bad("config", text))
        }
    };
    #[cfg(target_os = "linux")]
    let (mut checks, vm) = system::before(paths);
    #[cfg(target_os = "macos")]
    let (mut checks, vm) = (system::before(paths), true);
    checks.extend([
        memory(trine_host::memory()),
        disk(&paths.state),
        files(paths, vm),
        users(),
        config_check,
    ]);
    checks.extend(system::services());
    checks.push(engine(socket));
    checks.push(web(&config));
    checks.push(names(&config));
    checks.extend(system::after());
    checks
}
/// What a program says, when it could be run and was content.
fn said(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
/// The first numbers of a version, such as 6 and 8 of "6.8.0-49-generic".
fn version(text: &str) -> (u32, u32) {
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| n.parse().unwrap_or(0));
    (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0))
}

fn memory(usage: Result<Usage, String>) -> Check {
    let Usage {
        total_mib: total,
        used_mib: used,
    } = match usage {
        Ok(usage) => usage,
        Err(e) => return warn("memory", e),
    };
    let free = total - used;
    let text = format!("{free} MiB of {total} MiB of memory are free.");
    if total < 1800 {
        bad(
            "memory",
            format!("{text} Apps need more than this. 4 GiB is a fair start."),
        )
    } else if free < 512 {
        warn(
            "memory",
            format!("{text} Stop an app you don't use, or add memory."),
        )
    } else {
        good("memory", text)
    }
}
fn disk(state: &Path) -> Check {
    // Where it is, or where it will be.
    let there = state.ancestors().find(|p| p.exists());
    let Some(Ok(room)) = there.map(trine_host::room) else {
        return warn(
            "disk",
            format!("Can't tell how much room {} has.", state.display()),
        );
    };
    let free = room.total_mib - room.used_mib;
    let text = format!("{} GiB free for {}.", free / 1024, state.display());
    if free < 2048 {
        bad(
            "disk",
            format!("{text} Too little to install or update an app. Make room."),
        )
    } else if free < 10240 {
        warn(
            "disk",
            format!("{text} Apps and their copies will soon need more."),
        )
    } else {
        good("disk", text)
    }
}
fn executable(file: &Path) -> bool {
    file.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}
fn files(paths: &Paths, vm: bool) -> Check {
    #[cfg(target_os = "linux")]
    let restic = system::find("restic");
    #[cfg(target_os = "macos")]
    let restic = executable(&paths.programs.join("restic"));
    files_for(paths, vm, restic)
}
fn files_for(paths: &Paths, vm: bool, restic: bool) -> Check {
    let mut missing = vec![];
    let mut require = |file: &Path, program: bool| {
        if !file.is_file() || (program && !executable(file)) {
            missing.push(file.display().to_string());
        }
    };
    require(&paths.pages.join("index.html"), false);
    if vm {
        for program in ["trine-runner"].iter().chain(system::BROUGHT) {
            require(&paths.programs.join(program), true);
        }
        for file in ["vmlinux", "initramfs"] {
            require(&paths.programs.join(file), false);
        }
    }
    if !restic {
        missing.push("restic".into());
    }
    if missing.is_empty() {
        return good("files", "Trine's own files are in place.");
    }
    let missing = missing.join(", ");
    bad("files", format!("Missing: {missing}. Install Trine again."))
}
fn users() -> Check {
    match trine_host::users() {
        Ok(()) => good("users", "The users that Trine's parts run as exist."),
        Err(e) => bad("users", e),
    }
}
#[cfg(target_os = "linux")]
fn restart() -> &'static str {
    system::restart()
}
#[cfg(target_os = "macos")]
fn restart() -> String {
    format!("Run `{}`.", system::RESTART)
}
/// One of the parts that always run: `engine`, `web`, `proxy` or `door`.
fn service(part: &str, runs: bool) -> Check {
    if runs {
        return good("service", format!("The {part} runs."));
    }
    let (log, restart) = (log_of(part), restart());
    bad(
        "service",
        format!("The {part} doesn't run. Check `{log}`. {restart}"),
    )
}
fn engine(socket: &Path) -> Check {
    // Without a token it refuses, which shows that it is there.
    match Client::at(socket.into()).send(Request::Status) {
        Err(failure) if failure.code == Code::Internal => bad(
            "socket",
            format!(
                "The engine doesn't answer on {}. `{}` says why.",
                socket.display(),
                log_of("engine")
            ),
        ),
        _ => good("socket", "The engine answers on its socket."),
    }
}

/// The address to try on the box itself for one that is listened on.
fn here(listen: SocketAddr) -> SocketAddr {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4([127, 0, 0, 1].into()),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, listen.port())
}
/// The name and port of the configured address.
fn host_port(url: &str) -> (&str, u16) {
    let (scheme, host) = url.split_once("://").unwrap_or(("http", url));
    let usual = if scheme == "https" { 443 } else { 80 };
    match host.rsplit_once(':') {
        Some((name, port)) if !port.ends_with(']') => (name, port.parse().unwrap_or(usual)),
        _ => (host, usual),
    }
}
fn web(config: &Config) -> Check {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .proxy(None)
        .build()
        .into();
    let host = config.url.split_once("://").map_or("", |(_, h)| h);
    let local = format!("http://{}/", here(config.listen));
    if let Err(e) = agent.get(&local).header("Host", host).call() {
        return bad(
            "web",
            format!(
                "The dashboard doesn't answer on {local}: {e}. `{}` says why.",
                log_of("web")
            ),
        );
    }
    let (name, _) = host_port(&config.url);
    if name == "localhost" {
        return good(
            "web",
            "The dashboard answers. Another computer is paired first: `trine pair NAME --owner`. Then, there: `trine connect`. For your phone: `trine pair NAME --phone --owner`.",
        );
    }
    match agent.get(&config.url).call() {
        Ok(_) => good("web", format!("The dashboard answers at {}.", config.url)),
        Err(e) => warn(
            "web",
            format!(
                "The dashboard answers on the box, but {} didn't from here: {e}. Check the DNS name, the proxy or VPN in between, and the firewall.",
                config.url
            ),
        ),
    }
}
fn names(config: &Config) -> Check {
    let (host, port) = host_port(&config.url);
    if host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
        return bad(
            "names",
            "`url` is an IP address, so apps have no name below it and can't be opened. Use a name: see docs/access.md.",
        );
    }
    let app = format!("trine-doctor.{host}");
    let found: Vec<_> = (app.as_str(), port)
        .to_socket_addrs()
        .map(Iterator::collect)
        .unwrap_or_default();
    let local = host == "localhost";
    if local && !found.is_empty() && found.iter().all(|a| a.ip().is_loopback()) {
        good("names", "Names like app.localhost lead to this box.")
    } else if local {
        warn(
            "names",
            format!(
                "Names like app.localhost don't resolve here. Browsers manage without; other programs on the box may not.{}",
                system::NAMES
            ),
        )
    } else if found.is_empty() {
        bad(
            "names",
            format!("{app} doesn't resolve. Point *.{host} at this box in your DNS."),
        )
    } else {
        good("names", format!("Names below {host} resolve."))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_need_the_dashboard_and_backup_program_but_no_vm_files() {
        let dir = std::env::temp_dir().join(format!("trine-doctor-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut paths = Paths::inside(&dir);
        paths.programs = dir.clone();
        paths.pages = dir.clone();
        assert_eq!(files_for(&paths, false, true).state, State::Fail);
        std::fs::write(dir.join("index.html"), "home").unwrap();
        assert_eq!(files_for(&paths, false, true).state, State::Ok);
        assert_eq!(files_for(&paths, false, false).state, State::Fail);
        assert_eq!(files_for(&paths, true, true).state, State::Fail);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn little_memory_is_told_apart_from_used_memory() {
        let state = |total_mib: u64, free: u64| {
            let used_mib = total_mib - free;
            memory(Ok(Usage {
                total_mib,
                used_mib,
            }))
            .state
        };
        assert_eq!(state(1000, 900), State::Fail);
        assert_eq!(state(8000, 200), State::Warn);
        assert_eq!(state(8000, 4000), State::Ok);
    }
    #[test]
    fn addresses_are_read_as_a_browser_would() {
        assert_eq!(host_port("http://localhost:7474"), ("localhost", 7474));
        assert_eq!(
            host_port("https://home.example.org"),
            ("home.example.org", 443)
        );
        assert_eq!(host_port("http://[::1]"), ("[::1]", 80));
        assert_eq!(
            here("0.0.0.0:80".parse().unwrap()).to_string(),
            "127.0.0.1:80"
        );
    }
}

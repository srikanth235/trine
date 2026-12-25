//! The `trine` program.
mod advice;
mod agents;
mod args;
mod client;
mod commands;
mod connect;
mod dev;
mod doctor;
mod emergency;
mod join;
mod mcp;
mod observer;
mod owner;
mod pretend;
mod project;
mod serve;
mod show;
mod skill;
mod supply;
mod tools;
mod woken;

use args::Command;
use commands::Problem;
use std::{env, process::ExitCode};
use trine_core::{api::Reply, config::Config, paths::Paths};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let (name, rest) = match args.split_first() {
        Some((name, rest)) => (name.as_str(), rest),
        None => ("--help", &[][..]),
    };
    // systemd or launchd, and developers, run these. They stay out of the help.
    let part = match name {
        "dev" => Some(dev::run(rest)),
        "engine" => Some(engine()),
        "web" => Some(web()),
        "proxy" => Some(proxy()),
        "door" => Some(door()),
        "serve" => Some(serve::run(rest)),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        "keep" => Some(trine_host::keep(rest.first().map_or("", String::as_str))),
        #[cfg(target_os = "linux")]
        "container" => Some(trine_host::container(
            rest.first().map_or("", String::as_str),
        )),
        #[cfg(target_os = "linux")]
        "container-net" => Some(trine_host::container_net(
            rest.first().map_or("", String::as_str),
        )),
        "woken" => Some(woken::run(rest)),
        "pretend-agent" => Some(pretend::run(rest)),
        _ => None,
    };
    if let Some(result) = part {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if matches!(name, "--version" | "-V") {
        println!("trine {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let asked = matches!(name, "--help" | "-h" | "help");
    let topic = if asked {
        rest.first().map(String::as_str)
    } else {
        Some(name)
    };
    let Some(topic) = topic else {
        commands::print(&args::front_page());
        return ExitCode::SUCCESS;
    };
    let Some(command) = Command::find(topic) else {
        eprintln!("There is no command \"{topic}\". `trine --help` lists them all.");
        return ExitCode::from(2);
    };
    if asked || rest.iter().any(|a| matches!(a.as_str(), "--help" | "-h")) {
        commands::print(&command.help());
        return ExitCode::SUCCESS;
    }
    run(command, rest)
}

fn run(command: &'static Command, rest: &[String]) -> ExitCode {
    let mut json = false;
    let result = command
        .parse(rest)
        .map_err(Problem::Usage)
        .and_then(|args| {
            json = args.has("json");
            match command.name.as_str() {
                "mcp" => {
                    if let Some(name) = args.get("as") {
                        client::call_me(name);
                    }
                    mcp::serve(args.has("approve")).map_err(Problem::Failed)
                }
                "connect-agents" => agents::connect(&args.words, true),
                "join" => join_box(&args),
                "doctor" => Ok(doctor::run(json)),
                "install-skill" => install_skill(&args),
                "connect" => {
                    connect::run()?;
                    Ok(ExitCode::SUCCESS)
                }
                "observe" => observer::run(&args.words),
                "recover-owner" => match args.words.as_slice() {
                    [] => emergency::recover(false),
                    [v] if v == "drill" => emergency::recover(true),
                    _ => Err(Problem::Usage(
                        "Use recover-owner or recover-owner drill.".into(),
                    )),
                },
                "enroll" | "unenroll" => owner::identity(&args.words, command.name == "enroll"),
                "set-up" => owner::set_up(json),
                "setup-code" => owner::setup_code(),
                "test-wake" => owner::test_wake(json),
                _ => commands::run(command, &args),
            }
        });
    match result {
        Ok(code) => code,
        Err(Problem::Usage(text)) => {
            eprintln!("{text}\nUsage: {}", command.line());
            ExitCode::from(2)
        }
        Err(Problem::Failed(failure)) => {
            if json {
                commands::print_json(&Reply::Error(failure));
            } else {
                eprintln!("{}", failure.message.trim_end());
            }
            ExitCode::FAILURE
        }
    }
}

fn install_skill(args: &args::Args) -> commands::Result {
    let dir = skill::install(&args.words[0])?;
    if args.has("json") {
        commands::print(&serde_json::json!({ "installed": dir }).to_string());
    } else {
        commands::print(&format!(
            "The skill is in {}. Start your agent again to load it.",
            dir.display()
        ));
    }
    Ok(ExitCode::SUCCESS)
}
fn join_box(args: &args::Args) -> commands::Result {
    let name = join::join(&args.words[0])?;
    if args.has("json") {
        commands::print(&serde_json::json!({ "name": name }).to_string());
        return Ok(ExitCode::SUCCESS);
    }
    commands::print(&format!(
        "Paired. Your Trine server knows this computer as {name}.\nIts dashboard and apps, here: trine connect\n"
    ));
    agents::connect(&[], false)
}

fn engine() -> Result<(), String> {
    let paths = Paths::default();
    let config = Config::load(&paths.config)?;
    let host = trine_host::Machines::new(&paths)?;
    trine_engine::run(&paths, &config, Box::new(host), false)
}
fn web() -> Result<(), String> {
    let paths = Paths::default();
    let config = Config::load(&paths.config)?;
    trine_web::run(&paths, &config, &paths.pages)
}
fn proxy() -> Result<(), String> {
    trine_host::proxy(&Paths::default())
}
fn door() -> Result<(), String> {
    let paths = Paths::default();
    trine_door::run(&paths, &Config::load(&paths.config)?)
}

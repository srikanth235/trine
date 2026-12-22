//! The `trine` program.
mod advice;
mod agents;
mod args;
mod client;
mod commands;
mod connect;
mod dev;
mod doctor;
mod mcp;
mod owner;
mod pretend;
mod show;
mod skill;
mod woken;

use args::Command;
use commands::Problem;
use std::{env, path::Path, process::ExitCode};
use trine_core::{
    api::{Code, Reply},
    config::Config,
    paths::Paths,
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let (name, rest) = match args.split_first() {
        Some((name, rest)) => (name.as_str(), rest),
        None => ("--help", &[][..]),
    };
    // systemd and developers run these. They stay out of the help.
    let part = match name {
        "dev" => Some(dev::run(rest)),
        "engine" => Some(engine()),
        "web" => Some(web()),
        "proxy" => Some(proxy()),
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
    let for_owner = args::OWNER.iter().any(|c| c.name == command.name);
    let result = command
        .parse(rest)
        .map_err(Problem::Usage)
        .and_then(|args| {
            json = args.has("json");
            match command.name {
                "mcp" => {
                    if let Some(name) = args.get("as") {
                        client::call_me(name);
                    }
                    mcp::serve().map_err(Problem::Failed)
                }
                "connect-agents" => agents::connect(&args),
                "approve" if args.get("code").is_some() => commands::run(command, &args),
                "doctor" => Ok(doctor::run(json)),
                "skill" => install_skill(&args),
                "connect" => connect_box(&args),
                _ if for_owner => owner::run(command, &args),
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
                if failure.code == Code::SignIn && !for_owner {
                    eprintln!("{}", client::how_to_get_in());
                }
            }
            ExitCode::FAILURE
        }
    }
}

fn install_skill(args: &args::Args) -> commands::Result {
    if args.words[0] != "install" {
        return Err(Problem::Usage(
            "Say `trine skill install` and the agent.".into(),
        ));
    }
    let dir = skill::install(&args.words[1])?;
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
fn connect_box(args: &args::Args) -> commands::Result {
    let port = args.number("port")?.unwrap_or(7474);
    connect::run(&args.words[0], port).map_err(|e| Problem::Failed(client::internal(e)))?;
    Ok(ExitCode::SUCCESS)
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
    trine_web::run(&paths, &config, Path::new("/usr/share/trine/web"))
}
fn proxy() -> Result<(), String> {
    trine_host::proxy(&Paths::default())
}

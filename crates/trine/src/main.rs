//! The `trine` program.
mod advice;
mod agents;
mod args;
mod chat;
mod client;
mod commands;
mod connect;
mod dev;
mod doctor;
mod emergency;
mod join;
mod looks;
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
        "backup-vault" => Some(backup_vault(rest)),
        #[cfg(target_os = "linux")]
        "prepare-images" => Some(prepare_images(rest)),
        #[cfg(target_os = "linux")]
        "prepare-folder" => Some(prepare_folder(rest)),
        "web" => Some(web()),
        "proxy" => Some(proxy()),
        "door" => Some(door()),
        "serve" => Some(serve::run(rest)),
        #[cfg(target_os = "macos")]
        "keep" => Some(trine_host::keep(rest.first().map_or("", String::as_str))),
        #[cfg(target_os = "linux")]
        "keep" | "container" => {
            let app = rest.first().map_or("", String::as_str);
            Some(
                trine_host::image_runtime::verify_keeper(app).and_then(|()| {
                    if name == "keep" {
                        trine_host::keep(app)
                    } else {
                        trine_host::container(app)
                    }
                }),
            )
        }
        #[cfg(target_os = "linux")]
        "container-net" => {
            let word = |i: usize| rest.get(i).map_or("", String::as_str);
            Some(trine_host::container_net(word(0), word(1)))
        }
        #[cfg(target_os = "linux")]
        "end-apps" => Some(trine_host::image_runtime::end_apps()),
        "woken" => Some(woken::run(rest)),
        "woken-tools" => Some(woken::tools::serve()),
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
    let Some(command) = Command::find(&topic.replace('_', "-")) else {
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
                "connect-agents" => agents::connect(&args.words, true),
                "join" => join_box(&args),
                "guide" => chat::guide(&args),
                "doctor" => Ok(doctor::run(json)),
                "connect" => {
                    connect::run()?;
                    Ok(ExitCode::SUCCESS)
                }
                "observe" => observer::run(&args.words),
                "owner" => owner::factor(&args.words),
                "recover-owner" => match args.words.as_slice() {
                    [] => emergency::recover(false),
                    [v] if v == "drill" => emergency::recover(true),
                    _ => Err(Problem::Usage(
                        "Use recover-owner or recover-owner drill.".into(),
                    )),
                },
                "set-up" if args.has("try") => owner::try_out(json),
                "set-up" => owner::set_up(json),
                "setup-code" => owner::setup_code(),
                "test-wake" => owner::test_wake(json),
                _ => commands::run(command, &args),
            }
        });
    match result {
        Ok(code) => code,
        Err(Problem::Usage(text)) => {
            if json {
                commands::print_json(&Reply::Error(tools::invalid(text)));
            } else {
                eprintln!("{text}\nUsage: {}", command.line());
            }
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

fn join_box(args: &args::Args) -> commands::Result {
    let welcome = join::join(&args.words[0], args.get("as"))?;
    let name = welcome.name;
    if args.has("json") {
        commands::print(&serde_json::json!({ "name": name }).to_string());
        return Ok(ExitCode::SUCCESS);
    }
    if welcome.chat {
        return chat::begin(&name);
    }
    commands::print(&format!(
        "Paired. Your Trine server knows this computer as {name}.\nIts dashboard and apps, here: trine connect\n"
    ));
    agents::connect(&[], false)
}

#[cfg(target_os = "linux")]
fn prepare_images(args: &[String]) -> Result<(), String> {
    use trine_host::image_store;
    let state = Paths::default().state;
    match args {
        [] => image_store::prepare(&state, image_store::limit(&state)?),
        [arg] if arg == "--apply" => trine_host::storage::apply_pending(&state),
        [arg] if arg == "--release" => {
            image_store::release(&state)?;
            trine_host::close_disks(&state)
        }
        _ => Err("Usage: trine prepare-images [--apply | --release]".into()),
    }
}

/// A folder that apps share, for the unit that opens it. The engine may not mount anything.
#[cfg(target_os = "linux")]
fn prepare_folder(args: &[String]) -> Result<(), String> {
    let state = Paths::default().state;
    match args {
        [name] => trine_host::prepare_folder(&state, name, false),
        [name, arg] if arg == "--release" => trine_host::prepare_folder(&state, name, true),
        _ => Err("Usage: trine prepare-folder NAME [--release]".into()),
    }
}

fn backup_vault(args: &[String]) -> Result<(), String> {
    use std::path::Path;
    const USAGE: &str = "Usage: trine backup-vault DIRECTORY LOOPBACK_IP:PORT MAXIMUM_MIB PASSWORD_FILE\nRun as a dedicated user with a private directory. Bind only to loopback behind an SSH tunnel or a trusted HTTPS proxy.";
    if matches!(args, [help] if help == "--help" || help=="-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let [root, address, maximum, secret] = args else {
        return Err(USAGE.into());
    };
    let password = client::private_text(Path::new(secret)).map_err(|e| e.to_string())?;
    trine_web::vault::serve(
        Path::new(root),
        address.parse().map_err(|_| USAGE)?,
        maximum.parse().map_err(|_| USAGE)?,
        password.trim_end(),
    )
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

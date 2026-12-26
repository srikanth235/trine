//! The pretend agent of `trine dev --wake`. It does what a real one would for an app that is out of
//! memory, through the `trine` command, and nothing else.
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn trine(args: &[&str], input: Option<&str>) -> Result<(Option<i32>, String), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let (Some(mut pipe), Some(text)) = (child.stdin.take(), input) {
        pipe.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok((out.status.code(), text))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let prompt = args.first().ok_or("Trine runs this.")?;
    let Some(app) = prompt.lines().find_map(|l| l.strip_prefix("- App: ")) else {
        trine(&["status"], None)?;
        println!("I looked at the server. This is the pretend agent, so I changed nothing.");
        return Ok(());
    };
    let (_, logs) = trine(&["logs", app], None)?;
    if !logs.contains("Out of memory") {
        println!("{app} has a problem that I, a pretend agent, can't repair. I changed nothing.");
        return Ok(());
    }
    let (_, file) = trine(&["app", app, "--file"], None)?;
    let line = file
        .lines()
        .find(|l| l.starts_with("memory = "))
        .ok_or("The file has no `memory`.")?;
    let size = line.split('"').nth(1).unwrap_or_default();
    let mib = match (size.strip_suffix('G'), size.strip_suffix('M')) {
        (Some(g), _) => g.parse::<u32>().map(|g| g * 1024),
        (_, Some(m)) => m.parse(),
        _ => return Err(format!("\"{size}\" is no size.")),
    }
    .map_err(|e| e.to_string())?;
    let more = file.replacen(line, &format!("memory = \"{}M\"", mib * 2), 1);
    let why = format!("{app} ran out of memory.");
    let (exit, _) = trine(&["apply", "-", "--why", &why], Some(&more))?;
    if exit == Some(3) {
        println!(
            "{app} ran out of memory. I proposed doubling it to {}M.",
            mib * 2
        );
    } else if exit == Some(0) {
        println!(
            "{app} ran out of memory. I doubled it to {}M, and it works now.",
            mib * 2
        );
    } else {
        println!("{app} ran out of memory. Giving it more didn't work, so it needs you.");
    }
    Ok(())
}

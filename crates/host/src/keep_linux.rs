//! `trine keep APP` on Linux without systemd, or when apps run as containers.
use crate::{
    isolation,
    keeper::{self, Event},
    named,
};
use std::{fs, os::unix::process::CommandExt, process::Command, sync::mpsc::channel, thread};
use trine_core::{host::Result, paths::Paths};

pub fn keep(app: &str) -> Result {
    named(app)?;
    let paths = Paths::default();
    fs::create_dir_all(paths.run.join("jobs")).ok();
    let pid_file = paths.run.join("jobs").join(app);
    fs::write(&pid_file, std::process::id().to_string()).ok();
    let (tell, told) = channel();
    listen(tell.clone());
    let sockets = paths.run.join("apps").join(app);
    let command = || start_command(&paths, app);
    let kept = keeper::keep(&paths, app, &command, &sockets, (tell, told));
    let _ = fs::remove_file(pid_file);
    kept
}
fn start_command(paths: &Paths, app: &str) -> Result<Command> {
    let program = std::env::current_exe().map_err(|e| format!("Trine's own program: {e}"))?;
    let mut command = Command::new(program);
    match isolation::choose()? {
        isolation::Isolation::Container(_) => {
            command.args(["container", app]);
        }
        isolation::Isolation::Kvm => {
            command = Command::new(paths.programs.join("trine-runner"));
            command.arg(paths.run.join("machines").join(app));
        }
    }
    command
        .env("TRINE_DATA_DIR", &paths.state)
        .env("TRINE_RUN_DIR", &paths.run);
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    Ok(command)
}
fn listen(tell: std::sync::mpsc::Sender<Event>) {
    let term = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    thread::spawn(move || {
        let mut which = 0;
        while unsafe { libc::sigwait(&term, &mut which) } == 0 && tell.send(Event::Stop).is_ok() {}
    });
}

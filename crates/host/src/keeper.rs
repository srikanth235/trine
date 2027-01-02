//! Keeps one app's VM running, as systemd does on Linux: starts it again when it ends, gives up when
//! that doesn't help, writes down what it says, and asks its guest before ending it.
//!
//! One keeper runs for each app, apart from the engine, so an engine that ends leaves apps running.
//! What it does stands in a file that it holds locked. So the file can't say that a keeper runs when
//! none does, however that one ended.
use crate::{
    State,
    disks::failed,
    logging::{self, Capture, Log},
};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::FileExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::mpsc::{Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    api::LogLine,
    host::Result,
    paths::Paths,
    vm::{Ask, CONTROL_SOCKET},
};

/// Five starts in ten minutes are enough to know that another one doesn't help.
const STARTS: usize = 5;
const WITHIN: Duration = Duration::from_secs(600);
const PAUSE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 2 });
/// At most 8 services with 10 seconds each.
const PATIENCE: Duration = Duration::from_secs(100);

// What the keeper's file says: one letter, so that nobody reads half of it.
const UP: u8 = b'u';
const WAITS: u8 = b'w';
const ENDS: u8 = b'e';
const CRASHED: u8 = b'c';

fn note(paths: &Paths, app: &str) -> PathBuf {
    paths.run.join("kept").join(app)
}
pub fn state(paths: &Paths, app: &str) -> Result<State> {
    let path = note(paths, app);
    let file = match File::open(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
        file => file.map_err(failed(&path))?,
    };
    let kept = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0;
    let mut says = [0];
    // Nothing stands in it yet when its keeper has only just begun.
    let _ = file.read_at(&mut says, 0).map_err(failed(&path))?;
    Ok(State {
        up: kept && says[0] == UP,
        active: kept,
        waits: kept && says[0] == WAITS,
        crashed: !kept && says[0] == CRASHED,
    })
}
/// Whoever starts it again doesn't care how it ended before.
pub fn clear(paths: &Paths, app: &str) {
    let _ = fs::remove_file(note(paths, app));
}

/// The last lines, oldest first.
pub fn logs(paths: &Paths, app: &str, lines: u32) -> Result<Vec<LogLine>> {
    let path = paths.logs().join(app);
    logging::logs(&path, lines).map_err(failed(&path))
}
pub fn forget(paths: &Paths, app: &str) {
    logging::forget(&paths.logs().join(app));
}

/// What a keeper waits for.
pub enum Event {
    /// Someone wants the app to end.
    Stop,
    /// Its VM has ended.
    Ended,
}
struct Vm {
    child: Child,
    log: Capture,
}
// A concurrent fork can inherit the open file description until exec.
// Unlock explicitly on every return, including failed startup and shutdown.
struct Held<'a>(&'a File);
impl Drop for Held<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
fn start(command: Command, log: &Log, tell: &Sender<Event>) -> io::Result<Vm> {
    let (mut child, capture) = log.spawn(command)?;
    let (tell, id) = (tell.clone(), child.id());
    let waiter = thread::Builder::new().spawn(move || {
        // Keep the PID reserved until the keeper reaps its own child.
        let how = libc::WEXITED | libc::WNOWAIT;
        while unsafe { libc::waitid(libc::P_PID, id, &mut std::mem::zeroed(), how) } != 0
            && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
        {}
        let _ = tell.send(Event::Ended);
    });
    if let Err(e) = waiter {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    Ok(Vm {
        child,
        log: capture,
    })
}
/// Runs the VM until someone stops it or it has crashed too often. `command` makes a new one each
/// time. `sockets` is where the guest listens.
pub fn keep(
    paths: &Paths,
    app: &str,
    command: &dyn Fn() -> Result<Command>,
    sockets: &Path,
    (tell, told): (Sender<Event>, Receiver<Event>),
) -> Result {
    let path = note(paths, app);
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(failed(&path))?;
    // Waits for whoever is reading it.
    file.lock().map_err(failed(&path))?;
    let _held = Held(&file);
    let say = |what: u8| file.write_all_at(&[what], 0).map_err(failed(&path));
    let path = paths.logs().join(app);
    let log = Log::open(&path).map_err(failed(&path))?;
    let mut starts: VecDeque<Instant> = VecDeque::new();
    loop {
        starts.push_back(Instant::now());
        let vm = command().and_then(|command| {
            start(command, &log, &tell).map_err(|e| format!("The app's program: {e}"))
        });
        match vm {
            Err(e) => log.note(&e),
            Ok(mut vm) => {
                // A full disk can also prevent publishing state. Always stop
                // and reap the runner before giving up the keeper lock.
                let started = say(UP);
                let wanted = started.is_err() || matches!(told.recv(), Ok(Event::Stop));
                let mut state = started;
                if wanted {
                    state = state.and_then(|()| say(ENDS));
                    end(&vm.child, sockets, &told);
                }
                let _ = vm.child.wait();
                drop(vm.log);
                if wanted {
                    return state;
                }
            }
        }
        while starts.front().is_some_and(|at| at.elapsed() > WITHIN) {
            starts.pop_front();
        }
        if starts.len() >= STARTS {
            log.note("It ended too often, so it isn't started again.");
            return say(CRASHED);
        }
        say(WAITS)?;
        if told.recv_timeout(PAUSE).is_ok() {
            return Ok(());
        }
    }
}
/// Lets the services end in order, and ends the VM if they don't.
fn end(vm: &Child, sockets: &Path, told: &Receiver<Event>) {
    let asked = UnixStream::connect(sockets.join(CONTROL_SOCKET)).and_then(|mut guest| {
        guest.set_write_timeout(Some(Duration::from_secs(5)))?;
        let ask = serde_json::to_string(&Ask::Stop).expect("plain data is always valid JSON");
        writeln!(guest, "{ask}")
    });
    let until = Instant::now() + PATIENCE;
    // A guest that is gone, or that never got as far as listening, has nothing to end in order.
    while asked.is_ok() {
        match told.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Event::Stop) => {}
            Ok(Event::Ended) => return,
            Err(_) => break,
        }
    }
    unsafe { libc::kill(vm.id() as i32, libc::SIGKILL) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        os::unix::net::UnixListener,
        sync::mpsc,
        thread::JoinHandle,
    };

    struct Place(Paths);
    impl Place {
        fn new(name: &str) -> Self {
            let dir = format!("trine-keeper-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(dir);
            for folder in ["run/kept", "state/logs"] {
                fs::create_dir_all(dir.join(folder)).unwrap();
            }
            Self(Paths::inside(&dir))
        }
        /// Runs a shell script in place of a VM.
        fn keep(&self, script: &'static str) -> (Sender<Event>, JoinHandle<Result>) {
            let (tell, told) = mpsc::channel();
            let (paths, stop) = (self.0.clone(), tell.clone());
            let kept = thread::spawn(move || {
                let command = || {
                    let mut command = Command::new("sh");
                    command.args(["-c", script]).current_dir(&paths.run);
                    Ok(command)
                };
                keep(&paths, "app", &command, &paths.run, (tell, told))
            });
            (stop, kept)
        }
        fn until(&self, good: impl Fn(&State) -> bool) {
            let until = Instant::now() + Duration::from_secs(20);
            while !good(&state(&self.0, "app").unwrap()) {
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            }
        }
        fn said(&self, lines: u32) -> Vec<String> {
            let lines = logs(&self.0, "app", lines).unwrap();
            lines.into_iter().map(|l| l.text).collect()
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.run.parent().unwrap());
        }
    }

    #[test]
    fn keeper_releases_its_lock_even_if_a_child_inherited_a_descriptor() {
        let place = Place::new("lock");
        let path = note(&place.0, "app");
        let file = File::create(&path).unwrap();
        file.lock().unwrap();
        let inherited = file.try_clone().unwrap();
        {
            let _held = Held(&file);
            assert!(state(&place.0, "app").unwrap().active);
        }
        assert!(!state(&place.0, "app").unwrap().active);
        drop(inherited);
    }
    #[test]
    fn gives_up_on_what_keeps_ending() {
        let place = Place::new("crash");
        let (_, kept) = place.keep("echo '[web] no'; echo why >&2; exit 1");
        kept.join().unwrap().unwrap();
        let state = state(&place.0, "app").unwrap();
        assert!(state.crashed && !state.up && !state.active);
        let said = logs(&place.0, "app", 100).unwrap();
        assert_eq!(said.len(), 2 * STARTS + 1);
        assert_eq!(said[0].service.as_deref(), Some("web"));
        assert_eq!(
            (said[0].text.as_str(), said[1].text.as_str()),
            ("no", "why")
        );
        assert_eq!(
            place.said(1),
            ["It ended too often, so it isn't started again."]
        );
        clear(&place.0, "app");
        assert_eq!(super::state(&place.0, "app").unwrap(), State::default());
        forget(&place.0, "app");
        assert!(place.said(9).is_empty());
    }
    #[test]
    fn asks_the_guest_before_it_ends() {
        let place = Place::new("ask");
        let guest = UnixListener::bind(place.0.run.join(CONTROL_SOCKET)).unwrap();
        let (stop, kept) =
            place.keep("echo up; until [ -e asked ]; do sleep .01; done; echo in order");
        place.until(|s| s.up);
        stop.send(Event::Stop).unwrap();
        let mut asked = String::new();
        let (from, _) = guest.accept().unwrap();
        BufReader::new(from).read_line(&mut asked).unwrap();
        assert_eq!(serde_json::from_str::<Ask>(&asked).unwrap(), Ask::Stop);
        place.until(|s| s.active && !s.up);
        fs::write(place.0.run.join("asked"), "").unwrap();
        kept.join().unwrap().unwrap();
        assert_eq!(place.said(9), ["up", "in order"]);
        let state = state(&place.0, "app").unwrap();
        assert_eq!(state, State::default());
    }
    #[test]
    fn ends_a_guest_that_is_not_there() {
        let place = Place::new("gone");
        let (stop, kept) = place.keep("exec sleep 1000");
        place.until(|s| s.up);
        stop.send(Event::Stop).unwrap();
        kept.join().unwrap().unwrap();
        assert_eq!(state(&place.0, "app").unwrap(), State::default());
    }
    #[test]
    fn logs_survive_a_new_keeper_and_erase_removes_both_generations() {
        let place = Place::new("log");
        for line in ["echo '[web] first'", "echo '[db] next'"] {
            let (_, kept) = place.keep(line);
            kept.join().unwrap().unwrap();
        }
        assert_eq!(place.said(100).len(), 2 * (STARTS + 1));
        assert_eq!(place.said(100)[0], "first");
        assert_eq!(place.said(2)[0], "next");
        assert!(place.said(0).is_empty());
        let old = place.0.logs().join("app.old");
        fs::write(&old, b"1 older\n").unwrap();
        assert_eq!(place.said(100)[0], "older");
        forget(&place.0, "app");
        assert!(place.said(100).is_empty());
        assert!(!old.exists());
    }
}

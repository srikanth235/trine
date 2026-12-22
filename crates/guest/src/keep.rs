//! Keeps the services running, in order, until told to stop.
use crate::{output, sys};
use std::{
    ffi::CString,
    fs, io,
    net::{Ipv4Addr, TcpStream},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use trine_core::vm::{Service, Vital};

/// How long a service has to end by itself.
const PATIENCE: Duration = Duration::from_secs(10);
/// Between restarts, doubling each time up to the second.
const PAUSE: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(30));

pub struct Keeper {
    services: Vec<(Service, Mutex<State>)>,
}
#[derive(Default)]
struct State {
    pid: Option<i32>,
    restarts: u32,
    exit: Option<i32>,
    stopping: bool,
}
fn accepts(port: u16) -> bool {
    let to = (Ipv4Addr::LOCALHOST, port).into();
    TcpStream::connect_timeout(&to, Duration::from_millis(500)).is_ok()
}
/// Starts this program again as `init service <index>`, in namespaces of its own. Between here and
/// `execve` there is one thread left and nothing that could wait for the others.
fn spawn(index: usize) -> io::Result<(i32, fs::File)> {
    let mut ends = [0; 2];
    sys::check(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) })?;
    let [from, to] = ends.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    let nothing = fs::File::open("/dev/null")?;
    let args =
        ["init".into(), "service".into(), index.to_string()].map(|a| CString::new(a).unwrap());
    let args = [
        args[0].as_ptr(),
        args[1].as_ptr(),
        args[2].as_ptr(),
        std::ptr::null(),
    ];
    let flags = libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWIPC | libc::SIGCHLD;
    let pid = unsafe { libc::syscall(libc::SYS_clone, flags, 0, 0, 0, 0) } as i32;
    if pid == 0 {
        unsafe {
            libc::dup2(nothing.as_raw_fd(), 0);
            libc::dup2(to.as_raw_fd(), 1);
            libc::dup2(to.as_raw_fd(), 2);
            libc::execve(
                c"/proc/self/exe".as_ptr(),
                args.as_ptr(),
                [std::ptr::null()].as_ptr(),
            );
            libc::_exit(127);
        }
    }
    Ok((sys::check(pid)?, from.into()))
}
/// Whether a signal would do anything. The first process of a namespace doesn't get those it has no
/// handler for.
fn listens(pid: i32, signal: i32) -> bool {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status
        .lines()
        .find_map(|l| l.strip_prefix("SigCgt:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_none_or(|mask| mask >> (signal - 1) & 1 == 1)
}
impl Keeper {
    pub fn new(services: Vec<Service>) -> Arc<Self> {
        let services = services.into_iter().map(|s| (s, Mutex::default()));
        Arc::new(Self {
            services: services.collect(),
        })
    }
    /// Each service starts when all before it are ready.
    pub fn start(self: &Arc<Self>) {
        let keeper = self.clone();
        thread::spawn(move || {
            for (index, (service, state)) in keeper.services.iter().enumerate() {
                let one = keeper.clone();
                thread::spawn(move || one.keep(index));
                while let Some(port) = service.ready
                    && !accepts(port)
                {
                    if state.lock().unwrap().stopping {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }
    fn keep(&self, index: usize) {
        let (service, state) = &self.services[index];
        let name = &service.name;
        let mut pause = PAUSE.0;
        loop {
            let started = Instant::now();
            match self.once(index) {
                Ok(None) => return,
                Ok(Some(exit)) => println!("trine: {name} ended with {exit}"),
                Err(e) => println!("trine: {name} could not start: {e}"),
            }
            if started.elapsed() > Duration::from_secs(60) {
                pause = PAUSE.0;
            }
            let until = Instant::now() + pause;
            while Instant::now() < until {
                if state.lock().unwrap().stopping {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
            pause = (pause * 2).min(PAUSE.1);
            state.lock().unwrap().restarts += 1;
        }
    }
    /// Runs it until it ends. `None` when the app is stopping.
    fn once(&self, index: usize) -> io::Result<Option<i32>> {
        let (service, state) = &self.services[index];
        let (pid, output) = {
            let mut state = state.lock().unwrap();
            if state.stopping {
                return Ok(None);
            }
            let (pid, output) = spawn(index)?;
            state.pid = Some(pid);
            (pid, output)
        };
        let _ = output::label(&service.name, output, output::print);
        // Its output can close long before it ends. The number stays its own until `waitpid`.
        let mut status = 0;
        unsafe {
            let mut info = std::mem::zeroed();
            let wait = libc::WEXITED | libc::WNOWAIT;
            sys::check(libc::waitid(libc::P_PID, pid as u32, &mut info, wait))?;
        }
        let mut state = state.lock().unwrap();
        state.pid = None;
        sys::check(unsafe { libc::waitpid(pid, &mut status, 0) })?;
        let exit = if libc::WIFSIGNALED(status) {
            128 + libc::WTERMSIG(status)
        } else {
            libc::WEXITSTATUS(status)
        };
        state.exit = Some(exit);
        Ok((!state.stopping).then_some(exit))
    }
    /// Ends the services, the last one first.
    pub fn stop(&self) {
        for (_, state) in &self.services {
            state.lock().unwrap().stopping = true;
        }
        for (service, state) in self.services.iter().rev() {
            let signal = |signal: i32| {
                if let Some(pid) = state.lock().unwrap().pid {
                    unsafe { libc::kill(pid, signal) };
                }
            };
            let ended = || state.lock().unwrap().pid.is_none();
            let pid = state.lock().unwrap().pid;
            if pid.is_some_and(|pid| listens(pid, service.stop_signal)) {
                signal(service.stop_signal);
                let until = Instant::now() + PATIENCE;
                while !ended() && Instant::now() < until {
                    thread::sleep(Duration::from_millis(20));
                }
                if !ended() {
                    println!("trine: {} did not end in time", service.name);
                }
            }
            while !ended() {
                signal(libc::SIGKILL);
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
    pub fn vitals(&self) -> Vec<Vital> {
        let one = |(service, state): &(Service, Mutex<State>)| {
            let running = state.lock().unwrap().pid.is_some();
            let ready = running && service.ready.is_none_or(accepts);
            let state = state.lock().unwrap();
            Vital {
                name: service.name.clone(),
                running,
                ready,
                restarts: state.restarts,
                exit: state.exit,
            }
        };
        self.services.iter().map(one).collect()
    }
}
/// A fresh writable layer for each service.
pub fn scratch(services: &[Service]) -> io::Result<()> {
    clear_scratch()?;
    for service in services {
        for part in ["upper", "work"] {
            fs::create_dir_all(format!("/disk/scratch/{}/{part}", service.name))?;
        }
    }
    Ok(())
}
pub fn clear_scratch() -> io::Result<()> {
    if Path::new("/disk/scratch").exists() {
        fs::remove_dir_all("/disk/scratch")?;
    }
    Ok(())
}

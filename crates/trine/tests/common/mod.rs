//! Runs the real `trine` program.
#![allow(dead_code)] // Each test file uses a part of this.
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::FromRawFd,
        unix::{net::UnixListener, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    thread,
};

/// A folder of its own for each test, removed afterwards.
pub struct Folder(pub PathBuf);
impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // Short, as sockets go below it: on a Mac, the folder for these is a long one already.
        let name = format!(
            "t{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    pub fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path.to_str().unwrap().into()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn trine(socket: &Path, token: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trine"));
    command
        .env_remove("TRINE_KEY")
        .env("HOME", socket.parent().unwrap())
        .env_remove("XDG_CONFIG_HOME")
        .env("TRINE_SOCKET", socket)
        .env("TRINE_TOKEN", token)
        .stdin(Stdio::null());
    command
}
/// Exit code, standard output and standard error.
pub fn said(output: Output) -> (i32, String, String) {
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// An engine that answers each line with what `answer` says.
pub fn fake(socket: &Path, answer: impl Fn(Value) -> Value + Send + 'static) {
    let listener = UnixListener::bind(socket).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let reply = answer(serde_json::from_str(&line).unwrap());
            let _ = writeln!(stream, "{reply}");
        }
    });
}

/// The agent that Trine woke, as a client of `trine woken-tools`.
pub struct Woken {
    child: Child,
    write: ChildStdin,
    read: BufReader<ChildStdout>,
    next: u64,
}
impl Woken {
    pub fn start(mut command: Command) -> Self {
        let mut child = command
            .arg("woken-tools")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            write: child.stdin.take().unwrap(),
            read: BufReader::new(child.stdout.take().unwrap()),
            child,
            next: 1,
        }
    }
    pub fn send(&mut self, message: &Value) {
        writeln!(self.write, "{message}").unwrap();
    }
    pub fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.read.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    /// The whole response.
    pub fn ask(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let answer = self.receive();
        assert_eq!(answer["id"], id);
        answer
    }
    /// Whether it is an error, and its text.
    pub fn call(&mut self, tool: &str, arguments: Value) -> (bool, String) {
        let answer = self.ask("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &answer["result"];
        (
            result["isError"].as_bool().unwrap(),
            result["content"][0]["text"].as_str().unwrap().into(),
        )
    }
    /// Closes its input. It has to end by itself.
    pub fn end(mut self) {
        drop(self.write);
        assert!(self.child.wait().unwrap().success());
    }
}

/// Runs a command in a terminal of its own and types each answer when its question shows.
/// Gives the exit code and all that was on the screen.
pub fn in_terminal(mut command: Command, answers: &[(&str, &str)]) -> (i32, String) {
    let (mut near, mut far) = (0, 0);
    let none = std::ptr::null_mut();
    // SAFETY: openpty fills in the two numbers. Each is then owned by one `File`.
    let (mut near, far) = unsafe {
        assert_eq!(
            libc::openpty(&mut near, &mut far, none, none.cast(), none.cast()),
            0
        );
        (File::from_raw_fd(near), File::from_raw_fd(far))
    };
    command
        .stdin(far.try_clone().unwrap())
        .stdout(far.try_clone().unwrap())
        .stderr(far);
    // SAFETY: both calls are allowed between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    // It holds the far end too, and reading only ends when nobody does.
    drop(command);
    let mut screen = String::new();
    let mut answers = answers.iter();
    let mut next = answers.next();
    let mut seen = 0;
    let mut buffer = [0; 1024];
    while let Ok(n @ 1..) = near.read(&mut buffer) {
        screen.push_str(&String::from_utf8_lossy(&buffer[..n]));
        if let Some((question, answer)) = next
            && let Some(at) = screen[seen..].find(question)
        {
            seen += at + question.len();
            writeln!(near, "{answer}").unwrap();
            next = answers.next();
        }
    }
    assert!(next.is_none(), "never asked {next:?}: {screen}");
    (child.wait().unwrap().code().unwrap(), screen)
}

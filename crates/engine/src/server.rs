//! The engine's socket: one JSON [`Envelope`] per line, one line back for each.
use crate::engine::{Engine, lock};
use std::{
    collections::HashMap,
    fs::{self, Permissions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use trine_core::{
    api::{Code, Envelope, Failure, Reply},
    paths::Paths,
    relay,
};

/// An app file of 64 KiB, with every character escaped.
const LONGEST: usize = 512 * 1024;
/// How long a caller may take to send a line, and to read an answer.
const PATIENCE: Duration = Duration::from_secs(30);
const CONNECTIONS: usize = 256;
/// One user of the box can't take every connection.
const PER_USER: usize = 64;

pub fn listen(paths: &Paths) -> Result<UnixListener, String> {
    let socket = paths.engine();
    let at = |e: io::Error| format!("{}: {e}", socket.display());
    fs::create_dir_all(&paths.run).map_err(at)?;
    match fs::remove_file(&socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(at(e)),
        _ => {}
    }
    let listener = UnixListener::bind(&socket).map_err(at)?;
    // Anyone on the box may connect. The token decides what they may do.
    fs::set_permissions(&socket, Permissions::from_mode(0o666)).map_err(at)?;
    Ok(listener)
}

pub fn serve(engine: &Arc<Engine>, listener: &UnixListener) {
    let open: Arc<Mutex<HashMap<u32, usize>>> = Arc::default();
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else {
            // Out of file descriptors, most likely. Others will finish.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let user = user_of(&stream);
        let _ = stream.set_write_timeout(Some(PATIENCE));
        let full = {
            let mut open = lock(&open);
            let full = open.values().sum::<usize>() >= CONNECTIONS
                || open.get(&user).is_some_and(|n| *n >= PER_USER);
            if !full {
                *open.entry(user).or_default() += 1;
            }
            full
        };
        if full {
            let busy = refusal(Code::Busy, "Too many connections. Try again in a moment.");
            let _ = send(&mut stream, &busy);
            continue;
        }
        let engine = engine.clone();
        let place = Place {
            open: open.clone(),
            user,
        };
        // Without a thread the connection just closes.
        let _ = std::thread::Builder::new().spawn(move || talk(&engine, &mut stream, &place));
    }
}
/// A connection's place in the count.
struct Place {
    open: Arc<Mutex<HashMap<u32, usize>>>,
    user: u32,
}
impl Drop for Place {
    fn drop(&mut self) {
        let mut open = lock(&self.open);
        if let Some(count) = open.get_mut(&self.user) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.user);
            }
        }
    }
}
/// The user of whoever is at the other end.
#[cfg(target_os = "macos")]
fn user_of(stream: &UnixStream) -> u32 {
    let (mut user, mut group) = (u32::MAX, 0);
    // SAFETY: the descriptor is open, and both are there to be written to.
    unsafe { libc::getpeereid(stream.as_raw_fd(), &raw mut user, &raw mut group) };
    user
}
#[cfg(target_os = "linux")]
fn user_of(stream: &UnixStream) -> u32 {
    let mut peer = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: 0,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the buffer and its size belong together, and the descriptor is open.
    unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &raw mut size,
        )
    };
    peer.uid
}
fn refusal(code: Code, message: &str) -> Reply {
    Reply::Error(Failure {
        code,
        message: message.into(),
    })
}
fn send(stream: &mut UnixStream, reply: &Reply) -> io::Result<()> {
    let mut line = serde_json::to_vec(reply)?;
    line.push(b'\n');
    stream.write_all(&line)
}
fn talk(engine: &Arc<Engine>, stream: &mut UnixStream, place: &Place) -> io::Result<()> {
    let mut rest = vec![];
    while let Some(line) = next_line(stream, &mut rest)? {
        if line.len() > LONGEST {
            return send(stream, &refusal(Code::Invalid, "That request is too long."));
        }
        let reply = match serde_json::from_slice::<Envelope>(&line) {
            Ok(envelope) => catch_unwind(AssertUnwindSafe(|| engine.handle(envelope, place.user)))
                .unwrap_or_else(|_| {
                    refusal(
                        Code::Internal,
                        "Trine has a bug here. The engine's log says more.",
                    )
                }),
            Err(e) => refusal(
                Code::Invalid,
                &format!("That isn't a request Trine knows: {e}"),
            ),
        };
        send(stream, &reply)?;
    }
    Ok(())
}
/// The next line without its end. `rest` keeps what came after it. `None` at the end.
fn next_line(stream: &mut UnixStream, rest: &mut Vec<u8>) -> io::Result<Option<Vec<u8>>> {
    let deadline = Instant::now() + PATIENCE;
    let mut from = 0;
    loop {
        if let Some(end) = rest[from..].iter().position(|b| *b == b'\n') {
            let after = rest.split_off(from + end + 1);
            let mut line = std::mem::replace(rest, after);
            line.pop();
            return Ok(Some(line));
        }
        if rest.len() > LONGEST {
            return Ok(Some(std::mem::take(rest)));
        }
        from = rest.len();
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        relay::limited(stream.set_read_timeout(Some(left)))?;
        let mut buffer = [0; 16384];
        match stream.read(&mut buffer)? {
            0 => return Ok(None),
            n => rest.extend_from_slice(&buffer[..n]),
        }
    }
}

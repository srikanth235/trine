//! Sends requests to the engine: over its socket on the box itself, or through the door from a paired
//! device.
use std::{
    env, fs,
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use trine_core::{
    api::{Change, Code, Envelope, Failure, Reply, Request, State, Step},
    manifest::is_name,
    paths::Paths,
};
use trine_door::{Key, LEFT_OPEN, Link};

pub type Result<T> = std::result::Result<T, Failure>;

#[derive(Clone)]
pub struct Client {
    way: Way,
    /// Not the owner in their own terminal. It is told how to get in, when it isn't.
    pub is_agent: bool,
}
#[derive(Clone)]
enum Way {
    Socket { path: PathBuf, token: String },
    Door(Arc<Link>),
}
/// Where an agent runs, as its owner sees it.
#[derive(PartialEq)]
pub enum At {
    Server,
    /// `trine connect` opens the dashboard there.
    PairedComputer,
    /// In a chat or a cloud session, on a computer that the owner doesn't sit at.
    Elsewhere,
}
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });

pub fn internal(message: String) -> Failure {
    Failure {
        code: Code::Internal,
        message,
    }
}
pub fn unexpected() -> Failure {
    internal(
        "Trine gave an answer that this command doesn't know. Are both the same version?".into(),
    )
}
fn set(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

/// Where Trine is, seen from here.
pub enum Home {
    /// On this computer, with the engine's socket.
    Here(PathBuf),
    /// Elsewhere. The key is from the variable TRINE_KEY, or from the file of `trine join`.
    Paired(Key),
    Nowhere,
}
impl Home {
    pub fn find() -> Result<Self> {
        if let Some(socket) = set("TRINE_SOCKET") {
            return Ok(Self::Here(socket.into()));
        }
        if let Some(key) = set("TRINE_KEY") {
            let key: Key = key.parse().map_err(|()| {
                internal("TRINE_KEY isn't the whole key of a Trine server. Copy it again.".into())
            })?;
            if key.is_code() {
                return Err(internal(
                    "TRINE_KEY holds a code, which pairs one computer, once. For cloud sessions, the owner makes a key on the server: trine pair NAME --cloud --owner.".into(),
                ));
            }
            return Ok(Self::Paired(key));
        }
        let paths = Paths::default();
        // A local selection must not fall through to a different paired server
        // just because its engine is temporarily down.
        if set("TRINE_DATA_DIR").is_some() || set("TRINE_RUN_DIR").is_some() || local_engine(&paths)
        {
            return Ok(Self::Here(paths.engine()));
        }
        let Some(file) = key_file() else {
            return Ok(Self::Nowhere);
        };
        let failed = |why: &str| internal(format!("{}: {why}", file.display()));
        let key = match private_text(&file) {
            Ok(text) => text.parse(),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::Nowhere),
            Err(e) => return Err(failed(&e.to_string())),
        };
        key.map(Self::Paired)
            .map_err(|()| failed("This isn't a key any more. Delete the file and pair again."))
    }
}
fn local_engine(paths: &Paths) -> bool {
    paths.programs.join("trine-runner").is_file()
        || fs::symlink_metadata(paths.engine())
            .is_ok_and(|m| m.file_type().is_socket() && trusted(m.uid()))
}

fn trusted(uid: u32) -> bool {
    uid == 0 || uid == unsafe { libc::geteuid() }
}

pub(crate) fn private_text(path: &Path) -> io::Result<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || !trusted(meta.uid()) {
        return Err(io::Error::other(
            "Expected a private file owned by this user.",
        ));
    }
    if open_to_others(path, meta.uid(), meta.mode()) {
        return Err(io::Error::other(format!(
            "Others can read this key. Run: chmod 600 {}",
            path.display()
        )));
    }
    let mut text = String::new();
    if file.take(4097).read_to_string(&mut text)? > 4096 {
        return Err(io::Error::other("This key file is too large."));
    }
    Ok(text)
}
/// systemd lets the user of a service read its credentials with an ACL. That shows as a group which
/// may read. Nobody else gets into the folder.
fn open_to_others(path: &Path, owner: u32, mode: u32) -> bool {
    let credential = owner == 0 && path.starts_with("/run/credentials");
    mode & if credential { 0o037 } else { 0o077 } != 0
}
/// This computer's own key, once it is paired.
pub fn key_file() -> Option<PathBuf> {
    set("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(set("HOME")?).join(".config")))
        .map(|dir| dir.join("trine/key"))
}
pub fn not_paired() -> Failure {
    Failure {
        code: Code::SignIn,
        message: format!(
            "This computer isn't paired with a Trine server yet. {}",
            HOW_TO_PAIR
        ),
    }
}
const HOW_TO_PAIR: &str = "A chat in the Claude, ChatGPT or Grok app gets in with the message that the owner copies in Trine's dashboard under Agents. Another computer needs a code from the server: trine pair NAME --owner. With the code, run `trine join CODE` here. For cloud sessions they get a key instead, with --cloud, for the variable TRINE_KEY in the settings of their environment.";
/// The connection, which later requests of this process use too.
pub fn link(key: Key) -> Result<Arc<Link>> {
    static LAST: Mutex<Option<(String, Arc<Link>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let text = key.to_string();
    if let Some((of, link)) = last.as_ref()
        && *of == text
    {
        return Ok(link.clone());
    }
    let link = Arc::new(Link::new(key)?);
    *last = Some((text, link.clone()));
    Ok(link)
}

impl Client {
    pub fn at(path: PathBuf) -> Self {
        let token = String::new();
        Self {
            way: Way::Socket { path, token },
            is_agent: false,
        }
    }
    /// Without a token, for the owner to sign in. They only do that on the box itself: no password
    /// goes through the door.
    pub fn here() -> Result<Self> {
        match Home::find()? {
            Home::Here(socket) => Ok(Self::at(socket)),
            Home::Paired(_) => Err(internal(
                "This needs your password, which stays between you and the server. Do it there, or in the dashboard: `trine connect` opens it from here.".into(),
            )),
            Home::Nowhere => Err(not_paired()),
        }
    }
    /// On the box itself the engine knows the caller by the user it runs as, unless Trine started it.
    pub fn agent() -> Result<Self> {
        let way = match Home::find()? {
            Home::Here(path) => {
                let token = token()?;
                Way::Socket { path, token }
            }
            Home::Paired(key) => Way::Door(link(key)?),
            Home::Nowhere => return Err(not_paired()),
        };
        Ok(Self {
            way,
            is_agent: true,
        })
    }
    /// The same place, for whoever has this token.
    pub fn with(mut self, new: String) -> Self {
        if let Way::Socket { token, .. } = &mut self.way {
            *token = new;
        }
        self
    }
    /// A refusal is an error here, not a reply.
    pub fn send(&self, request: Request) -> Result<Reply> {
        let answer = match &self.way {
            Way::Socket { path, token } => over_socket(path, token, request),
            Way::Door(link) => link.ask(name(), request),
        };
        let answer = answer.and_then(|text| match serde_json::from_str(&text) {
            Ok(Reply::Error(failure)) => Err(failure),
            Ok(reply) => Ok(reply),
            Err(_) => Err(unexpected()),
        });
        answer.map_err(|mut failure| {
            if self.is_agent && failure.code == Code::SignIn {
                failure.message = format!("{} {}", failure.message, self.how_to_get_in());
            }
            failure
        })
    }
    fn how_to_get_in(&self) -> &'static str {
        match self.way {
            Way::Socket { .. } => HOW_TO_BE_LET_IN,
            Way::Door(_) if set("TRINE_KEY").is_some() => {
                "The owner makes a new key on the server, with `trine pair NAME --cloud --owner`, and puts it in TRINE_KEY in the settings of this environment."
            }
            Way::Door(_) => HOW_TO_PAIR,
        }
    }

    /// What opens from where the owner reads this, of the pages at `localhost`.
    pub fn runs_at(&self) -> At {
        match &self.way {
            Way::Socket { .. } => At::Server,
            Way::Door(link) => match link.welcome() {
                Ok(welcome) if !welcome.chat && welcome.port.is_some() => At::PairedComputer,
                _ => At::Elsewhere,
            },
        }
    }

    pub fn change(&self, id: u64) -> Result<Change> {
        self.expect_change(Request::Change { id })
    }
    pub fn expect_change(&self, request: Request) -> Result<Change> {
        match self.send(request)? {
            Reply::Change(change) => Ok(change),
            _ => Err(unexpected()),
        }
    }
    /// Answers once anything is different from when the number was `since`, or after a few seconds.
    fn news(&self, since: u64) -> Result<u64> {
        match self.send(Request::News { since })? {
            Reply::News { since } => Ok(since),
            _ => Err(unexpected()),
        }
    }
    /// Waits until the change is final, waits for the owner, or `limit` has passed.
    /// Each step is told once, as it happens.
    pub fn follow(
        &self,
        mut change: Change,
        limit: Duration,
        mut tell: impl FnMut(&Step),
    ) -> Result<Change> {
        let end = Instant::now() + limit;
        let mut told = 0;
        let mut news = 0;
        loop {
            for step in change.steps.iter().skip(told) {
                tell(step);
            }
            told = change.steps.len();
            if change.state != State::Running || Instant::now() >= end {
                return Ok(change);
            }
            // Learnt before the change is read, so that nothing is missed in between.
            news = self.news(news)?;
            change = self.change(change.id)?;
        }
    }
}

/// Check the connected peer, even for explicitly supplied paths. The service
/// runs as root on an installed box and as the caller in a development tree.
#[cfg(target_os = "linux")]
pub(crate) fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the socket is live and the buffer size matches the struct.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &raw mut len,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if len as usize != size_of::<libc::ucred>() {
        return Err(io::Error::other("Missing socket credentials."));
    }
    Ok(peer.uid)
}
#[cfg(target_os = "macos")]
pub(crate) fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (u32::MAX, 0);
    // SAFETY: the socket is live and both output values are writable.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &raw mut uid, &raw mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

fn over_socket(path: &Path, token: &str, request: Request) -> Result<String> {
    let away = |e: std::io::Error| {
        internal(format!(
            "Can't reach Trine at {}: {e}. Is it running here? `trine doctor` tells.",
            path.display()
        ))
    };
    let mut stream = UnixStream::connect(path).map_err(away)?;
    if !trusted(peer_uid(&stream).map_err(away)?) {
        return Err(internal(format!(
            "Refusing to send credentials. An unexpected user runs the service at {}.",
            path.display()
        )));
    }
    stream.set_read_timeout(Some(PATIENCE)).map_err(away)?;
    stream.set_write_timeout(Some(PATIENCE)).map_err(away)?;
    let mut line = serde_json::to_string(&Envelope {
        token: token.into(),
        agent: (!matches!(request, Request::RecoverOwner { .. })).then(name),
        request,
    })
    .expect("requests are plain data");
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(away)?;
    let mut reply = String::new();
    match BufReader::new(stream).read_line(&mut reply) {
        Ok(0) => Err(internal(format!(
            "Trine stopped before it answered. {LEFT_OPEN}"
        ))),
        Ok(_) => Ok(reply),
        Err(e) if e.kind() == ErrorKind::WouldBlock => Err(internal(format!(
            "Trine didn't answer within {} seconds, so the box may be very busy. {LEFT_OPEN}",
            PATIENCE.as_secs()
        ))),
        Err(e) => Err(away(e)),
    }
}

static NAME: OnceLock<String> = OnceLock::new();
/// What this agent is called in Trine's record.
pub fn call_me(name: &str) {
    let _ = NAME.set(name.into());
}
/// In a shell, some agents say who they are.
fn name() -> String {
    NAME.get().cloned().unwrap_or_else(|| {
        if set("CLAUDECODE").is_some() {
            return "claude".into();
        }
        set("AI_AGENT")
            .filter(|n| is_name(n))
            .unwrap_or("shell".into())
    })
}
/// Empty when there is none.
fn token() -> Result<String> {
    if let Some(token) = set("TRINE_TOKEN") {
        return Ok(token);
    }
    // The agent that Trine woke gets its token this way.
    let Some(file) = set("TRINE_TOKEN_FILE") else {
        return Ok(String::new());
    };
    match private_text(Path::new(&file)) {
        Ok(token) if token.trim().is_empty() => {
            Err(internal(format!("{file}: The token is empty.")))
        }
        Ok(token) => Ok(token.trim().into()),
        Err(e) => Err(internal(format!("{file}: {e}"))),
    }
}
/// For the agents of a user of the box itself.
pub const HOW_TO_BE_LET_IN: &str =
    "The owner lets this user's agents in once, in a terminal: trine connect-agents";

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, thread};

    #[test]
    fn old_files_do_not_hide_a_saved_pairing() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Paths::inside(dir.path());
        paths.programs = dir.path().join("lib");
        fs::create_dir_all(&paths.state).unwrap();
        fs::create_dir_all(&paths.run).unwrap();
        fs::write(paths.pid(), "123").unwrap();
        fs::write(paths.state.join("trine.db"), "").unwrap();
        fs::write(paths.engine(), "").unwrap();
        assert!(!local_engine(&paths));
        fs::remove_file(paths.engine()).unwrap();
        let _socket = UnixListener::bind(paths.engine()).unwrap();
        assert!(local_engine(&paths));
    }

    #[test]
    fn private_keys_are_single_owned_files() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        fs::write(&file, "sample").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            private_text(&file)
                .unwrap_err()
                .to_string()
                .contains("chmod 600")
        );
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(private_text(&file).unwrap(), "sample");
        let alias = dir.path().join("link");
        symlink(&file, &alias).unwrap();
        assert!(private_text(&alias).is_err());
        fs::hard_link(&file, dir.path().join("copy")).unwrap();
        assert!(private_text(&file).is_err());
    }

    #[test]
    fn a_credential_from_systemd_is_private() {
        let token = Path::new("/run/credentials/trine-wake.service/trine-token");
        assert!(!open_to_others(token, 0, 0o100_440));
        assert!(!open_to_others(token, 1000, 0o100_400));
        assert!(open_to_others(token, 0, 0o100_444));
        assert!(open_to_others(token, 1000, 0o100_440));
        assert!(open_to_others(Path::new("/etc/key"), 0, 0o100_440));
    }

    #[test]
    fn the_peer_is_checked_before_sending_a_secret() {
        let (stream, _other) = UnixStream::pair().unwrap();
        assert_eq!(peer_uid(&stream).unwrap(), unsafe { libc::geteuid() });
        assert!(trusted(peer_uid(&stream).unwrap()));
        assert!(trusted(0));
        assert!(!trusted(u32::MAX));
    }

    fn said(client: Client) -> String {
        client.send(Request::Status).unwrap_err().message
    }

    #[test]
    fn no_answer_is_told_from_nobody_there() {
        let path = env::temp_dir().join(format!("trine-door-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        assert!(said(Client::at(path.clone())).starts_with("Can't reach Trine"));

        let door = UnixListener::bind(&path).unwrap();
        let busy = said(Client::at(path.clone()));
        assert!(busy.starts_with("Trine didn't answer within"), "{busy}");
        let stops = thread::spawn(move || {
            for visitor in door.incoming().take(2) {
                let _ = BufReader::new(visitor.unwrap()).read_line(&mut String::new());
            }
        });
        let gone = said(Client::at(path.clone()));
        assert!(gone.starts_with("Trine stopped before"), "{gone}");
        stops.join().unwrap();
        fs::remove_file(&path).unwrap();
    }
}

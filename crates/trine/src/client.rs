//! Sends requests to the engine: over its socket on the box itself, or over HTTP from elsewhere.
use std::{
    env, fs,
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use trine_core::{
    api::{Change, Code, Envelope, Failure, Reply, Request, State, Step},
    manifest::is_name,
    paths::Paths,
};

pub type Result<T> = std::result::Result<T, Failure>;

#[derive(Clone)]
pub struct Client {
    way: Way,
    token: String,
    /// It is told how to get in, when it isn't.
    is_agent: bool,
}
#[derive(Clone)]
enum Way {
    Socket(PathBuf),
    Http(String),
}
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// It had been sent, so asking again could do it twice.
const LEFT_OPEN: &str = "What was asked may still have been done: look at `trine status` and `trine changes` before asking again.";

pub fn internal(message: String) -> Failure {
    Failure {
        code: Code::Internal,
        message,
    }
}
fn no_answer() -> Failure {
    internal(format!(
        "Trine didn't answer within {} seconds, so the box may be very busy. {LEFT_OPEN}",
        PATIENCE.as_secs()
    ))
}
pub fn unexpected() -> Failure {
    internal(
        "Trine gave an answer that this command doesn't know. Are both the same version?".into(),
    )
}
fn set(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

impl Client {
    /// Without a token, for signing in.
    pub fn nobody() -> Self {
        let Some(url) = set("TRINE_URL") else {
            let socket = set("TRINE_SOCKET").map(PathBuf::from);
            return Self::at(socket.unwrap_or_else(|| Paths::default().engine()));
        };
        Self {
            way: Way::Http(url.trim_end_matches('/').into()),
            token: String::new(),
            is_agent: false,
        }
    }
    pub fn at(socket: PathBuf) -> Self {
        Self {
            way: Way::Socket(socket),
            token: String::new(),
            is_agent: false,
        }
    }
    /// On the box itself, the engine knows the caller by the user it runs as. The saved token is
    /// for elsewhere.
    pub fn agent() -> Result<Self> {
        let client = Self::nobody();
        let elsewhere = matches!(client.way, Way::Http(_));
        Ok(Self {
            is_agent: true,
            token: token(elsewhere)?,
            ..client
        })
    }
    pub fn is_elsewhere(&self) -> bool {
        matches!(self.way, Way::Http(_))
    }
    pub fn with(mut self, token: String) -> Self {
        self.token = token;
        self
    }
    /// A refusal is an error here, not a reply.
    pub fn send(&self, request: Request) -> Result<Reply> {
        let text = match &self.way {
            Way::Socket(path) => self.over_socket(path, request),
            Way::Http(url) => self.over_http(url, request),
        }?;
        match serde_json::from_str(&text) {
            Ok(Reply::Error(mut failure)) => {
                if self.is_agent && failure.code == Code::SignIn {
                    failure.message = format!("{} {}", failure.message, how_to_get_in());
                }
                Err(failure)
            }
            Ok(reply) => Ok(reply),
            Err(_) => Err(unexpected()),
        }
    }
    fn over_socket(&self, path: &PathBuf, request: Request) -> Result<String> {
        let away = |e: std::io::Error| {
            internal(format!(
                "Can't reach Trine at {}: {e}. Is it running here? `systemctl status 'trine*'` tells. From another computer, set TRINE_URL to the dashboard's address.",
                path.display()
            ))
        };
        let mut stream = UnixStream::connect(path).map_err(away)?;
        stream.set_read_timeout(Some(PATIENCE)).map_err(away)?;
        let mut line = serde_json::to_string(&Envelope {
            token: self.token.clone(),
            agent: Some(name()),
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
            Err(e) if e.kind() == ErrorKind::WouldBlock => Err(no_answer()),
            Err(e) => Err(away(e)),
        }
    }
    fn over_http(&self, url: &str, request: Request) -> Result<String> {
        let away = |e: ureq::Error| match e {
            ureq::Error::Timeout(ureq::Timeout::Global) => no_answer(),
            e => internal(format!(
                "Can't reach Trine at {url}: {e}. Check TRINE_URL, and that the box is on."
            )),
        };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(PATIENCE))
            // Errors have a reply in the body too.
            .http_status_as_error(false)
            // A redirect could take the token to another place.
            .max_redirects(0)
            .build()
            .into();
        let body = serde_json::to_string(&request).expect("requests are plain data");
        let mut post = agent
            .post(format!("{url}/api"))
            .header("Content-Type", "application/json");
        if !self.token.is_empty() {
            post = post.header("Authorization", format!("Bearer {}", self.token));
        }
        post.send(body)
            .and_then(|mut reply| {
                // An app file and long logs fit; the default is less than Trine sends.
                reply
                    .body_mut()
                    .with_config()
                    .limit(32 << 20)
                    .read_to_string()
            })
            .map_err(away)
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

pub fn token_file() -> Option<PathBuf> {
    set("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(set("HOME")?).join(".config")))
        .map(|dir| dir.join("trine/token"))
}
static NAME: OnceLock<String> = OnceLock::new();
/// What this agent is called in Trine's record, from `trine mcp --as NAME`.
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
fn token(elsewhere: bool) -> Result<String> {
    if let Some(token) = set("TRINE_TOKEN") {
        return Ok(token);
    }
    // The agent that Trine woke gets its token this way.
    if let Some(file) = set("TRINE_TOKEN_FILE") {
        return match fs::read_to_string(&file) {
            Ok(token) => Ok(token.trim().into()),
            Err(e) => Err(internal(format!("{file}: {e}"))),
        };
    }
    let Some(path) = token_file().filter(|_| elsewhere) else {
        return Ok(String::new());
    };
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(internal(format!("{}: {e}", path.display()))),
    };
    if fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
        eprintln!(
            "Warning: others can read your token. Run: chmod 600 {}",
            path.display()
        );
    }
    Ok(text.trim().into())
}

/// What to do when the engine doesn't know the caller.
pub fn how_to_get_in() -> &'static str {
    if Client::nobody().is_elsewhere() {
        "An agent on another computer needs a token. The owner makes one there with: trine add-agent NAME --owner --save"
    } else {
        "The owner lets this user's agents in once, in a terminal: trine connect-agents"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, os::unix::net::UnixListener, thread};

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

        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let elsewhere = Client {
            way: Way::Http(format!("http://{}", door.local_addr().unwrap())),
            token: String::new(),
            is_agent: false,
        };
        let busy = said(elsewhere.clone());
        assert!(busy.starts_with("Trine didn't answer within"), "{busy}");
        drop(door);
        assert!(said(elsewhere).starts_with("Can't reach Trine"));
    }
}

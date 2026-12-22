//! What the engine does beyond the box's apps: it starts an agent and sends a message. Everything
//! real is in this file. Tests use something else.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::Duration,
};
use trine_core::{paths::Paths, wake::Job};

pub(crate) struct Message {
    pub title: String,
    pub body: String,
    /// The dashboard's page about it.
    pub link: String,
}

pub(crate) trait Outside: Send + Sync + 'static {
    /// Starts `trine woken` with the job, as `user`, with the token in the file `token`.
    fn start(&self, user: &str, job: &Job, token: &Path) -> Result<(), String>;
    /// Whether the last one started still runs.
    fn running(&self) -> bool;
    /// An error says nothing of the address, which may be a secret.
    fn send(&self, url: &str, message: &Message) -> Result<(), String> {
        post(url, message)
    }
}

const UNIT: &str = "trine-wake.service";
/// A run ends after this long, whatever it is doing.
const LIMIT: &str = "15min";

/// A transient unit of its own, so that there is only ever one, it has limits, its output is in the
/// journal, and it outlives a restart of the engine.
pub(crate) struct Systemd;
impl Outside for Systemd {
    fn start(&self, user: &str, job: &Job, token: &Path) -> Result<(), String> {
        let home = home(user)?;
        let program = std::env::current_exe().map_err(|e| format!("Where is `trine`: {e}"))?;
        let job = serde_json::to_string(job).map_err(|e| e.to_string())?;
        let out = Command::new("systemd-run")
            .args(["--unit", UNIT, "--uid", user, "--collect", "--quiet"])
            .arg("--description=The agent that Trine woke")
            .args([
                "--property=Type=exec",
                &format!("--property=RuntimeMaxSec={LIMIT}"),
                "--property=MemoryMax=2G",
                "--property=CPUQuota=200%",
                "--property=TasksMax=512",
                // No `sudo`, whatever the user may otherwise do.
                "--property=NoNewPrivileges=yes",
                "--property=PrivateTmp=yes",
                "--property=ProtectSystem=full",
            ])
            .arg(format!(
                "--property=LoadCredential=trine-token:{}",
                token.display()
            ))
            .arg(format!("--setenv=HOME={}", home.display()))
            .arg("--")
            .arg(program)
            .args(["woken", &job])
            .output()
            .map_err(|e| format!("`systemd-run`: {e}"))?;
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr);
            return Err(format!("`systemd-run` refused: {}", why.trim()));
        }
        Ok(())
    }
    fn running(&self) -> bool {
        Command::new("systemctl")
            .args(["is-active", UNIT])
            .output()
            .is_ok_and(|out| {
                let state = String::from_utf8_lossy(&out.stdout);
                matches!(state.trim(), "active" | "activating" | "deactivating")
            })
    }
}
/// The home folder of an ordinary user. Root is refused, under any name.
fn home(user: &str) -> Result<PathBuf, String> {
    let name = std::ffi::CString::new(user).map_err(|_| "That is no user's name.")?;
    let mut buffer = vec![0; 16384];
    // SAFETY: the struct is plain data, and the pointers in it point into `buffer`, which outlives
    // their use.
    unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        libc::getpwnam_r(
            name.as_ptr(),
            &raw mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut found,
        );
        if found.is_null() {
            return Err(format!("There is no user \"{user}\" on this box."));
        }
        if entry.pw_uid == 0 {
            return Err("The agent may not run as root. Set `wake.user` to another user.".into());
        }
        let home = std::ffi::CStr::from_ptr(entry.pw_dir);
        Ok(PathBuf::from(home.to_string_lossy().into_owned()))
    }
}

/// For `trine dev`: a plain process of whoever runs it.
pub(crate) struct Process {
    socket: PathBuf,
    child: Mutex<Option<Child>>,
}
impl Process {
    pub fn new(paths: &Paths) -> Self {
        Self {
            socket: paths.engine(),
            child: Mutex::default(),
        }
    }
}
impl Outside for Process {
    fn start(&self, _user: &str, job: &Job, token: &Path) -> Result<(), String> {
        let program = std::env::current_exe().map_err(|e| format!("Where is `trine`: {e}"))?;
        let job = serde_json::to_string(job).map_err(|e| e.to_string())?;
        let token = fs::canonicalize(token).map_err(|e| format!("The token: {e}"))?;
        let child = Command::new(program)
            .args(["woken", &job])
            .env("TRINE_SOCKET", &self.socket)
            .env("TRINE_TOKEN_FILE", token)
            .env_remove("TRINE_URL")
            .env_remove("TRINE_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        *crate::engine::lock(&self.child) = Some(child);
        Ok(())
    }
    fn running(&self) -> bool {
        let mut child = crate::engine::lock(&self.child);
        child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
}

/// A plain POST, as ntfy takes it. Other services that take a webhook get the text as the body.
fn post(url: &str, message: &Message) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .max_redirects(0)
        .build()
        .into();
    let sent = agent
        .post(url)
        .header("Title", &message.title)
        .header("Click", &message.link)
        .header("Content-Type", "text/plain; charset=utf-8")
        .send(message.body.as_str());
    match sent {
        // A redirect wasn't followed, so nothing arrived.
        Ok(reply) if reply.status().is_success() => Ok(()),
        Ok(reply) => Err(format!("The server answered {}.", reply.status().as_u16())),
        Err(ureq::Error::StatusCode(code)) => Err(format!("The server answered {code}.")),
        Err(_) => {
            Err("There was no answer. Check the address for messages and the box's network.".into())
        }
    }
}

//! What the engine does beyond the box's apps: it starts an agent. Everything real is here. Tests
//! use something else.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
};
use trine_core::{paths::Paths, wake::Job};

pub(crate) trait Outside: Send + Sync + 'static {
    /// Starts `trine woken` with the job, as `user`, with the token in the file `token`.
    fn start(&self, user: &str, job: &Job, token: &Path) -> Result<(), String>;
    /// Whether the last one started still runs.
    fn running(&self) -> bool;
}

#[cfg(target_os = "linux")]
#[path = "outside/linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "outside/mac.rs"]
mod system;
pub(crate) use system::System;

fn trine() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("Where is `trine`: {e}"))
}
/// The user, primary group and home of an ordinary user. Root is refused, under any name.
fn person(user: &str) -> Result<(u32, u32, PathBuf), String> {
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
        if entry.pw_uid == 0 || entry.pw_gid == 0 {
            return Err("The agent may not run as root. Set `wake.user` to another user.".into());
        }
        let home = std::ffi::CStr::from_ptr(entry.pw_dir);
        Ok((
            entry.pw_uid,
            entry.pw_gid,
            home.to_string_lossy().into_owned().into(),
        ))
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
        let job = serde_json::to_string(job).map_err(|e| e.to_string())?;
        let token = fs::canonicalize(token).map_err(|e| format!("The token: {e}"))?;
        let child = Command::new(trine()?)
            .args(["woken", &job])
            .env("TRINE_SOCKET", &self.socket)
            .env("TRINE_TOKEN_FILE", token)
            .env_remove("TRINE_KEY")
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

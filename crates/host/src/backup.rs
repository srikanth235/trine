//! Backups with restic. It stands alone, so that the real machine and `trine dev` share it.
//!
//! The password goes to restic through a pipe, never as an argument. The address and its
//! credentials go through the environment, which only root can read.
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File},
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{fs::DirBuilderExt, fs::MetadataExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use trine_core::host::{Repository, Result, Snapshot};

/// The name restic writes down as the machine, so that a new box carries on where the old one was.
const HOST: &str = "trine";

/// How long restic may go on trying a place that doesn't answer, instead of its own 15 minutes: when
/// someone waits to hear whether it is there, and while much is being sent or fetched.
const SOON: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });
const PATIENT: Duration = Duration::from_secs(300);

/// `work` is a folder of Trine's own on the disk that holds the apps.
pub struct Restic<'a> {
    pub to: &'a Repository,
    pub work: &'a Path,
    /// Whether restic gives way to everything else, as it should on a server with apps.
    pub gentle: bool,
}

impl Restic<'_> {
    /// Makes the repository if there is none and removes stale locks. `data` is the folder that
    /// holds the apps: a local repository has to be on another disk than it, and than the system.
    pub fn open(&self, data: Option<&Path>) -> Result {
        if let Some(data) = data {
            on_another_disk(&self.to.to, &[data, Path::new("/")])?;
        }
        match self.run(&["unlock"], SOON, &|_| {}) {
            Ok(_) => Ok(()),
            Err(e) if e.wrong_password() || e.trouble.is_some() => Err(e.say(self)),
            // There is none, or it can't be used. `init` never replaces one.
            Err(_) => self
                .run(&["init"], SOON, &|_| {})
                .map(drop)
                .map_err(|e| e.say(self)),
        }
    }

    /// Stores `record`, and with it the disk in the file `disk`. `name` says whose it is. The disk
    /// file is only read. Gives the backup's id.
    pub fn save(
        &self,
        name: Option<&str>,
        at: i64,
        disk: Option<&Path>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        // The same folder each time, so that restic reads only what changed.
        let stage = self.folder("stage")?.join(name.unwrap_or("box"));
        let _ = fs::remove_dir_all(&stage);
        let made = (|| {
            private(&stage)?;
            write_private(&stage.join("record.json"), record.as_bytes())?;
            if let Some(disk) = disk {
                let here = stage.join("disk");
                fs::hard_link(disk, &here)
                    .or_else(|_| fs::copy(disk, &here).map(drop))
                    .map_err(|e| format!("The copy can't be read: {e}"))?;
            }
            let name = match name {
                Some(app) => format!("app={app}"),
                None => "box".into(),
            };
            let stage = stage.to_str().ok_or("Trine's folder has an odd name.")?;
            let at = format!("at={at}");
            let args = [
                "backup", "--json", "--host", HOST, "--tag", "trine", "--tag", &name, "--tag", &at,
                stage,
            ];
            let mut id = None;
            let said = self.run(&args, PATIENT, &|heard| match heard {
                Heard::Line(line) => {
                    let line: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
                    if let Some(done) = line["percent_done"].as_f64() {
                        progress(&format!("{:.0}%", done * 100.0));
                    }
                }
                Heard::Trouble(why) => {
                    let why = hide(self.to, why);
                    progress(&format!("it doesn't get through ({why}), trying again"));
                }
            });
            for line in said.map_err(|e| e.say(self))?.lines() {
                let line: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
                if line["message_type"] == "summary" {
                    id = line["snapshot_id"].as_str().map(String::from);
                }
            }
            id.ok_or_else(|| "restic didn't say that the backup was stored.".to_owned())
        })();
        let _ = fs::remove_dir_all(&stage);
        made
    }

    pub fn list(&self) -> Result<Vec<Snapshot>> {
        let text = self
            .run(&["snapshots", "--json", "--tag", "trine"], SOON, &|_| {})
            .map_err(|e| e.say(self))?;
        let all: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("restic's list can't be read: {e}"))?;
        Ok(all
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(snapshot)
            .collect())
    }

    /// The folder the backup `id` was made from.
    fn made_from(&self, id: &str) -> Result<String> {
        let text = self
            .run(&["snapshots", "--json", id], SOON, &|_| {})
            .map_err(|e| e.say(self))?;
        let all: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        all[0]["paths"][0]
            .as_str()
            .map(String::from)
            .ok_or_else(|| "That backup isn't there any more.".into())
    }

    pub fn record(&self, id: &str) -> Result<String> {
        let path = format!("{}/record.json", self.made_from(id)?);
        self.run(&["dump", id, &path], SOON, &|_| {})
            .map_err(|e| e.say(self))
    }

    /// Writes the disk of the backup `id` to the file `to`. It is there whole, or not at all.
    pub fn fetch(&self, id: &str, to: &Path) -> Result {
        let from = format!("{id}:{}", self.made_from(id)?);
        // Beside `to`, so that the last step is a rename on one disk.
        let part = to.with_extension("part");
        let _ = fs::remove_dir_all(&part);
        let done = private(&part).and_then(|()| {
            let part = part.to_str().ok_or("Trine's folder has an odd name.")?;
            self.run(
                &["restore", &from, "--sparse", "--target", part],
                PATIENT,
                &|_| {},
            )
            .map_err(|e| e.say(self))?;
            let disk = Path::new(part).join("disk");
            let none = |e| format!("The backup has no disk in it: {e}");
            // A link would lead to a file of this box, which would then be taken for the disk.
            if !fs::symlink_metadata(&disk).map_err(none)?.is_file() {
                return Err("The disk in the backup isn't a file.".into());
            }
            fs::rename(disk, to).map_err(none)
        });
        let _ = fs::remove_dir_all(&part);
        done
    }

    pub fn prune(&self, apps: &[Option<String>]) -> Result {
        // Without a tag it would be about all of them.
        if apps.is_empty() {
            return Ok(());
        }
        let tags = apps.iter().map(|app| match app {
            Some(app) => format!("--tag=trine,app={app}"),
            None => "--tag=trine,box".into(),
        });
        let tags: Vec<_> = tags.collect();
        // Each app has a folder of its own in `save`, so each is counted by itself.
        let mut args = vec!["forget", "--prune", "--group-by=paths"];
        args.extend(["--keep-daily=7", "--keep-weekly=4", "--keep-monthly=6"]);
        args.extend(tags.iter().map(String::as_str));
        self.run(&args, PATIENT, &|_| {})
            .map(drop)
            .map_err(|e| e.say(self))
    }

    pub fn forget_app(&self, app: &str) -> Result {
        let all = self.list()?;
        let ids: Vec<_> = all
            .iter()
            .filter(|s| s.app.as_deref() == Some(app))
            .map(|s| s.id.as_str())
            .collect();
        // Without an id it would go by other rules.
        if ids.is_empty() {
            return Ok(());
        }
        let args = [&["forget", "--prune"], &ids[..]].concat();
        self.run(&args, PATIENT, &|_| {})
            .map(drop)
            .map_err(|e| e.say(self))
    }

    pub fn check(&self) -> Result {
        self.run(&["check", "--read-data-subset=5%"], PATIENT, &|_| {})
            .map(drop)
            .map_err(|e| e.say(self))
    }

    fn folder(&self, name: &str) -> Result<PathBuf> {
        let folder = self.work.join(name);
        private(&folder)?;
        Ok(folder)
    }

    /// Gives what restic wrote. `hear` is told of each line as it comes. Ends restic when the place
    /// hasn't answered for as long as `patience`.
    fn run(
        &self,
        args: &[&str],
        patience: Duration,
        hear: &dyn Fn(Heard),
    ) -> std::result::Result<String, Failed> {
        let other = |e: std::io::Error| Failed::new(format!("restic can't be run: {e}"));
        let cache = self.folder("cache").map_err(Failed::new)?;
        let (password, mut write) = pipe().map_err(other)?;
        // Far less than a pipe holds, so this doesn't wait for restic.
        write
            .write_all(self.to.password.as_bytes())
            .map_err(other)?;
        drop(write);
        let fd = password.as_raw_fd();
        let gentle = self.gentle;

        let mut command = Command::new("restic");
        command
            .arg("--cache-dir")
            .arg(&cache)
            .arg("--retry-lock=1m")
            .args(args)
            .env_clear()
            .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
            .env(
                "HOME",
                std::env::var_os("HOME").unwrap_or_else(|| "/root".into()),
            )
            .env("TMPDIR", self.folder("tmp").map_err(Failed::new)?)
            .envs(&self.to.env)
            .env("RESTIC_REPOSITORY", &self.to.to)
            .env("RESTIC_PASSWORD_FILE", format!("/proc/self/fd/{fd}"))
            .env("RESTIC_PROGRESS_FPS", "0.5")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: only system calls that are safe between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // The password's end of the pipe stays open for restic.
                libc::fcntl(fd, libc::F_SETFD, 0);
                if gentle {
                    libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                    // The idle class of disk use.
                    libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
                }
                // It ends with the engine.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                Failed::new("restic isn't installed. Install the restic package.".into())
            }
            _ => other(e),
        })?;
        drop(password);
        // Both are read on the side, so that a full pipe can't stop restic.
        let (tell, lines) = mpsc::channel();
        let out = child.stdout.take().expect("it is piped");
        let errors = child.stderr.take().expect("it is piped");
        each_line(out, tell.clone(), false);
        each_line(errors, tell, true);
        let (mut said, mut errors) = (String::new(), String::new());
        // Since when nothing gets through, and why.
        let mut trouble: Option<(Instant, String)> = None;
        for (line, is_error) in lines {
            if !is_error {
                hear(Heard::Line(&line));
                // Progress lines would add up over hours.
                if !line.contains("\"message_type\":\"status\"") {
                    said.push_str(&line);
                }
                continue;
            }
            // As in `Save(<data/1>) returned error, retrying after 1.2s: Post "http://…": no route to host`
            if let Some((_, why)) = line.split_once(" returned error, retrying after ") {
                let why = why.split_once(": ").map_or(why, |(_, why)| why).trim();
                let since = trouble.take().map_or_else(Instant::now, |(since, _)| since);
                trouble = Some((since, why.into()));
                hear(Heard::Trouble(why));
                if is_full(why) || since.elapsed() >= patience {
                    let _ = child.kill();
                    break;
                }
            } else if line.contains(" operation successful after ") {
                trouble = None;
            } else {
                errors.push_str(&line);
            }
        }
        let status = child.wait().map_err(other)?;
        if status.success() {
            return Ok(said);
        }
        Err(Failed {
            said: errors,
            trouble: trouble.map(|(_, why)| why),
        })
    }
}
enum Heard<'a> {
    Line(&'a str),
    /// Something didn't get through for this reason, and restic tries again.
    Trouble(&'a str),
}
fn each_line(from: impl Read + Send + 'static, to: mpsc::Sender<(String, bool)>, is_error: bool) {
    thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut line = vec![];
        while from.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if to
                .send((String::from_utf8_lossy(&line).into_owned(), is_error))
                .is_err()
            {
                return;
            }
            line.clear();
        }
    });
}

fn is_full(text: &str) -> bool {
    text.contains("no space left") || text.contains("disk quota exceeded")
}

/// What restic wrote when it gave up.
struct Failed {
    said: String,
    /// Why nothing got through to the place, when that is what it was.
    trouble: Option<String>,
}
impl Failed {
    fn new(said: String) -> Self {
        Self {
            said,
            trouble: None,
        }
    }
    fn wrong_password(&self) -> bool {
        self.said.contains("wrong password")
    }
    /// A sentence that says what to do.
    fn say(self, restic: &Restic) -> String {
        let text = self.trouble.as_ref().unwrap_or(&self.said);
        if self.wrong_password() {
            "The password doesn't open this backup.".into()
        } else if is_full(text) {
            "The place for backups is full. Make room there.".into()
        } else if text.contains("already locked") {
            "Something else is using the backup. Try again later.".into()
        } else if text.contains("isn't installed") {
            self.said
        } else {
            let last: Vec<_> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            let last = last[last.len().saturating_sub(3)..].join(" ");
            format!(
                "The backup place can't be used. Check that it is there. restic says: {}",
                hide(restic.to, &last)
            )
        }
    }
}

/// Takes passwords and credentials out of text.
fn hide(to: &Repository, text: &str) -> String {
    let in_address = to
        .to
        .split_once("://")
        .and_then(|(_, rest)| rest.split_once('@'))
        .and_then(|(user, _)| user.split_once(':'))
        .map(|(_, password)| password.to_owned());
    to.env
        .values()
        .chain(Some(&to.password))
        .chain(in_address.as_ref())
        .filter(|secret| secret.len() >= 4)
        .fold(text.to_owned(), |text, secret| {
            text.replace(secret, "[secret]")
        })
}

fn snapshot(found: &serde_json::Value) -> Option<Snapshot> {
    let tags: Vec<_> = found["tags"]
        .as_array()?
        .iter()
        .filter_map(|t| t.as_str())
        .collect();
    let tag = |start: &str| tags.iter().find_map(|t| t.strip_prefix(start));
    Some(Snapshot {
        id: found["id"].as_str()?.into(),
        app: tag("app=").map(String::from),
        at: tag("at=")?.parse().ok()?,
    })
}

/// An unplugged disk leaves an empty folder behind. Writing there would fill the system disk with
/// backups that are lost with it.
pub fn on_another_disk(to: &str, not: &[&Path]) -> Result {
    let Some(to) = to
        .strip_prefix("local:")
        .or(to.starts_with('/').then_some(to))
    else {
        return Ok(());
    };
    let device = |path: &Path| {
        path.ancestors()
            .find_map(|p| fs::metadata(p).ok())
            .map(|m| m.dev())
    };
    let there = device(Path::new(to));
    if not.iter().any(|path| device(path) == there) {
        return Err(format!(
            "{to} is on the same disk as this server, so the backup disk seems not to be plugged in. Plug it in, or choose a folder on another disk."
        ));
    }
    Ok(())
}

fn private(folder: &Path) -> Result {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|e| format!("{}: {e}", folder.display()))
}
fn write_private(path: &Path, bytes: &[u8]) -> Result {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}
/// A pipe whose ends other programs don't inherit.
fn pipe() -> std::io::Result<(File, File)> {
    let mut ends = [0; 2];
    // SAFETY: the array has room for both ends.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both are new, open and ours.
    Ok(unsafe { (File::from_raw_fd(ends[0]), File::from_raw_fd(ends[1])) })
}

/// Credentials from a file that only its owner, which is whoever runs this, can read. None when
/// there is no file.
pub fn credentials(file: &Path) -> Result<BTreeMap<String, String>> {
    let at = |why: &str| format!("{}: {why}", file.display());
    let meta = match fs::metadata(file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(at(&e.to_string())),
    };
    // SAFETY: a plain call.
    if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(at(
            "only root may read this file. Run `sudo chmod 600` on it.",
        ));
    }
    let text = fs::read_to_string(file).map_err(|e| at(&e.to_string()))?;
    let mut all = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, value) = line
            .split_once('=')
            .filter(|(name, _)| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            .ok_or_else(|| at("each line must look like NAME=value."))?;
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        all.insert(name.into(), value.into());
    }
    Ok(all)
}

#[cfg(test)]
mod tests;

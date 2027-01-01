//! Backups with restic. It stands alone, so that the real machine and `trine dev` share it.
//!
//! The password goes to restic through a pipe, never as an argument. The address and its
//! credentials go through the environment, which only root can read.
use crate::{
    storage::{self, HOST_RESERVE_MIB, MIB},
    system,
};
use std::{
    fs::{self, DirBuilder},
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::DirBuilderExt, fs::MetadataExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    home::is_shared,
    host::{Repository, Result, Snapshot},
};

/// The name restic writes down as the machine, so that a new box carries on where the old one was.
const HOST: &str = "trine";

/// How long restic may go on trying a place that doesn't answer, instead of its own 15 minutes: when
/// someone waits to hear whether it is there, and while much is being sent or fetched.
const SOON: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });
const PATIENT: Duration = Duration::from_secs(300);

/// Where a backup is put together.
const STAGE: &str = "stage";

// Two pairs of 16 MiB restic packs for temporary data and index changes.
// Keep the same margin on both filesystems, in addition to their reserves.
const WORK_MIB: u64 = 64;
const REPOSITORY_RESERVE_MIB: u64 = 512;
const CHECK_SPACE: Duration = Duration::from_millis(100);

fn local(to: &str) -> Option<&Path> {
    to.strip_prefix("local:")
        .or(to.starts_with('/').then_some(to))
        .map(Path::new)
}

// A repository may not exist before init. Only a missing component permits
// using its parent, never a permission or I/O error.
fn existing(path: &Path) -> Result<&Path> {
    for dir in path.ancestors() {
        match fs::metadata(dir) {
            Ok(meta) if meta.is_dir() => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => break,
        }
    }
    Err("The backup place can't be used. Check its folder and permissions.".into())
}

fn free_mib(path: &Path) -> Result<u64> {
    let usage = crate::room(path).map_err(|_| "Couldn't measure free space for backups.")?;
    Ok(usage.total_mib.saturating_sub(usage.used_mib))
}

fn repository_free(to: &str) -> Result<Option<u64>> {
    local(to).map(|p| free_mib(existing(p)?)).transpose()
}

// An app may not spend the last quarter of the remaining capacity, up to
// 256 MiB. Leave that for other apps and subsequent incremental backups.
fn allowance(free: u64, app: bool) -> Result<u64> {
    let room = free.saturating_sub(REPOSITORY_RESERVE_MIB + WORK_MIB);
    if room == 0 {
        return Err(format!(
            "The backup disk has {free} MiB free. Free space there to keep {REPOSITORY_RESERVE_MIB} MiB reserved and {WORK_MIB} MiB for restic."
        ));
    }
    Ok(if app {
        room - (room / 4).min(256)
    } else {
        room
    })
}

/// Local capacity only. Remote quotas and reachability need evidence from the
/// remote service. Never return a path, address or credential in diagnostics.
pub fn space(to: &str, data: &Path) -> serde_json::Value {
    let host = storage::budget(data).ok();
    let here = local(to).is_some();
    let free = repository_free(to);
    let mut limit = None;
    let result: Result = (|| {
        host.ok_or("Couldn't measure the server's disk.")?
            .require(WORK_MIB, "backup work")?;
        if let Some(free) = free.as_ref().map_err(String::clone)? {
            on_another_disk(to, &[data, Path::new("/")])
                .map_err(|_| "Connect the backup disk or choose a separate filesystem.")?;
            limit = Some(allowance(*free, true)?);
        }
        Ok(())
    })();
    let ready = if result.is_err() {
        Some(false)
    } else {
        here.then_some(true)
    };
    serde_json::json!({
        "kind": if here { "local" } else { "remote" },
        "enforced":if here {Some(false)} else {None},
        "host_free_mib": host.map(|b| b.free_mib),
        "host_available_mib": host.map(|b| b.available_mib),
        "host_reserve_mib": HOST_RESERVE_MIB,
        "work_mib": WORK_MIB,
        "repository_free_mib": free.ok().flatten(),
        "repository_reserve_mib": here.then_some(REPOSITORY_RESERVE_MIB),
        "app_write_limit_mib": limit,
        "ready": ready,
        "reason": result.err().or_else(|| (!here).then(|| "Remote space is unknown. Set a quota at the backup destination.".to_string())),
    })
}

/// Check both filesystems before interrupting an app. Only restic can tell
/// how much of the staged copy is new, so check that separately in save.
pub fn before_copy(to: &str, data: &Path, app: &str, used_mib: Option<u64>) -> Result {
    crate::named(app)?;
    on_another_disk(to, &[data, Path::new("/")])?;
    if let Some(free) = repository_free(to)? {
        allowance(free, true)?;
    }
    let size = storage::copy_mib(data, app, used_mib)?;
    storage::budget(data)?.require(size.saturating_add(WORK_MIB), "a backup copy")
}

/// What is kept with a record.
#[derive(Clone, Copy)]
pub enum Kept<'a> {
    /// An app's disk, as a file.
    Disk(&'a Path),
    /// A shared folder as it is, and about how many MiB are in it.
    Folder(&'a Path, u64),
}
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
        private(self.work)?;
        if let Some(repo) = local(&self.to.to) {
            let dir = fs::canonicalize(existing(repo)?).map_err(|e| e.to_string())?;
            if dir.starts_with(fs::canonicalize(self.work).map_err(|e| e.to_string())?) {
                return Err(
                    "Choose a backup repository outside Trine's temporary backup folder.".into(),
                );
            }
        }
        // Backups and restores are serialized. An interrupted backup can
        // leave a hard link holding the entire previous copy on the host.
        for dir in [STAGE, "tmp"] {
            clear(&self.work.join(dir))?;
        }
        match self.run(&["unlock"], SOON, &|_| {}) {
            Ok(_) => Ok(()),
            Err(e) if e.local || e.wrong_password() || e.trouble.is_some() => Err(e.say(self)),
            // There is none, or it can't be used. `init` never replaces one.
            Err(_) => self
                .run(&["init"], SOON, &|_| {})
                .map(drop)
                .map_err(|e| e.say(self)),
        }
    }

    /// Stores `record`, and the `kept` files with it, which are only read. `name` says whose it is.
    /// Gives the backup's id.
    pub fn save(
        &self,
        name: Option<&str>,
        at: i64,
        kept: Option<Kept>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        // The same folder each time, so that restic reads only what changed.
        if let Some(name) = name {
            crate::named(is_shared(name).unwrap_or(name))?;
        }
        let app = name.is_some();
        let stage = self.folder(STAGE)?.join(name.unwrap_or(".server"));
        clear(&stage)?;
        let made = (|| {
            let record_bytes = record.len() as u64;
            self.host_budget(self.work)?
                .require(WORK_MIB + record_bytes.div_ceil(MIB), "backup work")?;
            private(&stage)?;
            write_private(&stage.join("record.json"), record.as_bytes())?;
            let mut bytes = record_bytes;
            let (mut folder, mut used) = (None, None);
            if let Some(Kept::Folder(files, used_mib)) = kept {
                bytes = bytes.saturating_add(used_mib * MIB);
                folder = Some(files.to_str().ok_or("Trine's folder has an odd name.")?);
            }
            if let Some(Kept::Disk(disk)) = kept {
                let here = stage.join("disk");
                let meta = fs::symlink_metadata(disk).map_err(|e| e.to_string())?;
                // On a separate filesystem a second copy may expand holes.
                // Admit the full size before allowing that fallback.
                if let Err(e) = fs::hard_link(disk, &here) {
                    if !meta.is_file() {
                        return Err(format!("Couldn't stage the copy. {e}"));
                    }
                    self.host_budget(&stage)?
                        .require(WORK_MIB + meta.len().div_ceil(MIB), "a second backup copy")?;
                    fs::copy(disk, &here).map_err(|e| format!("Couldn't stage the copy. {e}"))?;
                }
                bytes = bytes.saturating_add(meta.len());
                let takes = fs::symlink_metadata(&here).map_err(|e| e.to_string())?;
                let takes = storage::allocated(&takes).div_ceil(MIB);
                used = Some(format!("used={takes}"));
            }
            let name = match name {
                Some(app) => format!("app={app}"),
                None => "box".into(),
            };
            let stage = stage.to_str().ok_or("Trine's folder has an odd name.")?;
            let at = format!("at={at}");
            let mut args = vec![
                "backup", "--json", "--host", HOST, "--tag", "trine", "--tag", &name, "--tag", &at,
                stage,
            ];
            if let Some(used) = &used {
                args.extend(["--tag", used]);
            }
            if let Some(files) = folder {
                // An app could put a link in the place of a folder while it is read.
                args.extend([files, "--one-file-system"]);
            }
            if crate::vault::enabled(self.to) {
                let cap = crate::vault::inspect(self.to)?.allowance(app)?;
                self.admit_limit(&args, bytes, cap, app)?;
            } else if let Some(free) = repository_free(&self.to.to)? {
                self.admit_save(&args, bytes, free, app)?;
            }
            let mut id = None;
            let send = || {
                self.run(&args, PATIENT, &|heard| match heard {
                    Heard::Line(line) => {
                        let line: serde_json::Value =
                            serde_json::from_str(line).unwrap_or_default();
                        if let Some(done) = line["percent_done"].as_f64() {
                            progress(&format!("{:.0}%", done * 100.0));
                        }
                    }
                    Heard::Trouble(why) => {
                        let why = hide(self.to, why);
                        progress(&format!("it doesn't get through ({why}), trying again"));
                    }
                })
            };
            let mut said = send();
            // An app may delete a file just before it is read. The second time there is little to send.
            if folder.is_some() && said.as_ref().is_err_and(|e| e.partly) {
                said = send();
            }
            for line in said.map_err(|e| e.say(self))?.lines() {
                let line: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
                if line["message_type"] == "summary" {
                    id = line["snapshot_id"].as_str().map(String::from);
                }
            }
            id.ok_or_else(|| "restic didn't say that the backup was stored.".to_owned())
        })();
        clear(&stage)?;
        made
    }

    fn host_budget(&self, path: &Path) -> Result<storage::Budget> {
        let state = self.work.parent().ok_or("Missing backup work directory.")?;
        storage::budget_at(state, path)
    }

    fn admit_save(&self, args: &[&str], bytes: u64, free: u64, app: bool) -> Result {
        self.admit_limit(args, bytes, allowance(free, app)?, app)
    }

    fn admit_limit(&self, args: &[&str], bytes: u64, limit: u64, app: bool) -> Result {
        if bytes.div_ceil(MIB) <= limit {
            return Ok(());
        }
        // An apparent 100 GiB disk may be mostly holes, or nearly identical
        // to yesterday's. Ask restic how much *new* data it would upload.
        let mut probe = args.to_vec();
        probe.push("--dry-run");
        let text = self
            .run(&probe, PATIENT, &|_| {})
            .map_err(|e| e.say(self))?;
        let needed = text
            .lines()
            .find_map(|line| {
                let summary: serde_json::Value = serde_json::from_str(line).ok()?;
                if summary["message_type"] != "summary" {
                    return None;
                }
                summary["data_added_packed"]
                    .as_u64()
                    .or_else(|| summary["data_added"].as_u64())
            })
            .ok_or("Couldn't measure the space needed for this backup.")?
            .div_ceil(MIB);
        let current = if crate::vault::enabled(self.to) {
            crate::vault::inspect(self.to)?.allowance(app)?
        } else {
            allowance(
                repository_free(&self.to.to)?.ok_or("The backup disk disappeared.")?,
                app,
            )?
        };
        let limit = limit.min(current);
        if needed > limit {
            return Err(format!(
                "The new backup data needs {needed} MiB. Only {limit} MiB are available after reserving room for other backups. Free space on the backup disk."
            ));
        }
        Ok(())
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

    fn found(&self, id: &str) -> Result<serde_json::Value> {
        let text = self
            .run(&["snapshots", "--json", id], SOON, &|_| {})
            .map_err(|e| e.say(self))?;
        let mut all: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        Ok(all[0].take())
    }
    fn made_from(&self, id: &str, shared: bool) -> Result<String> {
        made_from(&self.found(id)?, shared)
    }

    pub fn record(&self, id: &str) -> Result<String> {
        let path = format!("{}/record.json", self.made_from(id, false)?);
        self.run(&["dump", id, &path], SOON, &|_| {})
            .map_err(|e| e.say(self))
    }

    /// Writes the disk of the backup `id` to the file `to`. It is there whole, or not at all.
    pub fn fetch(&self, id: &str, to: &Path, disk_mib: u32) -> Result {
        let found = self.found(id)?;
        let from = format!("{id}:{}", made_from(&found, false)?);
        // Inspect the one file we need before restic writes a byte. A backup
        // can contain arbitrary other entries, including files and links.
        let ceiling = storage::archive_mib(u64::from(disk_mib)) * MIB;
        let listing = self
            .run(&["ls", "--json", &from, "/disk"], SOON, &|_| {})
            .map_err(|e| e.say(self))?;
        let bytes = listing
            .lines()
            .find_map(|line| {
                let node: serde_json::Value = serde_json::from_str(line).ok()?;
                if node["path"] == "/disk" && node["type"] == "file" {
                    node["size"].as_u64()
                } else {
                    None
                }
            })
            .ok_or("The disk in the backup isn't a regular file.")?;
        if bytes > ceiling {
            return Err(format!(
                "The disk in the backup exceeds the {} MiB restore limit for this app.",
                ceiling / MIB
            ));
        }
        let need = storage::archive_mib(takes_mib(&found, bytes));
        self.host_budget(to.parent().ok_or("Missing copies directory.")?)?
            .require(need, "a downloaded backup")?;
        // Beside `to`, so that the last step is a rename on one disk.
        let part = to.with_extension("part");
        let _ = fs::remove_dir_all(&part);
        let done = private(&part).and_then(|()| {
            let part = part.to_str().ok_or("Trine's folder has an odd name.")?;
            self.run_limited(
                &[
                    "restore",
                    &from,
                    "--include",
                    "/disk",
                    "--verify",
                    "--sparse",
                    "--target",
                    part,
                ],
                PATIENT,
                &|_| {},
                Some(ceiling),
            )
            .map_err(|e| e.say(self))?;
            let disk = Path::new(part).join("disk");
            let none = |e| format!("The backup has no disk in it: {e}");
            // A link would lead to a file of this box, which would then be taken for the disk.
            let meta = fs::symlink_metadata(&disk).map_err(none)?;
            if !meta.is_file() || meta.len() != bytes {
                return Err("The disk in the backup isn't the expected file.".into());
            }
            fs::rename(disk, to).map_err(none)
        });
        let _ = fs::remove_dir_all(&part);
        done
    }

    /// Puts the files that a backup has of a shared folder into the empty folder `to`, or those of a
    /// `part` of it.
    pub fn fetch_folder(&self, id: &str, part: &str, to: &Path) -> Result {
        let from = format!("{id}:{}", self.made_from(id, true)?);
        let to = to.to_str().ok_or("Trine's folder has an odd name.")?;
        let mut args = vec!["restore", &from, "--target", to];
        let only = format!("/{}", exactly(part.trim_matches('/')));
        if only.len() > 1 {
            args.extend(["--include", &only]);
        }
        self.run(&args, PATIENT, &|_| {}).map_err(|e| {
            match free_mib(Path::new(to)).is_ok_and(|free| free < 2 * WORK_MIB) {
                true => "The folder is too full. What comes back needs room beside what is there. Give the folder a bigger `size` first, or bring back a part of it.".into(),
                false => e.say(self),
            }
        })?;
        let mut found = fs::read_dir(to).map_err(|e| e.to_string())?;
        match only.len() > 1 && found.next().is_none() {
            true => Err(format!(
                "That backup has nothing called \"{part}\" in the folder."
            )),
            false => Ok(()),
        }
    }

    fn repack_limit(&self) -> Result<String> {
        let mib = if crate::vault::enabled(self.to) {
            crate::vault::inspect(self.to)?.allowance(false)?.min(32)
        } else {
            32
        };
        Ok(format!("--max-repack-size={mib}M"))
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
        let repack = self.repack_limit()?;
        let mut args = vec!["forget", "--prune", &repack, "--group-by=paths"];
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
        let repack = self.repack_limit()?;
        let args = [&["forget", "--prune", &repack], &ids[..]].concat();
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

    /// Freeze the minimum free space at admission, including app growth and
    /// logs. Keep reads available even when the repository itself is full.
    fn reserves(&self, args: &[&str]) -> Result<Vec<(PathBuf, u64)>> {
        let mut disks = Vec::new();
        if matches!(args[0], "backup" | "init" | "forget" | "restore" | "check") {
            let mut protect = |path: &Path| -> Result {
                let host = self.host_budget(path)?;
                host.require(WORK_MIB, "restic work")?;
                disks.push((
                    path.to_owned(),
                    host.free_mib.saturating_sub(host.available_mib),
                ));
                Ok(())
            };
            protect(&self.work.join("tmp"))?;
            if let Some(target) = args.windows(2).find(|w| w[0] == "--target") {
                let target = Path::new(target[1]);
                // A shared folder is a disk of its own. Its apps go on writing to it.
                match target.starts_with(self.work.with_file_name("folders")) {
                    true => disks.push((target.to_owned(), (free_mib(target)? / 20).min(WORK_MIB))),
                    false => protect(target)?,
                }
            }
        }
        if matches!(args[0], "backup" | "init" | "forget")
            && let Some(repo) = local(&self.to.to)
        {
            let dir = existing(repo)?;
            let free = free_mib(dir)?;
            let app = args[0] == "backup" && args.iter().any(|arg| arg.starts_with("app="));
            let writable = allowance(free, app)?;
            disks.push((dir.to_owned(), free - WORK_MIB - writable));
        }
        Ok(disks)
    }

    /// Gives what restic wrote. `hear` is told of each line as it comes. Ends restic when the place
    /// hasn't answered for as long as `patience`.
    fn run(
        &self,
        args: &[&str],
        patience: Duration,
        hear: &dyn Fn(Heard),
    ) -> std::result::Result<String, Failed> {
        self.run_limited(args, patience, hear, None)
    }

    fn run_limited(
        &self,
        args: &[&str],
        patience: Duration,
        hear: &dyn Fn(Heard),
        ceiling: Option<u64>,
    ) -> std::result::Result<String, Failed> {
        let other = |e: std::io::Error| Failed::new(format!("restic can't be run: {e}"));
        let tmp = self.folder("tmp").map_err(Failed::new)?;
        let reserves = self.reserves(args).map_err(Failed::new)?;
        let scratch = tempfile::tempdir_in(tmp).map_err(other)?;
        let (password, mut write) = std::io::pipe().map_err(other)?;
        // Far less than a pipe holds, so this doesn't wait for restic.
        write
            .write_all(self.to.password.as_bytes())
            .map_err(other)?;
        drop(write);
        let fd = password.as_raw_fd();
        let gentle = self.gentle;

        let mut command = Command::new("restic");
        command
            // A persistent cache can grow as large as the indexes of all
            // repositories ever used, outside the per-run disk checks.
            .arg("--no-cache")
            .arg("--pack-size=16")
            .arg("--retry-lock=1m")
            .args(args)
            .env_clear()
            .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
            .env(
                "HOME",
                std::env::var_os("HOME").unwrap_or_else(|| "/root".into()),
            )
            .envs(&self.to.env)
            .env_remove("TRINE_VAULT")
            .env("TMPDIR", scratch.path())
            .env("RESTIC_REPOSITORY", &self.to.to)
            .env("RESTIC_PASSWORD_FILE", format!("/dev/fd/{fd}"))
            .env("RESTIC_PROGRESS_FPS", "0.5")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: only system calls that are safe between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if let Some(max) = ceiling {
                    let limit = libc::rlimit {
                        rlim_cur: max,
                        rlim_max: max,
                    };
                    if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                // The password's end of the pipe stays open for restic.
                libc::fcntl(fd, libc::F_SETFD, 0);
                if gentle {
                    libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                }
                system::give_way(gentle);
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
        let mut checked = Instant::now();
        loop {
            // Check even during silent uploads and bursts of progress lines.
            if checked.elapsed() >= CHECK_SPACE {
                if let Err(why) = check_reserves(&reserves) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Failed::new(why));
                }
                checked = Instant::now();
            }
            let (line, is_error) = match lines.recv_timeout(CHECK_SPACE) {
                Ok(msg) => msg,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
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
            check_reserves(&reserves).map_err(Failed::new)?;
            return Ok(said);
        }
        Err(Failed {
            said: errors,
            local: false,
            trouble: trouble.map(|(_, why)| why),
            partly: status.code() == Some(3),
        })
    }
}

fn check_reserves(disks: &[(PathBuf, u64)]) -> Result {
    for (path, floor) in disks {
        // Leave an extra pack in hand while restic exits.
        if free_mib(path)? < floor.saturating_add(16) {
            return Err("Backup work stopped to protect reserved disk space. Free space on the server or backup disk before retrying.".into());
        }
    }
    Ok(())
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
    let text = text.to_ascii_lowercase();
    text.contains("no space left")
        || text.contains("disk quota exceeded")
        || text.contains("507 insufficient storage")
}

/// What restic wrote when it gave up.
struct Failed {
    said: String,
    /// Trine itself refused the work, before or while running restic.
    local: bool,
    /// Why nothing got through to the place, when that is what it was.
    trouble: Option<String>,
    /// It is stored, apart from files that couldn't be read.
    partly: bool,
}
impl Failed {
    fn new(said: String) -> Self {
        Self {
            said,
            local: true,
            trouble: None,
            partly: false,
        }
    }
    fn wrong_password(&self) -> bool {
        self.said.contains("wrong password")
    }
    /// A sentence that says what to do.
    fn say(self, restic: &Restic) -> String {
        if self.local {
            return hide(restic.to, &self.said);
        }
        let text = self.trouble.as_ref().unwrap_or(&self.said);
        if self.partly {
            let first = text.lines().next().unwrap_or_default();
            let first = hide(restic.to, first.trim());
            format!("Everything was sent but what couldn't be read. restic says: {first}")
        } else if self.wrong_password() {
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

/// A name that stands for nothing else where a pattern is expected.
fn exactly(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
fn tag<'a>(found: &'a serde_json::Value, start: &str) -> Option<&'a str> {
    let mut tags = found["tags"].as_array()?.iter().filter_map(|t| t.as_str());
    tags.find_map(|tag| tag.strip_prefix(start))
}
fn snapshot(found: &serde_json::Value) -> Option<Snapshot> {
    Some(Snapshot {
        id: found["id"].as_str()?.into(),
        app: tag(found, "app=").map(String::from),
        at: tag(found, "at=")?.parse().ok()?,
    })
}
/// What its disk of that many `bytes` takes here. Holes come back as holes, and most of a big one is.
fn takes_mib(found: &serde_json::Value, bytes: u64) -> u64 {
    let used = tag(found, "used=").and_then(|mib| mib.parse().ok());
    used.unwrap_or(u64::MAX).min(bytes.div_ceil(MIB))
}
/// The folder that backup was made from, which is in Trine's working folder, or the `shared` one that is
/// in there too. restic sorts them.
fn made_from(found: &serde_json::Value, shared: bool) -> Result<String> {
    let paths = found["paths"].as_array().into_iter().flatten();
    let own = |path: &&str| Path::new(path).parent().is_some_and(|p| p.ends_with(STAGE));
    paths
        .filter_map(|path| path.as_str())
        .find(|path| own(path) != shared)
        .map(String::from)
        .ok_or_else(|| "That backup isn't there any more.".into())
}

/// An unplugged disk leaves an empty folder behind. Writing there would fill the system disk with
/// backups that are lost with it.
pub fn on_another_disk(to: &str, not: &[&Path]) -> Result {
    let Some(to) = local(to) else {
        return Ok(());
    };
    let device = |path: &Path| -> Result<u64> {
        fs::metadata(existing(path)?)
            .map(|m| m.dev())
            .map_err(|_| "Couldn't identify the backup disk.".into())
    };
    let there = device(to)?;
    for path in not {
        if device(path)? == there {
            return Err("The backup disk seems not to be plugged in. Plug it in, or choose a folder on another disk.".into());
        }
    }
    Ok(())
}

fn clear(dir: &Path) -> Result {
    match fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Couldn't clear temporary backup data. {e}")),
    }
}

fn private(folder: &Path) -> Result {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    if !fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir()) {
        return Err("Expected a real directory for temporary backup files.".into());
    }
    Ok(())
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

#[cfg(test)]
mod tests;

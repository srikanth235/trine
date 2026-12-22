//! Runs apps as microVMs under systemd.
//!
//! The unit file for an app is `packaging/systemd/trine-app@.service`. It knows the same places as
//! [`Paths::default`], so apps only start on an installed box.
pub mod backup;
mod disks;
mod images;
mod layers;
mod machine;
mod outbound;
mod registry;
mod run;
mod unit;

use backup::Restic;
use disks::{Disks, failed, private};
use images::Images;
use std::{
    ffi::CString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{OpenOptionsExt, symlink},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use trine_core::{
    api::{LogLine, Usage},
    host::{Facts, Fetched, Host, Launch, Repository, Result, Running, Snapshot},
    manifest::{Image, is_name},
    paths::Paths,
    vm::{Ask, CONTROL_SOCKET, Vitals, WEB_SOCKET},
};

pub use outbound::{proxy, proxy_with, public};

/// What a VM needs besides its own memory.
const OVERHEAD_MIB: u32 = 128;
const PATIENCE: Duration = Duration::from_secs(5);

pub struct Machines {
    paths: Paths,
    images: Images,
    disks: Disks,
    /// Where restic keeps what it needs. On the disk of the copies, so that it can link them.
    backup: PathBuf,
}
/// Names become parts of paths and unit names, so they are checked here again.
fn named(app: &str) -> Result {
    if is_name(app) {
        Ok(())
    } else {
        Err(format!(
            "\"{}\" isn't the name of an app.",
            app.escape_debug()
        ))
    }
}
fn numbered(id: &str) -> Result {
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if (1..=64).contains(&id.len()) && id.bytes().all(good) {
        Ok(())
    } else {
        Err(format!(
            "\"{}\" isn't the name of a copy.",
            id.escape_debug()
        ))
    }
}
/// The number of a user and its group, which the package makes.
fn user(name: &str) -> Result<(u32, u32)> {
    let c_name = CString::new(name).expect("a plain name");
    let found = unsafe { libc::getpwnam(c_name.as_ptr()).as_ref() };
    found
        .map(|u| (u.pw_uid, u.pw_gid))
        .ok_or_else(|| format!("The user {name} is missing. Install Trine again."))
}
fn read_mib(name: &str) -> Result<u64> {
    let path = Path::new("/proc/meminfo");
    let text = fs::read_to_string(path).map_err(failed(path))?;
    let line = text.lines().find_map(|l| l.strip_prefix(name));
    let kib = line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok());
    Ok(kib.ok_or("/proc/meminfo is not as expected.")? / 1024)
}
/// Reads one line from a guest, which may send anything at any speed.
fn line(stream: &UnixStream) -> Option<String> {
    let until = Instant::now() + PATIENCE;
    let mut from = BufReader::new(stream).take(1 << 16);
    let mut line = vec![];
    while line.last() != Some(&b'\n') {
        let left = until.checked_duration_since(Instant::now())?;
        stream
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        let some = from.fill_buf().ok()?;
        let n = some
            .iter()
            .position(|b| *b == b'\n')
            .map_or(some.len(), |at| at + 1);
        if n == 0 {
            return None;
        }
        line.extend_from_slice(&some[..n]);
        from.consume(n);
    }
    String::from_utf8(line).ok()
}
impl Machines {
    pub fn new(paths: &Paths) -> Result<Self> {
        private(&paths.state)?;
        for dir in ["web", "proxy"] {
            let dir = paths.run.join(dir);
            fs::create_dir_all(&dir).map_err(failed(&dir))?;
        }
        private(&paths.run.join("machines"))?;
        Ok(Self {
            images: Images::new(paths.state.join("images"))?,
            disks: Disks::new(&paths.state)?,
            backup: paths.state.join("backup"),
            paths: paths.clone(),
        })
    }
    fn restic<'a>(&'a self, to: &'a Repository) -> Restic<'a> {
        Restic {
            to,
            work: &self.backup,
            gentle: true,
        }
    }
    /// Where the app's sockets are while it runs.
    fn sockets(&self, app: &str) -> PathBuf {
        self.paths.run.join("apps").join(app)
    }
    fn vitals(&self, app: &str) -> Option<Vitals> {
        let mut guest = UnixStream::connect(self.sockets(app).join(CONTROL_SOCKET)).ok()?;
        guest.set_write_timeout(Some(PATIENCE)).ok()?;
        writeln!(guest, "{}", serde_json::to_string(&Ask::Status).ok()?).ok()?;
        serde_json::from_str(&line(&guest)?).ok()
    }
    fn stopped(&self, app: &str) -> Result {
        named(app)?;
        let state = unit::state(app)?;
        if state.waits {
            // systemd is about to start it again. Whoever asks wants something else.
            return unit::stop(app);
        }
        if state.active {
            return Err(format!("{app} is running. Stop it first."));
        }
        Ok(())
    }
}
impl Host for Machines {
    fn facts(&self) -> Result<Facts> {
        let state = CString::new(self.paths.state.as_os_str().as_encoded_bytes());
        let mut disk: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(state.expect("a path").as_ptr(), &mut disk) } != 0 {
            return Err(failed(&self.paths.state)(std::io::Error::last_os_error()));
        }
        let mib = |blocks: u64| (blocks * disk.f_frsize) >> 20;
        let total = read_mib("MemTotal:")?;
        let name = Path::new("/proc/sys/kernel/hostname");
        Ok(Facts {
            name: fs::read_to_string(name)
                .map_err(failed(name))?
                .trim()
                .into(),
            memory: Usage {
                total_mib: total,
                used_mib: total.saturating_sub(read_mib("MemAvailable:")?),
            },
            disk: Usage {
                // What only root may use counts as neither.
                total_mib: mib(disk.f_blocks - disk.f_bfree + disk.f_bavail),
                used_mib: mib(disk.f_blocks - disk.f_bfree),
            },
        })
    }
    fn fetch(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched> {
        self.images.fetch(image, progress)
    }
    fn keep_images(&self, keep: &[String]) -> Result {
        self.images.keep(keep)
    }

    fn start(&self, launch: &Launch) -> Result {
        let app = launch.manifest.name.as_str();
        self.stopped(app)?;
        if !Path::new("/dev/kvm").exists() {
            return Err(
                "This box can't run apps, because /dev/kvm is missing. Turn on \
                 virtualization (VT-x or AMD-V) in its BIOS settings."
                    .into(),
            );
        }
        let dial = outbound::socket(&self.paths, app);
        let (mut machine, list) = machine::plan(launch, &self.images, &self.disks.disk(app))?;
        self.disks.ensure(app, launch.manifest.disk)?;
        if list.reach.is_empty() {
            outbound::close(&self.paths, app)?;
        } else {
            outbound::open(&self.paths, app, &list, user("trine-proxy")?)?;
            machine.dial = Some(dial.display().to_string());
        }

        // The unit reads this as a credential, also when systemd starts it again by itself.
        let file = self.machine_file(app);
        let text = serde_json::to_vec(&machine).expect("plain data is always valid JSON");
        let _ = fs::remove_file(&file);
        fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
            .and_then(|mut f| f.write_all(&text))
            .map_err(failed(&file))?;
        // The web server's own group is what lets it follow this.
        let link = self.web_link(app);
        let _ = fs::remove_file(&link);
        if launch.manifest.web.is_some() {
            symlink(self.sockets(app).join(WEB_SOCKET), &link).map_err(failed(&link))?;
        }
        unit::start(app, launch.manifest.memory.mib + OVERHEAD_MIB)
    }
    fn stop(&self, app: &str) -> Result {
        named(app)?;
        unit::stop(app)?;
        outbound::close(&self.paths, app)?;
        for file in [self.machine_file(app), self.web_link(app)] {
            let _ = fs::remove_file(file);
        }
        Ok(())
    }
    fn state(&self, app: &str) -> Result<Running> {
        named(app)?;
        let state = unit::state(app)?;
        Ok(Running {
            up: state.up,
            crashed: state.crashed,
            vitals: if state.up { self.vitals(app) } else { None },
        })
    }
    fn answers(&self, app: &str, _port: u16, path: &str) -> bool {
        if named(app).is_err() || path.bytes().any(|b| !b.is_ascii_graphic()) {
            return false;
        }
        let ask = || -> Option<String> {
            let mut web = UnixStream::connect(self.sockets(app).join(WEB_SOCKET)).ok()?;
            web.set_write_timeout(Some(PATIENCE)).ok()?;
            write!(
                web,
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nUser-Agent: trine\r\nAccept: */*\r\nConnection: close\r\n\r\n"
            )
            .ok()?;
            line(&web)
        };
        let status = ask().and_then(|l| l.strip_prefix("HTTP/1.")?.split(' ').nth(1)?.parse().ok());
        status.is_some_and(|s: u16| (200..400).contains(&s))
    }
    fn logs(&self, app: &str, lines: u32) -> Result<Vec<LogLine>> {
        named(app)?;
        unit::logs(app, lines)
    }

    fn copy(&self, app: &str, id: &str) -> Result {
        numbered(id)?;
        self.stopped(app)?;
        self.disks.copy(app, id)
    }
    fn restore(&self, app: &str, id: &str) -> Result {
        numbered(id)?;
        self.stopped(app)?;
        self.disks.restore(app, id)
    }
    fn has_copy(&self, app: &str, id: &str) -> bool {
        named(app).is_ok() && numbered(id).is_ok() && self.disks.has_copy(app, id)
    }
    fn delete_copy(&self, app: &str, id: &str) -> Result {
        named(app)?;
        numbered(id)?;
        self.disks.delete_copy(app, id)
    }
    fn erase(&self, app: &str) -> Result {
        self.stop(app)?;
        self.disks.erase(app)
    }

    fn open_backup(&self, to: &Repository) -> Result {
        self.restic(to).open(Some(&self.paths.state))
    }
    fn back_up(
        &self,
        to: &Repository,
        disk: Option<(&str, &str)>,
        record: &str,
        progress: &dyn Fn(&str),
    ) -> Result<String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_secs() as i64);
        let copy = match disk {
            Some((app, id)) => {
                named(app)?;
                numbered(id)?;
                Some(self.disks.copy_of(app, id))
            }
            None => None,
        };
        let app = disk.map(|(app, _)| app);
        self.restic(to)
            .save(app, now, copy.as_deref(), record, progress)
    }
    fn backups(&self, to: &Repository) -> Result<Vec<Snapshot>> {
        self.restic(to).list()
    }
    fn backup_record(&self, to: &Repository, id: &str) -> Result<String> {
        self.restic(to).record(id)
    }
    fn fetch_back(&self, to: &Repository, id: &str, app: &str, copy: &str) -> Result {
        named(app)?;
        numbered(copy)?;
        self.restic(to).fetch(id, &self.disks.new_copy(app, copy)?)
    }
    fn prune_backups(&self, to: &Repository, apps: &[Option<String>]) -> Result {
        self.restic(to).prune(apps)
    }
    fn forget_backups(&self, to: &Repository, app: &str) -> Result {
        self.restic(to).forget_app(app)
    }
    fn check_backup(&self, to: &Repository) -> Result {
        self.restic(to).check()
    }
}
impl Machines {
    fn machine_file(&self, app: &str) -> PathBuf {
        self.paths.run.join("machines").join(app)
    }
    fn web_link(&self, app: &str) -> PathBuf {
        self.paths.web().join(format!("{app}.sock"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked_before_they_are_used() {
        let dir = std::env::temp_dir().join(format!("trine-names-{}", std::process::id()));
        let host = Machines::new(&Paths::inside(&dir)).unwrap();
        for app in ["../x", "a/b", "", "A", "x.service", "x\n"] {
            assert!(
                host.erase(app).is_err() && host.logs(app, 1).is_err(),
                "{app}"
            );
            assert!(host.state(app).is_err() && host.stop(app).is_err(), "{app}");
            assert!(!host.has_copy(app, "1") && !host.answers(app, 80, "/"));
        }
        for id in ["..", "a/b", "", ".part", "1.part"] {
            assert!(host.copy("app", id).is_err() && host.delete_copy("app", id).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_guest_that_says_too_much_is_ignored() {
        let say = |bytes: Vec<u8>| {
            let (mut guest, host) = UnixStream::pair().unwrap();
            std::thread::spawn(move || guest.write_all(&bytes));
            line(&host)
        };
        assert_eq!(say(b"{}\nmore".into()).unwrap(), "{}\n");
        assert_eq!(say(b"{}".into()), None);
        assert_eq!(say(vec![b'x'; 1 << 20]), None);
        assert_eq!(say(b"\xff\n".into()), None);
    }
}

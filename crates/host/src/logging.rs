//! Keep a child from filling the host with logs. A single sink spans its
//! automatic restarts. Each run gets its own pipe and its own line boundaries.
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, ErrorKind, PipeReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use trine_core::{
    api::LogLine,
    host::{
        APP_LOG_BURST_BYTES, APP_LOG_BYTES_PER_SECOND, APP_LOG_FILE_BYTES, APP_LOG_RECORD_BYTES,
    },
};

pub(crate) const MAX_LINES: u32 = 1000;
const RECORD: usize = APP_LOG_RECORD_BYTES as usize;
const OVERSIZED: &[u8] = b"trine: omitted an oversized log line";
const PAUSED: &[u8] = b"trine: log rate limit reached, omitting lines";

/// Keep the extension so that the engine's engine.log.old and the logs of
/// an app called engine (engine.old) can never overwrite each other.
fn older(path: &Path) -> PathBuf {
    let mut file = path.as_os_str().to_owned();
    file.push(".old");
    file.into()
}

fn trusted_parent(path: &Path) -> io::Result<()> {
    let dir = fs::symlink_metadata(
        path.parent()
            .ok_or_else(|| io::Error::other("Missing log directory."))?,
    )?;
    if !dir.is_dir() || dir.uid() != unsafe { libc::geteuid() } || dir.mode() & 0o022 != 0 {
        return Err(io::Error::other("Expected a private log directory."));
    }
    Ok(())
}

fn open(path: &Path, write: bool, create: bool) -> io::Result<File> {
    trusted_parent(path)?;
    let file = OpenOptions::new()
        .read(true)
        .append(write)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.nlink() != 1 {
        return Err(io::Error::other("Expected an owned, private log file."));
    }
    if write && meta.mode() & 0o7777 != 0o600 {
        file.set_permissions(Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn tail(file: &File, size: u64, bytes: u64) -> io::Result<Vec<u8>> {
    let at = size.saturating_sub(bytes);
    let mut data = vec![0; (size - at) as usize];
    file.read_exact_at(&mut data, at)?;
    if at != 0 {
        // The first record may start part way through a message.
        let skip = data
            .iter()
            .position(|&b| b == b'\n')
            .map_or(data.len(), |i| i + 1);
        data.drain(..skip);
    }
    // A crashed writer may have left a fragment, possibly inside a secret.
    let end = data.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    data.truncate(end);
    Ok(data)
}

/// Upgrade old unbounded service logs and oversized keeper logs in place.
/// Never append a new process's output to an incomplete final record.
fn prepare(file: &mut File) -> io::Result<u64> {
    let size = file.metadata()?.len();
    let mut last = [0];
    if size != 0 {
        file.read_exact_at(&mut last, size - 1)?;
    }
    if size <= APP_LOG_FILE_BYTES && (size == 0 || last == *b"\n") {
        return Ok(size);
    }
    let keep = tail(file, size, APP_LOG_FILE_BYTES)?;
    file.set_len(0)?;
    file.write_all(&keep)?;
    Ok(keep.len() as u64)
}

struct Writer {
    path: PathBuf,
    file: File,
    size: u64,
    room: u64,
    since: Instant,
    missed: u64,
}
impl Writer {
    fn new(path: &Path) -> io::Result<Self> {
        match open(&older(path), true, false) {
            Ok(mut old) => {
                prepare(&mut old)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut file = open(path, true, true)?;
        let size = prepare(&mut file)?;
        Ok(Self {
            path: path.into(),
            file,
            size,
            room: APP_LOG_BURST_BYTES,
            since: Instant::now(),
            missed: 0,
        })
    }

    fn write(&mut self, message: &[u8]) -> io::Result<()> {
        let mut line = format!("{} ", crate::now()).into_bytes();
        line.extend_from_slice(if message.len() > RECORD {
            OVERSIZED
        } else {
            message.trim_ascii_end()
        });
        line.push(b'\n');
        if self.size + line.len() as u64 > APP_LOG_FILE_BYTES {
            let old = older(&self.path);
            fs::rename(&self.path, &old)?;
            self.file = open(&self.path, true, true).inspect_err(|_| {
                let _ = fs::rename(&old, &self.path);
            })?;
            self.size = 0;
        }
        if let Err(error) = self.file.write_all(&line) {
            // Keep incomplete records out of subsequent reads after ENOSPC.
            if self.file.set_len(self.size).is_err() {
                self.size = APP_LOG_FILE_BYTES;
            }
            return Err(error);
        }
        self.size += line.len() as u64;
        Ok(())
    }

    /// Always drain the child, even on a full disk. Charge for each record
    /// so that empty lines and their timestamps cannot bypass the budget.
    fn record(&mut self, message: &[u8], at: Instant) {
        let elapsed = at.saturating_duration_since(self.since);
        let extra = elapsed.as_micros() * u128::from(APP_LOG_BYTES_PER_SECOND) / 1_000_000;
        if extra != 0 {
            self.since = at;
            self.room = (self.room + extra.min(u128::from(APP_LOG_BURST_BYTES)) as u64)
                .min(APP_LOG_BURST_BYTES);
        }
        let cost = (message.len() as u64 + 32).max(256);
        if self.room < cost || (self.missed > 0 && self.room < 64 * 1024) {
            if self.missed == 0 {
                let _ = self.write(PAUSED);
            }
            self.missed = self.missed.saturating_add(1);
            return;
        }
        if self.missed != 0 {
            let _ = self.write(format!("trine: {} log lines omitted", self.missed).as_bytes());
            self.missed = 0;
        }
        self.room -= cost;
        let _ = self.write(message);
    }
}

/// A bounded, private file and the rate budget of its app or service.
pub struct Log(Arc<Mutex<Writer>>);
impl Log {
    pub fn open(path: &Path) -> io::Result<Self> {
        Writer::new(path).map(|writer| Self(Arc::new(Mutex::new(writer))))
    }

    pub(crate) fn note(&self, message: &str) {
        let mut writer = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if message.len() > RECORD {
            let _ = writer.write(OVERSIZED);
        } else {
            let _ = writer.write(message.replace(['\n', '\r'], " ").as_bytes());
        }
    }

    /// Reserve the reader thread before creating a process that depends on
    /// it. Only the pipe crosses into the child, never an open log file.
    pub fn spawn(&self, mut command: Command) -> io::Result<(Child, Capture)> {
        let (read, write) = io::pipe()?;
        command.stdout(write.try_clone()?).stderr(write);
        let capture = self.capture(read)?;
        let child = command.spawn()?;
        Ok((child, capture))
    }

    fn capture(&self, read: PipeReader) -> io::Result<Capture> {
        let done = Arc::new(AtomicBool::new(false));
        let reader = Drain {
            read,
            done: done.clone(),
            left: APP_LOG_BURST_BYTES as usize,
        };
        let sink = Self(self.0.clone());
        let task = thread::Builder::new()
            .name("log".into())
            .spawn(move || sink.follow(reader))?;
        Ok(Capture {
            done,
            task: Some(task),
        })
    }

    fn follow(&self, mut input: impl Read) {
        let mut block = [0; RECORD];
        let mut line = Vec::new();
        let mut skipping = false;
        loop {
            let n = match input.read(&mut block) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            let mut writer = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let at = Instant::now();
            for part in block[..n].split_inclusive(|&b| b == b'\n') {
                let payload = part.strip_suffix(b"\n").unwrap_or(part);
                if !skipping {
                    if line.len() + payload.len() > RECORD {
                        // Never turn the tail of a long line into a fresh
                        // service label or expose a chopped credential.
                        writer.record(OVERSIZED, at);
                        skipping = true;
                        line.clear();
                    } else {
                        line.extend_from_slice(payload);
                    }
                }
                if payload.len() != part.len() {
                    if !skipping {
                        writer.record(&line, at);
                        line.clear();
                    }
                    skipping = false;
                }
            }
        }
        if !line.is_empty() {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record(&line, Instant::now());
        }
    }
}

/// Keep alongside the child until it exits. A descendant might have kept a
/// copy of the writing end. Drain queued output without waiting for its EOF.
pub struct Capture {
    done: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

struct Drain {
    read: PipeReader,
    done: Arc<AtomicBool>,
    left: usize,
}
impl Read for Drain {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            // This cutoff is not a line boundary. Discard any fragment.
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let closing = self.done.load(Ordering::Acquire);
        let mut fd = libc::pollfd {
            fd: self.read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live descriptor with a single reader. Poll also wakes
        // on hangup, in which case the following read returns zero.
        match unsafe { libc::poll(&raw mut fd, 1, if closing { 0 } else { 100 }) } {
            -1 => Err(io::Error::last_os_error()),
            0 if !closing => Err(ErrorKind::Interrupted.into()),
            0 => Ok(0),
            _ => {
                let len = buf.len().min(self.left);
                let n = self.read.read(&mut buf[..len])?;
                if closing {
                    self.left -= n;
                }
                Ok(n)
            }
        }
    }
}

pub(crate) fn logs(path: &Path, lines: u32) -> io::Result<Vec<LogLine>> {
    let limit = lines.min(MAX_LINES) as usize;
    let mut found = Vec::new();
    for path in [path.to_owned(), older(path)] {
        if found.len() == limit {
            break;
        }
        let file = match open(&path, false, false) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            other => other?,
        };
        let bytes = ((limit - found.len()) as u64 * (APP_LOG_RECORD_BYTES + 32) + 1)
            .min(APP_LOG_FILE_BYTES);
        let data = tail(&file, file.metadata()?.len(), bytes)?;
        for line in data.rsplit(|&b| b == b'\n') {
            if line.len() > RECORD + 32 {
                continue;
            }
            let line = String::from_utf8_lossy(line);
            let Some((at, text)) = line.split_once(' ') else {
                continue;
            };
            let Ok(at) = at.parse() else { continue };
            found.push(crate::log_line(at, text.to_owned()));
            if found.len() == limit {
                break;
            }
        }
    }
    found.reverse();
    Ok(found)
}

pub(crate) fn forget(path: &Path) {
    if trusted_parent(path).is_err() {
        return;
    }
    let _ = fs::remove_file(older(path));
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests;

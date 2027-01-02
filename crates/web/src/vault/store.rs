//! One locked, private directory per vault. The layout is deliberately flat:
//! only the REST interface is a restic repository. No HTTP path is a local path.
use super::{BAD, CONFLICT, FULL, Fault, Result, category, object};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

const MIB: u64 = 1 << 20;
pub(super) const MAX_OBJECT: u64 = 64 * MIB;
const MAX_ENTRIES: usize = 131072;
const MAX_LOCKS: usize = 8;
const MARKER: &str = ".trine-vault-v1";
const QUOTA: &str = ".trine-quota";
const NEW_QUOTA: &str = ".trine-quota.tmp";
const UPLOAD: &str = ".upload-";

#[derive(Serialize, Debug)]
pub(super) struct Quota {
    version: u8,
    pub maximum_bytes: u64,
    pub limit_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Adjustment {
    pub expected_bytes: u64,
    pub limit_bytes: u64,
}

#[derive(Serialize)]
pub(super) struct Entry {
    pub name: String,
    pub size: u64,
    #[serde(skip)]
    inode: u64,
}

// Drop the descriptor before releasing the last outstanding reader.
pub(super) struct Reader {
    pub file: File,
    pub entry: Arc<Entry>,
}

struct State {
    files: BTreeMap<String, Arc<Entry>>,
    pending: BTreeSet<String>,
    locks: usize,
    used: u64,
    limit: u64,
    failed: bool,
}

pub(super) struct Store {
    root: PathBuf,
    directory: File,
    device: u64,
    maximum: u64,
    block: u64,
    state: Mutex<State>,
}

fn owned(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid takes no arguments.
    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}

fn file(path: &Path, device: u64) -> io::Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || !owned(&m) || m.dev() != device || m.nlink() != 1 {
        return Err(io::Error::other("Expected a private regular vault file."));
    }
    Ok(f)
}

fn create(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .mode(0o600)
        .create_new(true)
        .open(path)
}

fn valid(key: &str) -> bool {
    key == "config"
        || key
            .split_once('-')
            .is_some_and(|(kind, id)| object(kind, id))
}

fn lock(key: &str) -> bool {
    key.starts_with("locks-")
}

fn size_ok(key: &str, size: u64) -> bool {
    (1..=if lock(key) { 4096 } else { MAX_OBJECT }).contains(&size)
}

fn invalid() -> io::Error {
    io::Error::other(
        "Unexpected vault contents. Use an empty private directory or an existing Trine vault.",
    )
}

impl Store {
    pub fn open(root: &Path, quota_mib: u64) -> io::Result<Arc<Self>> {
        let maximum = quota_mib
            .checked_mul(MIB)
            .filter(|v| *v > 0)
            .ok_or_else(|| io::Error::other("Choose a positive vault size in MiB."))?;
        if !root.is_absolute()
            || root
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(io::Error::other("Supply an absolute vault directory."));
        }
        match DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)?;
        let meta = directory.metadata()?;
        if !owned(&meta) {
            return Err(io::Error::other(
                "Use an owned, private vault directory (mode 0700).",
            ));
        }
        directory.try_lock().map_err(|_| {
            io::Error::other(
                "The vault directory must support locking and be used by only one server.",
            )
        })?;
        let root = fs::canonicalize(root)?;
        let device = meta.dev();
        let block = meta.blksize().max(4096);
        // Charge data rounded to filesystem blocks and one more per entry.
        // Pre-charge room for root, marker, old and new policy, plus a fixed
        // lock pool. Even reading a full repository uses a restic lock.
        let reserved = block
            .checked_mul(4 + 2 * MAX_LOCKS as u64)
            .filter(|n| *n < maximum)
            .ok_or_else(|| io::Error::other("Quota too small for vault overhead."))?;
        if fs::read_dir(&root)?.next().is_none() {
            create(&root.join(MARKER))?.sync_all()?;
            directory.sync_all()?;
        }
        if file(&root.join(MARKER), device)
            .map_err(|_| invalid())?
            .metadata()?
            .len()
            != 0
        {
            return Err(invalid());
        }
        // Publication links the finished file first. After a power cut its
        // staging name may still be present alongside the published name.
        for item in fs::read_dir(&root)?.take(MAX_ENTRIES + 64) {
            let item = item?;
            let name = item.file_name();
            let name = name.to_str().ok_or_else(invalid)?;
            if name == NEW_QUOTA || name.strip_prefix(UPLOAD).is_some_and(valid) {
                let m = fs::symlink_metadata(item.path())?;
                if !m.is_file() || !owned(&m) || m.dev() != device {
                    return Err(invalid());
                }
                fs::remove_file(item.path())?;
            }
        }
        let mut state = State {
            files: BTreeMap::new(),
            pending: BTreeSet::new(),
            locks: 0,
            used: reserved,
            limit: maximum,
            failed: false,
        };
        for item in fs::read_dir(&root)? {
            let item = item?;
            let key = item.file_name().into_string().map_err(|_| invalid())?;
            if key == MARKER {
                continue;
            }
            let mut f = file(&item.path(), device)?;
            let m = f.metadata()?;
            if key == QUOTA {
                if m.len() > 20 {
                    return Err(invalid());
                }
                let mut text = String::new();
                f.read_to_string(&mut text)?;
                let n = text.parse::<u64>().map_err(|_| invalid())?;
                if n == 0 || !n.is_multiple_of(MIB) {
                    return Err(invalid());
                }
                state.limit = maximum.min(n);
                continue;
            }
            if !valid(&key) || !size_ok(&key, m.len()) {
                return Err(invalid());
            }
            if lock(&key) {
                state.locks += 1;
            }
            if state.locks > MAX_LOCKS || state.files.len() + 1 > MAX_ENTRIES + state.locks {
                return Err(invalid());
            }
            state.used = state
                .used
                .checked_add(charge(&key, m.len(), block))
                .ok_or_else(invalid)?;
            state
                .files
                .insert(key.clone(), Arc::new(Entry::new(&key, &m)));
        }
        Ok(Arc::new(Self {
            root,
            directory,
            device,
            block,
            maximum,
            state: Mutex::new(state),
        }))
    }

    fn state(&self) -> Result<MutexGuard<'_, State>> {
        let m = fs::symlink_metadata(&self.root)?;
        if !m.is_dir()
            || !owned(&m)
            || m.dev() != self.device
            || m.ino() != self.directory.metadata()?.ino()
        {
            return Err(Fault::Io);
        }
        self.state.lock().map_err(|_| Fault::Io)
    }

    fn status(&self, state: &State) -> Quota {
        Quota {
            version: 1,
            maximum_bytes: self.maximum,
            limit_bytes: state.limit,
            used_bytes: state.used,
            available_bytes: if state.failed || state.full() {
                0
            } else {
                state.limit.saturating_sub(state.used)
            },
        }
    }

    pub fn quota(&self) -> Result<Quota> {
        let state = self.state()?;
        Ok(self.status(&state))
    }

    pub fn adjust(&self, change: Adjustment) -> Result<Quota> {
        let mut state = self.state()?;
        state.writable()?;
        if !change.limit_bytes.is_multiple_of(MIB) || !change.expected_bytes.is_multiple_of(MIB) {
            return Err(BAD);
        }
        if !state.pending.is_empty() || change.expected_bytes != state.limit {
            return Err(CONFLICT);
        }
        // Four MiB for restic and at least one whole MiB for the next write.
        if change.limit_bytes > self.maximum
            || change.limit_bytes < state.used.saturating_add(5 * MIB)
        {
            return Err(FULL);
        }
        let path = self.root.join(QUOTA);
        match file(&path, self.device) {
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let tmp = self.root.join(NEW_QUOTA);
        let mut f = create(&tmp)?;
        let saved = (|| -> io::Result<()> {
            write!(f, "{}", change.limit_bytes)?;
            f.sync_all()?;
            fs::rename(&tmp, path)
        })();
        if let Err(e) = saved {
            let _ = fs::remove_file(tmp);
            return Err(e.into());
        }
        state.limit = change.limit_bytes;
        self.sync(&mut state)?;
        Ok(self.status(&state))
    }

    fn sync(&self, state: &mut State) -> Result<()> {
        if self.directory.sync_all().is_err() {
            state.failed = true;
            return Err(Fault::Io);
        }
        Ok(())
    }

    pub fn initialize(&self) -> Result<()> {
        let state = self.state()?;
        state.writable()?;
        if state.files.contains_key("config") || !state.pending.is_empty() {
            return Err(CONFLICT);
        }
        Ok(())
    }

    pub fn list(&self, kind: &str) -> Result<Vec<Arc<Entry>>> {
        if !category(kind) {
            return Err(BAD);
        }
        let prefix = format!("{kind}-");
        Ok(self
            .state()?
            .files
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .map(|(_, v)| v.clone())
            .collect())
    }

    fn checked(&self, key: &str, entry: &Entry) -> Result<File> {
        let f = file(&self.root.join(key), self.device)?;
        let m = f.metadata()?;
        if m.ino() != entry.inode || m.len() != entry.size {
            return Err(Fault::Io);
        }
        Ok(f)
    }

    pub fn read(&self, key: &str) -> Result<Reader> {
        let state = self.state()?;
        let entry = state.files.get(key).ok_or(Fault::Missing)?;
        Ok(Reader {
            file: self.checked(key, entry)?,
            entry: entry.clone(),
        })
    }

    pub fn remove(&self, key: &str) -> Result<()> {
        if key == "config" {
            return Err(BAD);
        }
        let mut state = self.state()?;
        state.writable()?;
        let entry = state.files.get(key).ok_or(Fault::Missing)?;
        // An unlinked file still consumes space until its last reader closes.
        if Arc::strong_count(entry) > 1 {
            return Err(CONFLICT);
        }
        drop(self.checked(key, entry)?);
        let cost = charge(key, entry.size, self.block);
        fs::remove_file(self.root.join(key))?;
        self.sync(&mut state)?;
        state.files.remove(key);
        state.used -= cost;
        state.locks -= usize::from(lock(key));
        Ok(())
    }

    pub fn reserve(self: &Arc<Self>, key: String, bytes: u64) -> Result<Upload> {
        if !valid(&key) || !size_ok(&key, bytes) {
            return Err(FULL);
        }
        let mut state = self.state()?;
        state.writable()?;
        if state.files.contains_key(&key) || state.pending.contains(&key) {
            return Err(CONFLICT);
        }
        let cost = charge(&key, bytes, self.block);
        if (lock(&key) && state.locks >= MAX_LOCKS)
            || (!lock(&key) && (state.full() || cost > state.limit.saturating_sub(state.used)))
        {
            return Err(FULL);
        }
        let path = self.root.join(format!("{UPLOAD}{key}"));
        let file = create(&path)?;
        state.used += cost;
        state.locks += usize::from(lock(&key));
        state.pending.insert(key.clone());
        Ok(Upload {
            store: self.clone(),
            key,
            path,
            file: Some(file),
            left: bytes,
            cost,
            published: false,
        })
    }
}

impl Entry {
    fn new(key: &str, meta: &fs::Metadata) -> Self {
        Self {
            name: key.split_once('-').map_or(key, |(_, id)| id).into(),
            size: meta.len(),
            inode: meta.ino(),
        }
    }
}
impl State {
    fn full(&self) -> bool {
        self.files.len() + self.pending.len() >= MAX_ENTRIES + self.locks
    }
    fn writable(&self) -> Result<()> {
        if self.failed { Err(Fault::Io) } else { Ok(()) }
    }
}

fn charge(key: &str, size: u64, block: u64) -> u64 {
    if lock(key) {
        0
    } else {
        (size.div_ceil(block) + 1) * block
    }
}

pub(super) struct Upload {
    store: Arc<Store>,
    key: String,
    path: PathBuf,
    file: Option<File>,
    left: u64,
    cost: u64,
    published: bool,
}

impl Upload {
    pub fn write(&mut self, chunk: &[u8]) -> Result<()> {
        self.left = self.left.checked_sub(chunk.len() as u64).ok_or(BAD)?;
        self.file.as_mut().ok_or(Fault::Io)?.write_all(chunk)?;
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        if self.left != 0 {
            return Err(BAD);
        }
        let file = self.file.take().ok_or(Fault::Io)?;
        file.sync_all()?;
        let entry = Entry::new(&self.key, &file.metadata()?);
        drop(file);
        let mut state = self.store.state()?;
        state.writable()?;
        // Unlike rename, a hard link never replaces the destination.
        fs::hard_link(&self.path, self.store.root.join(&self.key))?;
        self.published = true;
        state.pending.remove(&self.key);
        state.files.insert(self.key.clone(), Arc::new(entry));
        if fs::remove_file(&self.path).is_err() {
            state.failed = true;
            return Err(Fault::Io);
        }
        self.store.sync(&mut state)
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        drop(self.file.take());
        if let Ok(mut state) = self.store.state() {
            if fs::remove_file(&self.path).is_err() {
                state.failed = true;
                return;
            }
            state.pending.remove(&self.key);
            state.used -= self.cost;
            state.locks -= usize::from(lock(&self.key));
        }
    }
}

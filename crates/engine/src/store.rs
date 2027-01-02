//! The database. An app's record in here always describes the last state that worked: it is only
//! replaced in the same transaction that says a change is done.
use crate::{
    news::News,
    record::{App, Saved},
    settings::Setting,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use trine_core::{
    api::{Actor, Change, Door, Place, PlaceKind, State, Step},
    paths::Paths,
};

/// Link each admitted change to its source in the same transaction.
pub(crate) enum Origin {
    Submitted(Option<(String, String)>),
    Window(u64),
    Plan(u64),
}

const SCHEMA: &str = "
create table if not exists recurring (id integer primary key, child integer, stopped text, progress text not null);
create table if not exists maintenance (
    id integer primary key, result text, child integer);
create table if not exists receipt (
    key text primary key, intent text not null, change_id integer not null);
create table if not exists sample (at integer primary key, metrics text not null);
create table if not exists setting (name text primary key, value text not null);
-- The one that Trine wakes, and the one of `trine dev`.
create table if not exists agent (name text primary key, token text not null);
-- From where agents are let in: a user of the box, by number, or a device, by the hash of its token.
create table if not exists place (
    name text primary key, kind text not null, uid integer unique, token text unique,
    added integer not null, last_seen integer);
-- The connected devices that the owner is signed in on, each with the public key of its passkey.
create table if not exists phone (place text primary key, passkey text not null);
create trigger if not exists forget_phone after delete on place begin
    delete from phone where place = old.name;
end;
-- The connected devices that are someone else's, and whose, from the moment there is a code for them.
create table if not exists family (place text primary key, person text not null);
create trigger if not exists forget_family after delete on place begin
    delete from family where place = old.name;
end;
-- Who may still come, by the hash of the code they bring.
create table if not exists invite (
    name text primary key, kind text not null, code text not null, expires integer not null);
-- Where someone who types a code hears where this box is, for as long as there is an invite: see the core's `code`.
create table if not exists room (name text primary key, key text not null);
create trigger if not exists close_room after delete on invite begin
    delete from room where name = old.name;
end;
create table if not exists session (token text primary key, expires integer not null);
create table if not exists app (name text primary key, record text not null);
create table if not exists copy (
    app text not null, id text not null, at integer not null, change integer,
    record text not null, primary key (app, id));
-- What is in the backup, so that it needn't be asked each time.
create table if not exists remote (
    id text primary key, app text not null, at integer not null, record text not null);
create index if not exists remote_app_time on remote (app, at desc);
create trigger if not exists forget_verification after delete on remote begin
    delete from setting where name = 'readback:' || old.id;
end;
-- `shown` is what the API gives. `hidden` holds secrets.
create table if not exists change (
    id integer primary key autoincrement, app text, agent text, created integer not null,
    state text not null, shown text not null, hidden text not null);
create index if not exists change_app on change (app, id);
create index if not exists change_state on change (state);
-- Agent rate limits only need the last hour, even on a long-lived box.
create index if not exists change_agent_time on change (created) where agent is not null;
-- Every secret value an app has had, to cut out of its logs.
create table if not exists secret (
    app text not null, value text not null, primary key (app, value));
";

/// Presence only, scoped to a single status report. Never used for enforcement.
#[derive(Default)]
pub(crate) struct Checks {
    pub gateway: BTreeSet<u64>,
    pub objective: BTreeSet<u64>,
    pub recovery: BTreeSet<u64>,
}

/// Only the installed configuration needed for capacity reports. App secrets,
/// observed disk usage and host measurements must never be cached here.
pub(crate) struct Allocation {
    pub revision: u64,
    pub removed: bool,
    pub wanted: bool,
    pub memory_mib: u32,
    pub disk_mib: u32,
    pub digests: BTreeSet<String>,
}
type Inventory = BTreeMap<String, Allocation>;
struct CachedInventory {
    version: (u64, i64),
    apps: Arc<Inventory>,
}

pub struct Store {
    db: Mutex<Connection>,
    app_writes: Arc<AtomicU64>,
    inventory: Mutex<Option<CachedInventory>>,
    /// Told of everything that is written.
    pub news: Arc<News>,
}

/// What the engine needs to carry a change out, put it back or undo it.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Hidden {
    #[serde(default)]
    pub expected_revision: Option<u64>,
    /// The app before the change. Absent when it didn't exist.
    pub before: Option<App>,
    /// The app may have been stopped or altered.
    pub touched: bool,
    pub was_healthy: bool,
    /// Undoing it takes the data back too.
    pub data_back: bool,
    /// What a change to a setting replaced.
    #[serde(default)]
    pub was: Option<Setting>,
}
type Window = (Change, Option<String>, Option<u64>);
type Result<T = ()> = std::result::Result<T, String>;

/// Something in the backup.
pub struct Remote {
    /// What people and agents call it.
    pub id: String,
    pub at: i64,
    pub snapshot: String,
    pub record: String,
}
fn fail(e: impl std::fmt::Display) -> String {
    format!("Trine's database: {e}")
}
fn json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(fail)
}
fn parse<T: for<'a> Deserialize<'a>>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(fail)
}
fn word(state: State) -> &'static str {
    match state {
        State::Waiting => "waiting",
        State::Running => "running",
        State::Done => "done",
        State::RolledBack => "rolled_back",
        State::Failed => "failed",
        State::Rejected => "rejected",
    }
}
/// `ana` of `claude@ana`. Nothing for an agent of Trine's own.
pub fn place_of(agent: &str) -> Option<&str> {
    agent.split_once('@').map(|(_, place)| place)
}
/// How a place is known.
pub enum Known {
    User(u32),
    /// Each chat in an app has a token of its own.
    Device {
        tokens: Vec<String>,
        kind: PlaceKind,
    },
}
/// So many chats of one app can use the server. A new one takes the place of the oldest.
const CHATS: i64 = 20;
/// What the invitation of a chat has for a name, until the chat says which app it is in.
pub const CHAT: &str = "";
fn kind_word(kind: PlaceKind) -> &'static str {
    match kind {
        PlaceKind::User => "user",
        PlaceKind::Device => "device",
        PlaceKind::Cloud => "cloud",
        PlaceKind::Chat => "chat",
        PlaceKind::Phone => "phone",
    }
}
fn write_copy(db: &Connection, app: &str, copy: &Saved) -> Result {
    db.execute(
        "insert or replace into copy values (?1, ?2, ?3, ?4, ?5)",
        params![
            app,
            copy.id,
            copy.at,
            copy.change.map(|id| id as i64),
            json(&copy.app)?
        ],
    )
    .map(drop)
    .map_err(fail)
}

/// A standalone state folder is traversable. Protect the database and any
/// existing SQLite recovery files before allowing the services to walk it.
fn protect_database(path: &Path, create: bool) -> io::Result<()> {
    let safe =
        |m: &fs::Metadata| m.is_file() && m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() };
    match fs::symlink_metadata(path) {
        Ok(m) if !safe(&m) => {
            return Err(io::Error::other(
                "Expected an owned, private database file.",
            ));
        }
        // Closing an extra descriptor to a live SQLite file can also release
        // this process's advisory locks. Leave already-private files alone.
        Ok(m) if m.mode() & 0o7777 == 0o600 => return Ok(()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let file = OpenOptions::new()
        .create(create)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600)
        .open(path)?;
    if !safe(&file.metadata()?) {
        return Err(io::Error::other("Unsafe database file."));
    }
    file.set_permissions(Permissions::from_mode(0o600))
}

/// Who may get through to the state folder. On a Mac an app's VM has to, for its shared folders. A
/// systemd install keeps it private.
pub(crate) const STATE: u32 = if cfg!(target_os = "macos") {
    0o711
} else {
    0o700
};
impl Store {
    pub fn open(paths: &Paths) -> Result<Self> {
        let state = &paths.state;
        let at = |e| format!("{}: {e}", state.display());
        // When sockets or the config live in this folder, other users must walk it.
        // The database itself stays 0600.
        let mode = if paths.walkable() { 0o755 } else { STATE };
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state)
            .map_err(at)?;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(state)
            .map_err(at)?;
        let meta = dir.metadata().map_err(at)?;
        if state.file_name().is_none()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o022 != 0
        {
            return Err(format!(
                "{} must be an owned directory with no other writers.",
                state.display()
            ));
        }
        // macOS uses /var -> /private/var. Resolve trusted parent aliases once
        // and still ask SQLite to reject symlinks when opening its files.
        let state = fs::canonicalize(state).map_err(at)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let path = state.join(format!("trine.db{suffix}"));
            protect_database(&path, suffix.is_empty())
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        dir.set_permissions(Permissions::from_mode(mode))
            .map_err(at)?;
        let flags = rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut db = Connection::open_with_flags(state.join("trine.db"), flags).map_err(fail)?;
        db.busy_timeout(Duration::from_secs(10)).map_err(fail)?;
        db.pragma_update(None, "journal_mode", "wal")
            .map_err(fail)?;
        // A step that is on record must survive a power cut.
        db.pragma_update(None, "synchronous", "full")
            .map_err(fail)?;
        db.pragma_update(None, "secure_delete", "on")
            .map_err(fail)?;
        db.execute_batch(SCHEMA).map_err(fail)?;
        // Whatever is written is news. Whoever hears of it can only read once it is all written,
        // because there is one connection.
        let news = Arc::new(News::default());
        let tell = news.clone();
        let app_writes = Arc::new(AtomicU64::new(0));
        let generation = app_writes.clone();
        db.update_hook(Some(move |_, _: &str, table: &str, _| {
            if table == "app" {
                generation.fetch_add(1, Ordering::Relaxed);
            }
            tell.tell();
        }))
        .map_err(fail)?;
        Ok(Self {
            db: Mutex::new(db),
            app_writes,
            inventory: Mutex::default(),
            news,
        })
    }
    pub(crate) fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn run(&self, sql: &str, params: impl rusqlite::Params) -> Result<usize> {
        self.db().execute(sql, params).map_err(fail)
    }
    fn all<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        read: impl FnMut(&Row) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let db = self.db();
        let mut query = db.prepare_cached(sql).map_err(fail)?;
        let rows = query.query_map(params, read).map_err(fail)?;
        rows.collect::<rusqlite::Result<_>>().map_err(fail)
    }

    // Settings, and who is let in.

    /// Skip per-app reads when a policy has never been configured. Use the
    /// installation ID so a newly installed app cannot inherit an old policy.
    pub(crate) fn status_checks(&self) -> Result<Checks> {
        let names = self.all(
            "select name from setting where name glob 'gateway:*' or name glob 'ip:*'
             or name glob 'block_version:*' or name glob 'objective:*' or name glob 'recovery:*'",
            [],
            |row| row.get::<_, String>(0),
        )?;
        let mut checks = Checks::default();
        for name in names {
            let mut parts = name.split(':');
            let kind = parts.next();
            let Some(born) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
                continue;
            };
            match kind {
                Some("recovery") => {
                    checks.recovery.insert(born);
                }
                Some("objective") => {
                    checks.objective.insert(born);
                    checks.gateway.insert(born);
                }
                _ => {
                    checks.gateway.insert(born);
                }
            }
        }
        Ok(checks)
    }
    pub fn blocked_ips(&self, born: u64) -> Result<BTreeMap<String, i64>> {
        let prefix = format!("ip:{born}:");
        let rows=self.all("select name,cast(value as integer) from setting where name glob ?1 and cast(value as integer)>?2",params![format!("{prefix}*"),crate::now()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?;
        Ok(rows
            .into_iter()
            .map(|(key, expiry)| (key[prefix.len()..].to_owned(), expiry))
            .collect())
    }
    pub fn get(&self, name: &str) -> Result<Option<String>> {
        self.db()
            .prepare_cached("select value from setting where name = ?1")
            .map_err(fail)?
            .query_row([name], |r| r.get(0))
            .optional()
            .map_err(fail)
    }
    pub fn set(&self, name: &str, value: Option<&str>) -> Result {
        match value {
            Some(value) => self.run(
                "insert or replace into setting values (?1, ?2)",
                [name, value],
            ),
            None => self.run("delete from setting where name = ?1", [name]),
        }
        .map(drop)
    }
    /// The agent with that token, by its hash.
    pub fn agent(&self, token: &str) -> Result<Option<String>> {
        self.db()
            .prepare_cached("select name from agent where token = ?1")
            .map_err(fail)?
            .query_row([token], |r| r.get(0))
            .optional()
            .map_err(fail)
    }
    pub fn put_agent(&self, name: &str, token: &str) -> Result {
        self.run(
            "insert or replace into agent values (?1, ?2)",
            [name, token],
        )
        .map(drop)
    }
    pub fn places(&self) -> Result<Vec<(Place, Known)>> {
        Self::read_places(&self.db())
    }
    fn read_places(db: &Connection) -> Result<Vec<(Place, Known)>> {
        let mut query = db
            .prepare_cached(
                "select name, kind, added, last_seen, uid, token,
                     (select person from family where place = name and kind = 'phone')
                 from place order by name",
            )
            .map_err(fail)?;
        let rows = query
            .query_map([], |r| {
                let kind = match r.get::<_, String>(1)?.as_str() {
                    "user" => PlaceKind::User,
                    "device" => PlaceKind::Device,
                    "phone" => PlaceKind::Phone,
                    "chat" => PlaceKind::Chat,
                    _ => PlaceKind::Cloud,
                };
                let known = match r.get(4)? {
                    Some(uid) => Known::User(uid),
                    None => Known::Device {
                        tokens: {
                            let tokens: String = r.get(5)?;
                            tokens.split(' ').map(Into::into).collect()
                        },
                        kind,
                    },
                };
                let place = Place {
                    name: r.get(0)?,
                    kind,
                    added: r.get(2)?,
                    last_seen: r.get(3)?,
                    person: r.get(6)?,
                };
                Ok((place, known))
            })
            .map_err(fail)?;
        rows.collect::<rusqlite::Result<_>>().map_err(fail)
    }
    pub fn place(&self, name: &str) -> Result<Option<Place>> {
        let mut places = self.places()?.into_iter().map(|(place, _)| place);
        Ok(places.find(|place| place.name == name))
    }
    /// Any other place with the name is gone then.
    pub fn put_place(&self, name: &str, known: &Known, now: i64) -> Result {
        let (kind, uid, token) = match known {
            Known::User(uid) => (PlaceKind::User, Some(uid), None),
            Known::Device { tokens, kind } => (*kind, None, Some(tokens.join(" "))),
        };
        let kind = kind_word(kind);
        self.run(
            "insert or replace into place (name, kind, uid, token, added) values (?1, ?2, ?3, ?4, ?5)",
            params![name, kind, uid, token, now],
        )
        .map(drop)
    }
    /// Once a minute is often enough to know.
    pub fn saw(&self, place: &str, now: i64) -> Result {
        self.run(
            "update place set last_seen = ?2
             where name = ?1 and (last_seen is null or last_seen < ?2 - 60)",
            params![place, now],
        )
        .map(drop)
    }
    pub fn remove_place(&self, name: &str) -> Result<bool> {
        Ok(self.run("delete from place where name = ?1", [name])? > 0)
    }
    /// The owner is signed in on that device from now on, if it is still let in.
    pub fn own_phone(&self, name: &str, passkey: &str) -> Result<bool> {
        let done = self.run(
            "insert or replace into phone select name, ?2 from place where name = ?1 and kind = 'phone'",
            [name, passkey],
        );
        Ok(done? > 0)
    }
    /// Only while the owner is signed in there.
    pub fn passkey(&self, phone: &str) -> Result<Option<String>> {
        self.db()
            .prepare_cached("select passkey from phone where place = ?1")
            .map_err(fail)?
            .query_row([phone], |r| r.get(0))
            .optional()
            .map_err(fail)
    }
    /// Also one that asks for the new password first.
    pub fn has_phone(&self) -> Result<bool> {
        self.db()
            .prepare_cached(
                "select exists (select 1 from place where kind = 'phone'
                 and name not in (select place from family))",
            )
            .map_err(fail)?
            .query_row([], |r| r.get(0))
            .map_err(fail)
    }
    /// Whose device the next code with this name is for, unless it is the owner's.
    pub fn belongs(&self, name: &str, person: Option<&str>) -> Result {
        match person {
            Some(person) => self.run(
                "insert or replace into family values (?1, ?2)",
                [name, person],
            ),
            None => self.run("delete from family where place = ?1", [name]),
        }
        .map(drop)
    }
    /// Whether a person's device may join with this code, or else agents. `None` when nobody may.
    pub fn invited(&self, code: &str, now: i64) -> Result<Option<bool>> {
        self.db()
            .prepare_cached("select kind = 'phone' from invite where code = ?1 and expires > ?2")
            .map_err(fail)?
            .query_row(params![code, now], |r| r.get(0))
            .optional()
            .map_err(fail)
    }
    /// The code replaces an older one for that name. A code that can be typed has a `room`.
    pub fn invite(
        &self,
        name: &str,
        kind: PlaceKind,
        code: &str,
        room: Option<&str>,
        expires: i64,
    ) -> Result {
        let mut db = self.db();
        let tx = db.transaction().map_err(fail)?;
        tx.execute("delete from invite where name = ?1", [name])
            .map_err(fail)?;
        tx.execute(
            "insert into invite values (?1, ?2, ?3, ?4)",
            params![name, kind_word(kind), code, expires],
        )
        .map_err(fail)?;
        if let Some(room) = room {
            tx.execute("insert into room values (?1, ?2)", [name, room])
                .map_err(fail)?;
        }
        tx.commit().map_err(fail)
    }
    /// Read both under the same lock. Otherwise a join between the reads can hide
    /// both the last code and the first device and close the door mid-handshake.
    pub fn door(&self, now: i64, since: u64) -> Result<Door> {
        let db = self.db();
        let devices = Self::read_places(&db)?
            .into_iter()
            .flat_map(|(place, known)| {
                let tokens = match known {
                    Known::Device { tokens, .. } => tokens,
                    Known::User(_) => vec![],
                };
                tokens.into_iter().map(move |token| (token, place.clone()))
            })
            .collect();
        let codes = "select exists (select 1 from invite where expires > ?1)";
        let expects = db.query_row(codes, [now], |r| r.get(0)).map_err(fail)?;
        let rooms = db
            .prepare_cached("select key from room join invite using (name) where expires > ?1")
            .map_err(fail)?
            .query_map([now], |r| r.get(0))
            .map_err(fail)?
            .collect::<rusqlite::Result<_>>()
            .map_err(fail)?;
        Ok(Door {
            devices,
            expects,
            rooms,
            since,
        })
    }
    /// Lets in whatever came with the code, unless its name was taken meanwhile. The code is used
    /// up. Both at once: the door may close when it sees neither a code nor a device.
    /// A chat goes with the others of its `app`.
    pub fn join(
        &self,
        code: &str,
        app: &str,
        token: &str,
        passkey: Option<&str>,
        now: i64,
    ) -> Result<Option<String>> {
        let mut db = self.db();
        let tx = db.transaction().map_err(fail)?;
        tx.execute("delete from invite where expires <= ?1", [now])
            .map_err(fail)?;
        let invited = tx
            .query_row(
                "delete from invite where code = ?1 returning name, kind",
                [code],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(fail)?;
        let mut joined = None;
        if let Some((name, kind)) = invited {
            let owners = passkey.filter(|_| kind == kind_word(PlaceKind::Phone));
            let names = match name.as_str() {
                // Something else may have the app's name already.
                CHAT => vec![app.into(), format!("{app}-chat")],
                _ => vec![name],
            };
            // Hashes are as long as each other.
            let longest = (token.len() as i64 + 1) * CHATS - 1;
            for name in names {
                let added = tx
                    .execute(
                        "insert into place (name, kind, token, added) values (?1, ?2, ?3, ?4)
                         on conflict (name) do update
                         set token = substr(token || ' ' || excluded.token, -?5), added = excluded.added
                         where kind = 'chat' and excluded.kind = 'chat'",
                        params![name, kind, token, now, longest],
                    )
                    .map_err(fail)?;
                if added > 0 {
                    if let Some(passkey) = owners {
                        tx.execute(
                            "insert into phone select ?1, ?2
                             where not exists (select 1 from family where place = ?1)",
                            [&name, passkey],
                        )
                        .map_err(fail)?;
                    }
                    joined = Some(name);
                    break;
                }
            }
        }
        tx.commit().map_err(fail)?;
        Ok(joined)
    }
    pub fn sessions(&self, now: i64) -> Result<Vec<String>> {
        self.all("select token from session where expires > ?1", [now], |r| {
            r.get(0)
        })
    }
    pub fn add_session(&self, token: &str, expires: i64) -> Result {
        self.run("delete from session where expires < unixepoch()", params![])?;
        self.run(
            "insert into session values (?1, ?2)",
            params![token, expires],
        )
        .map(drop)
    }
    pub fn end_session(&self, token: &str) -> Result {
        self.run("delete from session where token = ?1", [token])
            .map(drop)
    }
    /// On every connected device too.
    pub fn end_sessions(&self) -> Result {
        let mut db = self.db();
        let tx = db.transaction().map_err(fail)?;
        tx.execute_batch("delete from session; delete from phone;")
            .map_err(fail)?;
        tx.commit().map_err(fail)
    }

    // Apps, their secrets and their copies.

    /// Concurrent readers share a single rebuild. The hook covers our own
    /// writes (even a rollback is safe), data_version covers other connections.
    /// Read the stamp before the rows, so a racing write forces another refresh.
    pub(crate) fn inventory(&self) -> Result<Arc<Inventory>> {
        let mut cache = self.inventory.lock().unwrap_or_else(|e| e.into_inner());
        let version = {
            let db = self.db();
            let external = db
                .prepare_cached("pragma data_version")
                .map_err(fail)?
                .query_row([], |r| r.get(0))
                .map_err(fail)?;
            (self.app_writes.load(Ordering::Relaxed), external)
        };
        if let Some(entry) = cache.as_ref()
            && entry.version == version
        {
            return Ok(entry.apps.clone());
        }
        let apps = Arc::new(
            self.apps()?
                .into_iter()
                .map(|(name, app)| {
                    (
                        name,
                        Allocation {
                            revision: app.last,
                            removed: app.removed,
                            wanted: app.wanted,
                            memory_mib: app.manifest.memory.mib,
                            disk_mib: app.manifest.disk.mib,
                            digests: app.images.into_values().map(|i| i.digest).collect(),
                        },
                    )
                })
                .collect::<Inventory>(),
        );
        *cache = Some(CachedInventory {
            version,
            apps: apps.clone(),
        });
        Ok(apps)
    }

    pub fn apps(&self) -> Result<BTreeMap<String, App>> {
        self.all("select name, record from app", [], |r| {
            Ok((r.get(0)?, r.get::<_, String>(1)?))
        })?
        .into_iter()
        .map(|(name, record)| Ok((name, parse(&record)?)))
        .collect()
    }
    pub fn app(&self, name: &str) -> Result<Option<App>> {
        let record: Option<String> = self
            .db()
            .prepare_cached("select record from app where name = ?1")
            .map_err(fail)?
            .query_row([name], |row| row.get(0))
            .optional()
            .map_err(fail)?;
        record.as_deref().map(parse).transpose()
    }
    pub fn remember_secrets(&self, app: &str, record: &App) -> Result {
        for held in record.secrets.values() {
            self.remember_secret(app, &held.value)?;
        }
        Ok(())
    }
    /// One of the server itself has no app.
    pub fn remember_secret(&self, app: &str, value: &str) -> Result {
        let sql = "insert or ignore into secret values (?1, ?2)";
        self.run(sql, [app, value]).map(drop)
    }
    /// The values of every app. One app may show another's.
    pub fn secrets(&self) -> Result<Vec<String>> {
        self.all("select value from secret", [], |r| r.get(0))
    }
    /// Newest first.
    pub fn copies(&self, app: &str) -> Result<Vec<Saved>> {
        self.all(
            "select id, at, change, record from copy where app = ?1 order by at desc, change desc",
            [app],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?
        .into_iter()
        .map(|(id, at, change, record)| {
            Ok(Saved {
                id,
                at,
                change: change.map(|id| id as u64),
                app: parse(&record)?,
                from: None,
            })
        })
        .collect()
    }
    pub fn put_copy(&self, app: &str, copy: &Saved) -> Result {
        write_copy(&self.db(), app, copy)?;
        Ok(())
    }
    pub fn forget_copy(&self, app: &str, id: &str) -> Result {
        self.run("delete from copy where app = ?1 and id = ?2", [app, id])
            .map(drop)
    }

    /// Newest first. What is in the backup of the app with that name.
    pub fn remote(&self, app: &str) -> Result<Vec<Saved>> {
        let all = self.remotes(app)?.into_iter();
        all.map(|copy| {
            Ok(Saved {
                id: copy.id,
                at: copy.at,
                change: None,
                app: parse(&copy.record)?,
                from: Some(copy.snapshot),
            })
        })
        .collect()
    }
    /// The same for anything, as it is there.
    pub fn remotes(&self, name: &str) -> Result<Vec<Remote>> {
        self.all(
            "select id, at, record from remote where app = ?1 order by at desc",
            [name],
            |r| {
                let snapshot: String = r.get(0)?;
                Ok(Remote {
                    id: format!("b{}", &snapshot[..snapshot.len().min(10)]),
                    at: r.get(1)?,
                    record: r.get(2)?,
                    snapshot,
                })
            },
        )
    }
    /// Each app in the backup by its name and the change that installed it, and its newest copy. A
    /// shared folder has no such change.
    pub fn newest_remotes(&self) -> Result<Vec<(String, u64, i64)>> {
        self.all(
            "select app, coalesce(json_extract(record, '$.born'), 0), max(at) from remote group by 1, 2",
            [],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.cast_unsigned(), r.get(2)?)),
        )
    }
    pub fn remote_ids(&self) -> Result<Vec<String>> {
        self.all("select id from remote", [], |r| r.get(0))
    }
    pub fn put_remote(&self, id: &str, app: &str, at: i64, record: &str) -> Result {
        self.run(
            "insert or replace into remote values (?1, ?2, ?3, ?4)",
            params![id, app, at, record],
        )
        .map(drop)
    }
    pub fn forget_remotes(&self, app: &str) -> Result {
        self.run("delete from remote where app = ?1", [app])
            .map(drop)
    }
    pub fn forget_all_remote(&self) -> Result {
        self.run("delete from remote", []).map(drop)
    }
    pub fn forget_remote(&self, id: &str) -> Result {
        self.run("delete from remote where id = ?1", [id]).map(drop)
    }
    pub fn put_app(&self, name: &str, app: &App) -> Result {
        self.run(
            "insert or replace into app values (?1, ?2)",
            [name, &json(app)?],
        )
        .map(drop)
    }
    /// New changes get higher numbers than this.
    pub fn reserve_changes(&self, highest: u64) -> Result {
        self.run(
            "update sqlite_sequence set seq = max(seq, ?1) where name = 'change'",
            [highest as i64],
        )
        .map(drop)
    }

    // Changes.

    pub fn windows(&self, pending: bool) -> Result<Vec<Window>> {
        self.all(
            "select c.id,c.shown,m.result,m.child from maintenance m join change c on m.id=c.id
            where ?1=0 or (m.result is null and m.child is null) order by m.id desc",
            [pending],
            |r| {
                Ok((
                    Self::read_change(r)?,
                    r.get(2)?,
                    r.get::<_, Option<i64>>(3)?.map(|id| id as u64),
                ))
            },
        )?
        .into_iter()
        .map(|(change, result, child)| Ok((Self::parse_change(change)?, result, child)))
        .collect()
    }
    pub fn close_window(&self, id: u64, result: &str) -> Result {
        self.run(
            "update maintenance set result=?2 where id=?1 and child is null and result is null",
            params![id as i64, result],
        )
        .map(drop)
    }
    pub fn checks(&self, app: &str, revision: u64) -> Result<Vec<Change>> {
        self.all(
            "select id, shown from change where app = ?1 and state = 'done'
             and json_extract(shown, '$.action.do') = 'confirm_check'
             and json_extract(shown, '$.action.revision') = ?2 order by id desc",
            params![app, revision as i64],
            Self::read_change,
        )?
        .into_iter()
        .map(Self::parse_change)
        .collect()
    }
    pub fn recovery_target(&self, app: &App) -> Result<Option<(u32, i64)>> {
        let key = format!("recovery:{}", app.born);
        self.get(&key)?.map(|v| parse(&v)).transpose()
    }

    /// One history query per installation, even on a long-lived repository.
    /// A later failure invalidates the earlier evidence for that copy.
    pub fn last_good_drill(&self, app: &str, copies: &[Saved]) -> Result<Option<i64>> {
        if copies.is_empty() {
            return Ok(None);
        }
        let ids = copies.iter().map(|copy| &copy.id).collect::<Vec<_>>();
        self.db()
            .query_row(
                "select max(json_extract(shown, '$.finished')) from change
             where state='done' and id in (
                select max(id) from change
                where app=?1 and state in ('done','failed')
                and json_extract(shown, '$.action.do')='restore_drill'
                and json_extract(shown, '$.action.copy') in (select value from json_each(?2))
                group by json_extract(shown, '$.action.copy'))",
                params![app, json(&ids)?],
                |row| row.get(0),
            )
            .map_err(fail)
    }

    pub fn last_drill(&self, app: &str, copy: &str) -> Result<Option<Change>> {
        self.db()
            .query_row(
                "select id, shown from change where app = ?1 and state in ('done','failed')
             and json_extract(shown, '$.action.do') = 'restore_drill'
             and json_extract(shown, '$.action.copy') = ?2 order by id desc limit 1",
                params![app, copy],
                Self::read_change,
            )
            .optional()
            .map_err(fail)?
            .map(Self::parse_change)
            .transpose()
    }
    pub fn receipt(&self, key: &str) -> Result<Option<(String, u64)>> {
        self.db()
            .query_row(
                "select intent,change_id from receipt where key = ?1",
                [key],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)),
            )
            .optional()
            .map_err(fail)
    }
    pub fn last_sample(&self) -> Result<Option<i64>> {
        self.db()
            .query_row("select max(at) from sample", [], |r| r.get(0))
            .map_err(fail)
    }
    pub fn sample(&self, at: i64, metrics: &serde_json::Value) -> Result {
        self.run(
            "insert or replace into sample values (?1,?2)",
            params![at, json(metrics)?],
        )?;
        self.run(
            "delete from sample where at < ?1 or at not in
            (select at from sample order by at desc limit 2016)",
            [at - 7 * 86400],
        )
        .map(drop)
    }
    pub fn samples(&self, before: Option<i64>) -> Result<Vec<serde_json::Value>> {
        self.all(
            "select metrics from sample where at < ?1 order by at desc limit 48",
            [before.unwrap_or(i64::MAX)],
            |r| r.get::<_, String>(0),
        )?
        .iter()
        .map(|text| parse(text))
        .collect()
    }

    /// Gives the change its number.
    pub fn add_change(&self, change: &mut Change, hidden: &Hidden, origin: Origin) -> Result {
        let agent = match &change.by {
            Actor::Agent { name } => Some(name),
            _ => None,
        };
        let mut connection = self.db();
        let db = connection.transaction().map_err(fail)?;
        db.execute(
            "insert into change (app, agent, created, state, shown, hidden)
             values (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                change.app,
                agent,
                change.created,
                word(change.state),
                json(change)?,
                json(hidden)?
            ],
        )
        .map_err(fail)?;
        change.id = db.last_insert_rowid() as u64;
        if let Origin::Plan(parent) = origin {
            let changed = db
                .execute(
                    "update change set shown = json_insert(shown, '$.children[#]', ?2)
                     where id = ?1 and state = 'running' and json_extract(shown, '$.action.do') = 'plan'",
                    params![parent as i64, change.id as i64],
                )
                .map_err(fail)?;
            if changed != 1 {
                return Err("The parent plan is no longer running.".into());
            }
        }
        if let Origin::Window(window) = origin
            && db.execute(
                "update maintenance set child = ?2 where id = ?1 and child is null and result is null",
                params![window as i64,change.id as i64],
            ).map_err(fail)? != 1
            && !crate::recurring::claim(&db,window,change.id)?
        {
            return Err("This window has already closed.".into());
        }
        if let Origin::Submitted(Some((key, intent))) = origin {
            db.execute(
                "insert into receipt values (?1,?2,?3)",
                params![key, intent, change.id as i64],
            )
            .map_err(fail)?;
        }
        db.commit().map_err(fail)
    }
    fn read_change(r: &Row) -> rusqlite::Result<(u64, String)> {
        Ok((r.get::<_, i64>(0)? as u64, r.get(1)?))
    }
    fn parse_change((id, shown): (u64, String)) -> Result<Change> {
        let mut change: Change = parse(&shown)?;
        change.id = id;
        Ok(change)
    }
    // Polling a change never needs its private rollback state.
    pub fn shown_change(&self, id: u64) -> Result<Option<Change>> {
        let row = self
            .db()
            .prepare_cached("select id, shown from change where id = ?1")
            .map_err(fail)?
            .query_row([id as i64], Self::read_change)
            .optional()
            .map_err(fail)?;
        row.map(Self::parse_change).transpose()
    }
    pub fn change(&self, id: u64) -> Result<Option<(Change, Hidden)>> {
        let row = self
            .db()
            .query_row(
                "select id, shown, hidden from change where id = ?1",
                [id as i64],
                |r| Ok((Self::read_change(r)?, r.get::<_, String>(2)?)),
            )
            .optional()
            .map_err(fail)?;
        row.map(|(shown, hidden)| Ok((Self::parse_change(shown)?, parse(&hidden)?)))
            .transpose()
    }
    /// Newest first.
    pub fn changes(
        &self,
        app: Option<&str>,
        before: Option<u64>,
        limit: u32,
    ) -> Result<Vec<Change>> {
        let before = before.map_or(i64::MAX, |id| id as i64);
        // A nullable OR prevents SQLite from seeking directly to this app's history.
        let rows = match app {
            Some(app) => self.all(
                "select id, shown from change where app = ?1 and id < ?2 order by id desc limit ?3",
                params![app, before, limit],
                Self::read_change,
            )?,
            None => self.all(
                "select id, shown from change where id < ?1 order by id desc limit ?2",
                params![before, limit],
                Self::read_change,
            )?,
        };
        rows.into_iter().map(Self::parse_change).collect()
    }
    pub fn changes_in(&self, state: State) -> Result<Vec<Change>> {
        self.all(
            "select id, shown from change where state = ?1 order by id",
            [word(state)],
            Self::read_change,
        )?
        .into_iter()
        .map(Self::parse_change)
        .collect()
    }
    /// How many changes agents made to an app since a time, whether or not they worked.
    pub fn count_by_agents(&self, app: &str, since: i64) -> Result<u32> {
        self.db()
            .query_row(
                "select count(*) from change where app = ?1 and agent is not null
                 and created > ?2 and state not in ('waiting', 'rejected')",
                params![app, since],
                |r| r.get(0),
            )
            .map_err(fail)
    }
    /// Backups that agents asked for since a time.
    pub fn count_agent_backups(&self, since: i64) -> Result<u32> {
        self.db()
            .query_row(
                "select count(*) from change where agent is not null and created > ?1
                 and state not in ('waiting', 'rejected') and json_extract(shown, '$.action.do') = 'backup'",
                [since],
                |r| r.get(0),
            )
            .map_err(fail)
    }
    /// All agents of one place count as one: they choose their names themselves.
    pub fn count_of_agent(&self, agent: &str, since: i64) -> Result<u32> {
        self.db()
            .query_row(
                "select count(*) from change where agent is not null and created > ?2 and (agent = ?1
                 or (instr(agent, '@') > 0 and substr(agent, instr(agent, '@') + 1) = ?3))",
                params![agent, since, place_of(agent)],
                |r| r.get(0),
            )
            .map_err(fail)
    }
    /// Changes both halves of a change, or neither.
    pub fn edit_change(&self, id: u64, edit: impl FnOnce(&mut Change, &mut Hidden)) -> Result {
        self.finish(id, None, edit)
    }
    /// Also replaces the app's record in the same transaction, with the copy the change made.
    pub fn finish(
        &self,
        id: u64,
        result: Option<(&str, &App, Option<&Saved>)>,
        edit: impl FnOnce(&mut Change, &mut Hidden),
    ) -> Result {
        let (mut change, mut hidden) = self
            .change(id)?
            .ok_or_else(|| fail(format!("change {id} is gone")))?;
        let already_done = change.state == State::Done;
        edit(&mut change, &mut hidden);
        let mut db = self.db();
        let tx = db.transaction().map_err(fail)?;
        tx.execute(
            "update change set state = ?2, shown = ?3, hidden = ?4 where id = ?1",
            params![
                id as i64,
                word(change.state),
                json(&change)?,
                json(&hidden)?
            ],
        )
        .map_err(fail)?;
        // Later history maintenance (e.g. erasing hidden data) must never replay a policy.
        if change.state == State::Done && !already_done {
            use trine_core::api::Action;
            let setting = |key: &str, value: &str| {
                tx.execute(
                    "insert or replace into setting values (?1,?2)",
                    params![key, value],
                )
                .map_err(fail)
            };
            match &change.action {
                Action::Reconnect { .. } => {
                    if let Some(app) = &hidden.before {
                        tx.execute(
                            "delete from setting where name=?1",
                            [format!("isolated:{}", app.born)],
                        )
                        .map_err(fail)?;
                        // Publish the new due time with the last release. Keep any
                        // later nightly run and leave manual backups available.
                        let earliest = change.finished.unwrap_or_else(crate::now)
                            + crate::backup::CATCH_UP_GRACE;
                        tx.execute(
                            "update setting set value=json_set(value, '$.next',
                                max(json_extract(value, '$.next'), ?1))
                             where name=?2 and not exists
                               (select 1 from setting where name glob 'isolated:*')",
                            params![earliest, crate::backup::LEDGER],
                        )
                        .map_err(fail)?;
                    }
                }
                Action::Recurring { .. } => {
                    crate::recurring::save(&tx, &change, hidden.before.as_ref())?
                }
                Action::Alerts { .. } => {
                    let previous: Option<String> = tx
                        .query_row("select value from setting where name='alerts'", [], |row| {
                            row.get(0)
                        })
                        .optional()
                        .map_err(fail)?;
                    setting(
                        "alerts",
                        &crate::alerts::apply(previous.as_deref(), id, &change.action)?,
                    )?;
                }
                Action::Objective { .. } => {
                    if let Some(app) = &hidden.before {
                        setting(
                            &format!("objective:{}", app.born),
                            &json(&(id, &change.action))?,
                        )?;
                    }
                }
                Action::AgentGuard { mode } => {
                    if mode == "revoke" {
                        // The owner may be doing this from a connected device.
                        tx.execute_batch("delete from invite; delete from place where kind != 'phone'; delete from agent; delete from setting where name glob 'grant:*';").map_err(fail)?;
                        setting("agent_guard", "frozen")?;
                    } else {
                        setting("agent_guard", mode)?;
                    }
                }
                Action::ImagePolicy { mode } => {
                    setting("image_policy", mode)?;
                }
                Action::LockBackups { until } => {
                    setting("backup_lock", &until.to_string())?;
                }
                Action::WebPolicy {
                    section, policy, ..
                } => {
                    if let Some(app) = &hidden.before {
                        setting(
                            &format!("gateway:{}:{section}", app.born),
                            &json(&(id, policy))?,
                        )?;
                    }
                }
                Action::BlockIp { address, until, .. } => {
                    if let Some(app) = &hidden.before {
                        setting(&format!("block_version:{}", app.born), &id.to_string())?;
                        let key = format!("ip:{}:{address}", app.born);
                        tx.execute("delete from setting where (name glob 'ip:*' and cast(value as integer)<=?1) or name=?2", params![crate::now(),key]).map_err(fail)?;
                        if *until > 0 {
                            setting(&key, &until.to_string())?;
                        }
                    }
                }
                Action::TrafficWatch { enabled, .. } => {
                    if let Some(app) = &hidden.before {
                        setting(
                            &format!("watch:{}", app.born),
                            if *enabled { "on" } else { "off" },
                        )?;
                    }
                }
                Action::WebAccess { .. } | Action::RateLimit { .. } => {
                    let key = if matches!(change.action, Action::WebAccess { .. }) {
                        "access"
                    } else {
                        "rate"
                    };
                    if let Some(app) = &hidden.before {
                        setting(&format!("{key}:{}", app.born), &json(&change.action)?)?;
                    }
                }
                Action::Firewall { mode, .. } => {
                    if let Some(app) = &hidden.before {
                        setting(&format!("firewall:{}", app.born), mode)?;
                    }
                }
                Action::Quarantine { .. } => {
                    if let Some(app) = &hidden.before {
                        setting(&format!("firewall:{}", app.born), "quarantine")?;
                    }
                }
                Action::RecoveryTarget { hours, .. } => {
                    if let Some(app) = &hidden.before {
                        let key = format!("recovery:{}", app.born);
                        if *hours == 0 {
                            tx.execute("delete from setting where name=?1", [key])
                                .map_err(fail)?;
                        } else {
                            let value = json(&(*hours, change.finished.unwrap_or(change.created)))?;
                            tx.execute(
                                "insert or replace into setting values (?1,?2)",
                                params![key, value],
                            )
                            .map_err(fail)?;
                        }
                    }
                }
                Action::Delegate { name, .. } => {
                    tx.execute(
                        "insert or replace into setting values (?1,?2)",
                        params![format!("grant:{name}"), json(&change.action)?],
                    )
                    .map_err(fail)?;
                }
                Action::Schedule {
                    window: Some(number),
                    ..
                } => {
                    tx.execute(
                        "update maintenance set result = 'cancelled'
                        where id = ?1 and child is null and result is null",
                        [*number as i64],
                    )
                    .map_err(fail)?;
                }
                Action::Schedule { .. } => {
                    tx.execute("insert into maintenance(id) values (?1)", [id as i64])
                        .map_err(fail)?;
                }
                _ => {}
            }
        }
        crate::recurring::settle(&tx, &change)?;
        if let (State::Done, Some(undone)) = (change.state, change.undoes) {
            tx.execute(
                "update change set shown = json_set(shown, '$.undone_by', ?2) where id = ?1",
                [undone as i64, id as i64],
            )
            .map_err(fail)?;
        }
        if let Some((name, app, copy)) = result {
            tx.execute(
                "insert or replace into app values (?1, ?2)",
                [name, &json(app)?],
            )
            .map_err(fail)?;
            if let Some(copy) = copy {
                write_copy(&tx, name, copy)?;
            }
        }
        tx.commit().map_err(fail)?;
        Ok(())
    }
    pub fn add_step(&self, id: u64, step: Step, replace_last: bool) -> Result {
        self.edit_change(id, |change, _| {
            if replace_last {
                change.steps.pop();
            }
            change.steps.push(step);
        })
    }
    /// Forgets an erased app, with every secret in its history.
    /// What the backup has of it is remembered: it is still there.
    pub fn forget_app(&self, name: &str) -> Result {
        let ids: Vec<i64> =
            self.all("select id from change where app = ?1", [name], |r| r.get(0))?;
        for id in ids {
            self.edit_change(id as u64, |_, hidden| {
                hidden.before = None;
            })?;
        }
        // A grant to restart the old app must never follow its name to a new one.
        self.run(
            "update setting set value=json_set(value, '$.mode','read_only')
                  where name glob 'grant:*' and json_extract(value,'$.app')=?1",
            [name],
        )?;
        if let Some(app) = self.app(name)? {
            self.set(&format!("recovery:{}", app.born), None)?;
            self.set(&format!("firewall:{}", app.born), None)?;
            self.set(&format!("access:{}", app.born), None)?;
            self.set(&format!("rate:{}", app.born), None)?;
        }
        self.run("delete from copy where app = ?1", [name])?;
        self.run("delete from secret where app = ?1", [name])?;
        self.run("delete from app where name = ?1", [name])
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use trine_core::paths::Paths;

    fn mode(path: &std::path::Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn setup_keeps_a_standalone_data_folder_walkable() {
        let dir = std::env::temp_dir().join(format!("trine-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = Paths {
            state: dir.clone(),
            run: dir.join("run"),
            config: dir.join("config.toml"),
            apps: dir.join("apps"),
            pages: dir.join("web"),
            programs: dir.join("lib"),
        };
        fs::write(dir.join("trine.db"), "").unwrap();
        fs::set_permissions(dir.join("trine.db"), Permissions::from_mode(0o644)).unwrap();
        let store = Store::open(&paths).unwrap();
        assert_eq!(mode(&dir), 0o755);
        for name in ["trine.db", "trine.db-wal", "trine.db-shm"] {
            assert_eq!(mode(&dir.join(name)), 0o600);
        }
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn setup_rejects_links_and_shared_writers() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("trine-private-{}", std::process::id()));
        let paths = Paths::inside(&dir);
        fs::create_dir(&dir).unwrap();
        let target = dir.join("unrelated");
        fs::write(&target, "untouched").unwrap();
        fs::set_permissions(&target, Permissions::from_mode(0o644)).unwrap();
        symlink(&dir, &paths.state).unwrap();
        assert!(Store::open(&paths).is_err());
        fs::remove_file(&paths.state).unwrap();
        fs::create_dir(&paths.state).unwrap();
        for name in [
            "trine.db",
            "trine.db-wal",
            "trine.db-shm",
            "trine.db-journal",
        ] {
            let link = paths.state.join(name);
            symlink(&target, &link).unwrap();
            assert!(Store::open(&paths).is_err());
            fs::remove_file(&link).unwrap();
        }
        fs::remove_file(paths.state.join("trine.db")).unwrap();
        fs::hard_link(&target, paths.state.join("trine.db")).unwrap();
        assert!(Store::open(&paths).is_err());
        fs::remove_file(paths.state.join("trine.db")).unwrap();
        assert_eq!(mode(&target), 0o644);
        assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");
        fs::set_permissions(&paths.state, Permissions::from_mode(0o777)).unwrap();
        assert!(Store::open(&paths).is_err());
        fs::set_permissions(&paths.state, Permissions::from_mode(0o755)).unwrap();
        Store::open(&paths).unwrap();
        assert_eq!(mode(&paths.state), STATE);
        fs::remove_dir_all(dir).unwrap();
    }
}

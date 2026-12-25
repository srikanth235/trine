//! Owner-supplied data only. Parse it off the request path. Files are
//! optional until an app relies on them, then any load failure closes that app.
use super::{Body, pages};
use hyper::{Response, StatusCode};
use ipnet::IpNet;
use maxminddb::{Reader, geoip2};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::Read,
    net::IpAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use trine_core::{gateway::Gateway, paths::Paths};

#[cfg(test)]
mod tests;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

// Work is bounded by the number of distinct prefix lengths, not the size of the feed.
#[derive(Default)]
struct Prefixes(BTreeMap<u8, HashMap<IpAddr, String>>);
impl Prefixes {
    fn parse(bytes: Vec<u8>, countries: bool) -> Result<Self, &'static str> {
        let mut result = Self::default();
        let lines = std::str::from_utf8(&bytes).map_err(|_| "invalid UTF-8")?;
        for (i, line) in lines.lines().enumerate() {
            if i >= 150_000 {
                return Err("too many lines");
            }
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let (raw, code) = if countries {
                let (prefix, code) = line.split_once(',').ok_or("expected CIDR,CC")?;
                if code.len() != 2 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
                    return Err("invalid country code");
                }
                (prefix, code)
            } else {
                (line, "")
            };
            let net = network(raw).ok_or("invalid IP prefix")?;
            if net.addr() != net.network()
                || net.addr() != net.addr().to_canonical()
                || net.prefix_len() == 0
            {
                return Err("invalid network address");
            }
            if let Some(prev) = result
                .0
                .entry(net.prefix_len())
                .or_default()
                .insert(net.addr(), code.to_owned())
                && prev != code
            {
                return Err("conflicting countries");
            }
        }
        if result.0.is_empty() {
            return Err("empty file");
        }
        Ok(result)
    }
    fn lookup(&self, ip: IpAddr) -> Option<&str> {
        self.0.iter().rev().find_map(|(&len, addresses)| {
            let net = IpNet::new(ip, len).ok()?;
            addresses.get(&net.network()).map(String::as_str)
        })
    }
    fn len(&self) -> usize {
        self.0.values().map(HashMap::len).sum()
    }
}
fn network(raw: &str) -> Option<IpNet> {
    raw.parse()
        .ok()
        .or_else(|| raw.parse::<IpAddr>().ok().map(IpNet::from))
}

type Database = Reader<Vec<u8>>;
fn database(bytes: Vec<u8>) -> Result<Database, &'static str> {
    let db = Database::from_source(bytes).map_err(|_| "invalid MMDB")?;
    if !db.metadata.database_type.contains("Country") && !db.metadata.database_type.contains("City")
    {
        return Err("expected Country or City MMDB");
    }
    db.verify().map_err(|_| "unverified MMDB")?;
    Ok(db)
}
// Ownership and mode can change within a single filesystem clock tick.
// Check them on cache hits and again on the opened file before decoding.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
    size: u64,
    owner: u32,
    mode: u32,
}

fn stamp(m: &fs::Metadata) -> Stamp {
    Stamp {
        device: m.dev(),
        inode: m.ino(),
        changed: (m.ctime(), m.ctime_nsec()),
        size: m.len(),
        owner: m.uid(),
        mode: m.mode(),
    }
}

struct Dataset<T> {
    stamp: Option<Stamp>,
    loaded: Option<i64>,
    data: Result<Arc<T>, &'static str>,
}
impl<T> Default for Dataset<T> {
    fn default() -> Self {
        Self {
            stamp: None,
            loaded: None,
            data: Err("missing"),
        }
    }
}
impl<T> Dataset<T> {
    fn load(
        &self,
        path: &Path,
        mb: u64,
        decode: impl FnOnce(Vec<u8>) -> Result<T, &'static str>,
    ) -> Self {
        let metadata = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(_) => {
                return Self {
                    data: Err("inaccessible"),
                    ..Default::default()
                };
            }
        };
        let id = stamp(&metadata);
        if self.stamp == Some(id) && self.data.is_ok() {
            return Self {
                stamp: self.stamp,
                loaded: self.loaded,
                data: self.data.clone(),
            };
        }
        let read = || {
            // SAFETY: geteuid takes no arguments and cannot fail.
            let uid = unsafe { libc::geteuid() };
            if !metadata.is_file()
                || metadata.mode() & 0o022 != 0
                || (metadata.uid() != 0 && metadata.uid() != uid)
            {
                return Err("unsafe ownership or permissions");
            }
            let limit = mb * 1024 * 1024;
            if metadata.len() > limit {
                return Err("oversized");
            }
            let mut file = File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .map_err(|_| "unreadable")?;
            let mut bytes = Vec::new();
            (&mut file)
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "read error")?;
            if bytes.len() as u64 != metadata.len()
                || stamp(&file.metadata().map_err(|_| "changed")?) != id
            {
                return Err("changed during load");
            }
            decode(bytes).map(Arc::new)
        };
        let data = read();
        Self {
            stamp: Some(id),
            loaded: data.is_ok().then(now),
            data,
        }
    }
    fn status(&self, count: impl FnOnce(&T) -> usize) -> Value {
        json!({"ready":self.data.is_ok(),"error":self.data.as_ref().err(),"loaded_at":self.loaded,
            "entries":self.data.as_deref().ok().map(count)})
    }
}

#[derive(Default)]
struct Snapshot {
    reputation: Dataset<Prefixes>,
    countries: Dataset<Prefixes>,
    mmdb: Dataset<Database>,
}
impl Snapshot {
    fn read(&self, dir: &Path) -> Self {
        Self {
            reputation: self.reputation.load(&dir.join("reputation.txt"), 8, |b| {
                Prefixes::parse(b, false)
            }),
            countries: self
                .countries
                .load(&dir.join("countries.txt"), 8, |b| Prefixes::parse(b, true)),
            mmdb: self.mmdb.load(&dir.join("country.mmdb"), 96, database),
        }
    }
    fn country(&self, ip: IpAddr) -> Result<Option<&str>, ()> {
        // A supplied but invalid file must not silently relax a deny rule.
        if let Err(reason) = self.countries.data
            && reason != "missing"
        {
            return Err(());
        }
        if let Err(reason) = self.mmdb.data
            && reason != "missing"
        {
            return Err(());
        }
        if let Ok(table) = &self.countries.data
            && let Some(country) = table.lookup(ip)
        {
            return Ok(Some(country));
        }
        if let Ok(reader) = &self.mmdb.data {
            let record = reader
                .lookup(ip)
                .map_err(|_| ())?
                .decode::<geoip2::Country>()
                .map_err(|_| ())?;
            return Ok(record.and_then(|r| r.country.iso_code));
        }
        self.countries.data.as_ref().map(|_| None).map_err(|_| ())
    }
    fn allowed(&self, g: &Gateway, ip: IpAddr, at: i64) -> Result<bool, ()> {
        let rules = &g.sources;
        let covers = |raw: &String| network(raw).is_some_and(|net| net.contains(&ip));
        if g.blocks
            .iter()
            .any(|(raw, until)| *until > at && covers(raw))
            || rules.deny.iter().any(covers)
        {
            return Ok(false);
        }
        if rules.reputation
            && self
                .reputation
                .data
                .as_ref()
                .map_err(|_| ())?
                .lookup(ip)
                .is_some()
        {
            return Ok(false);
        }
        if rules.allow_countries.is_empty() && rules.deny_countries.is_empty() {
            return Ok(true);
        }
        let country = self.country(ip)?;
        if !rules.allow_countries.is_empty() {
            return Ok(rules
                .allow_countries
                .iter()
                .any(|c| Some(c.as_str()) == country));
        }
        Ok(!rules
            .deny_countries
            .iter()
            .any(|c| Some(c.as_str()) == country))
    }
}

pub(crate) struct Datasets {
    dir: PathBuf,
    current: Arc<RwLock<Arc<Snapshot>>>,
}
impl Datasets {
    pub fn new(paths: &Paths) -> Self {
        Self {
            dir: paths.config.parent().expect("config directory").to_owned(),
            current: Default::default(),
        }
    }
    fn snapshot(&self) -> Arc<Snapshot> {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn run(&self) {
        let dir = self.dir.clone();
        let target = self.current.clone();
        tokio::spawn(async move {
            loop {
                let old = target.read().unwrap_or_else(|e| e.into_inner()).clone();
                let dir = dir.clone();
                let snapshot = tokio::task::spawn_blocking(move || old.read(&dir))
                    .await
                    .unwrap_or_default();
                *target.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(snapshot);
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
    }
    pub fn status(&self) -> Value {
        let snapshot = self.snapshot();
        json!({"reputation":snapshot.reputation.status(Prefixes::len),
            "countries":snapshot.countries.status(Prefixes::len),
            "mmdb":snapshot.mmdb.status(|db|db.metadata.node_count as usize)})
    }
    pub fn check(&self, g: &Gateway, ip: IpAddr) -> Option<Response<Body>> {
        match self.snapshot().allowed(g, ip, now()) {
            Ok(true) => None,
            Ok(false) => Some(pages::text(
                StatusCode::FORBIDDEN,
                "This network is not allowed.",
            )),
            Err(()) => Some(pages::text(
                StatusCode::SERVICE_UNAVAILABLE,
                "Waiting for access data.",
            )),
        }
    }
}

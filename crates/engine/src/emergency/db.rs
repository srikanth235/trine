//! The access changes, queue cancellations and evidence must either all
//! survive a crash or all roll back. No credential is written to history.
use crate::{auth, now, store::Store};
use rusqlite::{Connection, OptionalExtension, Result, Transaction, params};
use serde_json::{Value, json};

const KEY: &str = "emergency_key";
const STOPPED: &str = "Cancelled during emergency lockdown.";

pub(super) fn transaction<T>(
    store: &Store,
    operation: impl FnOnce(&mut Transaction<'_>) -> Result<T>,
) -> Result<T> {
    let mut connection = store.db();
    let mut tx = connection.transaction()?;
    let value = operation(&mut tx)?;
    tx.commit()?;
    Ok(value)
}

fn get(db: &Connection, name: &str) -> Result<Option<String>> {
    db.query_row("select value from setting where name=?1", [name], |row| {
        row.get(0)
    })
    .optional()
}

fn put(db: &Connection, name: &str, value: &str) -> Result<()> {
    db.execute(
        "insert or replace into setting(name,value) values (?1,?2)",
        [name, value],
    )?;
    Ok(())
}

fn evidence(db: &Connection, name: &str) -> Result<Value> {
    match get(db, name)? {
        None => Ok(Value::Null),
        Some(value) => serde_json::from_str(&value).map_err(|_| rusqlite::Error::InvalidQuery),
    }
}

pub(super) fn prepared(db: &Connection) -> Result<Value> {
    evidence(db, "emergency_prepared")
}

pub(super) fn issue(db: &Connection, digest: &str, id: u64) -> Result<()> {
    put(db, KEY, digest)?;
    put(
        db,
        "emergency_prepared",
        &json!({"change":id,"at":now()}).to_string(),
    )?;
    db.execute("delete from setting where name='emergency_checked'", [])?;
    Ok(())
}

pub(super) fn matches(db: &Connection, digest: &str) -> Result<bool> {
    Ok(get(db, KEY)?.is_some_and(|saved| auth::same(&saved, digest)))
}

// Pin the approval to one registration, including if the device was removed
// and paired under the same name in the same second. Never expose its token
// or the stored verifier to an agent.
pub(super) fn registration(db: &Connection, name: &str) -> Result<Option<String>> {
    db.query_row(
        "select kind, token from place where name=?1 and kind in ('chat','cloud','device','phone')",
        [name],
        |row| {
            let kind = match row.get::<_, String>(0)?.as_str() {
                "phone" => "the connected device",
                "device" => "the paired computer",
                "chat" => "the chat app",
                _ => "the cloud key",
            };
            let saved: String = row.get(1)?;
            let label = auth::hash(&format!("Trine registration {saved}"));
            Ok(format!("{kind} {name} (registration {})", &label[..16]))
        },
    )
    .optional()
}

fn ids(db: &Connection, sql: &str) -> Result<Vec<i64>> {
    db.prepare(sql)?.query_map([], |row| row.get(0))?.collect()
}

const WAITING: &str = "select id from change where state='waiting' order by id limit 200";
const WINDOWS: &str =
    "select id from maintenance where result is null and child is null order by id limit 200";
const RECURRING: &str = "select id from recurring where stopped is null order by id limit 200";

pub(super) fn status(db: &Connection, simulated: bool) -> Result<Value> {
    let prepared = prepared(db)?;
    let ready = !prepared.is_null() && get(db, KEY)?.is_some_and(|s| s.len() == 64);
    Ok(json!({
        "simulated":simulated,
        "agent_guard":get(db,"agent_guard")?.unwrap_or_else(||"normal".into()),
        "key_ready":ready, "prepared":prepared,
        "key_checked_at":evidence(db,"emergency_checked")?,
        "last_drill":evidence(db,"emergency_drill")?,
        "last_lockdown":evidence(db,"emergency_lockdown")?,
        "waiting":ids(db,WAITING)?,
        "queued_windows":ids(db,WINDOWS)?,
        "recurring":ids(db,RECURRING)?,
        "running":ids(db,"select id from change where state='running' order by id limit 200")?,
        "scope":"Lists show at most 200 change numbers each. Check agents for current access. Work already running may finish. Apps and automatic backups continue."
    }))
}

pub(super) fn lockdown(db: &Connection, device: Option<&str>, recovery: bool) -> Result<Value> {
    let at = now();
    let waiting = ids(db, WAITING)?;
    let windows = ids(db, WINDOWS)?;
    let recurring = ids(db, RECURRING)?;
    put(db, "agent_guard", "frozen")?;
    db.execute("delete from setting where name='setup'", [])?;
    let codes = db.execute("delete from invite", [])?;
    let sessions = db.execute("delete from session", [])? + db.execute("delete from phone", [])?;
    let places = if let Some(name) = device {
        db.execute("delete from setting where name='grant:' || ?1", [name])?;
        let removed = db.execute(
            "delete from place where name=?1 and kind in ('chat','cloud','device','phone')",
            [name],
        )?;
        if removed != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        removed
    } else {
        db.execute("delete from setting where name glob 'grant:*'", [])?;
        db.execute("delete from agent", [])?;
        db.execute("delete from place", [])?
    };
    let cancelled = db.execute(
        "update change set state='rejected',
          shown=json_insert(json_set(shown,'$.state','rejected','$.finished',?1),
                            '$.steps[#]',json_object('at',?1,'text',?2))
         where state='waiting'",
        params![at, STOPPED],
    )?;
    let closed = db.execute(
        "update maintenance set result=?1 where result is null and child is null",
        [STOPPED],
    )?;
    let stopped = db.execute(
        "update recurring set stopped=?1 where stopped is null",
        [STOPPED],
    )?;
    let event = json!({
        "at":at,"owner_recovery":recovery,"device":device,"places_revoked":places,
        "pairing_codes_cancelled":codes,"sessions_ended":sessions,
        "requests_cancelled":cancelled,"windows_cancelled":closed,"recurring_stopped":stopped,
        "requests":waiting,"windows":windows,"recurring":recurring,
    });
    put(db, "emergency_lockdown", &event.to_string())?;
    Ok(event)
}

pub(super) fn use_key(
    db: &Connection,
    digest: &str,
    password: Option<&str>,
) -> Result<Option<Value>> {
    // Verify again inside the transaction. A new key may have replaced the
    // one that matched before the password hashing step.
    if !matches(db, digest)? {
        return Ok(None);
    }
    let Some(password) = password else {
        put(db, "emergency_checked", &now().to_string())?;
        return Ok(Some(Value::Null));
    };
    db.execute("delete from setting where name in ('emergency_key','emergency_prepared','emergency_checked')",[])?;
    put(db, "password", password)?;
    db.execute("delete from setting where name = 'owner_factor'", [])?;
    lockdown(db, None, true).map(Some)
}

// Only simulated servers can run this. Use the actual recovery path with a
// throwaway verifier, then roll the savepoint back before reporting the drill.
pub(super) fn drill(tx: &mut Transaction<'_>, digest: &str, password: &str) -> Result<()> {
    let mut test = tx.savepoint()?;
    issue(&test, digest, 0)?;
    let result = use_key(&test, digest, Some(password))?.ok_or(rusqlite::Error::InvalidQuery)?;
    if matches(&test, digest)? || get(&test, "agent_guard")?.as_deref() != Some("frozen") {
        return Err(rusqlite::Error::InvalidQuery);
    }
    test.rollback()?;
    test.commit()?;
    put(
        tx,
        "emergency_drill",
        &json!({"at":now(),"simulated":true,"rolled_back":true,"would_cancel":result}).to_string(),
    )
}

pub(super) fn done(db: &Connection, id: u64) -> Result<()> {
    let rows = db.execute(
        "update change set state='done',
          shown=json_insert(json_set(shown,'$.state','done','$.finished',?1),
                            '$.steps[#]',json_object('at',?1,'text','Done.'))
         where id=?2 and state='running'",
        params![now(), id as i64],
    )?;
    if rows != 1 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}

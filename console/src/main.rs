mod mail;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};
use trine_control::{
    listener,
    manifest::{BOOT_BUDGET_MIB, Manifest},
    mem, valid,
};
const HOST: &str = "127.0.0.1:4176";
const ORIGIN: &str = "http://127.0.0.1:4176";
struct App {
    manifest: Mutex<Manifest>,
    db: Mutex<Connection>,
    key: String,
    sessions: Mutex<HashMap<String, Session>>,
    tickets: Mutex<HashMap<String, Instant>>,
    operations: tokio::sync::Mutex<()>,
}
/// Browsers send cookies to every port of a host, so guest apps on 127.0.0.1 receive ours.
/// The cookie therefore only opens site previews. The API needs the session token, which the
/// console sends in a header and no other port can read.
struct Session {
    view: String,
    expires: Instant,
}
type Shared = Arc<App>;
type Error = (StatusCode, Json<Value>);
type ResultJson = Result<Json<Value>, Error>;
fn error(code: StatusCode, msg: &str) -> Error {
    (code, Json(json!({"error":msg})))
}
fn internal<E: std::fmt::Display>(e: E) -> Error {
    eprintln!("{e}");
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Trine could not read the service. Try again.",
    )
}
fn random() -> Result<String, Error> {
    let mut buf = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(internal)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}
fn header<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|s| s.to_str().ok()).unwrap_or("")
}
fn cookie(h: &HeaderMap) -> &str {
    header(h, "cookie")
        .split(';')
        .find_map(|s| s.trim().strip_prefix("trine="))
        .unwrap_or("")
}
fn is_site(path: &str) -> bool {
    path.starts_with("/api/vms/") && path.ends_with("/site")
}
fn allowed(sessions: &HashMap<String, Session>, h: &HeaderMap, site: bool) -> bool {
    sessions.contains_key(header(h, "x-trine-session"))
        || (site && sessions.values().any(|s| s.view == cookie(h)))
}
#[test]
fn cookie_only_opens_sites() {
    let sessions = HashMap::from([(
        "token".to_owned(),
        Session {
            view: "view".into(),
            expires: Instant::now() + Duration::from_secs(9),
        },
    )]);
    let with = |name: &'static str, value: &'static str| {
        let mut h = HeaderMap::new();
        h.insert(name, value.parse().unwrap());
        h
    };
    let cookie = with("cookie", "other=1; trine=view");
    assert!(allowed(&sessions, &cookie, true) && !allowed(&sessions, &cookie, false));
    assert!(allowed(&sessions, &with("x-trine-session", "token"), false));
    assert!(!allowed(&sessions, &with("x-trine-session", "view"), false));
    assert!(!allowed(&sessions, &with("cookie", "trine=token"), true));
    assert!(!allowed(&sessions, &HeaderMap::new(), true));
}
async fn guard(State(a): State<Shared>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let path = req.uri().path();
    let origin = header(h, "origin");
    if header(h, "host") != HOST
        || (!origin.is_empty() && origin != ORIGIN)
        || (req.method() == "POST" && (origin != ORIGIN || header(h, "x-trine") != "1"))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if path.starts_with("/api/") && !matches!(path, "/api/login" | "/api/ticket") {
        let mut sessions = a.sessions.lock().unwrap();
        sessions.retain(|_, s| s.expires > Instant::now());
        if !allowed(&sessions, h, is_site(path)) {
            return error(StatusCode::UNAUTHORIZED, "Connect to your Pi to continue.")
                .into_response();
        }
    }
    let site = is_site(path);
    let mut r = next.run(req).await;
    for (name, value) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        (
            "content-security-policy",
            if site {
                "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
            } else {
                "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'self'; style-src 'self' 'unsafe-inline'"
            },
        ),
    ] {
        r.headers_mut().insert(name, value.parse().unwrap());
    }
    r
}
fn key_ok(a: &App, v: &Value) -> bool {
    bool::from(
        a.key
            .as_bytes()
            .ct_eq(v["key"].as_str().unwrap_or("").as_bytes()),
    )
}
fn denied() -> Error {
    error(
        StatusCode::UNAUTHORIZED,
        "Invalid key or expired sign-in link.",
    )
}
async fn ticket(State(a): State<Shared>, Json(v): Json<Value>) -> ResultJson {
    if !key_ok(&a, &v) {
        return Err(denied());
    }
    let token = random()?;
    let mut map = a.tickets.lock().unwrap();
    map.retain(|_, t| *t > Instant::now());
    map.insert(token.clone(), Instant::now() + Duration::from_secs(60));
    Ok(Json(json!({"ticket":token})))
}
async fn login(State(a): State<Shared>, Json(v): Json<Value>) -> Result<Response, Error> {
    if !key_ok(&a, &v)
        && !a
            .tickets
            .lock()
            .unwrap()
            .remove(v["ticket"].as_str().unwrap_or(""))
            .is_some_and(|t| t > Instant::now())
    {
        return Err(denied());
    }
    let (token, view) = (random()?, random()?);
    a.sessions.lock().unwrap().insert(
        token.clone(),
        Session {
            view: view.clone(),
            expires: Instant::now() + Duration::from_secs(28800),
        },
    );
    Ok((
        [(
            "set-cookie",
            format!("trine={view}; Path=/api/vms; HttpOnly; SameSite=Strict; Max-Age=28800"),
        )],
        Json(json!({"session":token})),
    )
        .into_response())
}
async fn logout(State(a): State<Shared>, h: HeaderMap) -> impl IntoResponse {
    a.sessions
        .lock()
        .unwrap()
        .remove(header(&h, "x-trine-session"));
    (
        [(
            "set-cookie",
            "trine=; Path=/api/vms; HttpOnly; SameSite=Strict; Max-Age=0",
        )],
        Json(json!({"ok":true})),
    )
}
/// Longer than the broker's slowest stop, start and health check together, so an operation that
/// succeeds is never reported as failed.
const OPERATION: Duration = Duration::from_secs(240);
async fn broker(cmd: String) -> Result<Value, Error> {
    ask(cmd, Duration::from_secs(60)).await
}
async fn ask(cmd: String, wait: Duration) -> Result<Value, Error> {
    let bytes = tokio::time::timeout(wait, async {
        let mut s = UnixStream::connect("/run/trine-broker.sock").await?;
        s.write_all(format!("{cmd}\n").as_bytes()).await?;
        let mut bytes = vec![];
        s.take(262144).read_to_end(&mut bytes).await?;
        Ok::<_, io::Error>(bytes)
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    let v: Value = serde_json::from_slice(&bytes).map_err(internal)?;
    if let Some(msg) = v["error"].as_str() {
        return Err(error(StatusCode::BAD_GATEWAY, msg));
    }
    Ok(v)
}
fn database(path: &str) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS vms(id INTEGER PRIMARY KEY CHECK(id BETWEEN 1 AND 16),name TEXT NOT NULL UNIQUE COLLATE NOCASE);
 CREATE TABLE IF NOT EXISTS samples(at INTEGER PRIMARY KEY,host INTEGER NOT NULL,workers INTEGER NOT NULL);
 CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY,vm INTEGER,action TEXT,result TEXT,at INTEGER DEFAULT (unixepoch()));")?;
    Ok(db)
}
fn discover(db: &Connection, manifest: &Manifest) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    for app in &manifest.apps {
        tx.execute("DELETE FROM vms WHERE id=?", [app.id])?;
    }
    for app in &manifest.apps {
        tx.execute(
            "INSERT INTO vms(id,name) VALUES (?,?)",
            params![app.id, app.name],
        )?;
    }
    tx.commit()
}
fn registered(a: &App, id: u8) -> Result<(), Error> {
    if !valid(id)
        || !a
            .db
            .lock()
            .unwrap()
            .query_row("SELECT EXISTS(SELECT 1 FROM vms WHERE id=?)", [id], |r| {
                r.get::<_, bool>(0)
            })
            .map_err(internal)?
    {
        return Err(error(StatusCode::NOT_FOUND, "Unknown VM"));
    }
    Ok(())
}
fn record_sample(db: &Connection, minute: i64, host: u64, workers: u64) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT OR REPLACE INTO samples VALUES(?,?,?)",
        params![minute, host, workers],
    )?;
    tx.execute(
        "DELETE FROM samples WHERE at<=? OR at>?",
        params![minute - 1440, minute],
    )?;
    tx.commit()
}
/// Adds a finished job or backup to the activity list once.
fn record_result(db: &Connection, at: &Value, action: &str, vm: &Value, ok: bool) {
    let Some(at) = at.as_i64() else { return };
    if let Err(e) = db.execute(
        "INSERT INTO events(vm,action,result,at) SELECT ?1,?2,?3,?4
         WHERE NOT EXISTS(SELECT 1 FROM events WHERE action=?2 AND at=?4 AND vm IS ?1)",
        params![vm.as_i64(), action, if ok { "ok" } else { "error" }, at],
    ) {
        eprintln!("Activity: {e}");
    }
}
fn record_work(db: &Connection, task: Option<&Value>, backup: Option<&Value>) {
    if let Some(task) = task
        && let Some(kind) = task["kind"].as_str()
        && matches!(task["phase"].as_str(), Some("complete" | "failed"))
    {
        record_result(
            db,
            &task["at"],
            kind,
            &task["id"],
            task["phase"] == "complete",
        );
    }
    if let Some(backup) = backup {
        match backup["phase"].as_str() {
            Some("complete") => {
                record_result(db, &backup["last"], "backup", &Value::Null, true);
                for id in backup["skipped"].as_array().into_iter().flatten() {
                    record_result(db, &backup["last"], "copy", id, false);
                }
            }
            Some("failed") => {
                record_result(db, &backup["started"], "backup", &backup["slot"], false)
            }
            _ => {}
        }
    }
}
fn read_json(file: &str) -> Option<Value> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}
const TASK: &str = "/var/lib/trine-control/job.json";
const BACKUP: &str = "/var/lib/trine-control/status.json";
#[test]
fn finished_work_is_listed_once() -> rusqlite::Result<()> {
    let db = database(":memory:")?;
    let done = json!({"phase":"complete","kind":"restore","id":3,"at":100});
    let failed = json!({"phase":"failed","started":90,"slot":4});
    for _ in 0..3 {
        record_work(&db, Some(&done), Some(&failed));
        record_work(
            &db,
            Some(&json!({"phase":"running","kind":"undo","id":3,"at":101})),
            None,
        );
        record_work(
            &db,
            Some(&json!({"phase":"complete","message":"old","at":1})),
            None,
        );
    }
    let partial = json!({"phase":"complete","last":110,"skipped":[5,6]});
    for _ in 0..2 {
        record_work(&db, None, Some(&partial));
    }
    let rows = db
        .prepare("SELECT vm,action,result,at FROM events ORDER BY at,vm")?
        .query_map([], |r| {
            Ok((
                r.get::<_, Option<u8>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(
        rows,
        [
            (Some(4), "backup".into(), "error".into(), 90),
            (Some(3), "restore".into(), "ok".into(), 100),
            (None, "backup".into(), "ok".into(), 110),
            (Some(5), "copy".into(), "error".into(), 110),
            (Some(6), "copy".into(), "error".into(), 110)
        ]
    );
    Ok(())
}
fn history(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    db.prepare("SELECT MAX(at), MAX(host), MAX(workers) FROM samples GROUP BY at/10 ORDER BY 1")?
        .query_map([],|r|Ok(json!({"time":r.get::<_,u64>(0)?*60000,"host":r.get::<_,u64>(1)?,"workers":r.get::<_,u64>(2)?})))?.collect()
}
async fn collect(a: Shared) {
    let mut ticks = tokio::time::interval(Duration::from_secs(60));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        if let (Ok((total, available)), Ok(Value::Object(snapshot))) =
            (mem(), broker("state".into()).await)
        {
            let workers = snapshot.values().filter_map(|v| v["pss"].as_u64()).sum();
            let minute = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                / 60;
            let db = a.db.lock().unwrap();
            record_work(&db, read_json(TASK).as_ref(), read_json(BACKUP).as_ref());
            if let Err(e) =
                record_sample(&db, minute as i64, total.saturating_sub(available), workers)
            {
                eprintln!("Memory sample: {e}");
            }
        }
    }
}
#[test]
fn history_is_bounded() -> rusqlite::Result<()> {
    let db = database(":memory:")?;
    for i in 0..1500 {
        record_sample(&db, i, 100, 50)?;
    }
    record_sample(&db, 1499, 123, 60)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM samples", [], |r| r.get::<_, i64>(0))?,
        1440
    );
    let h = history(&db)?;
    assert_eq!(h.len(), 144);
    assert_eq!(h.last().unwrap()["host"], 123);
    Ok(())
}
async fn state(State(a): State<Shared>) -> ResultJson {
    let metrics = broker("state".into()).await?;
    let (total, available) = mem().map_err(internal)?;
    let fresh = Manifest::load().map_err(internal)?;
    let mut current = a.manifest.lock().unwrap();
    let db = a.db.lock().unwrap();
    let working = std::path::Path::new("/var/lib/trine-control/working").exists();
    if !working && serde_json::to_vec(&fresh).ok() != serde_json::to_vec(&*current).ok() {
        discover(&db, &fresh).map_err(internal)?;
        *current = fresh;
    }
    let snapshots = read_json("/var/lib/trine-control/snapshots.json");
    let task = read_json(TASK);
    let backup = read_json(BACKUP);
    let catalog = read_json("/etc/trine/catalog.json");
    let network = read_json("/var/lib/trine-control/network.json");
    record_work(&db, task.as_ref(), backup.as_ref());
    let vms = db
        .prepare("SELECT id,name FROM vms ORDER BY id")
        .map_err(internal)?
        .query_map([], |r| {
            let id = r.get::<_, u8>(0)?;
            let m = &metrics[id.to_string()];
            let policy = current.app(id);
            let undo=std::path::Path::new(&format!("/var/lib/trine-control/undo-{id}")).exists();
            let paused = std::path::Path::new(&format!("/var/lib/trine-control/paused/{id}")).exists();
            Ok(json!({
               "id":id, "name":r.get::<_,String>(1)?, "assigned":policy.map_or(128,|p|p.guest_mib),
               "undo":undo,"app":policy.map_or("Zola",|p|p.profile.name()),"policy":policy,"paused":paused,"restarts":m["restarts"],
               "state":m["state"].as_str().unwrap_or("inactive"), "pss":m["pss"],
               "pid":m["pid"], "healthy":m["healthy"]==true,
               "cgroup":m["cgroup"], "result":m["result"]
            }))
        })
        .map_err(internal)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(internal)?;
    let events=db.prepare("SELECT name,action,result,at FROM events LEFT JOIN vms ON vms.id=events.vm ORDER BY at DESC,events.id DESC LIMIT 40").map_err(internal)?.query_map([],|r|Ok(json!({"name":r.get::<_,Option<String>>(0)?,"action":r.get::<_,String>(1)?,"result":r.get::<_,String>(2)?,"at":r.get::<_,u64>(3)?}))).map_err(internal)?.collect::<rusqlite::Result<Vec<_>>>().map_err(internal)?;
    let temp = fs::read_to_string("/sys/class/thermal/thermal_zone0/temp")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok());
    Ok(Json(
        json!({"history":history(&db).map_err(internal)?,"task":task,"working":working,"network":network,"catalog":catalog,"snapshots":snapshots,"schedule":current.backups,"backup":backup,"budget":BOOT_BUDGET_MIB,"total":total,"available":available,"vms":vms,"events":events,"temp":temp}),
    ))
}
async fn create(State(a): State<Shared>, Json(v): Json<Value>) -> ResultJson {
    let name = v["name"].as_str().unwrap_or("").trim();
    if !(1..=36).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Choose a name of 1–36 characters.",
        ));
    }
    let busy = || error(StatusCode::CONFLICT, "Another operation is in progress.");
    let _permit = a.operations.try_lock().map_err(|_| busy())?;
    if std::path::Path::new("/var/lib/trine-control/working")
        .try_exists()
        .map_err(internal)?
    {
        return Err(busy());
    }
    let mut current = a.manifest.lock().unwrap();
    let fresh = Manifest::load().map_err(internal)?;
    let mut db = a.db.lock().unwrap();
    if serde_json::to_vec(&fresh).map_err(internal)?
        != serde_json::to_vec(&*current).map_err(internal)?
    {
        discover(&db, &fresh).map_err(internal)?;
        *current = fresh;
    }
    let tx = db.transaction().map_err(internal)?;
    tx.execute("INSERT INTO vms(name) VALUES (?)", [name])
        .map_err(|_| {
            error(
                StatusCode::CONFLICT,
                "Use a unique name. This Pi supports 16 slots.",
            )
        })?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO events(vm,action,result) VALUES (?,'create','ok')",
        [id],
    )
    .map_err(internal)?;
    tx.commit().map_err(internal)?;
    Ok(Json(json!({"id":id})))
}
async fn logs(State(a): State<Shared>, Path(id): Path<u8>) -> ResultJson {
    registered(&a, id)?;
    broker(format!("logs {id}")).await.map(Json)
}
async fn settings() -> ResultJson {
    broker("settings".into()).await.map(Json)
}
async fn environment(State(a): State<Shared>, Path(id): Path<u8>) -> ResultJson {
    registered(&a, id)?;
    broker(format!("environment {id}")).await.map(Json)
}
async fn manage(State(a): State<Shared>, Json(job): Json<trine_control::jobs::Job>) -> ResultJson {
    if let trine_control::jobs::Job::Settings { edit, .. } = &job {
        edit.check()
            .map_err(|e| error(StatusCode::BAD_REQUEST, &e.to_string()))?;
    }
    if !job.validate() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Invalid maintenance request.",
        ));
    }
    let _permit = a
        .operations
        .try_lock()
        .map_err(|_| error(StatusCode::CONFLICT, "Another operation is in progress."))?;
    let line = serde_json::to_string(&job).map_err(internal)?;
    broker(format!("job {line}")).await.map(Json)
}
async fn backup(State(a): State<Shared>) -> ResultJson {
    let _permit = a
        .operations
        .try_lock()
        .map_err(|_| error(StatusCode::CONFLICT, "Another operation is in progress."))?;
    broker("backup".into()).await.map(Json)
}
async fn site(State(a): State<Shared>, Path(id): Path<u8>) -> Result<Response, Error> {
    if a.manifest
        .lock()
        .unwrap()
        .app(id)
        .is_some_and(|p| p.profile.name() != "Zola")
    {
        return Err(error(StatusCode::NOT_FOUND, "Unknown site"));
    }
    registered(&a, id)?;
    let page = broker(format!("page {id}")).await?;
    let html = page["html"]
        .as_str()
        .ok_or_else(|| error(StatusCode::BAD_GATEWAY, "Page unavailable"))?;
    Ok(axum::response::Html(html.to_owned()).into_response())
}
async fn action(State(a): State<Shared>, Path((id, op)): Path<(u8, String)>) -> ResultJson {
    registered(&a, id)?;
    if !matches!(op.as_str(), "start" | "stop" | "restart") {
        return Err(error(StatusCode::BAD_REQUEST, "Unknown action"));
    }
    // Its own task, so closing the page neither loses the event nor lets a second operation in.
    tokio::spawn(async move {
        let _permit = a
            .operations
            .try_lock()
            .map_err(|_| error(StatusCode::CONFLICT, "Another operation is in progress."))?;
        let result = ask(format!("{op} {id}"), OPERATION).await;
        a.db.lock()
            .unwrap()
            .execute(
                "INSERT INTO events(vm,action,result) VALUES (?,?,?)",
                params![id, op, if result.is_ok() { "ok" } else { "error" }],
            )
            .map_err(internal)?;
        result.map(Json)
    })
    .await
    .map_err(internal)?
}
async fn asset(Path(name): Path<String>) -> Response {
    let mime = match name.as_str() {
        "app.js" => "text/javascript",
        "app.css" => "text/css",
        "sans.woff2" | "serif.woff2" => "font/woff2",
        "index.html" => "text/html; charset=utf-8",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match fs::read(format!("/opt/trine/web/{name}")) {
        Ok(b) => ([("Content-Type", mime)], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let key = fs::read_to_string("/etc/trine/key")?.trim().to_string();
    assert_eq!(key.len(), 64);
    let db = database("/var/lib/trine-ui/control.db")?;
    let manifest = Manifest::load()?;
    discover(&db, &manifest)?;
    let a = Arc::new(App {
        manifest: Mutex::new(manifest),
        db: Mutex::new(db),
        key,
        sessions: Mutex::default(),
        tickets: Mutex::default(),
        operations: tokio::sync::Mutex::new(()),
    });
    tokio::spawn(collect(a.clone()));
    let router = Router::new()
        .route("/", get(|| asset(Path("index.html".to_owned()))))
        .route("/{name}", get(asset))
        .route("/api/ticket", post(ticket))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/state", get(state))
        .route("/api/backup", post(backup))
        .route(
            "/api/manage",
            post(manage).layer(DefaultBodyLimit::max(60000)),
        )
        .route("/api/settings", get(settings))
        .route("/api/vms/{id}/environment", get(environment))
        .route(
            "/api/mail",
            post(mail::handle).layer(DefaultBodyLimit::max(24576)),
        )
        .route("/api/vms", post(create))
        .route("/api/vms/{id}/logs", get(logs))
        .route("/api/vms/{id}/site", get(site))
        .route("/api/vms/{id}/{action}", post(action))
        .layer(DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn_with_state(a.clone(), guard))
        .with_state(a);
    let l = listener()?;
    l.set_nonblocking(true)?;
    axum::serve(UnixListener::from_std(l)?, router).await?;
    Ok(())
}
#[test]
fn slots_are_bounded() {
    let db = database(":memory:").unwrap();
    let manifest = Manifest::parse(include_str!("../autonomy/trine.toml")).unwrap();
    discover(&db, &manifest).unwrap();
    discover(&db, &manifest).unwrap();
    assert!(
        db.execute("INSERT INTO vms(name) VALUES ('preview')", [])
            .is_err()
    );
    for i in 5..=16 {
        db.execute("INSERT INTO vms(name) VALUES (?)", [i.to_string()])
            .unwrap();
    }
    assert!(
        db.execute("INSERT INTO vms(name) VALUES ('overflow')", [])
            .is_err()
    );
}

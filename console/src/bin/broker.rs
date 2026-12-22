use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use trine_control::{JOB_BOOT, boot_id, listener, manifest::Manifest, mem, read_kib, valid};

fn unit(i: u8) -> String {
    format!("trine-vm@{i}.service")
}
fn command(program: &str, args: &[&str]) -> io::Result<String> {
    let out = Command::new(program).args(args).output()?;
    if !out.status.success() {
        return Err(io::Error::other("systemd request failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
fn guest(id: u8, stop: bool) -> io::Result<bool> {
    let mut s = UnixStream::connect(format!("/run/trine-vm-{id}/http.sock"))?;
    let timeout = Some(Duration::from_millis(350));
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    s.write_all(if stop {
        b"TRINE EXIT\n"
    } else {
        b"GET / HTTP/1.0\r\n\r\n"
    })?;
    let mut buf = [0; 12];
    s.read_exact(&mut buf[..if stop { 9 } else { 12 }])?;
    Ok(if stop {
        buf.starts_with(b"stopping\n")
    } else {
        buf.starts_with(b"HTTP/1.") && &buf[8..] == b" 200"
    })
}
fn group_path(raw: &str, id: u8) -> Option<std::path::PathBuf> {
    let name = unit(id);
    let group = raw.lines().find_map(|line| line.strip_prefix("0::/"))?;
    if group.split('/').any(|s| matches!(s, "" | "." | ".."))
        || group.rsplit('/').next() != Some(name.as_str())
    {
        return None;
    }
    Some(std::path::Path::new("/sys/fs/cgroup").join(group))
}

fn accounting(pid: u32, id: u8) -> Option<Value> {
    if pid == 0 {
        return None;
    }
    let membership = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let dir = group_path(&membership, id)?;
    let read = |file: &str| {
        fs::read_to_string(dir.join(file))
            .ok()
            .map(|v| v.trim().to_owned())
    };
    let bytes = |file: &str| read(file)?.parse::<u64>().ok();
    Some(json!({
        "current":bytes("memory.current")?,
        "peak":bytes("memory.peak"),
        "max":read("memory.max")?,
        "swapMax":read("memory.swap.max")
    }))
}
/// Memory a restart gives back before the app starts again. File cache is left out because
/// `MemAvailable` already counts it.
fn held(stat: &str) -> u64 {
    let bytes = |key: &str| {
        stat.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(' ')?.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (bytes("anon") + bytes("shmem")) / 1024
}
fn freed_by_restart(id: u8) -> u64 {
    let read = || -> io::Result<u64> {
        let pid = command(
            "/usr/bin/systemctl",
            &["show", "-p", "MainPID", "--value", &unit(id)],
        )?;
        let member = match pid.trim() {
            "" | "0" => return Ok(0),
            pid => fs::read_to_string(format!("/proc/{pid}/cgroup"))?,
        };
        let dir = group_path(&member, id).ok_or(io::ErrorKind::NotFound)?;
        Ok(held(&fs::read_to_string(dir.join("memory.stat"))?))
    };
    read().unwrap_or(0)
}
/// KiB. An app may use its whole cap, and 512 MiB stays free for everything else.
fn fits(available: u64, freed: u64, cap_mib: u32) -> bool {
    available + freed >= u64::from(cap_mib + 512) * 1024
}
#[test]
fn restart_counts_the_memory_it_frees() {
    let stat = "anon 629145600\nfile 104857600\nanon_thp 1\nshmem 1048576\n";
    assert_eq!(held(stat), 601 * 1024);
    assert_eq!(held(""), 0);
    // OpenCode: an 896 MiB cap with 1.2 GiB available.
    assert!(!fits(1200 * 1024, 0, 896));
    assert!(fits(1200 * 1024, held(stat), 896));
}
#[test]
fn group_belongs_to_worker() {
    assert!(group_path("0::/system.slice/trine-vm@2.service\n", 2).is_some());
    assert!(group_path("0::/system.slice/trine-vm@1.service\n", 2).is_none());
    assert!(group_path("0::/../../trine-vm@2.service", 2).is_none());
    assert!(group_path("1:memory:/trine-vm@2.service", 2).is_none());
}
fn status() -> io::Result<Value> {
    let out = command(
        "/usr/bin/systemctl",
        &[
            "show",
            "--property=Id,ActiveState,MainPID,Result,NRestarts",
            "trine-vm@*.service",
        ],
    )?;
    let mut rows = json!({});
    for block in out.split("\n\n") {
        let field = |key: &str| block.lines().find_map(|line| line.strip_prefix(key));
        let Some(id) = field("Id=trine-vm@")
            .and_then(|v| v.strip_suffix(".service"))
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|i| valid(*i))
        else {
            continue;
        };
        let pid = field("MainPID=")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        let state = field("ActiveState=").unwrap_or("unknown");
        let pss = if pid > 0 {
            fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
                .ok()
                .and_then(|v| read_kib(&v, "Pss:"))
        } else {
            None
        };
        let healthy = state == "active" && guest(id, false).unwrap_or(false);
        rows[id.to_string()] = json!({
            "restarts":field("NRestarts=").and_then(|x|x.parse::<u32>().ok()),"state":state,"pid":pid,"pss":pss,"healthy":healthy,
            "cgroup":accounting(pid,id),"result":field("Result=")
        });
    }
    Ok(rows)
}
fn html(reply: &str) -> Option<&str> {
    let (headers, body) = reply.split_once("\r\n\r\n")?;
    let mut lines = headers.split("\r\n");
    if lines.next()? != "HTTP/1.1 200 OK" || body.is_empty() {
        return None;
    }
    let mut lengths = lines.filter_map(|l| l.strip_prefix("Content-Length: "));
    let size = lengths.next()?.parse::<usize>().ok()?;
    if lengths.next().is_some() || size > 32768 || size != body.len() {
        return None;
    }
    Some(body)
}

fn page(id: u8) -> io::Result<Value> {
    let mut s = UnixStream::connect(format!("/run/trine-vm-{id}/http.sock"))?;
    let budget = Duration::from_secs(2);
    let start = std::time::Instant::now();
    s.set_write_timeout(Some(budget))?;
    s.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
    let mut output = Vec::new();
    let mut buf = [0; 4096];
    let invalid = || io::Error::other("Could not load the Zola page");
    loop {
        let remaining = budget.checked_sub(start.elapsed()).ok_or_else(invalid)?;
        s.set_read_timeout(Some(remaining))?;
        let n = s.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if output.len() + n > 36864 {
            return Err(invalid());
        }
        output.extend_from_slice(&buf[..n]);
    }
    let body = html(std::str::from_utf8(&output).map_err(|_| invalid())?).ok_or_else(invalid)?;
    Ok(json!({"html":body}))
}

#[test]
fn page_contract() {
    assert_eq!(
        html("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX-Trine-Owner: private\r\n\r\nok"),
        Some("ok")
    );
    assert!(html("HTTP/1.1 302 Found\r\nContent-Length: 2\r\n\r\nok").is_none());
    assert!(html("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok").is_none());
    assert!(html("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nok").is_none());
    assert!(
        html(&format!(
            "HTTP/1.1 200 OK\r\nContent-Length: 32769\r\n\r\n{}",
            "x".repeat(32769)
        ))
        .is_none()
    );
}

fn exclusive() -> io::Result<fs::File> {
    let lock = fs::File::open("/var/lib/trine-control/operations.lock")?;
    lock.try_lock()
        .map_err(|_| io::Error::other("A maintenance task is running. Try again later."))?;
    Ok(lock)
}
/// A power cut leaves a queued job or a running backup on record with nothing working on it.
/// Checked once per broker start, before the first state report or job.
fn clear_interrupted() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Err(e) = interrupted_job().and_then(|_| interrupted_backup()) {
            eprintln!("Interrupted work: {e}");
        }
    });
}
fn interrupted_job() -> io::Result<()> {
    if !std::path::Path::new("/var/lib/trine-control/working").try_exists()?
        || fs::read_to_string(JOB_BOOT).ok() == Some(boot_id()?)
    {
        return Ok(());
    }
    // The job sees that it belongs to another boot, stops, and its cleanup releases the lock.
    command(
        "/usr/bin/systemctl",
        &["start", "--no-block", "trine-job.service"],
    )?;
    Ok(())
}
fn interrupted_backup() -> io::Result<()> {
    let path = "/var/lib/trine-control/status.json";
    let Some(mut status) = fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return Ok(());
    };
    if status["phase"] != "running" {
        return Ok(());
    }
    let state = command(
        "/usr/bin/systemctl",
        &[
            "show",
            "-p",
            "ActiveState",
            "--value",
            "trine-backup.service",
        ],
    )?;
    if !matches!(state.trim(), "inactive" | "failed") {
        return Ok(());
    }
    status["phase"] = json!("failed");
    let next = format!("{path}.next");
    fs::write(&next, status.to_string())?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&next, fs::Permissions::from_mode(0o644))?;
    fs::rename(next, path)
}
fn handle(input: &str) -> io::Result<Value> {
    if input == "settings" {
        return trine_control::settings::public(&trine_control::environment::read()?);
    }
    if input == "state" {
        clear_interrupted();
        return status();
    }
    if let Some(raw) = input.strip_prefix("job ") {
        let job = serde_json::from_str::<trine_control::jobs::Job>(raw)
            .map_err(|_| io::Error::other("Invalid task"))?;
        if !job.validate() {
            return Err(io::Error::other("Invalid parameters"));
        }
        clear_interrupted();
        let _lock = exclusive()?;
        match &job {
            trine_control::jobs::Job::Settings { revision, edit } => {
                trine_control::settings::change(
                    &trine_control::environment::read()?,
                    *revision,
                    edit,
                    &Manifest::load()?,
                )?;
            }
            trine_control::jobs::Job::Environment { id, set, remove } => {
                trine_control::settings::edit_local(
                    &trine_control::environment::read()?,
                    *id,
                    set,
                    remove,
                )?;
            }
            _ => {}
        }
        use std::os::unix::fs::OpenOptionsExt;
        if std::path::Path::new("/var/lib/trine-control/working").try_exists()? {
            return Err(io::Error::other("An operation is pending."));
        }
        fs::write(JOB_BOOT, boot_id()?)?;
        let encrypted = trine_control::vault::Record::Job.seal(raw.as_bytes())?;
        let path = "/var/lib/trine-control/working";
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| io::Error::other("An operation is pending."))?;
        let queued = (|| -> io::Result<()> {
            f.write_all(&encrypted)?;
            f.sync_all()?;
            command(
                "/usr/bin/systemctl",
                &["start", "--no-block", "trine-job.service"],
            )?;
            Ok(())
        })();
        if queued.is_err() {
            let _ = fs::remove_file(path);
        }
        queued?;
        return Ok(json!({"queued":true}));
    }
    if input == "backup" {
        clear_interrupted();
        let _lock = exclusive()?;
        command(
            "/usr/bin/systemctl",
            &["start", "--no-block", "trine-backup.service"],
        )?;
        return Ok(json!({"queued":true}));
    }
    let invalid = || io::Error::other("invalid operation");
    let (op, index) = input.split_once(' ').ok_or_else(invalid)?;
    let id = index
        .parse::<u8>()
        .ok()
        .filter(|i| valid(*i))
        .ok_or_else(invalid)?;
    let name = unit(id);
    if op == "environment" && (3..=6).contains(&id) {
        let vault = trine_control::environment::read()?;
        let vars = trine_control::environment::local(&vault, id)?;
        return Ok(json!({"names":vars.keys().collect::<Vec<_>>()}));
    }
    if op == "page" {
        return page(id);
    }
    if op == "logs" {
        let text = command(
            "/usr/bin/journalctl",
            &[
                "-b",
                "-u",
                &name,
                "-n",
                "36",
                "--no-pager",
                "-o",
                "short-iso",
            ],
        )?;
        return Ok(json!({"text":text.chars().take(32768).collect::<String>()}));
    }
    if !matches!(op, "start" | "stop" | "restart") {
        return Err(invalid());
    }
    let _lock = exclusive()?;
    let manifest = Manifest::load()?;
    let policy = manifest.app(id);
    if policy.is_some_and(|p| p.archived) {
        return Err(io::Error::other("Restore the archived app first"));
    }
    let cap = policy.map_or(192, |p| p.limit_mib);
    let big = policy.is_some_and(|p| p.guest_mib > 128);
    let freed = if op == "restart" {
        freed_by_restart(id)
    } else {
        0
    };
    if op != "stop" && !fits(mem()?.1, freed, cap) {
        return Err(io::Error::other("Insufficient available RAM for this app"));
    }
    let pause = format!("/var/lib/trine-control/paused/{id}");
    if policy.is_some() {
        if op == "stop" {
            fs::write(&pause, b"")?;
        } else {
            match fs::remove_file(&pause) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
    }
    if op != "start" {
        if policy.is_none() && guest(id, true).unwrap_or(false) {
            for _ in 0..if big { 150 } else { 40 } {
                thread::sleep(Duration::from_millis(100));
                if !std::path::Path::new(&format!("/run/trine-vm-{id}")).exists() {
                    break;
                }
            }
        }
        command("/usr/bin/systemctl", &["stop", &name])?;
    }
    if op != "stop" {
        if command(
            "/usr/bin/systemctl",
            &["show", "-p", "ActiveState", "--value", &name],
        )?
        .trim()
            == "failed"
        {
            command("/usr/bin/systemctl", &["reset-failed", &name])?;
        }
        command("/usr/bin/systemctl", &["start", &name])?;
        for _ in 0..if big { 200 } else { 40 } {
            thread::sleep(Duration::from_millis(120));
            if guest(id, false).unwrap_or(false) {
                if policy.is_some() {
                    command("/usr/bin/systemctl", &["reset-failed", &name])?;
                }
                return Ok(json!({"ok":true}));
            }
        }
        return Err(io::Error::other(
            "No HTTP 200 from the guest yet. Check its logs.",
        ));
    }
    Ok(json!({"ok":true}))
}
fn serve(mut s: UnixStream) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new((&s).take(65536)).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let response = handle(line.trim_end()).unwrap_or_else(|e| json!({"error":e.to_string()}));
    s.write_all(response.to_string().as_bytes())
}
/// Kept well under the unit's TasksMax, because each request may also run systemctl.
const REQUESTS: usize = 12;
/// Answers requests side by side, so readings continue while an app starts or stops.
/// `exclusive` still allows one operation at a time.
fn accept(
    streams: impl Iterator<Item = io::Result<UnixStream>>,
    answer: fn(UnixStream) -> io::Result<()>,
) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in streams {
        let mut stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        if open.load(Ordering::Acquire) >= REQUESTS {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let _ = stream.write_all(br#"{"error":"The controller is busy. Try again."}"#);
            continue;
        }
        open.fetch_add(1, Ordering::AcqRel);
        let slot = Slot(open.clone());
        let started = thread::Builder::new().spawn(move || {
            let _slot = slot;
            if let Err(e) = answer(stream) {
                eprintln!("{e}")
            }
        });
        if let Err(e) = started {
            eprintln!("{e}")
        }
    }
}
struct Slot(Arc<AtomicUsize>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
fn main() -> io::Result<()> {
    accept(listener()?.incoming(), serve);
    Ok(())
}
#[test]
fn a_slow_request_does_not_hold_up_others() {
    fn answer(mut s: UnixStream) -> io::Result<()> {
        let mut kind = [0];
        s.read_exact(&mut kind)?;
        if kind == *b"s" {
            s.read_exact(&mut kind)?;
        }
        s.write_all(b"done")
    }
    let (send, streams) = std::sync::mpsc::channel();
    let server = thread::spawn(move || accept(streams.into_iter(), answer));
    let connect = || {
        let (client, end) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        send.send(Ok(end)).unwrap();
        client
    };
    let read = |mut s: UnixStream| {
        let mut text = String::new();
        s.read_to_string(&mut text).unwrap();
        text
    };
    let mut slow = connect();
    slow.write_all(b"s").unwrap();
    let mut quick = connect();
    quick.write_all(b"q").unwrap();
    assert_eq!(read(quick), "done");
    slow.write_all(b"!").unwrap();
    assert_eq!(read(slow), "done");
    drop(send);
    server.join().unwrap();
}
#[test]
fn rejects_untrusted_commands() {
    for input in [
        "stop 0",
        "start 17",
        "restart -1",
        "enable 1",
        "logs 1 --all",
        "start 1;",
        "stop abc",
    ] {
        assert!(handle(input).is_err())
    }
}

//! Runs real apps on a real box with systemd, for `tests/apps.sh`.
//!
//!     apps pull DIR IMAGE...   download images into DIR, on a machine with internet
//!     apps web|miniflux        the tests, as root on the box
//!     apps proxy               the outbound proxy, which here may also reach the stand-in server
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{IpAddr, TcpListener},
    path::Path,
    process::{Command, ExitCode},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    host::{Host, Launch, Provided},
    manifest::{Image, Manifest},
    paths::Paths,
};
use trine_host::{Machines, VmImages};

type Result<T = ()> = std::result::Result<T, String>;

/// Stands in for a server on the internet. The box's `/etc/hosts` gives it a name.
const STAND_IN: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 9));
const LONG_ANSWER: usize = 6_000_000;
const REFS: &str = "refs.json";
/// Everything is slow in an emulated box.
const LONG: u64 = 120;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["pull", dir, ref images @ ..] => pull(Path::new(dir), images),
        ["proxy"] => trine_host::proxy_with(&Paths::default(), |ip| {
            ip == STAND_IN || trine_host::public(ip)
        }),
        ["web"] => web(),
        ["miniflux"] => miniflux(),
        _ => Err("See the top of crates/host/examples/apps.rs.".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}
fn pull(dir: &Path, images: &[&str]) -> Result {
    let host = VmImages::new(Paths::inside(dir).state.join("images"))?;
    let mut refs = BTreeMap::new();
    for name in images {
        let image = Image::parse(name).ok_or(format!("{name} isn't an image"))?;
        let started = Instant::now();
        let fetched = host.fetch(&image, &|text| println!("{text}"))?;
        println!("{name} took {:.1?}: {fetched:?}", started.elapsed());
        refs.insert(name.to_string(), fetched.digest);
    }
    let text = serde_json::to_string(&refs).map_err(|e| e.to_string())?;
    fs::write(dir.join(REFS), text).map_err(|e| e.to_string())
}

struct Box {
    host: Machines,
    refs: BTreeMap<String, String>,
    started: Instant,
}
fn check(ok: bool, what: &str) -> Result {
    if ok {
        println!("ok: {what}");
        Ok(())
    } else {
        Err(what.into())
    }
}
fn wait(what: &str, seconds: u64, mut done: impl FnMut() -> bool) -> Result {
    let started = Instant::now();
    while !done() {
        if started.elapsed() > Duration::from_secs(seconds) {
            return Err(format!("{what}: not after {seconds} s"));
        }
        thread::sleep(Duration::from_millis(200));
    }
    println!("ok: {what} ({:.1?})", started.elapsed());
    Ok(())
}
impl Box {
    fn new() -> Result<Self> {
        let refs = fs::read_to_string(Path::new("pulled").join(REFS))
            .map_err(|e| format!("{REFS}: {e}"))?;
        Ok(Self {
            host: Machines::new(&Paths::default())?,
            refs: serde_json::from_str(&refs).map_err(|e| e.to_string())?,
            started: Instant::now(),
        })
    }
    fn launch(&self, file: &str, uses: &[(&str, &str, u16)]) -> Result<Launch> {
        let manifest = Manifest::parse(file)?;
        let mut images = BTreeMap::new();
        for (name, service) in &manifest.services {
            let mut image = Image::parse(&service.image).expect("a checked image");
            image.digest = self.refs.get(&service.image).cloned();
            images.insert(name.clone(), self.host.fetch(&image, &|_| {})?);
        }
        let secrets = manifest.secrets.keys();
        Ok(Launch {
            images,
            secrets: secrets
                .map(|k| (k.clone(), format!("secret-of-{k}")))
                .collect(),
            url: format!("http://{}.localhost:7474", manifest.name),
            sign_in: "http://pocket-id.localhost:7474".into(),
            uses: uses
                .iter()
                .map(|(service, app, port)| {
                    let app = app.to_string();
                    (
                        service.to_string(),
                        Provided {
                            app,
                            port: *port,
                            alias: None,
                        },
                    )
                })
                .collect(),
            manifest,
        })
    }
    fn start(&self, launch: &Launch) -> Result {
        let app = &launch.manifest.name;
        self.host.start(launch)?;
        println!("{app} started at {:.1?}", self.started.elapsed());
        Ok(())
    }
    fn healthy(&self, launch: &Launch) -> Result {
        let app = &launch.manifest.name;
        let web = launch.manifest.web.as_ref().expect("a web page");
        wait(&format!("{app} is healthy"), LONG, || {
            self.host.answers(app, web.port, &web.health)
        })?;
        let vitals = self.host.state(app)?.vitals.ok_or("no vitals")?;
        check(
            vitals.services.iter().all(|s| s.running && s.ready),
            "every service is ready",
        )
    }
    /// What a service has written.
    fn said(&self, app: &str, service: &str) -> Vec<String> {
        let lines = self.host.logs(app, 1000).unwrap_or_default();
        let lines = lines
            .into_iter()
            .filter(|l| l.service.as_deref() == Some(service));
        lines.map(|l| l.text).collect()
    }
    fn show(&self, app: &str) {
        for line in self.host.logs(app, 200).unwrap_or_default() {
            println!(
                "  {app} {}: {}",
                line.service.unwrap_or("-".into()),
                line.text
            );
        }
    }
    fn restarts(&self, app: &str, service: &str) -> u32 {
        let vitals = self.host.state(app).ok().and_then(|s| s.vitals);
        let service = vitals.and_then(|v| v.services.into_iter().find(|s| s.name == service));
        service.map_or(0, |s| s.restarts)
    }
}
/// Runs a command and says whether it worked. What it prints is shown.
fn shell(script: &str) -> bool {
    let status = Command::new("sh").args(["-c", script]).status();
    status.is_ok_and(|s| s.success())
}
fn answer(script: &str) -> String {
    let output = Command::new("sh").args(["-c", script]).output();
    output.map_or(String::new(), |o| {
        String::from_utf8_lossy(&o.stdout).trim().into()
    })
}

const FRONT: &str = r#"
name = "front"
title = "Front"
about = "A web page."
memory = "128M"
disk = "64M"
[web]
port = 80
[network]
provides = { page = 80 }
[secrets]
word = { generate = 20 }
[services.web]
image = "mirror.gcr.io/library/nginx:1.28-alpine"
ready = 80
[services.web.files]
"/usr/share/nginx/html/word.txt" = "{{secret.word}} at {{url}}"
[services.other]
image = "mirror.gcr.io/library/nginx:1.28-alpine"
command = ["sh", "-c", "echo run $(cat /keep/count); echo x >> /keep/count; trap 'echo asked; exit 0' TERM; sleep 4 & wait"]
data = ["/keep"]
after = ["web"]
"#;
/// Tries every way out. `nc` in the image is busybox's, so each try has its own time limit.
const PROBE: &str = r#"
memory = "128M"
disk = "64M"
[services.probe]
image = "mirror.gcr.io/library/nginx:1.28-alpine"
command = ["sh", "-c", """
get() { echo "$1: $(wget -T 20 -qO- http://$1/ 2>&1 | tr '\n' ' ' | cut -c1-60)"; }
get outside.example.org:8080
echo "long answer: $(wget -T 20 -qO- http://outside.example.org:8080/long | wc -c)"
echo "long question: $(head -c 6000000 /dev/zero | nc outside.example.org 8082)"
get inside.example.org:8080
get outside.example.org:8081
get unlisted.example.org:8080
get 127.0.0.9:8080
get page.trine.internal:80
printf '[web] forged\\n\\0[web] forged too\\r\\n'
mknod /tmp/console c 229 0 || echo no devices
echo "console: open $(ls -l /proc/$$/fd | grep -c hvc0) times"
echo done
sleep 1000
"""]
"#;

fn stand_in() -> Result {
    let bind = |port: u16| TcpListener::bind((STAND_IN, port)).map_err(|e| e.to_string());
    let (web, counter) = (bind(8080)?, bind(8082)?);
    thread::spawn(move || {
        for mut stream in web.incoming().flatten() {
            let mut asked = [0; 4096];
            let n = stream.read(&mut asked).unwrap_or(0);
            let _ = stream.write_all(b"HTTP/1.0 200 OK\r\n\r\n");
            let _ = if asked[..n].starts_with(b"GET /long") {
                stream.write_all(&vec![b'x'; LONG_ANSWER])
            } else {
                stream.write_all(b"hello from outside")
            };
        }
    });
    // Answers only when the other side has said that it is done.
    thread::spawn(move || {
        for mut stream in counter.incoming().flatten() {
            let mut all = vec![];
            let _ = stream.read_to_end(&mut all);
            let _ = writeln!(stream, "heard {}", all.len());
        }
    });
    let hosts = "127.0.0.1 localhost\n127.0.0.9 outside.example.org\n\
        10.1.2.3 inside.example.org\n127.0.0.9 unlisted.example.org\n";
    fs::write("/etc/hosts", hosts).map_err(|e| e.to_string())
}
fn web() -> Result {
    let on = Box::new()?;
    stand_in()?;
    let front = on.launch(FRONT, &[])?;
    let probe = |name: &str, network: &str| {
        format!(
            "name = \"{name}\"\ntitle = \"Probe\"\nabout = \"Tries to get out.\"\n{PROBE}\n{network}"
        )
    };
    let network = r#"[network]
outbound = ["outside.example.org:8080", "outside.example.org:8082", "inside.example.org:8080"]
uses = ["page"]"#;
    let open = on.launch(&probe("open", network), &[("page", "front", 80)])?;
    let shut = on.launch(&probe("shut", ""), &[])?;

    on.start(&front)?;
    on.healthy(&front)?;
    check(
        on.host.answers("front", 80, "/word.txt"),
        "a file from the app file is there",
    )?;
    check(
        !on.host.answers("front", 80, "/none"),
        "a missing page is no answer",
    )?;
    let word = answer("curl -s --unix-socket /run/trine/web/front.sock http://x/word.txt");
    let wanted = "secret-of-word at http://front.localhost:7474";
    check(word == wanted, "its secret and address are filled in")?;
    check(
        on.host.start(&front).is_err(),
        "a running app can't be started again",
    )?;
    check(
        on.host.copy("front", "1").is_err(),
        "a running app can't be copied",
    )?;

    on.start(&open)?;
    on.start(&shut)?;
    for app in ["open", "shut"] {
        wait(&format!("{app} has tried"), LONG, || {
            on.said(app, "probe").contains(&"done".into())
        })
        .inspect_err(|_| on.show(app))?;
    }
    on.show("open");
    on.show("shut");
    let got = |app: &str, what: &str, text: &str| {
        let lines = on.said(app, "probe");
        lines
            .iter()
            .any(|l| l.starts_with(what) && l.contains(text))
    };
    check(
        got("open", "outside.example.org:8080", "hello from outside"),
        "a listed name is reached",
    )?;
    check(
        !got("open", "inside.example.org:8080", "hello"),
        "a private address isn't",
    )?;
    check(
        got("open", "long answer", "6000000"),
        "a long answer arrives whole",
    )?;
    check(
        got("open", "long question", "heard 6000000"),
        "a question's end is passed on",
    )?;
    check(
        got("open", "console", "open 0 times"),
        "a service gets no file of the guest's own",
    )?;
    let private = "It has no public address";
    let log = on.host.logs("open", 1000)?;
    check(
        log.iter()
            .any(|l| l.text.contains("inside") && l.text.contains(private)),
        "and the log says why",
    )?;
    check(
        !got("open", "outside.example.org:8081", "hello"),
        "another port isn't",
    )?;
    check(
        got("open", "unlisted.example.org:8080", "bad address"),
        "a name that isn't listed has no address",
    )?;
    check(
        !got("open", "127.0.0.9:8080", "hello"),
        "the box's own addresses aren't there",
    )?;
    check(
        got("open", "page.trine.internal:80", "<!DOCTYPE html>"),
        "another app's shared port is reached",
    )?;
    for what in ["outside.example.org:8080", "page.trine.internal:80"] {
        check(
            got("shut", what, "bad address"),
            "an app without grants reaches nothing",
        )?;
    }
    check(
        on.said("open", "web").is_empty(),
        "a service can't speak for another",
    )?;
    check(
        got("open", "no devices", ""),
        "a service can't make devices",
    )?;

    apart()?;

    wait("a service that ends is started again", 30, || {
        on.restarts("front", "other") >= 1
    })?;
    let pid = answer("systemctl show -P MainPID trine-app@front.service");
    check(shell(&format!("kill -9 {pid}")), "the VM is killed")?;
    wait("the box sees that", 10, || {
        on.host.state("front").is_ok_and(|s| !s.up)
    })?;
    on.healthy(&front)?;

    let before = answer("systemctl show -P NRestarts trine-app@front.service");
    check(before == "1", "systemd started it again")?;
    let stopping = Instant::now();
    on.host.stop("front")?;
    println!("front stopped in {:.1?}", stopping.elapsed());
    let state = on.host.state("front")?;
    check(!state.up && !state.crashed, "a stopped app hasn't crashed")?;
    check(
        on.host
            .logs("front", 5)?
            .iter()
            .any(|l| l.text == "trine: stopped"),
        "its disk was unmounted",
    )?;
    // Each run of this service writes one more x.
    let runs = || -> Vec<usize> {
        let lines = on.said("front", "other").into_iter();
        let runs = lines.filter(|l| l.starts_with("run"));
        runs.map(|l| l.matches('x').count()).collect()
    };
    let before = runs();
    let mut bigger = front.clone();
    bigger.manifest.disk.mib = 256;
    on.start(&bigger)?;
    on.healthy(&bigger)?;
    let vitals = on.host.state("front")?.vitals.ok_or("no vitals")?;
    check(vitals.disk_total_mib > 200, "its disk has grown")?;
    wait("its other service runs", 30, || runs().len() > before.len())?;
    check(
        runs()[before.len()] > before[before.len() - 1],
        "what it wrote before is there",
    )?;
    on.host.erase("front")?;
    check(
        !Path::new("/var/lib/trine/apps/front").exists(),
        "an erased app is gone",
    )?;
    on.host.stop("open")?;
    on.host.stop("shut")?;
    on.host.stop("never-there")
}
/// What the user of one app's VM can touch, in its unit and outside.
fn apart() -> Result {
    let pid = answer("systemctl show -P MainPID trine-app@shut.service");
    let user = answer(&format!("stat -c %u /proc/{pid}"));
    check(user != "0", "the VM isn't root's")?;
    let other = answer("stat -c %u /run/trine/apps/front");
    check(user != other, "each app has a user of its own")?;
    let connect = "import socket,sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])";
    let as_user = |user: &str, script: &str| {
        shell(&format!(
            "setpriv --reuid {user} --regid {user} --clear-groups {script} 2>/dev/null"
        ))
    };
    let inside = |script: &str| {
        shell(&format!(
            "nsenter -t {pid} -m -- setpriv --reuid {user} --regid {user} --clear-groups {script} 2>/dev/null"
        ))
    };
    check(
        inside("head -c 1 /var/lib/trine/apps/shut/disk"),
        "it reads its own disk",
    )?;
    for path in [
        "/var/lib/trine/apps/front",
        "/var/lib/trine/copies",
        "/run/trine/apps/front",
        "/run/trine/machines",
        "/run/trine/web",
        "/run/trine/proxy",
        "/etc/passwd",
    ] {
        check(
            !inside(&format!("ls {path}/. {path}")),
            &format!("its unit has no {path}"),
        )?;
    }
    let python = |path: &str| format!("python3 -c '{connect}' {path}");
    for path in [
        "apps/front/control.sock",
        "apps/front/web/port.sock",
        "apps/front/shared/port-80.sock",
        "web/front.sock",
        "proxy/open/dial.sock",
    ] {
        let path = format!("/run/trine/{path}");
        check(shell(&python(&path)), &format!("{path} is there"))?;
        check(
            !as_user(&user, &python(&path)),
            &format!("its user can't connect to {path}"),
        )?;
    }
    check(
        !as_user(&user, "head -c 1 /var/lib/trine/apps/front/disk"),
        "nor read another's disk",
    )?;
    let web = answer("id -u trine-web");
    check(
        as_user(&web, &python("/run/trine/web/front.sock")),
        "the web server reaches the page",
    )?;
    for path in ["control.sock", "shared/port-80.sock"] {
        let path = format!("/run/trine/apps/front/{path}");
        check(
            !as_user(&web, &python(&path)),
            &format!("the web server can't connect to {path}"),
        )?;
    }
    let arguments = answer(&format!(
        "tr '\\0' ' ' </proc/{pid}/cmdline; tr '\\0' ' ' </proc/{pid}/environ"
    ));
    check(
        !arguments.contains("secret-of"),
        "no secret is in its arguments",
    )
}

const MINIFLUX: &str = r#"
name = "miniflux"
title = "Miniflux"
about = "A quiet feed reader."
memory = "512M"
disk = "512M"
[web]
port = 8080
health = "/healthcheck"
[secrets]
database = { generate = 32 }
[services.app]
image = "ghcr.io/miniflux/miniflux:2.2.5"
after = ["db"]
[services.app.env]
DATABASE_URL = "postgres://miniflux:{{secret.database}}@db/miniflux?sslmode=disable"
RUN_MIGRATIONS = "1"
CREATE_ADMIN = "1"
ADMIN_USERNAME = "admin"
ADMIN_PASSWORD = "{{secret.database}}"
BASE_URL = "{{url}}"
[services.db]
image = "mirror.gcr.io/library/postgres:17"
data = ["/var/lib/postgresql/data"]
ready = 5432
[services.db.env]
POSTGRES_USER = "miniflux"
POSTGRES_PASSWORD = "{{secret.database}}"
"#;
fn miniflux() -> Result {
    let on = Box::new()?;
    let launch = on.launch(MINIFLUX, &[])?;
    on.start(&launch)?;
    on.healthy(&launch).inspect_err(|_| on.show("miniflux"))?;
    let call = |method: &str, path: &str, body: &str| {
        answer(&format!(
            "curl -s --max-time 60 --unix-socket /run/trine/web/miniflux.sock -u admin:secret-of-database \
             -X {method} -d '{body}' http://localhost/v1/{path}"
        ))
    };
    let add = |title: &str| call("POST", "categories", &format!("{{\"title\":\"{title}\"}}"));
    let has = |title: &str| call("GET", "categories", "").contains(title);
    println!("{}", add("before"));
    check(has("before"), "it keeps something new")?;

    on.host.stop("miniflux")?;
    on.host.copy("miniflux", "one")?;
    check(on.host.has_copy("miniflux", "one"), "its disk is copied")?;
    check(
        shell(
            "du -h --apparent-size /var/lib/trine/copies/miniflux/one; du -h /var/lib/trine/copies/miniflux/one",
        ),
        "the copy is there",
    )?;
    on.start(&launch)?;
    on.healthy(&launch).inspect_err(|_| on.show("miniflux"))?;
    check(has("before"), "its data outlives a stop")?;
    add("after");
    check(has("after"), "it changes")?;
    on.host.stop("miniflux")?;
    on.host.restore(&launch.manifest, "one")?;
    on.start(&launch)?;
    on.healthy(&launch).inspect_err(|_| on.show("miniflux"))?;
    check(
        has("before") && !has("after"),
        "the copy brings back what was",
    )?;
    let vitals = on.host.state("miniflux")?.vitals.ok_or("no vitals")?;
    println!("{vitals:?}");
    on.host.stop("miniflux")?;
    let log = on.said("miniflux", "db");
    check(
        log.iter()
            .any(|l| l.contains("database system is shut down")),
        "the database ended in order",
    )?;
    on.host.delete_copy("miniflux", "one")?;
    check(!on.host.has_copy("miniflux", "one"), "the copy is deleted")
}

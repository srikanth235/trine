//! `trine dev`: all of Trine on a pretend machine, for trying it and for tests.
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process, ptr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    api::{Action, Change, Envelope, Fault, Reply, Request, State},
    config::{Backup, Config, Wake},
    paths::Paths,
};
use trine_engine::simulated::Simulated;

const USAGE: &str = "Usage: trine dev [--port N] [--dir FOLDER] [--pages FOLDER] [--demo]
  --port   where the dashboard is, 7474 unless said
  --dir    keeps everything in this folder, instead of one that is deleted at the end
  --pages  the built dashboard, web/dist unless said
  --demo   begins with some apps, a change to decide on, a problem and a backup
  --wake   wakes a pretend agent when something stays broken, which repairs lack of memory

Backups go to a folder inside, with the real restic.";

struct Options {
    port: u16,
    dir: Option<PathBuf>,
    pages: PathBuf,
    demo: bool,
    wake: bool,
}
fn options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        port: 7474,
        dir: None,
        pages: "web/dist".into(),
        demo: false,
        wake: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--demo" {
            options.demo = true;
            continue;
        }
        if arg == "--wake" {
            options.wake = true;
            continue;
        }
        let value = args.next().ok_or(USAGE)?;
        match arg.as_str() {
            "--port" => options.port = value.parse().map_err(|_| USAGE)?,
            "--dir" => options.dir = Some(value.into()),
            "--pages" => options.pages = value.into(),
            _ => return Err(USAGE.into()),
        }
    }
    Ok(options)
}

pub fn run(args: &[String]) -> Result<(), String> {
    let options = options(args)?;
    if !options.pages.join("index.html").is_file() {
        eprintln!(
            "There is no dashboard in {}. Build it with `cd web && pnpm install && pnpm build`, or say where it is with --pages.",
            options.pages.display()
        );
    }
    let throwaway = options.dir.is_none();
    let dir = options
        .dir
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("trine-dev-{}", process::id())));
    let result = serve(&dir, options);
    if throwaway {
        let _ = fs::remove_dir_all(&dir);
    }
    result
}

/// Linux allows no longer path for a socket, and an app's name takes up to 32 of it.
const SOCKET_PATH: usize = 107;

fn serve(dir: &Path, options: Options) -> Result<(), String> {
    let (port, demo) = (options.port, options.demo);
    let paths = Paths::inside(dir);
    let longest = paths.web().join(format!("{}.sock", "a".repeat(32)));
    if longest.as_os_str().len() > SOCKET_PATH {
        return Err("The path of that folder is too long. Choose a shorter one with --dir.".into());
    }
    for folder in [&paths.state, &paths.run, &paths.web()] {
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    // A folder on the same disk is no backup, but it is enough to try it all.
    let backup = std::path::absolute(dir.join("backup")).map_err(|e| e.to_string())?;
    let pretend = if options.wake {
        let program = std::env::current_exe().map_err(|e| format!("Where is `trine`: {e}"))?;
        Some(Wake {
            user: "pretend".into(),
            run: None,
            command: vec![program.display().to_string(), "pretend-agent".into()],
        })
    } else {
        None
    };
    let config = Config {
        approve: trine_core::config::Approve::Chat,
        listen: ([127, 0, 0, 1], port).into(),
        url: format!("http://localhost:{port}"),
        wake: pretend,
        backup: Some(Backup {
            to: backup.to_string_lossy().into_owned(),
            credentials: None,
        }),
    };
    let pages = options.pages;
    let access = trine_engine::prepare_dev(&paths)?;

    // Whatever comes first ends all of it: a signal, or a part that gives up.
    let (end, ended) = mpsc::channel();
    let signals = hold_signals();
    let tell = end.clone();
    thread::spawn(move || {
        let mut signal = 0;
        // SAFETY: both point to values that live through the call.
        unsafe { libc::sigwait(&signals, &mut signal) };
        let _ = tell.send(Ok(()));
    });
    // What the demo begins with doesn't have to look like anything while it is made.
    let host = Simulated::with_pace(&paths, if demo { 0.05 } else { 1.0 });
    let machine = Box::new(host.clone());
    let (p, c, tell) = (paths.clone(), config.clone(), end.clone());
    thread::spawn(move || {
        let _ = tell.send(trine_engine::run(&p, &c, machine, true));
    });
    let (p, c, tell) = (paths.clone(), config.clone(), end.clone());
    thread::spawn(move || {
        let _ = tell.send(trine_web::run(&p, &c, &pages));
    });
    thread::spawn(move || {
        let ready = wait_for(&paths, &config).and_then(|()| {
            println!(
                "Trine runs on a pretend machine. Ctrl+C ends it.\n\n  \
                 Dashboard  {url}\n  Password   {password}\n\n\
                 To connect your own agents to it:\n\n  \
                 TRINE_SOCKET={socket} trine connect-agents\n\n\
                 For the `trine` command, as an agent with a token:\n\n  \
                 export TRINE_URL={url} TRINE_TOKEN={token}\n",
                socket = paths.engine().display(),
                url = config.url,
                password = access.password,
                token = access.agent_token,
            );
            if demo {
                seed(&paths, &access.password)?;
                host.set_pace(1.0);
                println!("The demo is ready.");
            }
            Ok(())
        });
        if ready.is_err() {
            let _ = end.send(ready);
        }
    });
    ended.recv().unwrap_or(Ok(()))
}
/// Keeps Ctrl+C and `kill` from ending the process, so that the folder can be deleted first. Threads
/// that start later inherit this.
fn hold_signals() -> libc::sigset_t {
    // SAFETY: `set` is made empty before anything reads it.
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, ptr::null_mut());
        set
    }
}
fn wait_for(paths: &Paths, config: &Config) -> Result<(), String> {
    let begin = Instant::now();
    while UnixStream::connect(paths.engine()).is_err()
        || std::net::TcpStream::connect(config.listen).is_err()
    {
        if begin.elapsed() > Duration::from_secs(10) {
            return Err("Trine didn't start.".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Asks the engine the way every front end does.
struct Caller<'a> {
    paths: &'a Paths,
    token: String,
}
impl Caller<'_> {
    fn ask(&self, request: Request) -> Result<Reply, String> {
        let envelope = Envelope {
            token: self.token.clone(),
            agent: None,
            request,
        };
        let mut line = serde_json::to_string(&envelope).map_err(|e| e.to_string())?;
        line.push('\n');
        let mut reply = String::new();
        UnixStream::connect(self.paths.engine())
            .and_then(|mut stream| {
                stream.write_all(line.as_bytes())?;
                BufReader::new(stream).read_line(&mut reply)
            })
            .map_err(|e| format!("The engine doesn't answer: {e}"))?;
        match serde_json::from_str(&reply).map_err(|e| e.to_string())? {
            Reply::Error(failure) => Err(failure.message),
            reply => Ok(reply),
        }
    }
    fn token(&self, request: Request) -> Result<String, String> {
        match self.ask(request)? {
            Reply::Token { token } => Ok(token),
            _ => Err("The engine gave no token.".into()),
        }
    }
    /// Proposes a change and waits until it is done, or waits for the owner.
    fn change(&self, action: Action, reason: &str) -> Result<Change, String> {
        let mut request = Request::Propose {
            action,
            reason: reason.into(),
            secrets: Default::default(),
        };
        loop {
            let Reply::Change(change) = self.ask(request)? else {
                return Err("The engine gave no change.".into());
            };
            if change.state != State::Running {
                return Ok(change);
            }
            thread::sleep(Duration::from_millis(150));
            request = Request::Change { id: change.id };
        }
    }
}

/// A box that an agent has looked after for a while. All of it goes through the API.
fn seed(paths: &Paths, password: &str) -> Result<(), String> {
    let nobody = Caller {
        paths,
        token: String::new(),
    };
    let password = password.to_owned();
    let owner = Caller {
        paths,
        token: nobody.token(Request::SignIn { password })?,
    };
    if matches!(owner.ask(Request::Status)?, Reply::Status(status) if !status.apps.is_empty()) {
        return Ok(()); // It was seeded in an earlier run.
    }
    let name = "study-laptop".into();
    let added = owner.change(Action::AddAgent { name }, "From the dashboard.")?;
    let token = added.told.ok_or("The engine gave no token.")?;
    let agent = Caller { paths, token };
    let apply = |file: String, reason: &str| agent.change(Action::Apply { file }, reason);

    let feeds = "docker.io/miniflux/miniflux:2.2.12";
    let git = "codeberg.org/forgejo/forgejo:13.0.2-rootless";
    let vault = "docker.io/vaultwarden/server:1.35.0-alpine";
    let recipes = "ghcr.io/mealie-recipes/mealie:v3.4.0";
    let photos = "ghcr.io/immich-app/immich-server:v2.4.1";
    // Each thread is one app, so that this takes as long as one of them.
    thread::scope(|scope| {
        let apps = [
            scope.spawn(|| {
                apply(app(FEEDS, feeds), "You asked for a place to read your feeds.")?;
                apply(
                    app(FEEDS, "docker.io/miniflux/miniflux:2.2.13"),
                    "2.2.13 fixes a security problem with shared entries.",
                )
            }),
            scope.spawn(|| apply(app(GIT, git), "You asked for a home for your code.")),
            scope.spawn(|| {
                apply(app(VAULT, vault), "You want to share passwords with your family.")?;
                let app = "vaultwarden".into();
                owner.change(Action::Restart { app }, "From the dashboard.")
            }),
            scope.spawn(|| {
                apply(app(RECIPES, recipes), "You picked this one of the three recipe apps.")?;
                let fault = |fault| {
                    let app = "mealie".into();
                    owner.ask(Request::Fault { app, fault })
                };
                fault(Fault::BadUpdate)?;
                let newer = app(RECIPES, "ghcr.io/mealie-recipes/mealie:v3.5.0");
                let tried = apply(newer, "3.5.0 can import recipes from videos.")?;
                fault(Fault::OutOfMemory)?;
                Ok(tried)
            }),
            scope.spawn(|| {
                let file = app(PHOTOS, photos);
                apply(file.clone(), "You want your phone's photos at home.")?;
                let mail = "\n[network]\noutbound = [\"smtp.example.org:465\"]\n\n\
                     [secrets.smtp_password]\n\
                     about = \"The password for sending mail as photos@example.org.\"\n\n[services.immich]";
                let file = file.replacen("\n[services.immich]", mail, 1);
                apply(
                    file,
                    "You asked to share albums by email. Immich has to reach your mail provider for that.",
                )
            }),
        ];
        apps.into_iter()
            .try_for_each(|app| app.join().expect("seeding doesn't panic").map(|_| ()))
    })?;
    owner.change(Action::Backup, "From the dashboard.")?;
    Ok(())
}
fn app(file: &str, image: &str) -> String {
    file.replace("IMAGE", image)
}
const FEEDS: &str = r#"name = "miniflux"
title = "Miniflux"
about = "A calm reader for news and blogs."
website = "https://miniflux.app"
first_use = "Sign in as admin. The password is the secret admin_password on the app's page."
memory = "512M"
disk = "4G"

[web]
port = 8080
health = "/healthcheck"

[secrets.admin_password]
generate = 24
about = "The password of the user admin."

[secrets.db_password]
generate = 32

[services.miniflux]
image = "IMAGE"
after = ["db"]

[services.miniflux.env]
BASE_URL = "{{url}}"
CREATE_ADMIN = "1"
ADMIN_USERNAME = "admin"
ADMIN_PASSWORD = "{{secret.admin_password}}"
DATABASE_URL = "postgres://miniflux:{{secret.db_password}}@db/miniflux?sslmode=disable"
RUN_MIGRATIONS = "1"

[services.db]
image = "docker.io/library/postgres:17-alpine"
data = ["/var/lib/postgresql/data"]
ready = 5432

[services.db.env]
POSTGRES_USER = "miniflux"
POSTGRES_PASSWORD = "{{secret.db_password}}"
"#;
const GIT: &str = r#"name = "forgejo"
title = "Forgejo"
about = "Your own place for code, issues and reviews."
website = "https://forgejo.org"
first_use = "Open it and register. The first account looks after the rest."
memory = "768M"
disk = "20G"

[web]
port = 3000
health = "/api/healthz"

[services.forgejo]
image = "IMAGE"
data = ["/var/lib/gitea"]

[services.forgejo.env]
FORGEJO__server__ROOT_URL = "{{url}}/"
FORGEJO__security__INSTALL_LOCK = "true"
"#;
const VAULT: &str = r#"name = "vaultwarden"
title = "Vaultwarden"
about = "Passwords for the whole family, in the Bitwarden apps."
website = "https://www.vaultwarden.net"
memory = "256M"
disk = "2G"

[web]
port = 80
health = "/alive"

[services.vaultwarden]
image = "IMAGE"
data = ["/data"]

[services.vaultwarden.env]
DOMAIN = "{{url}}"
"#;
const RECIPES: &str = r#"name = "mealie"
title = "Mealie"
about = "Recipes, meal plans and shopping lists."
website = "https://mealie.io"
memory = "384M"
disk = "4G"

[web]
port = 9000
health = "/api/app/about"

[services.mealie]
image = "IMAGE"
data = ["/app/data"]

[services.mealie.env]
BASE_URL = "{{url}}"
"#;
const PHOTOS: &str = r#"name = "immich"
title = "Immich"
about = "Backs up and sorts the photos from your phone."
website = "https://immich.app"
memory = "3G"
disk = "200G"
cpus = 2

[web]
port = 2283
health = "/api/server/ping"

[secrets.db_password]
generate = 32

[services.immich]
image = "IMAGE"
data = ["/data"]
after = ["db", "cache"]

[services.immich.env]
DB_HOSTNAME = "db"
DB_PASSWORD = "{{secret.db_password}}"
REDIS_HOSTNAME = "cache"

[services.db]
image = "ghcr.io/immich-app/postgres:14-vectorchord0.4.3"
data = ["/var/lib/postgresql/data"]
ready = 5432

[services.db.env]
POSTGRES_PASSWORD = "{{secret.db_password}}"

[services.cache]
image = "docker.io/valkey/valkey:8-alpine"
ready = 6379
"#;

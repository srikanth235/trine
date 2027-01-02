//! `trine dev`: all of Trine on a pretend machine, for trying it and for tests.
use crate::client::{Client, call_me, unexpected};
use std::{
    fs,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process, ptr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    api::{Action, Failure, Fault, Reply, Request, State},
    config::{Config, Wake},
    paths::Paths,
};
use trine_engine::simulated::{DRIVE, Simulated};

const USAGE: &str =
    "Usage: trine dev [--port N] [--dir FOLDER] [--pages FOLDER] [--demo | --new] [--wake]
                 [--relay URL] [--phone-page URL] [--phone-window URL]
  --port   where the dashboard is, 7474 unless said
  --dir    keeps everything in this folder, instead of one that is deleted at the end
  --pages  the built dashboard, web/dist unless said
  --demo   begins with some apps, a change to decide on, a problem and a backup
  --new    begins without a password, as after installing
  --wake   wakes a pretend agent when something stays broken, which proposes a memory increase
  --relay  the address of a relay for what is paired, instead of iroh's public ones
  --phone-page  where the page for connected devices is, instead of Trine's own
  --phone-window  the website at which that page shows apps

Backups go to a folder inside, with the real restic.";

/// More than anything on a pretend machine takes.
const PATIENCE: Duration = Duration::from_secs(120);

struct Options {
    port: u16,
    dir: Option<PathBuf>,
    pages: PathBuf,
    demo: bool,
    new: bool,
    wake: bool,
    relay: Option<String>,
    phone_page: String,
    phone_window: Option<String>,
}
fn options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        port: 7474,
        dir: None,
        pages: "web/dist".into(),
        demo: false,
        new: false,
        wake: false,
        relay: None,
        phone_page: Config::default().phone_page,
        phone_window: None,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--demo" {
            options.demo = true;
            continue;
        }
        if arg == "--new" {
            options.new = true;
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
            "--relay" => options.relay = Some(value.into()),
            "--phone-page" => options.phone_page.clone_from(value),
            "--phone-window" => options.phone_window = Some(value.into()),
            _ => return Err(USAGE.into()),
        }
    }
    if options.demo && options.new {
        return Err(USAGE.into());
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
        // A Mac's folder for these is long already, and see [`SOCKET_PATH`].
        .unwrap_or_else(|| std::env::temp_dir().join(format!("trine-{}", process::id())));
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
        relay: options.relay,
        phone_page: options.phone_page,
        phone_window: options.phone_window,
        wake: pretend,
        ..Config::default()
    };
    let pages = options.pages;
    let (password, token) = if options.new {
        (None, trine_engine::dev_agent(&paths)?)
    } else {
        let access = trine_engine::prepare_dev(&paths)?;
        (Some(access.password), access.agent_token)
    };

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
    let (p, c, tell) = (paths.clone(), config.clone(), end.clone());
    thread::spawn(move || {
        let _ = tell.send(trine_door::run(&p, &c));
    });
    thread::spawn(move || {
        let ready = wait_for(&paths, &config).and_then(|()| {
            let socket = paths.engine();
            let socket = socket.display();
            let way_in = match &password {
                Some(password) => format!("Password   {password}"),
                None => format!("No password yet. To connect your own device:  TRINE_SOCKET={socket} trine set-up --try"),
            };
            println!(
                "Trine runs on a pretend machine. Ctrl+C ends it.\n\n  \
                 Dashboard  {url}\n  {way_in}\n\n\
                 To connect your own agents to it:\n\n  \
                 TRINE_SOCKET={socket} trine connect-agents\n\n\
                 For the `trine` command, as an agent with a token:\n\n  \
                 export TRINE_SOCKET={socket} TRINE_TOKEN={token}\n",
                url = config.url(),
            );
            if let Some(password) = password.filter(|_| demo) {
                seed(&paths, &password).map_err(|e| e.message)?;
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

/// A box that an agent has looked after for a while. All of it goes through the API.
fn seed(paths: &Paths, password: &str) -> Result<(), Failure> {
    let agent = Client::at(paths.engine());
    let password = password.to_owned();
    let Reply::Token { token } = agent.send(Request::SignIn { password })? else {
        return Err(unexpected());
    };
    let owner = agent.clone().with(token);
    let does = |who: &Client, action, reason: &str| {
        let change = who.expect_change(Request::Propose {
            action,
            reason: reason.into(),
            secrets: Default::default(),
        })?;
        // Simulate the owner's independent review for the seeded history only.
        // Leave the request for a new mail password waiting for the demo user.
        let change = if change.state == State::Waiting && change.preview.asks.is_empty() {
            let review = change.preview.review.ok_or_else(unexpected)?;
            owner.expect_change(Request::Approve {
                signed: None,
                id: change.id,
                allows: None,
                confirm_text: review.confirm_text,
                digest: Some(review.digest),
                owner_code: None,
                secrets: Default::default(),
            })?
        } else {
            change
        };
        who.follow(change, PATIENCE, |_| {})
    };
    if matches!(owner.send(Request::Status)?, Reply::Status(status) if !status.apps.is_empty()) {
        return Ok(()); // It was seeded in an earlier run.
    }
    // From here on it is an agent of whoever runs this.
    call_me("claude");
    owner.send(Request::LetIn { owner_code: None })?;
    let apply = |file: String, reason: &str| does(&agent, Action::Apply { file }, reason);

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
                does(&owner, Action::Restart { app }, "From the dashboard.")
            }),
            scope.spawn(|| {
                apply(app(RECIPES, recipes), "You picked this one of the three recipe apps.")?;
                let fault = |fault| {
                    let app = "mealie".into();
                    owner.send(Request::Fault { app, fault })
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
    let backups = Action::BackupTo {
        to: format!("drive:{DRIVE}"),
        append_only: false,
        vault: false,
    };
    does(&agent, backups, "Nothing was backed up yet.")?;
    // The first one is made by itself.
    let begin = Instant::now();
    while begin.elapsed() < PATIENCE {
        let Reply::Status(status) = owner.send(Request::Status)? else {
            return Err(unexpected());
        };
        if status.backup.is_some_and(|b| b.last_good.is_some()) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(unexpected())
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
needs_https = "always"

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

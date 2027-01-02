//! Runs one app file on a real box with systemd, for `apps/check.sh`.
//!
//!     check pull STORE DIR FILE...     download into STORE, on a machine with internet, and put what
//!                                      these files need into DIR
//!     check run NAME [OLD_FILE]        the test, as root on the box
//!
//! With OLD_FILE the app starts from that file, gets data, and is then updated to NAME's file.
use std::{
    collections::BTreeMap,
    env, fs,
    os::unix::fs::symlink,
    path::Path,
    process::{Command, ExitCode},
    thread,
    time::{Duration, Instant},
};
use trine_core::{
    home::Place,
    host::{Host, Launch},
    manifest::{Image, Manifest},
    paths::Paths,
};
use trine_host::{Machines, VmImages};

type Result<T = ()> = std::result::Result<T, String>;

const REFS: &str = "refs.json";
/// Everything is many times slower in an emulated box. An engine gives an app 3 minutes on a real one.
const PATIENCE: Duration = Duration::from_secs(2400);

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["pull", store, dir, ref files @ ..] => pull(Path::new(store), Path::new(dir), files),
        ["proxy"] => trine_host::proxy(&Paths::default()),
        ["run", name] => run(name, None),
        ["run", name, old] => run(name, Some(old)),
        _ => Err("See the top of crates/host/examples/check.rs.".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}
fn read(file: &str) -> Result<Manifest> {
    let text = fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    Manifest::parse(&text).map_err(|e| format!("{file}: {e}"))
}
fn pull(store: &Path, dir: &Path, files: &[&str]) -> Result {
    let host = VmImages::new(Paths::inside(store).state.join("images"))?;
    let refs_file = store.join(REFS);
    let mut refs: BTreeMap<String, String> = fs::read_to_string(&refs_file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut needed = BTreeMap::new();
    for file in files {
        for service in read(file)?.services.into_values() {
            let name = service.image;
            let digest = match refs.get(&name) {
                Some(digest) => digest.clone(),
                None => fetch(&host, &name)?,
            };
            refs.insert(name.clone(), digest.clone());
            needed.insert(name, digest);
            let text = serde_json::to_string(&refs).map_err(|e| e.to_string())?;
            fs::write(&refs_file, text).map_err(|e| e.to_string())?;
        }
    }
    let offline = VmImages::new(dir.join("state/images"))?;
    for (name, digest) in &needed {
        for kind in ["squashfs", "json"] {
            let file = host.file(digest)?.with_extension(kind);
            let dest = offline.file(digest)?.with_extension(kind);
            if !dest.exists() {
                fs::hard_link(&file, &dest).map_err(|e| format!("{}: {e}", file.display()))?;
            }
        }
        // The catalog pins the multi-platform index. The offline VM has only the
        // platform image, so it needs the same lookup that a registry pull creates.
        if let Some(index) = Image::parse(name).and_then(|image| image.digest)
            && !index.eq_ignore_ascii_case(digest)
        {
            let file = offline.file(&index.to_ascii_lowercase())?;
            fs::write(file.with_extension("index"), digest).map_err(|e| e.to_string())?;
        }
    }
    let text = serde_json::to_string(&needed).map_err(|e| e.to_string())?;
    fs::write(dir.join(REFS), text).map_err(|e| e.to_string())
}
/// Docker Hub limits how often one may pull. Google's copy of it holds the same images.
fn fetch(host: &VmImages, name: &str) -> Result<String> {
    let copy = name.replacen("docker.io/", "mirror.gcr.io/", 1);
    for from in [copy.as_str(), name] {
        let image = Image::parse(from).ok_or(format!("{from} isn't an image"))?;
        match host.fetch(&image, &|text| println!("{text}")) {
            Ok(fetched) => {
                println!("{name} is {}", fetched.digest);
                return Ok(fetched.digest);
            }
            Err(e) => println!("{from}: {e}"),
        }
    }
    Err(format!("{name} can't be downloaded"))
}

struct Box {
    host: Machines,
    refs: BTreeMap<String, String>,
    started: Instant,
}
impl Box {
    fn launch(&self, manifest: Manifest) -> Result<Launch> {
        let mut images = BTreeMap::new();
        for (name, service) in &manifest.services {
            let mut image = Image::parse(&service.image).expect("a checked image");
            image.digest = self.refs.get(&service.image).cloned();
            images.insert(name.clone(), self.host.fetch(&image, &|_| {})?);
        }
        // Made-up values that stay the same from one version of the file to the next.
        let secrets = manifest.secrets.iter().map(|(name, secret)| {
            let length = secret.generate.map_or(32, usize::from);
            let value: String = format!("{name}0").replace('_', "").repeat(length);
            (name.clone(), value[..length].into())
        });
        Ok(Launch {
            images,
            secrets: secrets.collect(),
            url: format!("http://{}.localhost:7474", manifest.name),
            sign_in: "http://pocket-id.localhost:7474".into(),
            uses: BTreeMap::new(),
            manifest,
        })
    }
    fn healthy(&self, launch: &Launch) -> Result {
        let app = &launch.manifest.name;
        let web = launch.manifest.web.as_ref().ok_or("no web page")?;
        let since = Instant::now();
        loop {
            let state = self.host.state(app)?;
            let ready = state
                .vitals
                .as_ref()
                .is_some_and(|v| v.services.iter().all(|s| s.running && s.ready));
            if ready && self.host.answers(app, web.port, &web.health) {
                println!("ok: healthy after {} s", since.elapsed().as_secs());
                return self.vitals(app);
            }
            if state.crashed || since.elapsed() > PATIENCE {
                self.show(app, 400);
                let vitals = self.host.state(app)?.vitals;
                println!("the box sees: {vitals:?}");
                let _ = self.vitals(app);
                let why = if state.crashed {
                    "it crashed"
                } else {
                    "not healthy"
                };
                return Err(format!("{why} after {} s", since.elapsed().as_secs()));
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
    fn vitals(&self, app: &str) -> Result {
        let vitals = self.host.state(app)?.vitals.ok_or("no vitals")?;
        let mib = |kib: u64| kib / 1024;
        println!(
            "memory: {} MiB of {} MiB in use. disk: {} MiB of {} MiB in use.",
            mib(vitals.memory_total_kib - vitals.memory_available_kib),
            mib(vitals.memory_total_kib),
            vitals.disk_total_mib - vitals.disk_free_mib,
            vitals.disk_total_mib,
        );
        for service in &vitals.services {
            if service.restarts > 0 {
                println!(
                    "NOTE: {} was restarted {} times, last exit {:?}",
                    service.name, service.restarts, service.exit
                );
            }
        }
        Ok(())
    }
    fn show(&self, app: &str, lines: u32) {
        for line in self.host.logs(app, lines).unwrap_or_default() {
            let service = line.service.unwrap_or("-".into());
            println!("  {service}: {}", line.text);
        }
    }
    fn start(&self, launch: &Launch) -> Result {
        self.host.start(launch)?;
        println!("started at {} s", self.started.elapsed().as_secs());
        self.healthy(launch)
    }
    /// Lets `checks/NAME.sh` put files into the app's shared folders, under the names they have in its file.
    fn link_folders(&self, app: &Manifest) -> Result {
        for (name, folder) in &app.folders {
            let Place::Here(at) = folder.place(name) else {
                return Err(format!("`{name}` is on a drive. There is none here."));
            };
            let files = Paths::default().state.join("folders").join(at);
            symlink(files.join("data/files"), name).map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(())
    }
    /// The app's own part, in `checks/NAME.sh`: `seed` makes something, `verify` finds it again.
    fn script(&self, launch: &Launch, step: &str) -> Result {
        let app = &launch.manifest.name;
        let file = format!("checks/{app}.sh");
        if !Path::new(&file).exists() {
            return Err(format!("apps/{file} is missing"));
        }
        let mut command = Command::new("bash");
        command
            .arg("-c")
            .arg(format!(
                "set -euo pipefail; . ./checks/common.sh; . ./{file}; {step}"
            ))
            .env("APP", app)
            .env("URL", &launch.url);
        for (name, value) in &launch.secrets {
            command.env(format!("SECRET_{name}"), value);
        }
        let status = command.status().map_err(|e| e.to_string())?;
        if status.success() {
            println!("ok: {step}");
            Ok(())
        } else {
            self.show(app, 100);
            Err(format!("{step} failed"))
        }
    }
    /// What the services wrote outside their `data` folders. Anything that matters here is lost at
    /// the next start.
    fn outside(&self, app: &str) -> Result {
        // Time for the guest to write to its disk.
        thread::sleep(Duration::from_secs(40));
        let script = format!(
            "cp --sparse=always /var/lib/trine/apps/{app}/disk /var/tmp/disk && \
             rm -rf /var/tmp/scratch && mkdir /var/tmp/scratch && \
             debugfs -R 'rdump /scratch /var/tmp/scratch' /var/tmp/disk >/dev/null 2>&1; \
             cd /var/tmp/scratch/scratch 2>/dev/null && \
             find . -path '*/upper/*' ! -type d ! -type c -printf '%s %p\\n' | \
             awk '{{ split($2, p, \"/\"); key = p[2] \":\"; for (i = 4; i <= 7 && p[i] != \"\"; i++) key = key \"/\" p[i]; n[key]++; s[key] += $1 }} \
                  END {{ for (k in n) print s[k], n[k], k }}' | sort -rn | head -40; \
             rm -rf /var/tmp/disk /var/tmp/scratch"
        );
        println!("written outside data (bytes, files, where):");
        let status = Command::new("sh").args(["-c", &script]).status();
        status.map_err(|e| e.to_string()).map(drop)
    }
}
fn run(name: &str, old: Option<&str>) -> Result {
    let refs =
        fs::read_to_string(Path::new("pulled").join(REFS)).map_err(|e| format!("{REFS}: {e}"))?;
    let on = Box {
        host: Machines::new(&Paths::default())?,
        refs: serde_json::from_str(&refs).map_err(|e| e.to_string())?,
        started: Instant::now(),
    };
    let new = on.launch(read(&format!("{name}.toml"))?)?;
    let first = match old {
        Some(file) => on.launch(read(file)?)?,
        None => new.clone(),
    };
    on.start(&first)?;
    on.link_folders(&first.manifest)?;
    on.script(&first, "seed")?;
    on.script(&first, "verify")?;
    if old.is_none() {
        on.outside(name)?;
        on.vitals(name)?;
    }
    on.host.stop(name)?;
    on.host.copy(name, "one")?;
    if old.is_some() {
        println!("updating");
    }
    on.start(&new)?;
    on.script(&new, "verify")?;
    on.vitals(name)?;
    let log = on.host.logs(name, 4000)?;
    for line in log.iter().filter(|l| {
        let text = l.text.to_lowercase();
        [
            "out of memory",
            "oom-kill",
            "trine: could not connect",
            "did not end in time",
        ]
        .iter()
        .any(|bad| text.contains(bad))
    }) {
        println!("NOTE: {}", line.text);
    }
    on.host.stop(name)?;
    println!("ok: {name} passed");
    Ok(())
}

#[test]
fn offline_install_resolves_the_catalog_index_to_the_cached_platform_image() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let bundle = dir.path().join("bundle");
    let images = VmImages::new(store.join("state/images")).unwrap();
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/vaultwarden.toml");
    let name = read(file).unwrap().services["app"].image.clone();
    let image = Image::parse(&name).unwrap();
    let index = image.digest.as_ref().unwrap();
    let digest = format!("sha256:{}", "a".repeat(64));
    let refs = BTreeMap::from([(name, digest.clone())]);
    fs::write(store.join(REFS), serde_json::to_vec(&refs).unwrap()).unwrap();
    let data = images.file(&digest).unwrap();
    fs::write(&data, "image").unwrap();
    let metadata = serde_json::json!({
        "digest": digest, "entrypoint": [], "command": [], "env": {}, "cwd": "/",
        "user": "", "volumes": [], "stop_signal": 15, "image_mib": 1
    });
    fs::write(data.with_extension("json"), metadata.to_string()).unwrap();

    pull(&store, &bundle, &[file]).unwrap();
    let offline = VmImages::new(bundle.join("state/images")).unwrap();
    let lookup = offline.file(index).unwrap().with_extension("index");
    assert_eq!(fs::read_to_string(lookup).unwrap(), digest);
    assert_eq!(offline.fetch(&image, &|_| {}).unwrap().digest, digest);
}

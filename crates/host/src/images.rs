//! The images on this box: each a read-only squashfs, with what the image says about running it
//! next to it. An image is there once that second file is.
use crate::{
    Runtime, containers,
    disks::failed,
    layers,
    registry::{self, Source},
    run::{missing, run, run_any},
    storage::{self, IMAGE_CACHE_MIB, IMAGE_LIMIT_MIB, MIB},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use trine_core::{
    host::{Fetched, Result},
    manifest::Image,
};

const PART: &str = "part-";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Stored {
    #[serde(flatten)]
    pub fetched: Fetched,
    /// What asks it to end.
    pub stop_signal: i32,
    /// Full expanded cost, including layers hidden by newer layers.
    #[serde(default)]
    pub image_mib: u64,
    /// Only an exact immutable reference absent before our pull is eligible
    /// for removal. Never infer ownership from a tag, size or image id.
    #[serde(default)]
    managed: Option<String>,
}
pub struct Images {
    dir: PathBuf,
}
/// Images write it as `SIGINT`, `INT` or `2`.
fn signal(name: &str) -> i32 {
    match name.trim_start_matches("SIG") {
        "HUP" => 1,
        "INT" => 2,
        "QUIT" => 3,
        "KILL" => 9,
        "USR1" => 10,
        "USR2" => 12,
        "WINCH" => 28,
        "PWR" => 30,
        "RTMIN+3" => 37,
        number => number
            .parse()
            .ok()
            .filter(|n| (1..=64).contains(n))
            .unwrap_or(15),
    }
}
fn read(digest: String, settings: &Value) -> Stored {
    let config = &settings["config"];
    let text = |key: &str| config[key].as_str().unwrap_or_default().to_string();
    let list = |key: &str| -> Vec<String> {
        let items = config[key].as_array().into_iter().flatten();
        items.filter_map(|v| v.as_str().map(Into::into)).collect()
    };
    let env = list("Env");
    let env = env.iter().filter_map(|e| e.split_once('='));
    let volumes = config["Volumes"].as_object();
    Stored {
        fetched: Fetched {
            digest,
            entrypoint: list("Entrypoint"),
            command: list("Cmd"),
            env: env.map(|(k, v)| (k.into(), v.into())).collect(),
            cwd: text("WorkingDir"),
            user: text("User"),
            volumes: volumes
                .into_iter()
                .flat_map(|v| v.keys().cloned())
                .collect(),
        },
        image_mib: 0,
        managed: None,
        stop_signal: signal(&text("StopSignal")),
    }
}
impl Images {
    /// Clears what a download that was cut off left behind.
    pub fn new(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir).map_err(failed(&dir))?;
        for entry in fs::read_dir(&dir).map_err(failed(&dir))?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(PART) {
                fs::remove_dir_all(entry.path()).map_err(failed(&dir))?;
            }
        }
        Ok(Self { dir })
    }
    pub fn file(&self, digest: &str) -> Result<PathBuf> {
        Ok(self
            .dir
            .join(format!("{}.squashfs", registry::hex(digest)?)))
    }
    fn index(&self, digest: &str) -> Result<PathBuf> {
        Ok(self.file(digest)?.with_extension("index"))
    }
    pub fn stored(&self, digest: &str) -> Result<Option<Stored>> {
        // Container pulls store metadata without packing a VM image.
        if !self.file(digest)?.is_file() {
            return Ok(None);
        }
        self.metadata(digest)
    }
    fn metadata(&self, digest: &str) -> Result<Option<Stored>> {
        let path = self.file(digest)?.with_extension("json");
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(&path)(e)),
        }
    }
    pub fn fetch(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched> {
        self.provision(image, None, &mut BTreeMap::new(), progress)
    }

    pub(crate) fn provision(
        &self,
        image: &Image,
        runtime: Option<Runtime>,
        charged: &mut BTreeMap<String, u64>,
        progress: &dyn Fn(&str),
    ) -> Result<Fetched> {
        let _permit = storage::writer();
        let state = self.dir.parent().ok_or("Missing image store parent.")?;
        let wanted = image.digest.as_ref().map(|d| d.to_ascii_lowercase());
        let cached =
            |digest: &str, charges: &mut BTreeMap<String, u64>| -> Result<Option<Fetched>> {
                let Some(mut stored) = self.metadata(digest)? else {
                    return Ok(None);
                };
                if stored.fetched.digest != digest {
                    return Err("Unexpected cached image identity.".into());
                }
                let size = if let Some(runtime) = runtime {
                    let reference = format!("{}@{digest}", image.source());
                    let Some(size) = inspect_size(runtime, &reference)? else {
                        return Ok(None);
                    };
                    size
                } else {
                    let file = self.file(digest)?;
                    if !file.is_file() {
                        return Ok(None);
                    }
                    file.metadata().map_err(failed(&file))?.len().div_ceil(MIB)
                };
                let size = size.max(stored.image_mib);
                charge(charges, digest, size)?;
                // Upgrade older metadata on a cache hit without downloading or
                // taking ownership of an administrator's image.
                if stored.image_mib == 0 && size > 0 {
                    stored.image_mib = size;
                    let part = Part::new(&self.dir)?;
                    self.publish(&part, &stored)?;
                }
                Ok(Some(stored.fetched))
            };
        if let Some(wanted) = &wanted {
            let leads = fs::read_to_string(self.index(wanted)?)
                .ok()
                .filter(|l| registry::hex(l).is_ok());
            if let Some(hit) = cached(leads.as_ref().unwrap_or(wanted), charged)? {
                return Ok(hit);
            }
        }
        let mut source = Source::new(image);
        let (digest, contents) = source.manifest(wanted.as_ref().unwrap_or(&image.tag))?;
        if let Some(wanted) = wanted.filter(|w| *w != digest) {
            let index = self.index(&wanted)?;
            fs::write(&index, &digest).map_err(failed(&index))?;
        }
        if let Some(hit) = cached(&digest, charged)? {
            return Ok(hit);
        }

        let mut stored = read(digest.clone(), &source.settings(&contents.config)?);
        let name = format!("{}:{}", image.source(), image.tag);
        let part = Part::new(&self.dir)?;
        let total = download_size(&contents.layers)?;
        let compressed = total.div_ceil(MIB);
        let reference = format!("{}@{digest}", image.source());
        let present = match runtime {
            Some(rt) => inspect_size(rt, &reference)?,
            None => None,
        };
        if let Some(size) = present {
            // Pre-existing administrator images are counted, never collected.
            stored.image_mib = size;
            charge(charged, &digest, size)?;
            storage::budget(state)?.require(16, "image metadata")?;
        } else {
            storage::budget(state)?.require(compressed + 16, "staging the image download")?;
            let mut expanded = 0;
            let mut entries = 0;
            let (mut before, mut told) = (0, Instant::now());
            let mut layers = vec![];
            for (index, layer) in contents.layers.iter().enumerate() {
                let path = part.0.join(index.to_string());
                source.layer(layer, &path, &mut |done| {
                    if told.elapsed() > Duration::from_secs(1) {
                        told = Instant::now();
                        progress(&format!(
                            "Checking {name}: {} of {} MiB",
                            (before + done) / MIB,
                            compressed
                        ));
                    }
                })?;
                before += layer.size;
                let (bytes, files) = layers::measure(&path, IMAGE_LIMIT_MIB * MIB - expanded)
                    .map_err(|e| {
                        format!(
                            "Cannot admit {name} within the {IMAGE_LIMIT_MIB} MiB image limit: {e}"
                        )
                    })?;
                expanded += bytes;
                entries += files;
                if runtime.is_some() {
                    // The runtime will retrieve this exact checked digest itself.
                    fs::remove_file(&path).map_err(failed(&path))?;
                } else {
                    layers.push(path);
                }
            }
            let cost = expanded.div_ceil(MIB).max(compressed).max(1);
            charge(charged, &digest, cost)?;
            stored.image_mib = cost;
            let inventory = inventory(&self.dir)?;
            if inventory
                .values()
                .copied()
                .fold(0u64, u64::saturating_add)
                .saturating_sub(*inventory.get(&digest).unwrap_or(&0))
                .saturating_add(cost)
                > IMAGE_CACHE_MIB
            {
                return Err(format!(
                    "The shared image budget is {IMAGE_CACHE_MIB} MiB. Check readiness and remove unused apps or choose a smaller image."
                ));
            }
            progress(&format!("Preparing {name}"));
            if let Some(rt) = runtime {
                let root = runtime_root(rt)?;
                // The daemon can stage compressed blobs and unpacked snapshots
                // together. Some Docker installations use a separate containerd store.
                let required = (cost + compressed) * 2 + 64;
                for dir in [
                    root.as_path(),
                    Path::new("/var/lib/containerd"),
                    Path::new("/var/tmp"),
                ] {
                    if dir != root && !dir.is_dir() {
                        continue;
                    }
                    storage::budget_at(state, dir)?.require(required, "container image layers")?;
                    storage::check_inodes(dir, entries)?;
                }
                containers::pull(rt, &image.source(), &digest, progress)?;
                stored.managed = Some(reference);
            } else {
                storage::budget(state)?.require(cost + 64, "packing a VM image")?;
                let packed = part.0.join("squashfs");
                pack(&layers, &packed)?;
                let file = self.file(&digest)?;
                fs::File::open(&packed)
                    .and_then(|f| f.sync_all())
                    .map_err(failed(&packed))?;
                fs::rename(&packed, &file).map_err(failed(&file))?;
            }
        }
        self.publish(&part, &stored)?;
        Ok(stored.fetched)
    }
    fn publish(&self, part: &Part, stored: &Stored) -> Result {
        let about = part.0.join("json");
        let text = serde_json::to_vec(&stored).expect("plain data is always valid JSON");
        fs::write(&about, text).map_err(failed(&about))?;
        let path = self.file(&stored.fetched.digest)?.with_extension("json");
        fs::File::open(&about)
            .and_then(|f| f.sync_all())
            .map_err(failed(&about))?;
        fs::rename(&about, &path).map_err(failed(&path))?;
        fs::File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(failed(&self.dir))?;
        Ok(())
    }
    pub fn keep(&self, digests: &[String]) -> Result {
        self.retain(digests, None)
    }
    pub(crate) fn retain(&self, digests: &[String], runtime: Option<Runtime>) -> Result {
        let _permit = storage::writer();
        let keep: Vec<&str> = digests
            .iter()
            .map(|d| registry::hex(d))
            .collect::<Result<_>>()?;
        // The JSON first: without it, the rest no longer counts.
        for kind in ["json", "squashfs"] {
            for entry in fs::read_dir(&self.dir)
                .map_err(failed(&self.dir))?
                .flatten()
            {
                let path = entry.path();
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                if kind == "json" && path.extension().is_some_and(|e| e == "index") {
                    let leads = fs::read_to_string(&path).unwrap_or_default();
                    if !keep.iter().any(|k| leads.ends_with(k)) {
                        fs::remove_file(&path).map_err(failed(&path))?;
                    }
                    continue;
                }
                if path.extension().is_some_and(|e| e == kind) && !keep.contains(&&*name) {
                    if kind == "json"
                        && let Some(rt) = runtime
                        && name.len() == 64
                    {
                        let digest = format!("sha256:{name}");
                        if let Some(stored) = self.metadata(&digest)?
                            && let Some(reference) = stored.managed
                        {
                            untag_unused(rt, &reference, &digest)?;
                        }
                    }
                    fs::remove_file(&path).map_err(failed(&path))?;
                }
            }
        }
        Ok(())
    }
}
fn download_size(layers: &[registry::Piece]) -> Result<u64> {
    if layers.len() > 256 {
        return Err("An image can have at most 256 layers.".into());
    }
    layers.iter().try_fold(0u64, |sum, l| {
        sum.checked_add(l.size)
            .filter(|bytes| *bytes <= IMAGE_LIMIT_MIB * MIB)
            .ok_or_else(|| format!("The image exceeds the {IMAGE_LIMIT_MIB} MiB download limit."))
    })
}

fn charge(charged: &mut BTreeMap<String, u64>, digest: &str, size: u64) -> Result {
    let cost = size.max(charged.get(digest).copied().unwrap_or(0));
    let others: u64 = charged
        .iter()
        .filter(|(d, _)| *d != digest)
        .map(|(_, v)| *v)
        .sum();
    if cost.saturating_add(others) > IMAGE_LIMIT_MIB {
        return Err(format!(
            "App images exceed the {IMAGE_LIMIT_MIB} MiB limit. Use smaller images or fewer services."
        ));
    }
    charged.insert(digest.to_owned(), cost);
    Ok(())
}

pub(crate) fn inventory(dir: &Path) -> Result<BTreeMap<String, u64>> {
    let mut sizes = BTreeMap::new();
    for entry in fs::read_dir(dir).map_err(failed(dir))? {
        let path = entry.map_err(failed(dir))?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let digest = format!(
            "sha256:{}",
            path.file_stem().unwrap_or_default().to_string_lossy()
        );
        registry::hex(&digest)?;
        let body = fs::read(&path).map_err(failed(&path))?;
        let item: Stored =
            serde_json::from_slice(&body).map_err(|_| "Invalid cached image metadata.")?;
        let file_size =
            fs::metadata(path.with_extension("squashfs")).map_or(0, |m| m.len().div_ceil(MIB));
        sizes.insert(digest, item.image_mib.max(file_size));
    }
    Ok(sizes)
}

fn inspect_size(runtime: Runtime, reference: &str) -> Result<Option<u64>> {
    let (code, out, err) = run_any(
        runtime.program(),
        &["image", "inspect", "--format", "{{.Size}}", reference],
    )?;
    if code == Some(0) {
        return out
            .trim()
            .parse::<u64>()
            .map(|size| Some(size.div_ceil(MIB)))
            .map_err(|_| "Cannot measure the runtime image.".into());
    }
    let error = err.to_ascii_lowercase();
    if [
        "no such image",
        "no such object",
        "image not known",
        "not found",
        "image unknown",
        "does not exist",
    ]
    .iter()
    .any(|s| error.contains(s))
    {
        return Ok(None);
    }
    Err("Cannot check the local image store. Verify that the runtime is available.".into())
}

pub(crate) fn runtime_root(runtime: Runtime) -> Result<PathBuf> {
    let field = match runtime {
        Runtime::Docker => "{{.DockerRootDir}}",
        Runtime::Podman => "{{.Store.GraphRoot}}",
    };
    let root = PathBuf::from(run(runtime.program(), &["info", "--format", field])?.trim());
    if !root.is_absolute() || !root.is_dir() {
        return Err("The container runtime must use an accessible local image store.".into());
    }
    Ok(root)
}

fn untag_unused(runtime: Runtime, reference: &str, digest: &str) -> Result {
    let Some((repo, id)) = reference.split_once('@') else {
        return Err("Invalid managed image.".into());
    };
    if id != digest || Image::parse(&format!("{repo}:check@{digest}")).is_none() {
        return Err("Unexpected managed image reference.".into());
    }
    // Never use a global prune, force deletion, an image ID or a mutable tag.
    // A daemon must refuse removal if an external container still depends on it.
    if inspect_size(runtime, reference)?.is_some() {
        let program = runtime.program();
        // Another administrator may have tagged a once-unreferenced image.
        // Leave the runtime copy alone in that case, even if no app uses it.
        let tags = run(
            program,
            &[
                "image",
                "inspect",
                "--format",
                "{{json .RepoTags}}",
                reference,
            ],
        )?;
        let tags: Option<Vec<String>> =
            serde_json::from_str(&tags).map_err(|_| "Cannot verify image ownership.")?;
        if tags.is_some_and(|tags| tags.iter().any(|tag| tag != reference)) {
            return Ok(());
        }
        let used = run(
            program,
            &["ps", "-aq", "--filter", &format!("ancestor={reference}")],
        )?;
        if used.trim().is_empty() {
            run(program, &["image", "rm", "--no-prune", reference])?;
        }
    }
    Ok(())
}

/// A folder that goes away with whatever is still in it.
struct Part(PathBuf);
impl Part {
    fn new(dir: &Path) -> Result<Self> {
        for n in 0.. {
            let path = dir.join(format!("{PART}{n}"));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(failed(&path)(e)),
            }
        }
        unreachable!()
    }
}
impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
/// `sqfstar` is made for this, but the one of Debian 12 and Ubuntu 22.04 takes no compression level.
/// There a folder that no layer mentions belongs to whoever runs this, which is root.
pub fn pack(layers: &[PathBuf], to: &Path) -> Result {
    let mut child = Command::new("mksquashfs")
        .arg("-")
        .arg(to)
        .args([
            "-tar",
            "-comp",
            "zstd",
            "-Xcompression-level",
            "3",
            "-quiet",
            "-no-progress",
        ])
        .args(["-root-mode", "755", "-root-uid", "0", "-root-gid", "0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| missing("mksquashfs", e))?;
    let input = child.stdin.take().expect("it was asked for");
    let mut errors = child.stderr.take().expect("it was asked for");
    let errors = std::thread::spawn(move || {
        let mut text = vec![];
        let _ = io::copy(&mut errors, &mut text);
        String::from_utf8_lossy(&text).trim().to_string()
    });
    let merged = layers::merge(layers, io::BufWriter::with_capacity(1 << 17, input));
    let status = child.wait().map_err(|e| missing("mksquashfs", e))?;
    let errors = errors.join().unwrap_or_default();
    match merged {
        // When it gives up, all the merger sees is a closed pipe.
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
        _ if !status.success() => Err(format!("The image could not be packed: {errors}")),
        merged => merged.map_err(|e| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_expanded_budget_covers_all_services_without_double_charging() {
        let mut costs = BTreeMap::new();
        charge(&mut costs, "db", 512).unwrap();
        charge(&mut costs, "db", 512).unwrap();
        charge(&mut costs, "cache", IMAGE_LIMIT_MIB - 512).unwrap();
        assert!(charge(&mut costs, "web", 1).is_err());
        assert!(charge(&mut costs, "db", 513).is_err());
        assert_eq!(costs.len(), 2);
        assert_eq!(costs["db"], 512);
    }
    #[test]
    fn registry_sizes_are_checked_before_writing_any_layers() {
        let piece = |size| registry::Piece {
            size,
            digest: "unused".into(),
        };
        assert_eq!(download_size(&[piece(3), piece(5)]).unwrap(), 8);
        assert!(download_size(&[piece(IMAGE_LIMIT_MIB * MIB), piece(1)]).is_err());
        assert!(download_size(&[piece(1), piece(u64::MAX)]).is_err());
        assert!(download_size(&vec![piece(1); 257]).is_err());
    }
    #[test]
    fn only_matching_immutable_references_are_eligible_for_cleanup() {
        let a = format!("sha256:{}", "a".repeat(64));
        let b = format!("sha256:{}", "b".repeat(64));
        for reference in [
            "docker.io/my/db:latest",
            &format!("docker.io/my/db@{b}"),
            &format!("-x@{a}"),
        ] {
            assert!(untag_unused(Runtime::Docker, reference, &a).is_err());
        }
    }
    #[test]
    fn what_an_image_says_about_itself() {
        let settings = serde_json::json!({"config": {
            "Env": ["PATH=/bin", "EMPTY=", "TWO=a=b"], "Entrypoint": ["run.sh"], "Cmd": null,
            "Volumes": {"/data": {}}, "User": "app", "StopSignal": "SIGINT",
        }});
        let stored = read("sha256:x".into(), &settings);
        assert_eq!(stored.fetched.env["TWO"], "a=b");
        assert_eq!(stored.fetched.env["EMPTY"], "");
        assert_eq!(stored.fetched.entrypoint, ["run.sh"]);
        assert!(stored.fetched.command.is_empty());
        assert_eq!(stored.fetched.volumes, ["/data"]);
        assert_eq!((stored.stop_signal, signal("3"), signal("")), (2, 3, 15));
        let text = serde_json::to_string(&stored).unwrap();
        assert_eq!(serde_json::from_str::<Stored>(&text).unwrap(), stored);
        // The engine can read the same file.
        assert_eq!(
            serde_json::from_str::<Fetched>(&text).unwrap(),
            stored.fetched
        );
    }
    #[test]
    fn only_kept_images_stay() {
        let dir = std::env::temp_dir().join(format!("trine-images-{}", std::process::id()));
        fs::create_dir_all(dir.join("part-0")).unwrap();
        let images = Images::new(dir.clone()).unwrap();
        assert!(!dir.join("part-0").exists());
        let digests = ["a", "b"].map(|c| format!("sha256:{}", c.repeat(64)));
        for digest in &digests {
            fs::write(images.file(digest).unwrap(), "").unwrap();
            let stored = read(digest.clone(), &Value::Null);
            let json = serde_json::to_string(&stored).unwrap();
            fs::write(images.file(digest).unwrap().with_extension("json"), json).unwrap();
        }
        // An index that leads to each. No registry is asked, or this would fail.
        let indexes = ["c", "d"].map(|c| format!("sha256:{}", c.repeat(64)));
        for (index, digest) in indexes.iter().zip(&digests) {
            fs::write(images.index(index).unwrap(), digest).unwrap();
            let image = Image::parse(&format!("nowhere.invalid/x:1@{index}")).unwrap();
            assert_eq!(images.fetch(&image, &|_| {}).unwrap().digest, *digest);
        }
        images.keep(&digests[..1]).unwrap();
        assert!(images.stored(&digests[0]).unwrap().is_some());
        assert!(images.stored(&digests[1]).unwrap().is_none());
        assert!(images.index(&indexes[0]).unwrap().exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_file(images.file(&digests[0]).unwrap()).unwrap();
        assert!(images.stored(&digests[0]).unwrap().is_none());
        assert!(images.metadata(&digests[0]).unwrap().is_some());
        assert!(images.keep(&["../x".into()]).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// What someone looking at a folder sees: every path with its kind, permissions, owner, time,
    /// contents, link target, capabilities and how many names it has.
    #[cfg(target_os = "linux")]
    fn seen(root: &Path) -> std::collections::BTreeMap<PathBuf, String> {
        use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
        let mut all = std::collections::BTreeMap::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let about = fs::symlink_metadata(&path).unwrap();
                let kind = about.file_type();
                let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
                let mut value = [0u8; 64];
                let len = unsafe {
                    let name = c"security.capability".as_ptr();
                    libc::lgetxattr(
                        c_path.as_ptr(),
                        name,
                        value.as_mut_ptr().cast(),
                        value.len(),
                    )
                };
                let owner = format!("{:o} {}:{}", about.mode(), about.uid(), about.gid());
                let rest = if kind.is_dir() {
                    folders.push(path.clone());
                    String::new()
                } else if kind.is_symlink() {
                    fs::read_link(&path).unwrap().display().to_string()
                } else if kind.is_file() {
                    let digest = registry::digest(&fs::read(&path).unwrap());
                    let value = &value[..len.max(0) as usize];
                    format!("{} {} {digest} {value:?}", about.mtime(), about.nlink())
                } else {
                    continue;
                };
                all.insert(
                    path.strip_prefix(root).unwrap().into(),
                    format!("{owner} {rest}"),
                );
            }
        }
        all
    }
    #[test]
    fn layers_are_packed_with_the_tools_of_this_system() {
        let dir = std::env::temp_dir().join(format!("trine-pack-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o4750);
        header.set_uid(70);
        header.set_gid(71);
        header.set_mtime(1);
        header.set_size(5);
        let mut layer = tar::Builder::new(fs::File::create(dir.join("layer")).unwrap());
        layer
            .append_data(&mut header, "app/run", &b"hello"[..])
            .unwrap();
        layer.finish().unwrap();
        pack(&[dir.join("layer")], &dir.join("image")).unwrap();
        let unsquashfs = |options: &[&str], path: &[&str]| {
            let mut command = Command::new("unsquashfs");
            command.args(options).arg(dir.join("image")).args(path);
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        };
        let list = unsquashfs(&["-lln"], &[]);
        assert!(list.contains("-rwsr-x--- 70/71"), "{list}");
        assert_eq!(unsquashfs(&["-cat"], &["app/run"]), "hello");
        fs::write(dir.join("layer"), "not a layer").unwrap();
        assert!(pack(&[dir.join("layer")], &dir.join("bad")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    /// Unpacks the layers one by one with tar and rm, inside the folder, as a reference.
    #[cfg(target_os = "linux")]
    fn unpack(layers: &[PathBuf], to: &Path) {
        fs::create_dir_all(to).unwrap();
        for layer in layers {
            let script = r#"
                set -e; cd "$2"
                list=$(mktemp)
                tar -tf "$1" | sed 's|^\./||' | grep -E '(^|/)\.wh\.' >"$list" || :
                while read -r gone; do
                    dir=$(dirname "$gone") name=$(basename "$gone")
                    [ -d "$dir" ] || continue
                    if [ "$name" = .wh..wh..opq ]; then find "$dir" -mindepth 1 -delete
                    else rm -rf "$dir/${name#.wh.}"; fi
                done <"$list"
                rm "$list"
                tar -xpf "$1" --numeric-owner --xattrs --xattrs-include=security.capability --exclude='.wh.*'
            "#;
            let status = Command::new("sh")
                .args(["-c", script, "sh"])
                .arg(layer)
                .arg(to)
                .status();
            assert!(status.unwrap().success());
        }
    }
    #[test]
    #[ignore = "needs root, internet and minutes"]
    #[cfg(target_os = "linux")]
    fn real_images_come_out_as_when_unpacked() {
        let names = std::env::var("IMAGES")
            .unwrap_or("mirror.gcr.io/library/postgres:17 ghcr.io/miniflux/miniflux:2.2.5".into());
        for name in names.split(' ') {
            let dir = std::env::temp_dir().join(format!("trine-real-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let image = Image::parse(name).unwrap();
            let mut source = Source::new(&image);
            let (_, contents) = source.manifest(&image.tag).unwrap();
            let mut layers = vec![];
            for (n, layer) in contents.layers.iter().enumerate() {
                layers.push(dir.join(n.to_string()));
                source.layer(layer, &layers[n], &mut |_| {}).unwrap();
            }
            pack(&layers, &dir.join("image")).unwrap();
            let out = dir.join("ours");
            let args = [&"-q", &"-n", &"-d", &out as &dyn AsRef<std::ffi::OsStr>];
            let mut unsquashfs = Command::new("unsquashfs");
            let status = unsquashfs
                .args(args.map(|a| a.as_ref()))
                .arg(dir.join("image"))
                .status();
            assert!(status.unwrap().success());
            unpack(&layers, &dir.join("theirs"));
            let (ours, theirs) = (seen(&out), seen(&dir.join("theirs")));
            // A careful tar saves links that lead outside the folder as files that hold the target.
            let saved = |path: &PathBuf| {
                let target = fs::read_link(out.join(path)).ok()?;
                let digest = registry::digest(target.as_os_str().as_encoded_bytes());
                Some(theirs.get(path)?.contains(&digest))
            };
            let mut wrong = vec![];
            for path in ours.keys().chain(theirs.keys()) {
                if ours.get(path) != theirs.get(path) && saved(path) != Some(true) {
                    wrong.push((path, ours.get(path), theirs.get(path)));
                }
            }
            fs::remove_dir_all(dir).unwrap();
            println!("{name}: {} layers, {} files", layers.len(), ours.len());
            assert!(
                wrong.is_empty(),
                "{} differ: {:#?}",
                wrong.len(),
                &wrong[..wrong.len().min(12)]
            );
        }
    }
}

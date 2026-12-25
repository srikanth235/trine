//! The images on this box: each a read-only squashfs, with what the image says about running it
//! next to it. An image is there once that second file is.
use crate::{
    disks::failed,
    layers,
    registry::{self, Source},
    run::missing,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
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
        let wanted = image.digest.as_ref().map(|d| d.to_ascii_lowercase());
        if let Some(wanted) = &wanted {
            // It may name an index, which leads to the image for this kind of computer.
            let leads = fs::read_to_string(self.index(wanted)?);
            let leads = leads.ok().filter(|l| registry::hex(l).is_ok());
            if let Some(stored) = self.stored(leads.as_ref().unwrap_or(wanted))? {
                return Ok(stored.fetched);
            }
        }
        let mut source = Source::new(image);
        let (digest, contents) = source.manifest(wanted.as_ref().unwrap_or(&image.tag))?;
        if let Some(wanted) = wanted.filter(|w| *w != digest) {
            let index = self.index(&wanted)?;
            fs::write(&index, &digest).map_err(failed(&index))?;
        }
        if let Some(stored) = self.stored(&digest)? {
            return Ok(stored.fetched);
        }

        let stored = read(digest.clone(), &source.settings(&contents.config)?);
        let name = format!("{}:{}", image.source(), image.tag);
        let part = Part::new(&self.dir)?;
        let total: u64 = contents.layers.iter().map(|l| l.size).sum();
        let (mut before, mut told) = (0, Instant::now());
        let mut layers = vec![];
        for (index, layer) in contents.layers.iter().enumerate() {
            let path = part.0.join(index.to_string());
            source.layer(layer, &path, &mut |done| {
                if told.elapsed() > Duration::from_secs(1) {
                    told = Instant::now();
                    let mb = |bytes: u64| bytes / 1_000_000;
                    progress(&format!(
                        "Downloading {name}: {} of {} MB",
                        mb(before + done),
                        mb(total)
                    ));
                }
            })?;
            before += layer.size;
            layers.push(path);
        }
        progress(&format!("Preparing {name}"));
        let packed = part.0.join("squashfs");
        pack(&layers, &packed)?;
        let about = part.0.join("json");
        let text = serde_json::to_vec(&stored).expect("plain data is always valid JSON");
        fs::write(&about, text).map_err(failed(&about))?;
        // The second name is what makes it count, so everything has to be on the disk before it.
        let file = self.file(&digest)?;
        for (from, to) in [
            (&packed, file.clone()),
            (&about, file.with_extension("json")),
        ] {
            fs::File::open(from)
                .and_then(|f| f.sync_all())
                .map_err(failed(from))?;
            fs::rename(from, &to).map_err(failed(&to))?;
        }
        fs::File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(failed(&self.dir))?;
        Ok(stored.fetched)
    }
    /// The image's settings, without packing its layers. Containers pull the layers themselves.
    pub fn describe(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched> {
        let wanted = image.digest.as_ref().map(|d| d.to_ascii_lowercase());
        if let Some(wanted) = &wanted {
            let leads = fs::read_to_string(self.index(wanted)?);
            let leads = leads.ok().filter(|l| registry::hex(l).is_ok());
            if let Some(stored) = self.metadata(leads.as_ref().unwrap_or(wanted))? {
                return Ok(stored.fetched);
            }
        }
        let mut source = Source::new(image);
        let (digest, contents) = source.manifest(wanted.as_ref().unwrap_or(&image.tag))?;
        if let Some(wanted) = wanted.filter(|w| *w != digest) {
            let index = self.index(&wanted)?;
            fs::write(&index, &digest).map_err(failed(&index))?;
        }
        if let Some(stored) = self.metadata(&digest)? {
            return Ok(stored.fetched);
        }
        progress(&format!("Reading {}:{}", image.source(), image.tag));
        let stored = read(digest.clone(), &source.settings(&contents.config)?);
        let path = self.file(&digest)?.with_extension("json");
        let text = serde_json::to_vec(&stored).expect("plain data is always valid JSON");
        fs::write(&path, text).map_err(failed(&path))?;
        Ok(stored.fetched)
    }
    pub fn keep(&self, digests: &[String]) -> Result {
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
                    fs::remove_file(&path).map_err(failed(&path))?;
                }
            }
        }
        Ok(())
    }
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

//! Merges an image's layers into one tar stream, without unpacking them. Nothing in an image is ever
//! a file of its own on the host.
//!
//! The first pass over the layers works out what the finished tree looks like, in memory and without
//! contents. The second writes that tree, taking each file from the layer that has it.
use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ffi::OsStr,
    fs::File,
    io::{self, BufReader, Read, Seek, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
};
use tar::{Archive, Builder, Entry, EntryType, Header};

/// What an image may be when unpacked.
const LARGEST: u64 = 64 << 30;
const MOST_FILES: usize = 4_000_000;
const LINKS_FOLLOWED: usize = 40;
const LONGEST_LINK: usize = 4096;
/// What may describe one file: its headers, long names and attributes. It is read into memory.
const LONGEST_ABOUT: u64 = 4 << 20;
/// Names, links and attributes of all files together, which stay in memory.
const MOST_KEPT: usize = if cfg!(test) { 64 << 20 } else { 512 << 20 };

fn bad<T>(why: impl std::fmt::Display) -> io::Result<T> {
    Err(io::Error::other(format!("The image is damaged: {why}.")))
}
fn show(path: &[u8]) -> String {
    format!("\"{}\"", path.escape_ascii())
}

#[derive(Clone, Debug)]
struct About {
    mode: u32,
    uid: u64,
    gid: u64,
    mtime: u64,
    xattrs: Vec<(String, Vec<u8>)>,
}
impl About {
    fn size(&self) -> usize {
        self.xattrs.iter().map(|(k, v)| k.len() + v.len()).sum()
    }
}
/// Folders that no layer describes.
const PLAIN: About = About {
    mode: 0o755,
    uid: 0,
    gid: 0,
    mtime: 0,
    xattrs: vec![],
};
enum What {
    Folder(About),
    Link(Vec<u8>, About),
    /// Index into [`Tree::files`]. Several places can hold the same file.
    File(usize),
}
struct Node {
    layer: usize,
    what: What,
}
/// Where a file's contents are: the entry's position in its layer.
struct Contents {
    layer: usize,
    entry: usize,
    about: About,
}
#[derive(Default)]
struct Tree {
    /// By path without a slash at the start. A folder comes before what is in it.
    nodes: BTreeMap<Vec<u8>, Node>,
    files: Vec<Contents>,
    /// Bytes of memory that names, links and attributes take, roughly.
    kept: usize,
}
fn join(folder: &[u8], name: &[u8]) -> Vec<u8> {
    if folder.is_empty() {
        name.to_vec()
    } else {
        [folder, b"/", name].concat()
    }
}
fn split(path: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    path.split(|b| *b == b'/')
        .filter(|p| !p.is_empty() && *p != b".")
}
/// `a/b/c` gives `a` and `a/b`.
fn above(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    let slashes = path.iter().enumerate().filter(|(_, b)| **b == b'/');
    slashes.map(|(at, _)| &path[..at])
}
impl Tree {
    /// Follows links in all of `path`, as a program inside the image would.
    fn follow(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        let mut rest: VecDeque<Vec<u8>> = split(path).map(Into::into).collect();
        let mut at: Vec<u8> = vec![];
        let mut links = 0;
        while let Some(part) = rest.pop_front() {
            if part == b".." {
                let end = at.iter().rposition(|b| *b == b'/').unwrap_or(0);
                at.truncate(end);
                continue;
            }
            let next = join(&at, &part);
            match self.nodes.get(&next).map(|n| &n.what) {
                Some(What::Link(target, _)) => {
                    links += 1;
                    if links > LINKS_FOLLOWED {
                        return bad(format_args!("links at {} go in a circle", show(path)));
                    }
                    if target.starts_with(b"/") {
                        at.clear();
                    }
                    for part in split(target).rev() {
                        rest.push_front(part.into());
                    }
                }
                _ => at = next,
            }
        }
        Ok(at)
    }
    /// The place an entry means: links are followed in its folder, not in its own name.
    fn place(&self, path: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let mut parts: Vec<&[u8]> = split(path).collect();
        if parts.contains(&&b".."[..]) || path.contains(&0) || path.len() > 4096 {
            return bad(format_args!("it has a file called {}", show(path)));
        }
        let Some(name) = parts.pop() else {
            return Ok(None);
        };
        Ok(Some(join(&self.follow(&parts.join(&b'/'))?, name)))
    }
    fn below(&self, path: &[u8]) -> Vec<Vec<u8>> {
        let start = if path.is_empty() {
            vec![]
        } else {
            join(path, b"")
        };
        let rest = self.nodes.range(start.clone()..);
        rest.take_while(|(p, _)| p.starts_with(&start))
            .map(|(p, _)| p.clone())
            .collect()
    }
    fn remove(&mut self, path: &[u8]) {
        for path in self.below(path) {
            self.nodes.remove(&path);
        }
        self.nodes.remove(path);
    }
    /// Takes away what earlier layers put at these paths. What this layer put there stays, along
    /// with the folders it needs.
    fn hide(&mut self, paths: Vec<Vec<u8>>, layer: usize) {
        let mut needed = HashSet::new();
        for path in paths.iter().filter(|p| self.nodes[*p].layer == layer) {
            needed.extend(above(path).map(Vec::from));
        }
        for path in paths {
            if self.nodes[&path].layer < layer && !needed.contains(&path) {
                self.nodes.remove(&path);
            }
        }
    }
    fn keep(&mut self, bytes: usize) -> io::Result<()> {
        // Each has some bookkeeping of its own too.
        self.kept += bytes + 100;
        if self.kept > MOST_KEPT {
            return bad("it has too many files, or says too much about them");
        }
        Ok(())
    }
    fn put(&mut self, path: Vec<u8>, layer: usize, what: What) -> io::Result<()> {
        for folder in above(&path) {
            if !matches!(self.nodes.get(folder), Some(n) if matches!(n.what, What::Folder(_))) {
                self.keep(folder.len())?;
                let what = What::Folder(PLAIN);
                self.nodes.insert(folder.into(), Node { layer, what });
            }
        }
        let folder = |n: &Node| matches!(n.what, What::Folder(_));
        if self.nodes.get(&path).is_some_and(folder) && !matches!(what, What::Folder(_)) {
            self.remove(&path);
        }
        let about = match &what {
            What::Folder(about) => about.size(),
            What::Link(target, about) => target.len() + about.size(),
            What::File(_) => 0,
        };
        self.keep(path.len() + about)?;
        self.nodes.insert(path, Node { layer, what });
        if self.nodes.len() > MOST_FILES {
            return bad("it has too many files");
        }
        Ok(())
    }
    fn add(&mut self, layer: usize, index: usize, entry: &mut Entry<impl Read>) -> io::Result<()> {
        let Some(path) = self.place(&entry.path_bytes())? else {
            return Ok(());
        };
        let start = path.iter().rposition(|b| *b == b'/').map_or(0, |at| at + 1);
        let (folder, name) = (&path[..start.saturating_sub(1)], &path[start..]);
        if name == b".wh..wh..opq" {
            self.hide(self.below(folder), layer);
            return Ok(());
        }
        if name.starts_with(b".wh..wh.") {
            return Ok(());
        }
        if let Some(gone) = name.strip_prefix(b".wh.") {
            if matches!(gone, b"" | b"." | b"..") {
                return bad(format_args!("it removes {}", show(&path)));
            }
            let gone = join(folder, gone);
            let mut paths = self.below(&gone);
            if self.nodes.contains_key(&gone) {
                paths.push(gone);
            }
            self.hide(paths, layer);
            return Ok(());
        }
        let about = about(entry)?;
        let link = entry.link_name_bytes().unwrap_or_default().into_owned();
        if link.len() > LONGEST_LINK {
            return bad(format_args!("the link {} is too long", show(&path)));
        }
        let what = match entry.header().entry_type() {
            EntryType::Directory => What::Folder(about),
            EntryType::Symlink if link.is_empty() || link.contains(&0) => {
                return bad(format_args!("the link {} leads nowhere", show(&path)));
            }
            EntryType::Symlink => What::Link(link, about),
            EntryType::Link => {
                let target = self.place(&link)?.unwrap_or_default();
                match self.nodes.get(&target).map(|n| &n.what) {
                    Some(What::File(file)) => What::File(*file),
                    Some(What::Link(to, about)) => What::Link(to.clone(), about.clone()),
                    _ => {
                        return bad(format_args!(
                            "{} is linked to {}, which is not a file",
                            show(&path),
                            show(&link)
                        ));
                    }
                }
            }
            EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => {
                self.keep(about.size())?;
                self.files.push(Contents {
                    layer,
                    entry: index,
                    about,
                });
                What::File(self.files.len() - 1)
            }
            // The guest makes the devices a service needs.
            EntryType::Char | EntryType::Block | EntryType::Fifo => {
                self.remove(&path);
                return Ok(());
            }
            _ => return Ok(()),
        };
        self.put(path, layer, what)
    }
}
fn about(entry: &mut Entry<impl Read>) -> io::Result<About> {
    let mut xattrs = vec![];
    for field in entry.pax_extensions()?.into_iter().flatten() {
        let field = field?;
        let key = field.key().unwrap_or_default();
        if key.starts_with("GNU.sparse.") {
            return bad("it has a sparse file in a form Trine can't read");
        }
        // Other kinds mean something to the host or to overlays, not to the service.
        if let Some(name) = key.strip_prefix("SCHILY.xattr.")
            && (name.starts_with("user.") || name == "security.capability")
        {
            xattrs.push((key.into(), field.value_bytes().into()));
        }
    }
    let header = entry.header();
    Ok(About {
        mode: header.mode()? & 0o7777,
        uid: header.uid()?,
        gid: header.gid()?,
        // Older than 1970 or later than 2106 don't fit.
        mtime: header.mtime().unwrap_or(0).min(u32::MAX.into()),
        xattrs,
    })
}

struct Capped<R> {
    from: R,
    left: u64,
    /// How much may be read until this is set again.
    next: Rc<Cell<u64>>,
}
impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(buffer)?;
        let next = self.next.get().checked_sub(n as u64).ok_or_else(|| {
            io::Error::other("The image is damaged: what describes a file is too long.")
        })?;
        self.next.set(next);
        self.left = self.left.checked_sub(n as u64).ok_or_else(too_big)?;
        Ok(n)
    }
}
fn too_big() -> io::Error {
    io::Error::other("The image is too big. Unpacked, it may be 64 GB at most.")
}
/// Layers say how they are packed, not always truthfully. Their first bytes can't be wrong.
fn open(path: &Path, left: u64) -> io::Result<Capped<Box<dyn Read>>> {
    let mut file = File::open(path)?;
    let mut magic = [0; 4];
    let n = file.read(&mut magic)?;
    file.rewind()?;
    let file = BufReader::with_capacity(1 << 17, file);
    let from: Box<dyn Read> = match magic[..n] {
        [0x1f, 0x8b, ..] => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        [0x28, 0xb5, 0x2f, 0xfd] | [0x50..=0x5f, 0x2a, 0x4d, 0x18] => {
            Box::new(zstd::Decoder::with_buffer(file)?)
        }
        _ => Box::new(file),
    };
    let next = Rc::new(Cell::new(u64::MAX));
    Ok(Capped { from, left, next })
}

/// Measure every layer, including files hidden by later layers, before
/// giving the digest to an external daemon. Account for sparse holes and
/// a filesystem block per entry. Never extract registry files on the host.
pub(crate) fn measure(path: &Path, bytes: u64) -> io::Result<(u64, u64)> {
    let from = open(path, bytes)?;
    let next = from.next.clone();
    next.set(LONGEST_ABOUT);
    let mut archive = Archive::new(from);
    let mut overhead = 0u64;
    let mut files = 0;
    for entry in archive.entries()? {
        let entry = entry?;
        files += 1;
        let stored = if entry.header().entry_type() == EntryType::GNUSparse {
            entry.header().entry_size()?
        } else {
            entry.size()
        };
        next.set(stored.saturating_add(511 + LONGEST_ABOUT));
        overhead = overhead
            .saturating_add(4096)
            .saturating_add(entry.size().saturating_sub(stored));
        if overhead > bytes || stored > bytes {
            return Err(too_big());
        }
    }
    let mut reader = archive.into_inner();
    // Include padding after tar's end marker in the expansion bound.
    next.set(bytes);
    io::copy(&mut reader, &mut io::sink())?;
    let used = (bytes - reader.left)
        .checked_add(overhead)
        .filter(|v| *v <= bytes)
        .ok_or_else(too_big)?;
    Ok((used, files))
}

/// Writes the finished tree as a tar stream. `layers` are the layers' files, the lowest first.
pub fn merge(layers: &[PathBuf], to: impl Write) -> io::Result<()> {
    let mut tree = Tree::default();
    let mut left = LARGEST;
    for (layer, path) in layers.iter().enumerate() {
        let from = open(path, left)?;
        let next = from.next.clone();
        next.set(LONGEST_ABOUT);
        let mut archive = Archive::new(from);
        // The holes of sparse files are written out in full, but aren't read from the layer.
        let mut holes: u64 = 0;
        for (index, entry) in archive.entries()?.enumerate() {
            let mut entry = entry?;
            tree.add(layer, index, &mut entry)?;
            // Before the next one's name, this one's contents are passed over.
            let header = entry.header();
            let stored = match header.entry_type() {
                EntryType::GNUSparse => header.entry_size()?,
                _ => entry.size(),
            };
            next.set(stored.saturating_add(511 + LONGEST_ABOUT));
            holes = holes.saturating_add(entry.size().saturating_sub(stored));
        }
        let read = archive.into_inner();
        left = read.left.checked_sub(holes).ok_or_else(too_big)?;
    }

    let mut out = Builder::new(to);
    let mut places: HashMap<usize, Vec<&[u8]>> = HashMap::new();
    for (path, node) in &tree.nodes {
        match &node.what {
            What::Folder(about) => {
                let mut header = start(&mut out, EntryType::Directory, about)?;
                out.append_data(&mut header, name(path), io::empty())?;
            }
            What::Link(target, about) => {
                let mut header = start(&mut out, EntryType::Symlink, about)?;
                out.append_link(&mut header, name(path), name(target))?;
            }
            What::File(file) => places.entry(*file).or_default().push(path),
        }
    }
    for (layer, path) in layers.iter().enumerate() {
        let here: HashMap<usize, (&About, &[&[u8]])> = places
            .iter()
            .map(|(file, places)| (&tree.files[*file], places))
            .filter(|(contents, _)| contents.layer == layer)
            .map(|(contents, places)| (contents.entry, (&contents.about, &places[..])))
            .collect();
        if here.is_empty() {
            continue;
        }
        let mut archive = Archive::new(open(path, LARGEST)?);
        for (index, entry) in archive.entries()?.enumerate() {
            let mut entry = entry?;
            let Some((about, [first, others @ ..])) = here.get(&index) else {
                continue;
            };
            let mut header = start(&mut out, EntryType::Regular, about)?;
            header.set_size(entry.size());
            out.append_data(&mut header, name(first), &mut entry)?;
            for other in others.iter() {
                let mut header = start(&mut out, EntryType::Link, &PLAIN)?;
                out.append_link(&mut header, name(other), name(first))?;
            }
        }
    }
    out.into_inner()?.flush()
}
fn name(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}
fn start(out: &mut Builder<impl Write>, kind: EntryType, about: &About) -> io::Result<Header> {
    if !about.xattrs.is_empty() {
        out.append_pax_extensions(about.xattrs.iter().map(|(k, v)| (&k[..], &v[..])))?;
    }
    let mut header = Header::new_gnu();
    header.set_entry_type(kind);
    header.set_size(0);
    header.set_mode(about.mode);
    header.set_uid(about.uid);
    header.set_gid(about.gid);
    header.set_mtime(about.mtime);
    Ok(header)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// One line for each entry: `d path`, `f path contents`, `l path target`, `h path target`,
    /// `c path` for a device.
    fn layer(entries: &[&str]) -> Vec<u8> {
        let mut out = Builder::new(vec![]);
        for (n, line) in entries.iter().enumerate() {
            let mut words = line.splitn(3, ' ');
            let mut word = || words.next().unwrap_or_default();
            let (kind, path, rest) = (word(), word(), word());
            let mut header = Header::new_gnu();
            header.set_mode(0o640);
            header.set_uid(n as u64);
            header.set_gid(0);
            header.set_mtime(1);
            header.set_size(if kind == "f" { rest.len() as u64 } else { 0 });
            header.set_entry_type(match kind {
                "d" => EntryType::Directory,
                "l" => EntryType::Symlink,
                "h" => EntryType::Link,
                "c" => EntryType::Char,
                _ => EntryType::Regular,
            });
            // Straight into the header, since the builder refuses names that a bad image has.
            header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
            if matches!(kind, "l" | "h") {
                header.as_mut_bytes()[157..157 + rest.len()].copy_from_slice(rest.as_bytes());
            }
            header.set_cksum();
            let data = if kind == "f" { rest.as_bytes() } else { &[] };
            out.append(&header, data).unwrap();
        }
        out.into_inner().unwrap()
    }
    fn merged(name: &str, layers: &[Vec<u8>]) -> io::Result<Vec<String>> {
        let dir = std::env::temp_dir().join(format!("trine-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let mut paths = vec![];
        for (n, layer) in layers.iter().enumerate() {
            paths.push(dir.join(n.to_string()));
            fs::write(&paths[n], layer)?;
        }
        let mut out = vec![];
        let result = merge(&paths, &mut out);
        fs::remove_dir_all(dir)?;
        result?;
        let mut lines = vec![];
        for entry in Archive::new(&out[..]).entries()? {
            let mut entry = entry?;
            let mut text = String::new();
            entry.read_to_string(&mut text)?;
            let path = entry.path()?.display().to_string();
            let link = entry.link_name()?.map(|l| l.display().to_string());
            lines.push(match (entry.header().entry_type(), link) {
                (EntryType::Directory, _) => format!("d {path}"),
                (EntryType::Symlink, Some(to)) => format!("l {path} {to}"),
                (EntryType::Link, Some(to)) => format!("h {path} {to}"),
                _ => format!("f {path} {text}"),
            });
        }
        Ok(lines)
    }
    #[test]
    fn expansion_is_measured_before_a_container_pull_including_hidden_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layer");
        let mut tar = layer(&["d data", &format!("f data/log {}", "x".repeat(256 << 10))]);
        // Additional padding must count even if it comes after the end marker.
        tar.extend(vec![0; 8192]);
        let mut gzip = flate2::write::GzEncoder::new(vec![], Default::default());
        gzip.write_all(&tar).unwrap();
        let packed = gzip.finish().unwrap();
        assert!(packed.len() < 8192);
        std::fs::write(&path, packed).unwrap();
        let expected = tar.len() as u64 + 2 * 4096;
        assert_eq!(measure(&path, expected).unwrap(), (expected, 2));
        assert!(measure(&path, expected - 1).is_err());
        assert!(measure(&path, 8192).is_err());
    }
    #[test]
    fn later_layers_win() {
        let lines = merged(
            "win",
            &[
                layer(&["d etc", "f etc/a old", "f etc/b kept", "d dir", "f dir/x x"]),
                layer(&["f etc/a new", "f dir now-a-file", "f etc/b/c now-a-folder"]),
            ],
        );
        assert_eq!(
            lines.unwrap(),
            [
                "d etc",
                "d etc/b",
                "f etc/a new",
                "f dir now-a-file",
                "f etc/b/c now-a-folder"
            ]
        );
    }
    #[test]
    fn whiteouts_hide_only_lower_layers() {
        let lower = layer(&[
            "d a",
            "f a/old 1",
            "f a-b 2",
            "d a/sub",
            "f a/sub/x 3",
            "f gone 4",
        ]);
        for upper in [
            &[
                "f a/new 5",
                "f a/.wh..wh..opq ",
                "f .wh.gone ",
                "f .wh.missing ",
            ],
            &[
                "f .wh.gone ",
                "f a/.wh..wh..opq ",
                "f a/new 5",
                "f a/.wh.never ",
            ],
            &["f a/new 5", "f .wh.a ", "f .wh.gone ", "f .wh..wh.plnk "],
        ] {
            let lines = merged("hide", &[lower.clone(), layer(upper)]).unwrap();
            assert_eq!(lines, ["d a", "f a-b 2", "f a/new 5"]);
        }
    }
    #[test]
    fn hard_links_keep_the_file_they_meant() {
        let lines = merged(
            "links",
            &[
                layer(&["f a one"]),
                layer(&["h b a", "f c two", "h d /c"]),
                layer(&["f a three", "f .wh.c "]),
            ],
        );
        assert_eq!(lines.unwrap(), ["f b one", "f d two", "f a three"]);
        let same = merged("same", &[layer(&["f a one", "h b ./a", "h c b"])]);
        assert_eq!(same.unwrap(), ["f a one", "h b a", "h c a"]);
        assert!(merged("none", &[layer(&["h b a"])]).is_err());
        assert!(merged("folder", &[layer(&["d a", "h b a"])]).is_err());
    }
    #[test]
    fn folders_that_are_links_are_followed_inside_the_image() {
        let lines = merged(
            "follow",
            &[
                layer(&[
                    "d usr",
                    "d usr/lib",
                    "l lib usr/lib",
                    "l up ../../../etc",
                    "l abs /usr",
                ]),
                layer(&["f lib/x 1", "f up/y 2", "f abs/z 3", "f lib/.wh.none "]),
            ],
        );
        assert_eq!(
            lines.unwrap(),
            [
                "l abs /usr",
                "d etc",
                "l lib usr/lib",
                "l up ../../../etc",
                "d usr",
                "d usr/lib",
                "f usr/lib/x 1",
                "f etc/y 2",
                "f usr/z 3"
            ]
        );
        let circle = merged("circle", &[layer(&["l a b", "l b a", "f a/x 1"])]);
        assert!(circle.unwrap_err().to_string().contains("circle"));
    }
    #[test]
    fn a_folder_replaces_a_link_and_devices_are_left_out() {
        let lines = merged(
            "replace",
            &[
                layer(&["d real", "l dir real", "f null 1"]),
                layer(&["d dir", "f dir/x 2", "c null", "c new"]),
            ],
        );
        assert_eq!(lines.unwrap(), ["d dir", "d real", "f dir/x 2"]);
    }
    #[test]
    fn names_can_not_leave_the_image() {
        for bad in [
            "f ../x 1",
            "f a/../../x 1",
            "f .wh... ",
            "f .wh. ",
            "h a ../../etc/shadow",
        ] {
            assert!(merged("bad", &[layer(&[bad])]).is_err(), "{bad}");
        }
        assert_eq!(
            merged("abs", &[layer(&["f /etc//./x 1"])]).unwrap(),
            ["d etc", "f etc/x 1"]
        );
    }
    #[test]
    fn long_names_attributes_and_packed_layers() {
        let long = format!("{}/{}", "d".repeat(120), "f".repeat(200));
        let mut out = Builder::new(vec![]);
        out.append_pax_extensions([
            ("SCHILY.xattr.security.capability", &b"\x01\0\0\x02"[..]),
            ("SCHILY.xattr.trusted.overlay.opaque", b"y"),
        ])
        .unwrap();
        let mut header = Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o4755);
        header.set_uid(3_000_000);
        header.set_gid(7);
        out.append_data(&mut header, &long, &b"ok"[..]).unwrap();
        let plain = out.into_inner().unwrap();
        let mut gzip = flate2::write::GzEncoder::new(vec![], Default::default());
        gzip.write_all(&plain).unwrap();
        // Tools that make files seekable write several frames, one after another.
        let half = plain.len() / 2;
        let mut frames = zstd::encode_all(&plain[..half], 1).unwrap();
        frames.extend(zstd::encode_all(&plain[half..], 1).unwrap());
        for (n, packed) in [plain.clone(), gzip.finish().unwrap(), frames]
            .iter()
            .enumerate()
        {
            let path =
                std::env::temp_dir().join(format!("trine-packed-{n}-{}", std::process::id()));
            fs::write(&path, packed).unwrap();
            let mut merged = vec![];
            merge(std::slice::from_ref(&path), &mut merged).unwrap();
            fs::remove_file(path).unwrap();
            let mut archive = Archive::new(&merged[..]);
            let mut entry = archive.entries().unwrap().nth(1).unwrap().unwrap();
            assert_eq!(entry.path().unwrap(), Path::new(&long));
            let about = about(&mut entry).unwrap();
            assert_eq!((about.mode, about.uid, about.gid), (0o4755, 3_000_000, 7));
            let keys: Vec<_> = about.xattrs.iter().map(|(k, _)| k.as_str()).collect();
            assert_eq!(keys, ["SCHILY.xattr.security.capability"]);
        }
    }
    #[test]
    fn what_is_said_about_a_file_is_limited() {
        let one = |out: Builder<Vec<u8>>| merged("about", &[out.into_inner().unwrap()]);
        let error = |result: io::Result<Vec<String>>| result.unwrap_err().to_string();
        let big = vec![b'x'; 20 << 20];
        let mut header = Header::new_gnu();
        header.set_size(0);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);

        // A record that is read into memory whole.
        let mut out = Builder::new(vec![]);
        out.append_pax_extensions([("comment", &big[..])]).unwrap();
        out.append_data(&mut header.clone(), "a", io::empty())
            .unwrap();
        assert!(error(one(out)).contains("describes a file"));
        // The same after a file that has something in it.
        let mut out = Builder::new(vec![]);
        let mut full = header.clone();
        full.set_size(3);
        out.append_data(&mut full, "full", &b"abc"[..]).unwrap();
        out.append_pax_extensions([("comment", &big[..])]).unwrap();
        out.append_data(&mut header.clone(), "a", io::empty())
            .unwrap();
        assert!(error(one(out)).contains("describes a file"));

        let mut link = header.clone();
        link.set_entry_type(EntryType::Symlink);
        let mut out = Builder::new(vec![]);
        out.append_link(&mut link, "a", "x".repeat(5000)).unwrap();
        assert!(error(one(out)).contains("link"));

        // Each is small enough, but all of them have to be remembered.
        let mut out = Builder::new(vec![]);
        for n in 0..17_000 {
            out.append_link(&mut link, format!("a{n}"), "x".repeat(4000))
                .unwrap();
        }
        assert!(error(one(out)).contains("too many"));
    }
    #[test]
    fn the_holes_of_a_sparse_file_count() {
        // One hole and nothing stored: a few hundred bytes for a file of any size.
        let sparse = |size: u64| {
            let mut header = Header::new_gnu();
            header.set_entry_type(EntryType::GNUSparse);
            header.set_mode(0o644);
            header.set_uid(0);
            header.set_gid(0);
            header.set_size(0);
            header.as_mut_bytes()[0] = b'a';
            // As GNU writes a number that is too big for octal digits: a flag and the bytes.
            let mut number = [0; 12];
            number[0] = 0x80;
            number[4..].copy_from_slice(&size.to_be_bytes());
            let gnu = header.as_gnu_mut().unwrap();
            gnu.sparse[0].offset = number;
            gnu.sparse[0].numbytes = *b"00000000000\0";
            gnu.realsize = number;
            header.set_cksum();
            let mut out = Builder::new(vec![]);
            out.append(&header, io::empty()).unwrap();
            out.into_inner().unwrap()
        };
        /// Holds this much, so that a mistake ends the test and doesn't fill the disk.
        struct Small(usize);
        impl Write for Small {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                let left = self.0.checked_sub(data.len());
                self.0 = left.ok_or(io::ErrorKind::StorageFull)?;
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let merged = |layers: &[u64]| {
            let paths: Vec<_> = (0..layers.len())
                .map(|n| {
                    std::env::temp_dir().join(format!("trine-sparse-{n}-{}", std::process::id()))
                })
                .collect();
            for (path, size) in paths.iter().zip(layers) {
                fs::write(path, sparse(*size)).unwrap();
            }
            let result = merge(&paths, Small(1 << 24));
            paths.iter().for_each(|path| fs::remove_file(path).unwrap());
            result
        };
        assert!(merged(&[1 << 20]).is_ok());
        for layers in [&[1 << 50][..], &[40 << 30, 40 << 30]] {
            let error = merged(layers).unwrap_err().to_string();
            assert!(error.contains("too big"), "{layers:?}: {error}");
        }
    }
}

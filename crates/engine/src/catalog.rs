//! The app files Trine ships.
use std::{fs, path::Path};
use trine_core::manifest::Manifest;

/// In order of their names. A file that doesn't parse is left out with a warning.
pub fn read(folder: &Path) -> Vec<(Manifest, String)> {
    let mut apps: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "toml"))
        .filter_map(|path| {
            let read = fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|file| Ok((Manifest::parse(&file)?, file)));
            read.map_err(|e| eprintln!("Leaving out {}: {e}", path.display()))
                .ok()
        })
        .collect();
    apps.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    apps
}

//! The box's front door. It parses HTTP and decides nothing.
use std::path::Path;
use trine_core::{config::Config, paths::Paths};

/// Serves `pages` (the built dashboard), `/api` and the apps.
pub fn run(_paths: &Paths, _config: &Config, _pages: &Path) -> Result<(), String> {
    Err("not written yet".into())
}

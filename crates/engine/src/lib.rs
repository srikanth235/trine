//! The only part of Trine that decides anything.
use trine_core::{config::Config, host::Host, paths::Paths};

pub mod simulated;

/// Serves the engine's socket until the process is told to stop.
pub fn run(
    _paths: &Paths,
    _config: &Config,
    _host: Box<dyn Host>,
    _simulated: bool,
) -> Result<(), String> {
    Err("not written yet".into())
}

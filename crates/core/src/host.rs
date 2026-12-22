//! What the engine needs from the machine it runs on. `trine-host` does it with systemd and
//! microVMs. `trine dev` does it with a simulation.
//!
//! Calls block. An error is a sentence that an agent or a person can act on.
use crate::{
    api::{Fault, LogLine, Usage},
    manifest::{Image, Manifest},
    vm::Vitals,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Result<T = ()> = std::result::Result<T, String>;

pub trait Host: Send + Sync + 'static {
    fn facts(&self) -> Result<Facts>;

    /// Downloads an image and makes it ready to run. Returns quickly when it is already here.
    /// Without a digest the registry says what the tag means now.
    fn fetch(&self, image: &Image, progress: &dyn Fn(&str)) -> Result<Fetched>;
    /// Deletes every image that isn't in `keep`, by digest.
    fn keep_images(&self, keep: &[String]) -> Result;

    /// Makes the app's disk if there is none, grows it if it is too small, and starts the VM.
    /// Returns when the VM's process runs, before its services are ready.
    fn start(&self, launch: &Launch) -> Result;
    /// Stops the services in order. Fine when it isn't running.
    fn stop(&self, app: &str) -> Result;
    fn state(&self, app: &str) -> Result<Running>;
    /// Whether a GET of `path` on the app's web port answers below 400.
    fn answers(&self, app: &str, port: u16, path: &str) -> bool;
    /// Oldest first. Only the last `lines`.
    fn logs(&self, app: &str, lines: u32) -> Result<Vec<LogLine>>;

    /// Copies the disk of a stopped app. A copy is complete or absent.
    fn copy(&self, app: &str, id: &str) -> Result;
    /// Replaces the disk of a stopped app by a copy. The copy stays.
    fn restore(&self, app: &str, id: &str) -> Result;
    /// Whether this copy is still here.
    fn has_copy(&self, app: &str, id: &str) -> bool;
    fn delete_copy(&self, app: &str, id: &str) -> Result;
    /// Deletes the app's disk and copies.
    fn erase(&self, app: &str) -> Result;

    /// Only the simulation can.
    fn fault(&self, _app: &str, _fault: Fault) -> Result {
        Err("Only `trine dev` can make things go wrong.".into())
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub name: String,
    pub memory: Usage,
    /// Where apps are kept.
    pub disk: Usage,
}
/// An image that is ready to run. The engine stores this, so that a start never depends on the
/// registry and an undo gets exactly the image that worked.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Fetched {
    /// `sha256:…` of the manifest for this machine's architecture.
    pub digest: String,
    pub entrypoint: Vec<String>,
    pub command: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    pub user: String,
    /// Folders the image says hold data.
    pub volumes: Vec<String>,
}
/// All it takes to start an app.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub manifest: Manifest,
    /// By service.
    pub images: BTreeMap<String, Fetched>,
    pub secrets: BTreeMap<String, String>,
    /// For `{{url}}`.
    pub url: String,
    /// Where each name in `uses` leads. Names that no app provides are left out.
    pub uses: BTreeMap<String, Provided>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provided {
    pub app: String,
    pub port: u16,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Running {
    /// The VM's process runs.
    pub up: bool,
    /// It ended without being told to.
    pub crashed: bool,
    /// What the VM says. Absent while it boots.
    pub vitals: Option<Vitals>,
}

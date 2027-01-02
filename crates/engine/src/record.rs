//! What the engine keeps about an app.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use trine_core::{
    host::Fetched,
    manifest::{Image, Manifest},
};

/// A change goes from one of these to another. The database holds the last one that worked, so
/// putting an app back means making the machine match its record again.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct App {
    /// The text as it was written, with its comments.
    pub file: String,
    pub manifest: Manifest,
    /// By service.
    pub images: BTreeMap<String, Fetched>,
    /// Only those the file declares.
    pub secrets: BTreeMap<String, Held>,
    /// Which app each name in `uses` leads to. It is settled when the file is applied, so an app
    /// that provides the name later isn't connected until someone applies the file again.
    pub links: BTreeMap<String, Link>,
    /// Whether it should run.
    pub wanted: bool,
    pub removed: bool,
    /// An agent decided how it runs, and the owner hasn't approved that yet. It only matters when
    /// the app gets more reach.
    pub unseen: bool,
    /// The change that installed it. It tells apart two apps that had the same name, one after the
    /// other was erased.
    pub born: u64,
    /// The change that made this record.
    pub last: u64,
    /// How much of its disk was used when last seen, to know whether a copy fits.
    pub used_mib: Option<u64>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Held {
    pub value: String,
    /// Someone typed it. Trine made the others.
    pub typed: bool,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub app: String,
    pub born: u64,
}
/// A copy of an app's data, with the record that goes with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub id: String,
    pub at: i64,
    pub change: Option<u64>,
    pub app: App,
    /// The backup it is in, when it isn't on this box.
    pub from: Option<String>,
}
/// The copy a change makes before it touches data.
pub fn copy_id(change: u64) -> String {
    format!("c{change}")
}

impl App {
    /// See [`trine_core::api::App::called`].
    pub fn called(&self) -> &str {
        let Manifest { name, title, .. } = &self.manifest;
        if title.to_lowercase().replace(' ', "-") == *name {
            title
        } else {
            name
        }
    }
    /// Everything about it that needs a restart to change, apart from what a moved tag means.
    fn launch(&self) -> (Manifest, &BTreeMap<String, Held>, &BTreeMap<String, Link>) {
        let mut manifest = self.manifest.clone();
        manifest.title.clear();
        manifest.about.clear();
        manifest.website = None;
        manifest.first_use = None;
        if let Some(web) = &mut manifest.web {
            web.health.clear();
            web.needs_https = None;
        }
        // Pocket ID is told about this, not the app. What the app has to know is in its services.
        manifest.sign_in = None;
        manifest.secrets.clear();
        (manifest, &self.secrets, &self.links)
    }
    pub fn runs_like(&self, other: &Self) -> bool {
        self.launch() == other.launch()
    }
    pub fn same_images(&self, other: &Self) -> bool {
        self.images
            .iter()
            .map(|(service, image)| (service, &image.digest))
            .eq(other
                .images
                .iter()
                .map(|(service, image)| (service, &image.digest)))
    }
    pub fn image(&self, service: &str) -> Option<Image> {
        Image::parse(&self.manifest.services.get(service)?.image)
    }
    /// The tag of the image people think of as the app.
    pub fn version(&self) -> String {
        self.manifest.main().map_or_else(String::new, |i| i.tag)
    }
}

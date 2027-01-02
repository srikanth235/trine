//! Rules delivered only over the local web socket. Changes hold one section
//! at a time so changing the cache cannot accidentally remove authentication.
use crate::{address::Address, api::WebRule, filter::FilterPolicy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Where people come back to after signing in to an app that Trine asks for.
pub const GATE_BACK: &str = "/_trine/in";
/// Trine asks people to sign in before they get to the app. Pocket ID knows the app by its name.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Gate {
    /// Pocket ID's address, as a browser opens it.
    pub issuer: String,
    /// Where it sends them back to, at the app's own address.
    pub back: String,
    /// Who may be in there, by their ids at Pocket ID. Nothing while it hasn't said since Trine
    /// started.
    pub people: Option<Vec<String>>,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Sources {
    pub reputation: bool,
    pub deny: Vec<String>,
    pub allow_countries: Vec<String>,
    pub deny_countries: Vec<String>,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CachePolicy {
    pub paths: Vec<String>,
    pub seconds: u32,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Mitigation {
    pub per_second: u32,
    pub duration_seconds: u32,
    pub cooldown_seconds: u32,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Gateway {
    pub born: u64,
    pub revision: u64,
    pub running: bool,
    pub versions: BTreeMap<String, u64>,
    pub blocks: BTreeMap<String, i64>,
    pub filter: FilterPolicy,
    pub gate: Option<Gate>,
    pub cache: CachePolicy,
    pub sources: Sources,
    pub mitigation: Mitigation,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Dispatch {
    /// How people reach the dashboard.
    #[serde(default)]
    pub url: String,
    pub rules: BTreeMap<String, WebRule>,
    pub gateways: BTreeMap<String, Gateway>,
    /// Where the web server answers itself: at the address, and at the one that is to take its place.
    #[serde(default)]
    pub serve: Vec<Address>,
    /// By the hash of each one's token.
    #[serde(default)]
    pub phones: BTreeMap<String, Phone>,
}
/// A connected device that opens apps in Trine's own page, wherever it is.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Phone {
    /// Whose it is. When that changes, all that was open there ends.
    pub person: Option<String>,
    /// What they may open.
    pub apps: Vec<String>,
}

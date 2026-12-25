//! Rules delivered only over the local web socket. Changes hold one section
//! at a time so changing the cache cannot accidentally remove authentication.
use crate::{api::WebRule, filter::FilterPolicy, https::HttpsPolicy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct IdentityPolicy {
    pub users: Vec<String>,
    pub session_minutes: u32,
    pub revision: u64,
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
    pub identity: IdentityPolicy,
    pub cache: CachePolicy,
    pub sources: Sources,
    pub mitigation: Mitigation,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Dispatch {
    #[serde(default)]
    pub url: String,
    pub rules: BTreeMap<String, WebRule>,
    pub gateways: BTreeMap<String, Gateway>,
    pub https: HttpsPolicy,
    pub hosts: Vec<String>,
}

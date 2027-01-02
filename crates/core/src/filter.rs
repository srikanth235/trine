//! Per-app HTTP policy. Only validated, finite rules can leave the engine.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Bots {
    #[default]
    Off,
    Block,
    Challenge,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FilterPolicy {
    pub waf: bool,
    pub bots: Bots,
    pub per_ip: u32,
    pub endpoints: Vec<Endpoint>,
    pub login: Option<Login>,
    pub api: Vec<Api>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub path: String,
    #[serde(default)]
    pub per_second: u32,
    #[serde(default)]
    pub per_ip: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub path: String,
    pub failures: u32,
    pub window_seconds: u32,
    pub ban_seconds: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Api {
    pub path: String,
    pub methods: Vec<String>,
    pub max_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Schema>,
}

// A closed subset of JSON Schema. Never fetch remote references or run a
// regular expression supplied by an app. Unsupported keywords are errors.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(
    deny_unknown_fields,
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Schema {
    Object {
        #[serde(default)]
        properties: BTreeMap<String, Schema>,
        #[serde(default)]
        required: Vec<String>,
        #[serde(default = "yes")]
        additional_properties: bool,
    },
    String {
        #[serde(default)]
        min_length: usize,
        #[serde(default = "max")]
        max_length: usize,
    },
    Array {
        items: Box<Schema>,
        #[serde(default)]
        min_items: usize,
        #[serde(default = "max")]
        max_items: usize,
    },
    Integer {},
    Number {},
    Boolean {},
    Null {},
}
fn yes() -> bool {
    true
}
fn max() -> usize {
    MAX_BYTES
}

impl Schema {
    fn valid(&self, depth: usize, remaining: &mut usize) -> bool {
        if depth > 6 || *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        match self {
            Self::Object {
                properties,
                required,
                ..
            } => {
                let key = |s: &str| {
                    !s.is_empty()
                        && s.len() <= 64
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                };
                properties.len() <= 32
                    && required.len() <= 32
                    && required
                        .iter()
                        .all(|k| key(k) && properties.contains_key(k))
                    && required.iter().collect::<BTreeSet<_>>().len() == required.len()
                    && properties
                        .iter()
                        .all(|(name, schema)| key(name) && schema.valid(depth + 1, remaining))
            }
            Self::String {
                min_length,
                max_length,
            } => min_length <= max_length && *max_length <= MAX_BYTES,
            Self::Array {
                items,
                min_items,
                max_items,
            } => {
                min_items <= max_items
                    && *max_items <= MAX_BYTES
                    && items.valid(depth + 1, remaining)
            }
            _ => true,
        }
    }
    pub fn accepts(&self, value: &Value) -> bool {
        match self {
            Self::Object {
                properties,
                required,
                additional_properties,
            } => value.as_object().is_some_and(|map| {
                required.iter().all(|k| map.contains_key(k))
                    && map.iter().all(|(k, v)| match properties.get(k) {
                        Some(rule) => rule.accepts(v),
                        None => *additional_properties,
                    })
            }),
            Self::String {
                min_length,
                max_length,
            } => value
                .as_str()
                .is_some_and(|s| (*min_length..=*max_length).contains(&s.chars().count())),
            Self::Array {
                items,
                min_items,
                max_items,
            } => value.as_array().is_some_and(|list| {
                (*min_items..=*max_items).contains(&list.len())
                    && list.iter().all(|item| items.accepts(item))
            }),
            Self::Integer {} => value.is_i64() || value.is_u64(),
            Self::Number {} => value.is_number(),
            Self::Boolean {} => value.is_boolean(),
            Self::Null {} => value.is_null(),
        }
    }
}

fn valid_path(path: &str) -> bool {
    path == "/"
        || (path.starts_with('/')
            && path.len() <= 160
            && path[1..].split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
            }))
}
impl FilterPolicy {
    pub fn validate(&self) -> Result<(), String> {
        if self.per_ip > 10_000 || self.endpoints.len() > 16 || self.api.len() > 16 {
            return Err("Use at most 10,000 requests per second per client and up to 16 endpoint and 16 API rules.".into());
        }
        let mut paths = BTreeSet::new();
        for rate in &self.endpoints {
            if !valid_path(&rate.path)
                || !paths.insert(&rate.path)
                || !(1..=10_000).contains(&rate.per_ip.max(rate.per_second))
            {
                return Err("Each endpoint needs a unique path and a per_second or per_ip limit of 1 to 10,000.".into());
            }
        }
        if let Some(rule) = &self.login
            && (!valid_path(&rule.path)
                || !(1..=100).contains(&rule.failures)
                || !(1..=3600).contains(&rule.window_seconds)
                || !(1..=86400).contains(&rule.ban_seconds))
        {
            return Err("Give a login path, 1 to 100 failures, a 1 to 3,600 second window and a ban lasting 1 to 86,400 seconds.".into());
        }
        paths.clear();
        let mut nodes = 128;
        for api in &self.api {
            if !valid_path(&api.path)
                || !paths.insert(&api.path)
                || api.methods.is_empty()
                || api.methods.len() > 7
                || api.methods.iter().collect::<BTreeSet<_>>().len() != api.methods.len()
                || !api.methods.iter().all(|m| {
                    matches!(
                        m.as_str(),
                        "GET" | "HEAD" | "OPTIONS" | "POST" | "PUT" | "PATCH" | "DELETE"
                    )
                })
                || api.max_bytes > MAX_BYTES
            {
                return Err("Each API rule needs a unique path, distinct HTTP methods and max_bytes from 0 to 262144.".into());
            }
            if let Some(schema) = &api.schema
                && (api.max_bytes == 0
                    || !api
                        .methods
                        .iter()
                        .any(|m| matches!(m.as_str(), "POST" | "PUT" | "PATCH" | "DELETE"))
                    || !schema.valid(1, &mut nodes))
            {
                return Err("Use a bounded JSON schema with declared fields on a method that accepts a body. See the request filter guide.".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_policy_is_disabled_and_invalid_rules_are_rejected() {
        assert_eq!(
            serde_json::from_value::<FilterPolicy>(json!({})).unwrap(),
            FilterPolicy::default()
        );
        for bad in [
            json!({"per_ip":10001}),
            json!({"endpoints":[{"path":"/api","per_ip":2},{"path":"/api","per_second":5}]}),
            json!({"endpoints":[{"path":"/api/../login","per_ip":1}]}),
            json!({"endpoints":[{"path":"/"}]}),
            json!({"api":[{"path":"/","methods":["ANY"],"max_bytes":0}]}),
            json!({"login":{"path":"/login","failures":4,"window_seconds":60,"ban_seconds":0}}),
        ] {
            assert!(
                serde_json::from_value::<FilterPolicy>(bad)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
        for bad in [
            json!({"wfa": true}),
            json!({"bots":"always"}),
            json!({"api":[{"path":"/api","methods":["POST"],"max_bytes":256,"schema":{"type":"number","minimum":0}}]}),
        ] {
            assert!(serde_json::from_value::<FilterPolicy>(bad).is_err());
        }
    }

    #[test]
    fn schemas_are_local_bounded_and_strict() {
        let schema: Schema = serde_json::from_value(json!({
            "type":"object","required":["tags"],"additionalProperties":false,
            "properties":{"tags":{"type":"array","minItems":1,"maxItems":2,
                "items":{"type":"string","maxLength":3}}}
        }))
        .unwrap();
        assert!(schema.valid(1, &mut 10));
        assert!(!schema.valid(1, &mut 2));
        assert!(!schema.valid(5, &mut 10));
        assert!(schema.accepts(&json!({"tags":["one","two"]})));
        assert!(!schema.accepts(&json!({"tags":["one","two"], "owner":true})));
        assert!(!schema.accepts(&json!({"tags":["long"]})));
        assert!(!schema.accepts(&json!({"tags":[]})));
        assert!(!schema.accepts(&json!({})));
    }
}

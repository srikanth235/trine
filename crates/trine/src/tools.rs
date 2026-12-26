//! What can be asked and done, read from the types of the API. The MCP tools and the commands both
//! come from here, so neither can miss one, or say something else about it.
use crate::client::Result;
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, sync::LazyLock};
use trine_core::api::{Action, Code, Failure, Request};

pub struct Tool {
    pub name: String,
    pub about: String,
    /// `None` when it only looks.
    pub destructive: Option<bool>,
    /// What it takes, in order, each as JSON Schema.
    pub takes: Map<String, Value>,
    pub needs: Vec<String>,
    /// It alters something, and takes a `why`.
    pub is_action: bool,
}
pub static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    let requests = json!(schemars::schema_for!(Request));
    let actions = json!(schemars::schema_for!(Action));
    let why = variants(&requests)
        .find(|v| name(v, "op") == "propose")
        .expect("it is how all is done")["properties"]["reason"]
        .clone();
    let requests = variants(&requests).filter_map(|v| Tool::from(v, "op"));
    let actions = variants(&actions).filter_map(|v| {
        let mut tool = Tool::from(v, "do")?;
        tool.is_action = true;
        tool.destructive = Some(tool.destructive.unwrap_or_default());
        tool.takes.insert("why".into(), why.clone());
        tool.needs.push("why".into());
        Some(tool)
    });
    requests.chain(actions).collect()
});
fn variants(schema: &Value) -> impl Iterator<Item = &Value> {
    schema["oneOf"].as_array().into_iter().flatten()
}
fn name<'a>(variant: &'a Value, tag: &str) -> &'a str {
    let name = &variant["properties"][tag]["const"];
    name.as_str().expect("each has a name")
}
/// A paragraph of a comment is one line for whoever reads it here.
fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().replace('\n', " ")
}
impl Tool {
    fn from(variant: &Value, tag: &str) -> Option<Self> {
        if variant.get("private").is_some() {
            return None;
        }
        let mut takes = Map::new();
        let mut needs = vec![];
        let must = variant["required"].as_array();
        let must = |name: &str| must.is_some_and(|all| all.iter().any(|n| n == name));
        for (name, field) in variant["properties"].as_object()? {
            if name == tag || field.get("private").is_some() {
                continue;
            }
            // Leaving it out is how to say none.
            let kind = field["type"].as_array().map_or(&field["type"], |k| &k[0]);
            let mut clear = Map::from_iter([("type".to_owned(), kind.clone())]);
            if field.get("description").is_some() {
                clear.insert("description".into(), text(&field["description"]).into());
            }
            if kind == "array" && name == "actions" {
                clear.insert("minItems".into(), 1.into());
                clear.insert("maxItems".into(), 8.into());
                let step = json!({
                    "type":"object",
                    "properties":{
                        "do":{"type":"string","enum":["apply","start","stop","restart","remove","undo"]},
                        "app":{"type":"string"},
                        "file":{"type":"string"},
                        "id":{"type":"integer"}
                    },
                    "required":["do"],
                    "additionalProperties":false
                });
                clear.insert("items".into(), step);
            }
            if let Some(default) = field.get("default") {
                clear.insert("default".into(), default.clone());
            }
            if must(name) || field["agents"] == "must" {
                needs.push(name.clone());
            }
            takes.insert(name.clone(), clear.into());
        }
        Some(Self {
            name: name(variant, tag).into(),
            about: text(&variant["description"]),
            destructive: variant.get("destructive").and_then(Value::as_bool),
            takes,
            needs,
            is_action: false,
        })
    }
    /// One that isn't in the API, and only looks.
    pub fn extra(name: &str, about: &str, takes: Value, needs: &str) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            destructive: None,
            takes: takes.as_object().cloned().unwrap_or_default(),
            needs: vec![needs.into()],
            is_action: false,
        }
    }
    pub fn find(name: &str) -> Option<&'static Self> {
        TOOLS.iter().find(|tool| tool.name == name)
    }
    /// Text that isn't text by its schema becomes what it should be: models do that, and all that is
    /// typed in a shell is text. What the tool doesn't know is refused, as it could matter.
    pub fn check(&self, given: Map<String, Value>) -> Result<Map<String, Value>> {
        let mut out = Map::new();
        for (name, value) in given {
            let Some(field) = self.takes.get(&name) else {
                return Err(invalid(format!("`{}` takes no `{name}`.", self.name)));
            };
            if value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty()) {
                continue;
            }
            let kind = field["type"].as_str().unwrap_or_default();
            let value = match (kind, value.as_str()) {
                ("integer", Some(text)) => text.trim().parse::<u64>().map_or(value, Into::into),
                ("boolean", Some(text)) => text.parse::<bool>().map_or(value, Into::into),
                ("array", Some(text)) => serde_json::from_str(text).unwrap_or(value),
                _ => value,
            };
            let right = match kind {
                "integer" => value.is_u64(),
                "boolean" => value.is_boolean(),
                "array" => value.is_array(),
                _ => value.is_string(),
            };
            if !right {
                let kind = match kind {
                    "integer" => "a whole number",
                    "boolean" => "true or false",
                    "array" => "an array of app changes",
                    _ => "text",
                };
                return Err(invalid(format!("`{name}` must be {kind}.")));
            }
            out.insert(name, value);
        }
        match self.needs.iter().find(|name| !out.contains_key(*name)) {
            Some(name) => Err(invalid(format!("`{name}` is missing."))),
            None => Ok(out),
        }
    }
    /// What to send for it.
    pub fn request(&self, given: Map<String, Value>) -> Result<Request> {
        let mut given = self.check(given)?;
        let wrong = |e: serde_json::Error| invalid(format!("`{}`: {e}.", self.name));
        let name = self.name.clone().into();
        if !self.is_action {
            given.insert("op".into(), name);
            return serde_json::from_value(given.into()).map_err(wrong);
        }
        let reason = text(&given.remove("why").unwrap_or_default());
        given.insert("do".into(), name);
        Ok(Request::Propose {
            action: serde_json::from_value(given.into()).map_err(wrong)?,
            reason,
            secrets: BTreeMap::new(),
        })
    }
}
pub fn invalid(message: String) -> Failure {
    let code = Code::Invalid;
    Failure { code, message }
}

//! Prints the API's types for the dashboard, which is TypeScript. Its build runs this, so there is
//! nothing to keep in step by hand.
use schemars::{JsonSchema, SchemaGenerator, generate::SchemaSettings};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use trine_core::api::{Reply, Request};

fn main() {
    let settings = SchemaSettings::draft2020_12;
    let mut types = BTreeMap::new();
    // What may be left out of a request is always in a reply.
    add::<Request>(settings().for_deserialize(), &mut types);
    add::<Reply>(settings().for_serialize(), &mut types);
    println!("// Made by crates/core/examples/types.rs from crates/core/src/api.rs.");
    for (name, shape) in types {
        println!("export type {name} = {shape};");
    }
}
fn add<T: JsonSchema>(settings: SchemaSettings, types: &mut BTreeMap<String, String>) {
    let mut all = SchemaGenerator::new(settings)
        .into_root_schema_for::<T>()
        .to_value();
    let parts = all.as_object_mut().and_then(|all| all.remove("$defs"));
    let parts = parts
        .and_then(|parts| parts.as_object().cloned())
        .unwrap_or_default();
    for (name, schema) in parts.iter().chain([(&T::schema_name().into_owned(), &all)]) {
        let shape = shape(schema);
        let had = types.insert(name.clone(), shape.clone());
        assert!(
            had.is_none_or(|had| had == shape),
            "two types are called {name}"
        );
    }
}
fn shape(schema: &Value) -> String {
    // An unconstrained JSON value can still carry a description or a default.
    if schema == &Value::Bool(true)
        || schema.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "description" | "default"))
        })
    {
        return "unknown".into();
    }
    let every = |list: &Value, between: &str| {
        let shapes: Vec<_> = list.as_array().into_iter().flatten().map(shape).collect();
        shapes.join(between)
    };
    if let Some(one) = schema.get("const") {
        return one.to_string();
    }
    if let Some(name) = schema["$ref"].as_str() {
        let name = name.trim_start_matches("#/$defs/");
        return match schema.get("properties") {
            Some(_) => format!("{} & {name}", object(schema)),
            None => name.into(),
        };
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(list) = schema.get(key) {
            return every(list, " | ");
        }
    }
    if let Some(words) = schema["enum"].as_array() {
        let words: Vec<_> = words.iter().map(Value::to_string).collect();
        return words.join(" | ");
    }
    match &schema["type"] {
        Value::Array(names) => {
            let one = |name: &Value| {
                let mut schema = schema.clone();
                schema["type"] = name.clone();
                shape(&schema)
            };
            names.iter().map(one).collect::<Vec<_>>().join(" | ")
        }
        Value::String(name) => match name.as_str() {
            "integer" => "number".into(),
            "array" => format!("Array<{}>", shape(&schema["items"])),
            "object" => object(schema),
            name => name.into(),
        },
        _ => panic!("no type for {schema}"),
    }
}
fn object(schema: &Value) -> String {
    let none = Map::new();
    let fields = schema["properties"].as_object().unwrap_or(&none);
    if let (true, Some(values)) = (fields.is_empty(), schema.get("additionalProperties")) {
        return format!("Record<string, {}>", shape(values));
    }
    let needed = |name: &String| {
        let needed = schema["required"].as_array();
        needed.is_some_and(|needed| needed.iter().any(|n| n == name))
    };
    let field = |(name, schema): (&String, &Value)| {
        let mark = if needed(name) { "" } else { "?" };
        format!("{name}{mark}: {}", shape(schema))
    };
    format!(
        "{{ {} }}",
        fields.iter().map(field).collect::<Vec<_>>().join("; ")
    )
}

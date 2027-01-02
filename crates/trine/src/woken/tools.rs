//! `trine woken-tools`: Trine's tools for the agent that Trine woke. Nobody watches that one, and it
//! reads logs that anyone may have written into, so it gets these and no shell. They go over standard
//! input and output as MCP, which the programs it can be bring along. Everyone else uses the commands.
use crate::{
    advice,
    client::{Client, Result, unexpected},
    commands::{Way, next},
    looks, show, skill,
    tools::{TOOLS, Tool, invalid},
};
use serde_json::{Map, Value, json};
use std::{
    io::{BufRead, Write},
    sync::LazyLock,
    time::Duration,
};
use trine_core::{
    api::{Action, Change, Reply, Request},
    manifest::Manifest,
};

/// Goes before what is written for whoever types the commands.
pub const AS_TOOLS: &str = "Where this says `trine show-secret`, use your tool `show_secret`, and its options are the tool's fields. For `--preview` use the tool `preview`.";
/// Newest first.
const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// These programs often give up on a call after a minute.
const FOLLOW: Duration = Duration::from_secs(45);

pub fn serve() -> std::result::Result<(), String> {
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Err(_) => error(Value::Null, -32700, "That isn't JSON."),
            // What has no number wants no answer.
            Ok(message) => match message.get("id").cloned() {
                Some(id) => answer(id, &message),
                None => continue,
            },
        };
        let mut out = std::io::stdout().lock();
        writeln!(out, "{reply}")
            .and_then(|()| out.flush())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}
fn answer(id: Value, message: &Value) -> Value {
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let wanted = params["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS.iter().find(|v| **v == wanted);
            json!({
                "protocolVersion": version.unwrap_or(&VERSIONS[0]),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "trine", "version": env!("CARGO_PKG_VERSION")},
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools().map(described).collect::<Vec<_>>()}),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let Some(tool) = tools().find(|tool| tool.name == name) else {
                return error(id, -32602, &format!("Unknown tool: {name}"));
            };
            let given = params["arguments"].as_object().cloned();
            let (text, failed) = match call(tool, given.unwrap_or_default()) {
                Ok(text) => (text, false),
                Err(failure) => (failure.message, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": failed})
        }
        method => return error(id, -32601, &format!("Unknown method: {method}")),
    };
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// What the commands do with an option or a word of their own.
static OWN: LazyLock<[Tool; 3]> = LazyLock::new(|| {
    [
        Tool::extra(
            "guide",
            "Use index for available topics, projects for GitHub links and unlisted apps, app-files before writing an app.toml and fixing for repairs. Use app-<name> only if listed.",
            json!({"topic": {"type": "string", "enum": skill::topics()}}),
            "topic",
        ),
        preview_tool(),
        Tool::extra(
            "wait",
            "Follows a change for up to 45 seconds, until it is finished or waits for the owner.",
            json!({"id": {"type": "integer", "description": "The change's number"}}),
            "id",
        ),
    ]
});
/// Use the action tools' own fields so new actions can always be tried without committing them.
fn preview_tool() -> Tool {
    let mut names = vec![];
    let mut fields = Map::new();
    for tool in TOOLS.iter().filter(|t| t.is_action) {
        names.push(&tool.name);
        for (name, field) in &tool.takes {
            if name != "why" {
                fields.entry(name).or_insert_with(|| field.clone());
            }
        }
    }
    fields.insert(
        "do".into(),
        json!({"type": "string", "enum": names, "default": "apply"}),
    );
    Tool {
        name: "preview".into(),
        about: "Read only. Shows effects, approval and whether undo is possible. Send only the fields of the chosen action, without why. For an app.toml send file alone. Examples: do=restart with app, do=undo with id, do=restore with only app and copy.".into(),
        destructive: None,
        takes: fields,
        needs: vec![],
        is_action: false,
    }
}
/// It has nobody to ask, so none of them passes on a yes. The engine refuses one from it too.
fn tools() -> impl Iterator<Item = &'static Tool> {
    TOOLS.iter().chain(looks::LOOKS.iter()).chain(OWN.iter())
}
fn described(tool: &Tool) -> Value {
    let hints = match tool.destructive {
        None => json!({"readOnlyHint": true}),
        Some(harsh) => json!({"readOnlyHint": false, "destructiveHint": harsh}),
    };
    json!({
        "name": tool.name,
        "description": tool.about,
        "inputSchema": {
            "type": "object",
            "properties": tool.takes,
            "required": tool.needs,
            "additionalProperties": false,
        },
        "annotations": hints,
    })
}

/// What the command of that name prints.
fn call(tool: &Tool, given: Map<String, Value>) -> Result<String> {
    if looks::is_one(tool) {
        return looks::look(tool, given).map(|(_, text)| text);
    }
    let given = tool.check(given)?;
    if tool.name == "guide" {
        let text = skill::guide(given["topic"].as_str().unwrap_or_default())
            .ok_or_else(|| invalid("Unknown guide. Read topic index for the list.".into()))?;
        return Ok(format!("{AS_TOOLS}\n\n{text}"));
    }
    let client = Client::agent()?;
    let request = match tool.name.as_str() {
        "preview" => return preview(&client, given),
        "wait" => {
            let id = given["id"].as_u64().unwrap_or_default();
            return follow(&client, client.change(id)?);
        }
        _ => tool.request(given)?,
    };
    let named = matches!(request, Request::Catalog { name: Some(_) });
    match (client.send(request)?, tool.destructive) {
        // The file alone, to be used as it is.
        (Reply::Catalog { mut apps }, _) if named => {
            apps.pop().map(|app| app.file).ok_or_else(unexpected)
        }
        (Reply::App(app), _) => Ok(format!(
            "{}\nIts file:\n{}",
            shown(&Reply::App(app.clone()))?,
            app.file
        )),
        (Reply::Change(change), Some(_)) => follow(&client, change),
        (reply, _) => shown(&reply),
    }
}
fn shown(reply: &Reply) -> Result<String> {
    show::reply(reply).ok_or_else(unexpected)
}
fn preview(client: &Client, mut given: Map<String, Value>) -> Result<String> {
    let name = given.remove("do");
    if name.is_none() && !given.contains_key("file") {
        return Err(invalid(
            "Choose an action with `do`, or supply `file` to preview an apply. To check health use `app` or `status`.".into(),
        ));
    }
    let name = name.as_ref().and_then(Value::as_str).unwrap_or("apply");
    let tool = Tool::find(name)
        .filter(|t| t.is_action)
        .ok_or_else(|| invalid(format!("There is no action `{name}` to preview.")))?;
    given.insert("why".into(), "Preview only.".into());
    let Request::Propose { action, .. } = tool.request(given)? else {
        return Err(unexpected());
    };
    let advice = match &action {
        Action::Apply { file } => Manifest::parse(file).map_or(vec![], |app| advice::on(&app)),
        _ => vec![],
    };
    let mut text = shown(&client.send(Request::Preview { action })?)?;
    for line in advice {
        text.push_str(&format!("Consider: {line}\n"));
    }
    Ok(text)
}
fn follow(client: &Client, change: Change) -> Result<String> {
    let change = client.follow(change, FOLLOW, |_| {})?;
    let next = next(client, &change, Way::Tools);
    Ok(format!("{}{next}\n", show::change(&change)))
}

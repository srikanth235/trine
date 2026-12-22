use crate::{
    environment::{self, Vars},
    manifest::{Manifest, Profile},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Managed {
    revision: u64,
    files: Vars,
    secrets: BTreeMap<String, Secret>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Secret {
    value: String,
    grants: BTreeMap<u8, String>,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    SaveFile {
        path: String,
        body: String,
    },
    DeleteFile {
        path: String,
    },
    Create {
        name: String,
        value: String,
    },
    Rotate {
        name: String,
        value: String,
    },
    Grant {
        name: String,
        id: u8,
        variable: String,
    },
    Revoke {
        name: String,
        id: u8,
    },
    Delete {
        name: String,
    },
}

fn require(ok: bool, msg: &'static str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(msg))
    }
}
fn slug(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn allowed(path: &str) -> bool {
    path == "opencode.json"
        || path
            .strip_prefix("commands/")
            .and_then(|s| s.strip_suffix(".md"))
            .is_some_and(slug)
}
fn content(path: &str, body: &str) -> io::Result<()> {
    require(allowed(path), "Use opencode.json or commands/name.md.")?;
    require(
        !body.trim().is_empty() && body.len() <= 16384 && !body.contains('\0'),
        "Enter a nonempty file up to 16 KiB.",
    )?;
    if path != "opencode.json" {
        return Ok(());
    }
    let parsed: Value =
        serde_json::from_str(body).map_err(|_| io::Error::other("Check the JSON syntax."))?;
    let fields = parsed
        .as_object()
        .ok_or_else(|| io::Error::other("Use a JSON object."))?;
    for (key, v) in fields {
        let s = v.as_str().unwrap_or("");
        let valid = match key.as_str() {
            "$schema" => s == "https://opencode.ai/config.json",
            "model" => s.split_once('/').is_some_and(|(p, m)| {
                slug(p)
                    && !m.is_empty()
                    && !m.contains(['#', '{', '}'])
                    && !m.chars().any(char::is_whitespace)
            }),
            "default_agent" => slug(s),
            "username" | "timezone" => {
                !s.trim().is_empty()
                    && s.len() <= 128
                    && !s.contains(['{', '}'])
                    && !s.chars().any(char::is_control)
            }
            "share" => matches!(s, "manual" | "disabled"),
            "update" => s == "disable",
            "snapshots" | "automations" => v.is_boolean(),
            "compaction" => v.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| {
                    matches!(k.as_str(), "auto" | "background" | "prune") && v.is_boolean()
                })
            }),
            _ => {
                return Err(io::Error::other(
                    "Unsupported field. Use a listed OpenCode setting. Keep credentials in Shared secrets.",
                ));
            }
        };
        require(
            valid,
            "Invalid OpenCode setting. Check types, model format and permitted values.",
        )?;
    }
    Ok(())
}
fn valid_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= 8192 && !value.contains('\0')
}
impl Edit {
    pub fn check(&self) -> io::Result<()> {
        use Edit::*;
        let name = match self {
            SaveFile { path, body } => {
                require(
                    !matches!(
                        path.to_ascii_lowercase().as_str(),
                        "commands/init.md"
                            | "commands/goal.md"
                            | "commands/review.md"
                            | "commands/automation.md"
                    ),
                    "That command is built into OpenCode. Choose another name.",
                )?;
                return content(path, body);
            }
            DeleteFile { path } => return require(allowed(path), "Unsupported file name."),
            Create { name, value } | Rotate { name, value } => {
                require(valid_value(value), "Use a nonempty secret up to 8 KiB.")?;
                name
            }
            Grant { name, id, variable } => {
                require(
                    environment::name_ok(*id, variable),
                    "Choose an eligible app and an unreserved variable name.",
                )?;
                name
            }
            Revoke { name, id } => {
                require((3..=6).contains(id), "Unknown app.")?;
                name
            }
            Delete { name } => name,
        };
        require(
            slug(name),
            "Use up to 48 letters, digits, dashes or underscores. Start with a letter or digit.",
        )
    }
}
fn read(v: &Value) -> io::Result<Managed> {
    match v.get("managed") {
        None => Ok(Managed::default()),
        Some(data) => serde_json::from_value(data.clone())
            .map_err(|_| io::Error::other("Invalid managed settings.")),
    }
}
impl Managed {
    fn packet(&self) -> io::Result<Vec<u8>> {
        let mut packet = vec![];
        let mut files = self.files.clone();
        let mut commands = serde_json::Map::new();
        for (path, body) in &self.files {
            if let Some(name) = path
                .strip_prefix("commands/")
                .and_then(|file| file.strip_suffix(".md"))
            {
                commands.insert(name.to_owned(), json!({"template":body}));
            }
        }
        if !commands.is_empty() {
            let mut config: Value =
                serde_json::from_str(files.get("opencode.json").map_or("{}", String::as_str))
                    .map_err(|_| io::Error::other("Invalid configuration"))?;
            let root = config
                .as_object_mut()
                .ok_or_else(|| io::Error::other("Expected an OpenCode object."))?;
            root.insert("commands".to_owned(), Value::Object(commands));
            files.insert("opencode.json".to_owned(), config.to_string());
        }
        for (path, body) in &files {
            packet.extend(path.bytes());
            packet.push(0);
            packet.extend(body.bytes());
            packet.push(0);
        }
        Ok(packet)
    }
    fn resolve(&self, v: &Value, id: u8) -> io::Result<Vars> {
        let mut out = environment::local(v, id)?;
        for secret in self.secrets.values() {
            if let Some(key) = secret.grants.get(&id) {
                require(
                    out.insert(key.clone(), secret.value.clone()).is_none(),
                    "Variable already used by this app. Choose another name.",
                )?;
            }
        }
        require(
            environment::valid(id, &out, &[]),
            "Combined variables exceed this app’s limits.",
        )?;
        Ok(out)
    }
    fn check(&self, v: &Value, m: &Manifest) -> io::Result<()> {
        require(
            self.files.len() <= 16 && self.packet()?.len() <= 32768,
            "Use up to 16 files and 32 KiB including generated command entries.",
        )?;
        require(
            self.secrets.len() <= 48,
            "Up to 48 shared secrets are supported.",
        )?;
        let mut targets = BTreeSet::new();
        for (p, b) in &self.files {
            content(p, b)?;
            targets.insert(6);
        }
        for (name, s) in &self.secrets {
            require(
                slug(name) && valid_value(&s.value),
                "Invalid shared secret.",
            )?;
            for (&id, key) in &s.grants {
                require(
                    environment::name_ok(id, key),
                    "Reserved name or unknown app.",
                )?;
                targets.insert(id);
            }
        }
        for id in targets {
            require(
                m.app(id).is_some_and(|a| {
                    a.packaged
                        && !a.archived
                        && matches!(
                            (id, a.profile),
                            (3, Profile::Forgejo)
                                | (4, Profile::Stalwart)
                                | (5, Profile::Miniflux)
                                | (6, Profile::OpenCode)
                        )
                }),
                "Install the current app runtime first.",
            )?;
        }
        for id in 3..=6 {
            self.resolve(v, id)?;
        }
        Ok(())
    }
    fn secret(&mut self, name: &str) -> io::Result<&mut Secret> {
        self.secrets
            .get_mut(name)
            .ok_or_else(|| io::Error::other("Unknown secret."))
    }
}
pub fn validate(v: &Value, m: &Manifest) -> io::Result<()> {
    read(v)?.check(v, m)
}
pub fn resolve(v: &Value, id: u8) -> io::Result<Vars> {
    read(v)?.resolve(v, id)
}
pub fn packet(v: &Value, id: u8) -> io::Result<Vec<u8>> {
    require(id == 6, "No managed files for this VM.")?;
    let managed = read(v)?;
    for (p, b) in &managed.files {
        content(p, b)?;
    }
    let data = managed.packet()?;
    require(data.len() <= 32768, "Invalid packet.")?;
    Ok(data)
}
pub fn public(v: &Value) -> io::Result<Value> {
    let managed = read(v)?;
    let list = managed
        .secrets
        .iter()
        .map(|(name, s)| json!({"name":name,"grants":s.grants}))
        .collect::<Vec<_>>();
    Ok(json!({"revision":managed.revision,"files":managed.files,"secrets":list}))
}
pub fn change(v: &Value, revision: u64, edit: &Edit, m: &Manifest) -> io::Result<(Value, Vec<u8>)> {
    use Edit::*;
    edit.check()?;
    let mut data = read(v)?;
    require(
        data.revision == revision,
        "Settings changed. Reopen this panel to load the latest version.",
    )?;
    let affected = match edit {
        SaveFile { path, body } => {
            data.files.insert(path.clone(), body.clone());
            vec![6]
        }
        DeleteFile { path } => {
            require(data.files.remove(path).is_some(), "Unknown file.")?;
            vec![6]
        }
        Create { name, value } => {
            require(
                !data.secrets.contains_key(name),
                "This secret already exists.",
            )?;
            data.secrets.insert(
                name.clone(),
                Secret {
                    value: value.clone(),
                    grants: BTreeMap::new(),
                },
            );
            vec![]
        }
        Rotate { name, value } => {
            let s = data.secret(name)?;
            s.value = value.clone();
            s.grants.keys().copied().collect()
        }
        Grant { name, id, variable } => {
            let s = data.secret(name)?;
            require(
                !s.grants.contains_key(id),
                "Revoke the previous grant for this app first.",
            )?;
            s.grants.insert(*id, variable.clone());
            vec![*id]
        }
        Revoke { name, id } => {
            require(
                data.secret(name)?.grants.remove(id).is_some(),
                "The app has no grant.",
            )?;
            vec![*id]
        }
        Delete { name } => {
            require(
                data.secret(name)?.grants.is_empty(),
                "Revoke all grants before deleting this secret.",
            )?;
            data.secrets.remove(name);
            vec![]
        }
    };
    data.revision = data
        .revision
        .checked_add(1)
        .ok_or_else(|| io::Error::other("Revision exhausted."))?;
    data.check(v, m)?;
    let mut next = v.clone();
    next["managed"] =
        serde_json::to_value(data).map_err(|_| io::Error::other("Cannot prepare settings."))?;
    require(
        serde_json::to_vec(&next)?.len() <= 1024 * 1024,
        "App settings storage is full.",
    )?;
    Ok((next, affected))
}

pub fn edit_local(v: &Value, id: u8, set: &Vars, remove: &[String]) -> io::Result<Value> {
    let mut vars = environment::local(v, id)?;
    for key in remove {
        require(vars.remove(key).is_some(), "Unknown local variable.")?;
    }
    vars.extend(set.clone());
    let mut next = v.clone();
    next["runtime_env"][id.to_string()] = json!(vars);
    resolve(&next, id)?;
    require(
        serde_json::to_vec(&next)?.len() <= 1024 * 1024,
        "App settings storage is full.",
    )?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Edit::*;
    fn manifest() -> Manifest {
        Manifest::parse(include_str!("../autonomy/installed.toml")).unwrap()
    }
    fn apply(v: &Value, edit: Edit) -> (Value, Vec<u8>) {
        change(v, read(v).unwrap().revision, &edit, &manifest()).unwrap()
    }
    fn create() -> Value {
        apply(
            &json!({"smtp":"unrelated"}),
            Create {
                name: "build-key".into(),
                value: "synthetic=abc$".into(),
            },
        )
        .0
    }
    fn grant(id: u8, variable: &str) -> Edit {
        Grant {
            name: "build-key".into(),
            id,
            variable: variable.into(),
        }
    }
    #[test]
    fn scoped_grants_and_rotation() {
        let v = create();
        assert!(resolve(&v, 6).unwrap().is_empty());
        let (v, ids) = apply(&v, grant(6, "OC_KEY"));
        assert_eq!(ids, [6]);
        assert!(resolve(&v, 5).unwrap().is_empty());
        assert_eq!(resolve(&v, 6).unwrap()["OC_KEY"], "synthetic=abc$");
        let (v, _) = apply(&v, grant(5, "FEED_KEY"));
        assert!(!public(&v).unwrap().to_string().contains("synthetic"));
        assert_eq!(public(&v).unwrap()["secrets"][0]["grants"]["6"], "OC_KEY");
        let (v, ids) = apply(
            &v,
            Rotate {
                name: "build-key".into(),
                value: "second".into(),
            },
        );
        assert_eq!(ids, [5, 6]);
        assert_eq!(resolve(&v, 5).unwrap()["FEED_KEY"], "second");
        assert_eq!(resolve(&v, 6).unwrap()["OC_KEY"], "second");
        let (v, ids) = apply(
            &v,
            Revoke {
                name: "build-key".into(),
                id: 6,
            },
        );
        assert_eq!(ids, [6]);
        assert!(resolve(&v, 6).unwrap().is_empty());
        assert_eq!(v["smtp"], "unrelated");
        assert!(
            change(
                &v,
                5,
                &Delete {
                    name: "build-key".into()
                },
                &manifest()
            )
            .is_err()
        );
        let (v, _) = apply(
            &v,
            Revoke {
                name: "build-key".into(),
                id: 5,
            },
        );
        let (v, _) = apply(
            &v,
            Delete {
                name: "build-key".into(),
            },
        );
        assert!(read(&v).unwrap().secrets.is_empty());
    }
    #[test]
    fn conflicts_and_forbidden_bindings() {
        let start = create();
        for edit in [
            grant(6, "OPENCODE_PASSWORD"),
            grant(1, "VALUE"),
            grant(96, "TOKEN"),
            grant(3, "LD_PRELOAD"),
            grant(5, "DATABASE_URL"),
        ] {
            assert!(change(&start, 1, &edit, &manifest()).is_err());
        }
        let local = Vars::from([("MY_KEY".into(), "own".into())]);
        let saved = edit_local(&start, 6, &local, &[]).unwrap();
        assert!(change(&saved, 1, &grant(6, "MY_KEY"), &manifest()).is_err());
        let (v, _) = apply(&start, grant(6, "MY_KEY"));
        assert!(edit_local(&v, 6, &local, &[]).is_err());
        assert!(change(&v, 1, &grant(5, "KEY"), &manifest()).is_err());
        assert!(change(&v, 2, &grant(6, "ANOTHER"), &manifest()).is_err());
        let (v, _) = apply(
            &v,
            Create {
                name: "other".into(),
                value: "two".into(),
            },
        );
        assert!(
            change(
                &v,
                3,
                &Grant {
                    name: "other".into(),
                    id: 6,
                    variable: "MY_KEY".into()
                },
                &manifest()
            )
            .is_err()
        );
    }
    #[test]
    fn file_contract() {
        for p in [
            "/etc/passwd",
            "commands/../x.md",
            "commands/.md",
            "commands/a/b.md",
            "commands/a\0.md",
            "opencode.json/../x",
        ] {
            assert!(content(p, "test").is_err());
        }
        for body in [
            "[]",
            "{",
            "null",
            r#"{"apiKey":"no"}"#,
            r#"{"snapshots":"false"}"#,
            r#"{"server":{}}"#,
        ] {
            assert!(content("opencode.json", body).is_err());
        }
        assert!(
            SaveFile {
                path: "commands/review.md".into(),
                body: "Read".into()
            }
            .check()
            .is_err()
        );
        assert!(content("commands/check-tests.md", &"a".repeat(16385)).is_err());
        let (v, ids) = apply(
            &create(),
            SaveFile {
                path: "commands/check-tests.md".into(),
                body: "Read $ARGUMENTS".into(),
            },
        );
        assert_eq!(ids, [6]);
        let (v, _) = apply(
            &v,
            SaveFile {
                path: "opencode.json".into(),
                body: r#"{"share":"disabled"}"#.into(),
            },
        );
        let payload = String::from_utf8(packet(&v, 6).unwrap()).unwrap();
        let mut parts = payload.split_terminator('\0');
        assert_eq!(parts.next(), Some("commands/check-tests.md"));
        assert_eq!(parts.next(), Some("Read $ARGUMENTS"));
        assert_eq!(parts.next(), Some("opencode.json"));
        let config: Value = serde_json::from_str(parts.next().unwrap()).unwrap();
        assert_eq!(config["share"], "disabled");
        assert_eq!(
            config["commands"]["check-tests"]["template"],
            "Read $ARGUMENTS"
        );
        assert!(parts.next().is_none());
        assert!(packet(&v, 5).is_err());
        assert!(
            !public(&v).unwrap()["files"]["opencode.json"]
                .as_str()
                .unwrap()
                .contains("commands")
        );
        let (v, _) = apply(
            &v,
            DeleteFile {
                path: "opencode.json".into(),
            },
        );
        assert!(
            !public(&v).unwrap()["files"]
                .as_object()
                .unwrap()
                .contains_key("opencode.json")
        );
    }
}

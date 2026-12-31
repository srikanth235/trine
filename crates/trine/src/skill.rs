//! The skill: how an agent uses Trine well. The program carries it, so it always fits. Agents get it
//! from `trine mcp`, and those that can't read skills there have it put where they look for them.
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, sync::LazyLock};
use trine_core::paths::Paths;

macro_rules! files {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_str!(concat!("../../../skill/trine/", $path)))),+,
          ("references/setup.md", include_str!("../../../skill/trine-setup/SKILL.md"))]
    };
}
const FILES: &[(&str, &str)] = files![
    "SKILL.md",
    "references/app-files.md",
    "references/fixing.md",
    "references/readiness.md",
    "references/connectivity.md",
    "references/delegation.md",
    "references/deployment.md",
    "references/projects.md",
    "references/verification.md",
    "references/migration.md",
    "references/networking.md",
    "references/secrets.md",
    "references/backups.md",
    "references/recovery.md",
    "references/security.md",
    "references/protection.md",
    "references/people.md",
    "references/gateway.md",
    "references/operations.md",
    "references/monitoring.md",
    "references/incidents.md",
    "references/updates.md",
    "references/coordination.md",
    "references/maintenance.md",
    "references/retirement.md",
    "apps/actual.md",
    "apps/forgejo.md",
    "apps/immich.md",
    "apps/mealie.md",
    "apps/miniflux.md",
    "apps/opencode.md",
    "apps/paperless.md",
    "apps/pocket-id.md",
    "apps/uptime-kuma.md",
    "apps/vaultwarden.md",
];

fn topic(path: &str) -> String {
    if path == "SKILL.md" {
        return "overview".into();
    }
    path.trim_start_matches("references/")
        .trim_end_matches(".md")
        .replace("apps/", "app_")
        .replace('-', "_")
}

pub fn topics() -> Vec<String> {
    std::iter::once("index".into())
        .chain(FILES.iter().map(|(path, _)| topic(path)))
        .collect()
}

pub fn guide(wanted: &str) -> Option<String> {
    if wanted == "index" {
        return Some(
            FILES
                .iter()
                .map(|(path, text)| {
                    let title = text
                        .lines()
                        .find_map(|s| s.strip_prefix("# "))
                        .unwrap_or(path);
                    format!("{} — {title}", topic(path))
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    FILES
        .iter()
        .find(|(path, _)| topic(path) == wanted)
        .map(|(_, text)| (*text).into())
}

/// What it is called over MCP. Each file has its path below this.
const ROOT: &str = "skill://trine/";

/// The skill as MCP's skills extension describes one: what it is for, and every file with its digest.
pub static ENTRY: LazyLock<Value> = LazyLock::new(|| {
    let head = FILES[0].1.split("---\n").nth(1).expect("it has a head");
    let about: Map<_, _> = head
        .lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.into(), value.into()))
        .collect();
    let files = FILES.iter().map(|(name, text)| {
        let digest: String = Sha256::digest(text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        json!({"uri": format!("{ROOT}{name}"), "digest": format!("sha256:{digest}"), "size": text.len()})
    });
    json!({
        "uri": format!("{ROOT}{}", FILES[0].0),
        "frontmatter": about,
        "resources": files.collect::<Vec<_>>(),
    })
});
/// The files as MCP resources.
pub fn resources() -> Value {
    let files = FILES.iter().map(
        |(name, _)| json!({"uri": format!("{ROOT}{name}"), "name": name, "mimeType": "text/markdown"}),
    );
    files.collect()
}
pub fn read(uri: &str) -> Option<&'static str> {
    let wanted = uri.strip_prefix(ROOT)?;
    let mut files = FILES.iter();
    files
        .find(|(name, _)| *name == wanted)
        .map(|(_, text)| *text)
}

/// Where each agent's documentation says it reads a user's skills from.
fn skills(agent: &str, set: impl Fn(&str) -> Option<PathBuf>) -> Result<PathBuf, String> {
    let home = || set("HOME").ok_or("HOME isn't set, so there is nowhere to put the skill.");
    Ok(match agent {
        "claude" => match set("CLAUDE_CONFIG_DIR") {
            Some(dir) => dir,
            None => home()?.join(".claude"),
        },
        "grok" => match set("GROK_HOME") {
            Some(dir) => dir,
            None => home()?.join(".grok"),
        },
        "opencode" => match set("XDG_CONFIG_HOME") {
            Some(dir) => dir,
            None => home()?.join(".config"),
        }
        .join("opencode"),
        "pi" => home()?.join(".pi/agent"),
        _ => {
            return Err(format!(
                "There is no agent \"{agent}\" here. Say claude, grok, opencode or pi. For another one, copy {} to where it reads skills.",
                Paths::default().apps.with_file_name("skill/trine").display()
            ));
        }
    }
    .join("skills"))
}

/// The folder it wrote. An older copy of the skill is replaced.
pub fn install(agent: &str) -> Result<PathBuf, String> {
    let set = |name: &str| {
        let value = env::var_os(name).filter(|v| !v.is_empty());
        value.map(PathBuf::from)
    };
    let dir = skills(agent, set)?.join("trine");
    for (name, text) in FILES {
        let path = if *name == "references/setup.md" {
            dir.with_file_name("trine-setup").join("SKILL.md")
        } else {
            dir.join(name)
        };
        fs::create_dir_all(path.parent().expect("it has a folder"))
            .and_then(|()| fs::write(&path, text))
            .map_err(|e| format!("Can't write {}: {e}.", path.display()))?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_agent_gets_the_skill_where_it_looks() {
        let home = |name: &str| (name == "HOME").then(|| PathBuf::from("/home/a"));
        for (agent, dir) in [
            ("claude", "/home/a/.claude/skills"),
            ("grok", "/home/a/.grok/skills"),
            ("opencode", "/home/a/.config/opencode/skills"),
            ("pi", "/home/a/.pi/agent/skills"),
        ] {
            assert_eq!(skills(agent, home).unwrap(), PathBuf::from(dir));
        }
        assert!(skills("vim", home).is_err());
    }
    #[test]
    fn every_file_of_the_skill_is_carried() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skill/trine");
        let there = fs::read_dir(dir.join("references")).unwrap().count()
            + fs::read_dir(dir.join("apps")).unwrap().count()
            + 2;
        for entry in fs::read_dir(dir.join("../../apps")).unwrap() {
            let file = entry.unwrap().path();
            if file.extension().is_some_and(|ext| ext == "toml") {
                let name = file.file_stem().unwrap().to_str().unwrap();
                let page = guide(&topic(&format!("apps/{name}.md")))
                    .unwrap_or_else(|| panic!("{name} has no guide"));
                let catalog =
                    trine_core::manifest::Manifest::parse(&fs::read_to_string(file).unwrap())
                        .unwrap();
                for service in catalog.services.values() {
                    for field in std::iter::once(&service.image).chain(&service.data) {
                        assert!(
                            page.contains(field),
                            "Update the guide for {} with {field}",
                            catalog.name
                        );
                    }
                }
            }
        }
        assert_eq!(FILES.len(), there);
    }
}

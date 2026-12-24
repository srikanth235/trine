//! The skill: how an agent uses Trine well. The program carries it, so it always fits. Agents get it
//! from `trine mcp`, and those that can't read skills there have it put where they look for them.
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, sync::LazyLock};
use trine_core::paths::Paths;

const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../../../skill/trine/SKILL.md")),
    (
        "references/app-files.md",
        include_str!("../../../skill/trine/references/app-files.md"),
    ),
    (
        "references/fixing.md",
        include_str!("../../../skill/trine/references/fixing.md"),
    ),
];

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
        let path = dir.join(name);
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
        let there = fs::read_dir(dir.join("references")).unwrap().count() + 1;
        assert_eq!(FILES.len(), there);
    }
}

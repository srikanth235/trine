//! The skill: how an agent uses Trine well. The program carries it, so it always fits. `trine guide` reads
//! from it, `trine connect-agents` puts it where agents look for skills, and the plugin has it too.
use std::{env, fs, path::PathBuf};

macro_rules! files {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_str!(concat!("../../../plugin/skills/trine/", $path)))),+,
          ("references/setup.md", include_str!("../../../plugin/skills/trine-setup/SKILL.md")),
          ("references/cloud.md", include_str!("../../../plugin/skills/trine-setup/references/cloud.md")),
          ("references/try.md", include_str!("../../../plugin/skills/trine-setup/references/try.md"))]
    };
}
const FILES: &[(&str, &str)] = files![
    "SKILL.md",
    "references/app-files.md",
    "references/folders.md",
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
    "apps/adguard-home.md",
    "apps/audiobookshelf.md",
    "apps/forgejo.md",
    "apps/home-assistant.md",
    "apps/immich.md",
    "apps/jellyfin.md",
    "apps/mealie.md",
    "apps/miniflux.md",
    "apps/navidrome.md",
    "apps/nextcloud.md",
    "apps/opencloud.md",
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
        .replace("apps/", "app-")
}

pub fn topics() -> Vec<String> {
    std::iter::once("index".into())
        .chain(FILES.iter().map(|(path, _)| topic(path)))
        .collect()
}

pub fn guide(wanted: &str) -> Option<String> {
    let wanted = wanted.replace('_', "-");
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
        "codex" => home()?.join(".agents"),
        "opencode" => match set("XDG_CONFIG_HOME") {
            Some(dir) => dir,
            None => home()?.join(".config"),
        }
        .join("opencode"),
        "pi" => home()?.join(".pi/agent"),
        _ => return Err(format!("There is no agent \"{agent}\" here.")),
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
        let setup = dir.with_file_name("trine-setup");
        let path = match *name {
            "references/setup.md" => setup.join("SKILL.md"),
            "references/cloud.md" | "references/try.md" => setup.join(name),
            _ => dir.join(name),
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
            ("codex", "/home/a/.agents/skills"),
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
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin/skills/trine");
        let there = fs::read_dir(dir.join("references")).unwrap().count()
            + fs::read_dir(dir.join("apps")).unwrap().count()
            + fs::read_dir(dir.join("../trine-setup/references"))
                .unwrap()
                .count()
            + 2;
        for entry in fs::read_dir(dir.join("../../../apps")).unwrap() {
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

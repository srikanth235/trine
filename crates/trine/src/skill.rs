//! Puts the skill where an agent looks for skills. The program carries it, so this also works on
//! a laptop that has nothing of Trine but `trine`.
use std::{env, fs, path::PathBuf};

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

/// Where each agent's documentation says it reads a user's skills from.
fn skills(agent: &str, set: impl Fn(&str) -> Option<PathBuf>) -> Result<PathBuf, String> {
    let home = || set("HOME").ok_or("HOME isn't set, so there is nowhere to put the skill.");
    Ok(match agent {
        "claude" => match set("CLAUDE_CONFIG_DIR") {
            Some(dir) => dir,
            None => home()?.join(".claude"),
        },
        "opencode" => match set("XDG_CONFIG_HOME") {
            Some(dir) => dir,
            None => home()?.join(".config"),
        }
        .join("opencode"),
        "pi" => home()?.join(".pi/agent"),
        _ => {
            return Err(format!(
                "There is no agent \"{agent}\" here. Say claude, opencode or pi. For another one, copy /usr/share/trine/skill/trine to where it reads skills."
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

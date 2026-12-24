---
name: stack
description: Use before writing or reviewing Trine's Rust, SQLite, React, TypeScript, JavaScript, shell, Python, Git hooks or CI workflows.
---

# Stack

Start with a neighbouring implementation and its tests. Keep one owner for each rule. Add comments
for constraints the code cannot express. Check the [workspace](../../../Cargo.toml) and
[web package](../../../web/package.json) before adding dependencies and keep lockfiles in sync.

| Work | Practices |
| --- | --- |
| Rust, SQLite, cross-platform services | [Engine and host](rust.md) |
| TypeScript, React, browser tests and agent add-ons | [Web and JavaScript](web.md) |
| Shell, Python, Git hooks and Actions | [Scripts and automation](scripts.md) |

For a change that crosses a trust boundary, identify the caller, who authenticates it and which
process has the privilege to act. Follow [Change](../change/SKILL.md) and the
[access guide](../../../docs/access.md). Test refusal through the same interface used for success.
Choose [checks](../land/SKILL.md) for the code that actually runs.

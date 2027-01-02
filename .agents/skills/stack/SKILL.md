---
name: stack
description: Use before writing or reviewing Trine's Rust, SQLite, React, TypeScript, JavaScript, shell, Python, Git hooks, dependencies, security boundaries or CI workflows.
metadata:
  internal: true
---

# Stack

Start with a neighbouring implementation and its tests. Keep one owner for each rule. Add comments
for constraints the code cannot express. Check the [workspace](../../../Cargo.toml) and
[web package](../../../web/package.json) before adding dependencies and keep lockfiles in sync.

Use the local guide and follow the references that affect your decision. For SQL embedded in Rust,
check both languages. Trine's contracts and supported versions take precedence over general advice.

| Work | Start here |
| --- | --- |
| Rust, concurrency, native calls and cross-platform services | [Rust](rust.md) |
| SQLite schema, queries, transactions and recovery | [SQLite](sqlite.md) |
| TypeScript, React, the page for connected devices and browser tests | [Web and JavaScript](web.md) |
| Python tests, shell, Git hooks and Actions | [Scripts and automation](scripts.md) |
| Security, privilege boundaries, dependencies and CI | [Security references](security/general/INDEX.md) |

For a change that crosses a trust boundary, identify the caller, who authenticates it and which
process has the privilege to act. Follow [Change](../change/SKILL.md) and the
[access guide](../../../docs/access.md). Test refusal through the same interface used for success.
Choose [checks](../land/SKILL.md) for the code that actually runs.

Keep the [sources, adaptations and license notices](SOURCES.md) with the references when updating them.

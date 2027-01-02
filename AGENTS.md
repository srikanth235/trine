# Working on Trine

Trine runs self-hosted apps for people who would rather leave administration to their own AI agent.
The agent proposes work. The engine decides what may happen, records it and keeps apps running
when the agent is gone. Start with the [design](docs/design.md) and the [code map](CONTRIBUTING.md#layout).

Design [the agent's workflow](docs/agent-workflows.md) first. Every dashboard administration task
needs an agent path through the same engine. Keep owner authentication, consent and secret entry private.

## Checks

- On a fresh clone run `git config --local core.hooksPath .githooks`. Claude Code sets this at
  session start when no hooks path is configured.
- Write commits and PR titles as `type(scope): subject (#N)`. See the
  [commit rules](CONTRIBUTING.md#commits-and-pull-requests).
- Choose [checks](.agents/skills/land/SKILL.md) that exercise the affected behaviour. Report what ran
  on a simulated box, an emulated host or real hardware. Keep those claims separate.

## Skills

There are two sets, for two readers. Keep them apart.

- **For people who run a server:** [plugin/skills](plugin/skills). `trine` teaches an agent to operate a server and
  `trine-setup` helps before there is one. These go out with Trine, its [plugin](plugin/README.md) and
  [skills.sh](https://www.skills.sh). Keep development instructions out of them.
- **For people who develop Trine:** [.agents/skills](.agents/skills), listed below. Claude Code reads the same files
  through `CLAUDE.md` and `.claude/skills`. Each says `internal: true` under `metadata`, which keeps it out of
  what skills.sh offers to users.

Read [Stack](.agents/skills/stack/SKILL.md) before writing or reviewing code. Follow the relevant links
for the task.

| Question | Start here |
| --- | --- |
| What can an owner rely on? | [Product](.agents/skills/product/SKILL.md) |
| How should a page, prompt or error explain a choice? | [Design](.agents/skills/design/SKILL.md) |
| Who validates a change and how does it survive a crash? | [Change](.agents/skills/change/SKILL.md) |
| How do I write Rust, SQL, TypeScript or scripts here? | [Stack](.agents/skills/stack/SKILL.md) |
| How do commands, pairing, approvals and unattended agents work? | [Assistant](.agents/skills/assistant/SKILL.md) |
| What can be recovered after a failed update or a lost disk? | [Backup](.agents/skills/backup/SKILL.md) |
| How do I add or update a catalog app? | [Apps](.agents/skills/apps/SKILL.md) |
| Which tests, builds and release checks apply? | [Land](.agents/skills/land/SKILL.md) |
| How do I coordinate explicitly requested parallel work? | [Orchestrate](.agents/skills/orchestrate/SKILL.md) |

## Conventions

Explain a decision once, where someone might get it wrong. Link to the code and tests for current
details. When behaviour changes, update affected docs in the same change. Label proposals as such.
Use short, plain sentences and name tests after the facts they establish. See the
[skill review cases](tests/skills.md) when changing this guidance.

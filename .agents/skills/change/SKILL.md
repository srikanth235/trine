---
name: change
description: Use when adding or reviewing a request, action, policy check, stored change, host operation or microVM boundary in Trine.
metadata:
  internal: true
---

# Change

Trace a similar operation from the caller to the durable outcome. For an app update, follow
`Action::Apply` through these boundaries.

1. **Contract.** Define requests, replies and actions in the [shared API](../../../crates/core/src/api.rs).
   Its schemas feed [commands](../../../crates/trine/src/tools.rs) and
   [dashboard types](../../../crates/core/examples/types.rs). Check which operations are private.
   A public description becomes the help that an agent reads. Exercise a dashboard action as a command too,
   including a read-only preview, approval or refusal as needed and verification by a fresh client.
2. **Decision.** [Authentication](../../../crates/engine/src/auth.rs) establishes who is asking.
   [Policy](../../../crates/engine/src/policy.rs) compares the current record with the proposed result.
   Derive effects from that comparison even for undo and restore. A reason string or disabled button
   cannot authorize the action. Check [approval](../assistant/SKILL.md) again if the target changes.
3. **Execution.** Follow the [worker](../../../crates/engine/src/work.rs) and [store](../../../crates/engine/src/store.rs).
   Keep the last working record until the proposed app is healthy. Save enough before touching the
   machine to recover across a restart. Keep secret state out of the public change record.
4. **Outcome.** Check the history and the actual app after success, refusal and failure. A lost reply
   leaves the outcome unknown. Look up the change before retrying a write.

**Where does a setting belong?** One that an agent may propose, such as the server's address or the place for backups,
is a change: [settings.rs](../../../crates/engine/src/settings.rs) plans, carries out and undoes it, and asks the owner
for its keys. The [settings file](../../../crates/core/src/config.rs) holds only what no agent may ask for, such as
how changes are approved.

For host or isolation changes, follow the [machine boundary](machines.md). For data changes,
check [recovery](../backup/SKILL.md). Exercise [policy](../../../crates/engine/src/tests/policy.rs),
[interruption](../../../crates/engine/src/tests/crash.rs) and the affected
[client path](../../../crates/trine/tests/story.rs).

---
name: orchestrate
description: Use only when the user explicitly requests work across multiple agents or sessions on Trine.
metadata:
  internal: true
---

# Coordinate sessions

Divide the requested outcome into independently testable changes. Give each session the starting
revision, files it owns, constraints, acceptance case and evidence to return. Assign a single writer
to shared contracts such as the [API](../../../crates/core/src/api.rs), [manifest](../../../crates/core/src/manifest.rs)
and [VM protocol](../../../crates/core/src/vm.rs).

Agree on the contract before splitting client and engine work. Tell dependent sessions when it changes.
Keep one owner for integration, regenerate dashboard types from the combined source and check that
the same operation has the same outcome through the affected clients.

Read the combined diff for permission changes, recovery gaps and conflicting edits. Run the
[relevant checks](../land/SKILL.md) on the integrated revision. Identify which results came from
a simulator, an emulated host or a real device.

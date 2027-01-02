---
name: backup
description: Use when changing local copies, rollback, restore, restic backups, retention, permanent erasure or recovery status.
metadata:
  internal: true
---

# Backup and recovery

Start with what was lost and which copy still exists.

| Event | What to trace |
| --- | --- |
| An update fails its health check | The [worker](../../../crates/engine/src/work.rs) restores the previous app and data, then checks them. Distinguish a successful rollback from a failed recovery. |
| Someone asks to undo or restore | Check [policy](../../../crates/engine/src/policy.rs) against the resulting app. Restoring old access or a typed secret can need consent. Verify what happens to writes made since the copy. |
| The disk is gone | Local copies are gone too. Check for a [place for backups](../../../docs/design.md#backups), a usable password and the app's last successful copy. |
| Files in a [shared folder](../../../docs/design.md#shared-folders) are gone | Only what is missing [comes back](../../../crates/engine/src/folders.rs), while apps go on using it. An undo of an app's change brings nothing back there. |
| Someone removes an app | Removal retains data. Permanent local erasure and erasure from the backup have different consequences. Show which copies survive before approval. |

The place is a [change](../change/SKILL.md) that the owner approves, with its keys typed in that review. It counts only
once it opens, and the first backup follows at once. Undoing goes back to the place before, where nothing was deleted.
Test both, and a drive that isn't plugged in, with the [cases](../../../crates/engine/src/tests/settings.rs).

Follow [scheduling and records](../../../crates/engine/src/backup.rs) through the
[restic integration](../../../crates/host/src/backup.rs) to the [owner's view](../../../web/src/pages/Backups.tsx).
A completed run can skip an app. Preserve the older usable copy and report the gap. Keep passwords
out of arguments, history and diagnostics.

Check [engine cases](../../../crates/engine/src/tests/backup.rs) for refusal, partial results and undo.
For storage changes, use [the restore drill](../../../tests/backup.sh) to recover on a fresh box.
Verify actual app data. Pairing, change history and the owner's login are outside the app backup.
The [list of people](../../../docs/people.md) is Pocket ID's data and comes back with that app.

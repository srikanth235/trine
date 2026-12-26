# Check independent backup coverage

**When** — A new app, a missed backup or a question about what could be lost.

## Inspect

Read `recovery`, `status.backup`, `readiness` and `recovery_kit`. Compare each active app's newest repository copy with the owner's acceptable data loss. Check skipped apps, failed runs, retention and the saved-password flag. A local copy shares the disk's fate.

Read `readiness.storage.backup` on the actual server. If `ready` is false, resolve `reason` before starting another backup. Null means unknown. Compare `repository_free_mib`, `repository_reserve_mib` and `app_write_limit_mib`. The last value estimates how much new data one app can send this run. Deduplication and sparse files can make a large disk cheap to back up.

| `kind` | What the measurement covers | What to do |
| --- | --- | --- |
| `local` | Free space on a separate filesystem, with 512 MiB reserved and 64 MiB for work. | Check the mount and physical independence. A second partition can fail with the first. |
| `remote` | An ordinary restic destination such as SFTP. Its quota may be unknown. | Have the owner verify capacity and set limits at the destination. |
| `vault` | One Trine vault shared by every app and snapshot in this repository. | Confirm `enforced=true`. Check `used_mib`, `limit_mib` and the owner's `maximum_mib`. |

A vault charges stored objects, filesystem overhead, space for read locks and in-flight uploads. Other uses of the destination disk can reduce real free space. The sending host leaves 4 MiB for vault work. A full vault can still serve earlier snapshots. Follow `guide` topic `recovery` for a read or drill.

Check host `storage.available_mib`, app `requested_disk_mib` and measured usage. A sparse disk can need its full quota while staging a restore. Include space for temporary conversion and the working app. VM hosts write ext4 copies and container hosts write `volume_tar` archives of kept folders. Trine can convert either on repository fetch. Use `restore_formats` on the actual destination and read `guide` topic `recovery` for a move.

## Act within the request

For an age alert preview `recovery_target` with the app and `hours`. Zero clears it. A target shorter than the backup cadence needs additional scheduled backups. The owner configures an independent disk or restic destination and stores credentials privately. Explain that a backup briefly stops each app. Preview `backup` before risky work. Never mark `kept_backup_password` unless the owner personally confirms it.

If a vault runs out of room, keep the earlier snapshots, inspect skipped apps and ask which recovery points must survive. Read `guide` topic `operations` before proposing `storage_quota` with `store="vault"`. Only the owner configures the destination, transport, credentials and maximum. Keep the vault login and the separate restic encryption password out of chat. A quota limits writes. For protection against deletion review `lock_backups` and independent retention with the owner.

## Verify and hand off

Inspect `recovery` with `app` for copy IDs, ages, saved disk sizes, readback times and drill outcomes. Check omitted apps. Escalate any app without a viable independent copy. A successful readback demonstrates storage access on the tested host. Booting a replacement, checking a record and verifying real sign-in require separate evidence.

After an approved capacity change, re-read `readiness`. If a retry was authorized, preview and run one `backup`, follow its change ID and check each previously skipped app for a newer repository copy. A completed run can still omit an app.

Only when the owner requests a rehearsal, preview `restore_drill` with the exact repository `copy` and `app`. Wait for private approval. Verify that the drill succeeded and left the live revision unchanged. If the question is simply whether the backup included the app, answer from `recovery`.

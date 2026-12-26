# Check independent backup coverage

**When** — A new app, a missed backup or a question about what could be lost.

## Inspect

Read `recovery`, `status.backup`, `readiness` and `recovery_kit`. Compare each active app's newest repository copy with the owner's acceptable data loss. Check skipped apps, failed runs, retention and the saved-password flag. A local copy shares the disk's fate.

Read `readiness.storage.backup` for `kind`, `ready` and `reason`. A false result means stop and resolve the cause. For local storage compare `repository_free_mib`, `repository_reserve_mib` and `app_write_limit_mib` with the proposed backup. The per-app allowance leaves space for other apps and backup work. Remote free space can be unknown. Verify the remote quota and reachability independently. A local capacity check cannot prove successful delivery.

Check host `storage.available_mib`, app `requested_disk_mib` and measured usage. A sparse disk can need its full quota while staging a restore. Include space for temporary conversion and the working app. VM hosts write ext4 copies and container hosts write `volume_tar` archives of kept folders. Trine can convert either on repository fetch. Use `restore_formats` on the actual destination and read `guide` topic `recovery` for a move.

## Act within the request

For an age alert preview `recovery_target` with the app and `hours`. Zero clears it. A target shorter than the backup cadence needs additional scheduled backups. The owner configures an independent disk or restic destination and stores credentials privately. Explain that a backup briefly stops each app. Preview `backup` before risky work. Never mark `kept_backup_password` unless the owner personally confirms it.

## Verify and hand off

Inspect `recovery` with `app` for copy IDs, ages, saved disk sizes, readback times and drill outcomes. Check omitted apps. Escalate any app without a viable independent copy. A successful readback demonstrates storage access on the tested host. Booting a replacement, checking a record and verifying real sign-in require separate evidence.

Only when the owner requests a rehearsal, preview `restore_drill` with the exact repository `copy` and `app`. Wait for private approval. Verify that the drill succeeded and left the live revision unchanged. If the question is simply whether the backup included the app, answer from `recovery`.

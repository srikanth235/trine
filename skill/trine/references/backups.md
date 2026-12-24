# Check independent backup coverage

**When** — A new app, a missed backup or a question about what could be lost.

## Inspect

Read `recovery` and `status.backup`. Compare each active app’s newest independent copy with the owner’s acceptable data loss. Check skipped apps, failed runs, retention and the saved-password flag. A local copy shares the disk’s fate.

## Act within the request

For a requested age alert preview `recovery_target` with the app and `hours`. Zero clears it. This changes alerts in Trine only. A target shorter than the backup cadence needs additional scheduled backups. The owner sets up a separate disk or restic destination and stores credentials privately. Explain that a backup briefly stops each app. Preview `backup` before risky work. Never mark `kept_backup_password` unless the owner personally confirms it.

## Verify and hand off

Check each new copy, including apps omitted from the last run. A completed backup does not prove a restore. Offer to test a restore. Request `restore_drill` only when the owner asks to rehearse recovery or test reading the bytes. Checking that an app was included uses `recovery` and needs no drill. Escalate any app with no viable independent copy.

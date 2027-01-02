# Set up backups and check them

**When** — Nothing is backed up, a new drive or place for backups, a missed one, or a question about what could be lost.

Copies on the server are lost with its disk. A backup keeps every app and [shared folder](folders.md) on the server, encrypted, in another place. Folders on a drive aren't in there: say so when an app uses one.

## Set up the first one

When `trine status` says that nothing is backed up, offer this once, in one sentence.

1. **A drive.** One that stays plugged into the server by USB is the easiest. `trine drives` says for each `Backups can go there as drive:1A2B-3C4D`, or what is wrong with it. Formatting erases a drive, so the owner does that, on another computer.
2. **The change.** Name the drive and its size to the owner. Files on it stay. Every night each app stops for a moment while it is copied.
   `trine backup-to drive:1A2B-3C4D --why "Keep a copy of every app on the Seagate drive"`
3. **Their approval.** They decide in Trine. Give them the link, then follow it with `trine wait ID`. If it failed, nothing has changed.
4. **The first backup** starts by itself, as a change of its own. Find it in `trine changes` and wait for it. Then `trine status` names the last good backup, and no app that was left out.
5. **The password.** Without it nobody can open the backup on a new server. Ask the owner to keep it somewhere other than this server, such as on paper. The dashboard shows it under Backups, or they see it privately after `trine show-backup-password --why "…"`. Once they say that they kept it: `trine kept-backup-password --why "…"`.

Without a drive:

| Place | `backup-to` | The owner types in Trine |
| --- | --- | --- |
| Storage at a company | `s3:https://s3.example.org/bucket`, `b2:bucket:folder` | Its keys |
| Another computer | `sftp:user@host:/backups` | Nothing. Root on the server needs the SSH key for it |
| A restic REST server | `rest:https://host/` | Its user and password |
| A Trine vault, with `--vault` | `rest:https://host/` | Its password |
| A folder on another disk | `/mnt/usb/trine` | Nothing |

Keep keys out of the address and the chat. Backups of 7 days, 4 weeks and 6 months stay. With `--append-only` all of them do, so it grows.

To change the keys, propose the same place again. Backups in an older place stay there, and `trine undo ID` goes back to it. `trine backup-to nowhere --why "…"` ends them.

## Check

Read `trine status` and `trine recovery`. Compare each app's newest copy in the backup with what the owner can afford to lose. A finished run can still leave an app or a folder out: `status.backup.skipped` says why, and its older copies stay.

Before another try, read `readiness.storage.backup`. If `ready` is false, deal with `reason` first, such as a drive that isn't plugged in. Null means unknown. `app_write_limit_mib` estimates how much new data one app can send. What `kind` is it?

- `local`: compare `repository_free_mib` with `repository_reserve_mib`.
- `remote`: Trine doesn't know how much room there is. The owner looks there.
- `vault`: expect `enforced=true`. All apps share `limit_mib`, which `trine guide operations` changes. A full one still gives back old copies.

A restore can need an app's whole `requested_disk_mib` on the server, beside the working app. VM hosts write ext4 copies, container hosts `volume_tar` archives, and either restores both.

## Act within the request

- `trine backup --why "…"` runs one now, once an hour at most.
- `trine recovery-target immich 48 --why "…"` alerts the owner when an app's newest copy is older than that many hours. Zero ends it. For less than a day, add runs with `recurring`.
- When room runs out, keep the old copies and ask which ones matter.
- `lock-backups` stops Trine from deleting copies until a time. It can't stop someone who has the keys.
- Only when the owner asks for a test: `trine restore-drill APP COPY --why "…"` reads one copy back, without starting it. Whether an app is in the backup, `recovery` tells.

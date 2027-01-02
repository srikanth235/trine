# Recover after damage or disk loss

**When** — Corruption, a destructive mistake, a failed migration or a lost machine.

## Choose the recovery point

Identify the first bad write, affected apps and whether current data is accessible. Inspect `recovery`, `app`, `changes` and `recovery-kit`. Pick an exact copy ID from before the incident. Explain which later writes and settings a restore could lose. Compare current and saved `requested_disk_mib` with `readiness.storage.available_mib` on the destination. Allow space for both the working data and staged conversion, plus local rollback copies. Never remove the last working copy to pass a capacity check.

## Recover from a vault

Check `readiness.storage.backup`. A full vault reserves space for restic read locks. Check the desired snapshot before proposing more storage. A drill or restore still needs space on the receiving machine. Allow up to the saved disk size plus 25% and 1 MiB for the downloaded copy, with additional space for conversion. Check the destination's `storage.image_quota` separately. See `trine guide backups` and `trine guide operations` if the next backup cannot fit.

The owner first brings back the tunnel or proxy to the vault. Use the same `rest:` address for `to`, never the vault's folder. In the private review they type `trine` as the user, the vault's password and the backup password. Trine then reads the vault's limit again by itself.

## Check portability

VM backups contain an ext4 app disk, container backups a `volume_tar` archive of kept folders. Trine converts either on fetch. On the destination read `readiness`. Check `restore_formats`, CPU architecture, image availability, quota prerequisites and space for staged data plus the working copy. Discuss the change to a shared kernel before moving VM workloads to a container host. Preserve the original repository. If a mount, retained path or file is unsupported, report the failure and keep the source available. Never drop data to force a conversion.

## Act within the request

- For a coverage check, use `recovery` alone. When the owner requests a rehearsal, preview `restore-drill` with only `app` and the exact repository `copy`. Obtain private approval. The scratch read exercises the storage path on this host and discards the copy without booting the app. Inspect `drill` on that copy and verify the live revision stayed unchanged.
- For an existing app, preview `undo` for the latest eligible change or `restore` with `app` and `copy`. Check the proposed data replacement, retained settings and loss window with the owner. Follow the change to completion.
- For a clean replacement, keep the old host offline. Plug in the drive and look at `trine drives`, or take the address from the recovery kit. `trine restore-box drive:1A2B-3C4D --why "…"` brings every app back, and backups go on there. The owner types the backup password in Trine, with the keys of the place. Apps can resume external jobs at once. To check the data before that, use `restore-isolated` as in `trine guide operations`.

## Verify with the owner

Check `recovery-kit`, logs, `app` and `verify-app`. Have the owner open a known record privately. Pair devices and set gateway policies again. Only after verification request `confirm-check` with `--check restored_data` for the exact app revision. Get private approval for `reconnect` at that revision, providers first. Then give the server the same address as before, or everyone needs a new link. Verify real sign-in, data and a fresh independent backup.

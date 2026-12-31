# Recover after damage or disk loss

**When** — Corruption, a destructive mistake, a failed migration or a lost machine.

## Choose the recovery point

Identify the first bad write, affected apps and whether current data is accessible. Inspect `recovery`, `app`, `changes` and `recovery-kit`. Pick an exact copy ID from before the incident. Explain which later writes and settings a restore could lose. Compare current and saved `requested_disk_mib` with `readiness.storage.available_mib` on the destination. Allow space for both the working data and staged conversion, plus local rollback copies. Never remove the last working copy to pass a capacity check.

## Recover from a vault

Check `readiness.storage.backup`. A full vault reserves space for restic read locks. Check the desired snapshot before proposing more storage. A drill or restore still needs space on the receiving machine. Allow up to the saved disk size plus 25% and 1 MiB for the downloaded copy, with additional space for conversion. Check the destination's `storage.image_quota` separately. See `trine guide backups` and `trine guide operations` if the next backup cannot fit.

The owner restores the trusted HTTPS route or SSH tunnel and private vault login on the replacement. Use the exact configured REST address for `to`. The vault directory is private to its server. Access it through the REST endpoint. Keep the original vault intact, including its hidden metadata. The owner supplies the separate restic encryption password privately when prompted. Never ask for either secret in chat.

## Check portability

Read `readiness` on the destination. VM backups contain an ext4 app disk. Container backups contain a `volume_tar` archive of declared kept folders. `copy_format` describes new copies on this host. An older repository copy may come from a different runtime.

Trine recognizes both formats on fetch and converts as needed. Check `restore_formats`, CPU architecture, image availability, quota prerequisites and space for staged data plus the working copy. Discuss the change to a shared kernel before moving VM workloads to a container host. Preserve the original repository. If a mount, retained path or file is unsupported, report the failure and keep the source available. Never drop data to force a conversion.

## Act within the request

- For a coverage check, use `recovery` alone. When the owner requests a rehearsal, preview `restore-drill` with only `app` and the exact repository `copy`. Obtain private approval. The scratch read exercises the storage path on this host and discards the copy without booting the app. Inspect `drill` on that copy and verify the live revision stayed unchanged.
- For an existing app, preview `undo` for the latest eligible change or `restore` with `app` and `copy`. Check the proposed data replacement, retained settings and loss window with the owner. Follow the change to completion.
- For a clean replacement, read `trine guide operations`. Keep the old host offline and the replacement private. Preview `restore-isolated` with `to` set to the repository. The owner provides credentials privately. A normal `restore-box` can resume external jobs immediately.

## Verify with the owner

Check `recovery-kit`, logs, `app` and `verify-app`. Have the owner open a known record privately. Rebuild access, pairings, gateway policies and backup configuration on the replacement. Only after verification request `confirm-check` with `--check restored_data` for the exact app revision. Get private approval for `reconnect` at that revision, providers first. Verify real sign-in, data and a fresh independent backup.

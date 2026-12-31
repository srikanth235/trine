# Owner objectives, recovery and emergency operations

Start with `status`, `objectives`, `recovery_kit`, `maintenance`, `notifications` and `emergency_status`. Say what is unknown. Use `preview` with `do` and the exact proposed fields. Call the matching tool with a short `why` only when authorized. Give the owner the change ID and explain reach, downtime and how to recover. A waiting change requires a private decision. Re-read the state after approval. Never ask for keys, passwords, device codes, personal records or receiver URLs in chat.

## Keep the owner's rules

Read `objectives` for the installed `app`. Use `objective` with that `app` and current `version`. An edit replaces all fields. Set `access` to `configured` to leave existing access rules in place, `closed` to deny new web requests, or `mfa` with exact comma-separated `users` matching an enrolled identity policy. For MFA, first review `gateway` and the gateway guide. Check HTTPS and observed enforcement after propagation. The login closes if the group changes. `clear` removes the additional restrictions. Never infer that a configured route or a working health check proves a user can sign in.

Set `backup_hours` (1–8760) and `drill_days` (1–365) to require recent repository evidence. Zero or omission disables that check. `repairs` is a comma-separated subset of `restart,update,drill`. Omission permits no scheduled app work. Listing a task never grants or schedules it. Investigate `attention` and missing evidence before promising safety.

## Manage app storage

Read `readiness` and `monitoring`. Compare `requested_disk_mib` with measured `disk.used_mib`, `disk.total_mib` and host free space. A stopped app still has a configured quota. For requested growth follow `guide` topic `readiness`. Increase only `disk` in the complete installed file. Preview with `file` alone, then use `apply` with the same text and current `expected_revision`. Shrinking is unsupported. Verify the change and observed capacity.

Use `readiness.storage` before an update, backup or restore. Compare `available_mib` and `runtime_available_mib` with the work planned. Separate each app's `images_mib`, `log_mib` and `local_copies_mib` in `readiness.apps[name]` from its kept data. A null measurement is unknown. Use the `monitoring` guide for missing log lines and the `backups` guide for repository pressure. Avoid global cleanup commands and changes to unrelated apps.

## Change a shared quota

Read `readiness` on the intended server. Simulations cannot enforce these quotas. Identify which store is full and confirm `enforced=true` before proposing a change. A larger shared limit leaves each app's `disk` unchanged.

- For `store="images"`, inspect `storage.image_quota`. On supported Linux hosts the ext4 filesystem holds VM images or Trine's private container runtime, layers and staging. Compare `free_mib` and `usable_mib` with the operation. The limit can only grow, in 128 MiB steps up to 1048576 MiB. The increase consumes host space permanently. Check `storage.available_mib` first. The separate per-app `storage.image_limit_mib` still applies.
- For `store="vault"`, inspect `storage.backup` and confirm `kind="vault"`. Use a whole MiB limit at least 5 MiB above `used_mib` and no higher than `maximum_mib`. A reduction keeps stored copies but can block later backups. Confirm the owner's retention goals and physical space on the vault host. The owner alone selects the destination and ceiling.

1. Use the current `limit_mib` as `expected_mib`. For example, if the owner requested a vault increase from 64 to 96 MiB and the maximum permits it, call `preview` with `{"do":"storage_quota","store":"vault","expected_mib":64,"limit_mib":96}`.
2. Explain the affected store, current usage, proposed limit and impact on other apps. Call `storage_quota` with the same three fields, a short `why` and a fresh `request_id`. Wait for private owner approval. Never supply a path, address or credential.
3. Follow the change ID and re-read `readiness` to check the actual limit and free space. After a timeout, conflict or interrupted change, check `changes` and current capacity before doing anything else. Re-preview stale proposals. Follow `guide` topic `backups` to verify coverage.

## Restore to a replacement

1. Inspect `recovery` and `recovery_kit`. Propose `export_kit` for the owner to save privately offline. Keep an independent encrypted repository and its password separately. A successful `restore_drill` checks stored bytes only.
2. Read `guide` topic `recovery`. Check `readiness` on the destination for architecture, storage capacity, quota support and `restore_formats`. Trine converts ext4 VM copies and `volume_tar` container archives on repository fetch. Obtain the owner's agreement before moving to a shared host kernel.
3. Disconnect the old host. Install Trine on a clean replacement with loopback HTTP, no public forwarding and access to a copy of the repository. Pair a trusted device. Request `restore_isolated` with `to` set to the repository. The owner supplies the password privately. Avoid `restore_box` when isolation is needed.
4. Inspect `recovery_kit`, `app` and logs. Apps have no outbound network or links to other apps. Rebuild gateway rules, identities, objectives and grants. Ask the owner to open a known original record privately. Never confirm success from health alone.
5. Only after that check, propose `confirm_check` with `app`, current `revision` and `check="restored_data"`. Confirm the old worker cannot send mail or repeat jobs. Review `reconnect` with that app and revision, providers first. Confirm the intended network, user access, data and a fresh backup.

## Work while agents are offline

Read `maintenance` for server time, windows and plans. For `recurring`, choose `task` of `backup` for the server, or `restart`, `update` (catalog patch) or `drill` (latest copy) with `app`. Supply `start` and `until` in Unix seconds, `minutes` (1–60), `every_hours` (1–720), `max_runs` (1–366). Expiry is within 366 days. Fit complete nonoverlapping windows. A window limits start time, not total downtime. Never interpret a saved plan as a run. Inspect child changes, missed runs and stop reasons. Investigate failures before proposing another plan. Cancel with only `task="cancel"` and `plan` set to its ID.

## Notify the owner

Read `notifications`. Have the owner configure a private loopback receiver. Propose `alerts` with `mode="test"`, verify `alerts.test.delivered_at` and `tested`, and check real delivery with the owner before `mode="enable"`. Use `acknowledge` with the matching `incident` ID to silence retries. Verify the cause is resolved and a recovery notice was accepted. `disable` stops automatic delivery. A second paired machine running `trine observe` can detect an unreachable host. Use `observer_status` on that paired computer. The owner privately configures it and runs `trine observe test` to arm the receiver. `observer_check` performs one due check or returns a recent result. Keep the independent process running for continuous coverage.

## Recover access

Review `agents`, `emergency_status` and pending changes from a separate trusted device. Propose `emergency` with `mode="prepare"` to issue a one-use offline key privately. The owner checks it using `sudo trine recover-owner drill` from an independent server terminal. `mode="drill"` is a simulation only. For a lost laptop, phone or cloud key, confirm its exact name in `agents` and request `mode="lockdown"` with `device`. This also signs the owner out in every browser and on every phone. Omitting the device disconnects all computers, phones, cloud keys and local agents. When only the device is gone and nobody can use it, `shut_out` is enough. Give the dashboard `link`, since `phone_link` may lead to the lost phone. Check cancelled changes, running work, device access and the freeze. If locked out, the owner uses `sudo trine recover-owner` privately. Re-pair trusted devices, replace the key and review pending changes and permissions before asking to lift the freeze.

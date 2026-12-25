# Check the host and app disk quotas

**When** — Choosing a host, installing an app, enlarging storage or moving to a replacement.

## Check capacity

Read `status` and `readiness`. Identify the intended server, architecture, runtime and power requirements. A sleeping Mac cannot serve apps. If `simulated` is true the usage samples are synthetic. Repeat the checks on real hardware. If the engine is unreachable, ask the owner to run `trine doctor` on the server.

Compare host `free_disk_mib` and `free_memory_mib` with the workload. Top-level `requested_disk_mib` sums the configured ceilings, including stopped apps and removed apps whose data is retained. Thinly allocated images can fill the physical host before every app reaches its limit. Allow separate space for images, logs, local copies, backups and conversion staging.

Read `readiness.apps[name]` or `app` and `monitoring` for the specific workload. Its `requested_disk_mib` comes from the installed file. Its latest `disk.used_mib` and `disk.total_mib` describe the mounted filesystem. Formatting and filesystem metadata can reduce usable capacity. Null usage means no current measurement, including when stopped. Check both the app and host before deciding which disk is full.

## Check isolation

- A VM has a separate kernel and an ext4 app disk. On Linux check `kvm_device_accessible`. A successful boot is stronger evidence.
- Podman and Docker apps share the host kernel. Each app's kept folders share a private, loop-mounted sparse ext4 filesystem. The limit covers the sum of those folders. Check `quota_ready`, `quota_error`, `disk_limit_scope` and `disk_limit_enforced`. A failed preflight requires repair before deployment. The host needs a root Trine service with CAP_SYS_ADMIN, an available Linux loop device, mount tools, util-linux and e2fsprogs. Trine refuses to start without the private mount. Never work around this by granting the app privileges.
- A readiness check inspects prerequisites. Verify a real start and the observed capacity afterwards. A null enforcement value gives no assurance.

## Grow an app disk on request

1. Check `recovery` and the host's headroom. Read `app` for the complete installed `file` and current revision. Preserve local settings and every service mount. Consult `app_files` for sizes.
2. Increase only the top-level `disk` value, for example from `"2G"` to `"4G"`. Shrinking is unsupported. Send the entire edited text to `preview` as `file` alone. Explain any interruption and wait for required consent.
3. Use `apply` with that exact `file`, a short `why`, a fresh `request_id` and the previous `expected_revision`. On conflict re-read the app. Follow the change and check `app`, `verify_app` and `monitoring`. Leave a stopped app stopped unless the owner requests a start.

## Plan recovery

Check `backup_on_server_disk`. If true, inspect the backup mount. Even separate filesystems may share one physical disk. Compare the source `copy_format` and destination `restore_formats`. Trine can fetch ext4 VM copies and volume_tar container archives across runtimes. Read `guide` topic `recovery` before a move.

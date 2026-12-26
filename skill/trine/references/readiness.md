# Check the host and app disk quotas

**When** — Choosing a host, installing an app, enlarging storage or moving to a replacement.

## Check capacity

Read `status` and `readiness`. Identify the intended server, architecture, runtime and power requirements. A sleeping Mac cannot serve apps. If `simulated` is true the usage samples are synthetic. Repeat the checks on real hardware. If the engine is unreachable, ask the owner to run `trine doctor` on the server.

Compare `free_memory_mib` and `readiness.storage.available_mib` with the workload. The latter already accounts for the 512 MiB `host_reserve_mib`, unallocated growth promised to existing sparse disks in `sparse_growth_mib` and `log_allowance_mib`. Avoid subtracting them twice. Top-level `free_disk_mib` shows raw space. Top-level `requested_disk_mib` sums the configured ceilings, including stopped apps and removed apps whose data is retained.

Check `storage.image_limit_mib` (8192 MiB across all distinct image digests in an app), `image_cache_limit_mib` (16384 MiB) and measured `image_cache_mib`. Container storage can live on a different filesystem. Check `runtime_available_mib` as well. Leave room for unpacking, copies and restore staging. These limits are fixed. If a check fails, identify the affected filesystem and explain the shortfall. Never prune the whole daemon or delete backups to make an install pass.

Check `storage.log_backend`. For `rotating_files`, budget `log_mib_per_app` across the two retained files, plus `runtime_log_mib_per_service` on containers. For `trine_journal`, Linux VM logs share a volatile 64 MiB retention target (`shared_journal_target_mib`) on the host. Per-app journal usage is unknown. A host reboot clears this history. See `monitoring` for gaps.

Read `readiness.apps[name]` or `app` and `monitoring` for the specific workload. Its `requested_disk_mib` comes from the installed file. Its latest `disk.used_mib` and `disk.total_mib` describe the mounted filesystem. Formatting and filesystem metadata can reduce usable capacity. Null usage means no current measurement, including when stopped. Check both the app and host before deciding which disk is full.

## Check isolation

- A VM has a separate kernel and an ext4 app disk. On Linux check `kvm_device_accessible`. A successful boot is stronger evidence.
- Podman and Docker apps share the host kernel. Each app's kept folders share a private, loop-mounted sparse ext4 filesystem. The limit covers the sum of those folders. Check `quota_ready`, `quota_error`, `disk_limit_scope` and `disk_limit_enforced`. A failed preflight requires repair before deployment. The host needs a root Trine service with CAP_SYS_ADMIN, an available Linux loop device, mount tools, util-linux and e2fsprogs. Trine refuses to start without the private mount. Never work around this by granting the app privileges.
- On containers, `storage.writable_root` is false. Declare durable paths in service `data`. Per service, `scratch_mib_per_service` is 96 MiB across temporary mounts and `shm_mib_per_service` is 64 MiB. Temporary data can vanish at restart. Check the app's required writable paths and memory before deploying.
- A readiness check inspects prerequisites. Verify a real start and the observed capacity afterwards. A null enforcement value gives no assurance.

## Grow an app disk on request

1. Check `recovery` and the host's headroom. Read `app` for the complete installed `file` and current revision. Preserve local settings and every service mount. Consult `app_files` for sizes.
2. Increase only the top-level `disk` value, for example from `"2G"` to `"4G"`. Shrinking is unsupported. Send the entire edited text to `preview` as `file` alone. Explain any interruption and wait for required consent.
3. Use `apply` with that exact `file`, a short `why`, a fresh `request_id` and the previous `expected_revision`. On conflict re-read the app. Follow the change and check `app`, `verify_app` and `monitoring`. Leave a stopped app stopped unless the owner requests a start.

## Plan recovery

Check `backup_on_server_disk`. If true, inspect the backup mount. Even separate filesystems may share one physical disk. Compare the source `copy_format` and destination `restore_formats`. Trine can fetch ext4 VM copies and `volume_tar` container archives across runtimes. Read `guide` topic `recovery` before a move.

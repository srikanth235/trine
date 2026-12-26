# Check the host and app disk quotas

**When** — Choosing a host, installing an app, enlarging storage or moving to a replacement.

## Check capacity

Read `status` and `readiness`. Identify the intended server, architecture, runtime and power requirements. A sleeping Mac cannot serve apps. If `simulated` is true the usage samples are synthetic. Repeat the checks on real hardware. If the engine is unreachable, ask the owner to run `trine doctor` on the server.

Compare `free_memory_mib` and `readiness.storage.available_mib` with the workload. The latter already accounts for the 512 MiB `host_reserve_mib`, unallocated growth promised to existing sparse disks in `sparse_growth_mib` and `log_allowance_mib`. Avoid subtracting them twice. Top-level `free_disk_mib` shows raw space. Top-level `requested_disk_mib` sums the configured ceilings, including stopped apps and removed apps whose data is retained.

Compare `storage.image_limit_mib` (8192 MiB across the distinct digests in an app), `image_cache_limit_mib` and `image_cache_mib`. The cache estimate counts expanded layers including hidden files. A shared digest counts once per app and once in the cache. Check `storage.image_quota` separately for the physical filesystem's `enforced`, `ready`, `limit_mib`, `usable_mib`, `used_mib` and `free_mib`. Check `runtime_available_mib` on containers too. Leave room for unpacking and restore staging. Never prune a host-wide daemon or delete backups to make an install pass.

Check `storage.log_backend`. For `rotating_files`, budget `log_mib_per_app` across the two retained files, plus `runtime_log_mib_per_service` on containers. For `trine_journal`, Linux VM logs share a volatile 64 MiB retention target (`shared_journal_target_mib`) on the host. Per-app journal usage is unknown. A host reboot clears this history. See `monitoring` for gaps.

Read `readiness.apps[name]` or `app` and `monitoring` for the specific workload. Its `requested_disk_mib` comes from the installed file. Its latest `disk.used_mib` and `disk.total_mib` describe the mounted filesystem. Formatting and filesystem metadata can reduce usable capacity. Null usage means no current measurement, including when stopped. Check both the app and host before deciding which disk is full.

## Check isolation

- A VM has a separate kernel and an ext4 app disk. On Linux check `kvm_device_accessible`. A successful boot is stronger evidence.
- Podman and Docker apps share the host kernel. Each app's kept folders share a private, loop-mounted sparse ext4 filesystem. The limit covers the sum of those folders. Check `quota_ready`, `quota_error`, `disk_limit_scope` and `disk_limit_enforced`. A failed preflight requires repair before deployment. The host needs a root Trine service with CAP_SYS_ADMIN, an available Linux loop device, mount tools, util-linux and e2fsprogs. Trine refuses to start without the private mount. Never work around this by granting the app privileges.
- On containers, `storage.writable_root` is false. Declare durable paths in service `data`. Per service, `scratch_mib_per_service` is 96 MiB across temporary mounts and `shm_mib_per_service` is 64 MiB. Temporary data can vanish at restart. Check the app's required writable paths and memory before deploying.
- A readiness check inspects prerequisites. Verify a real start and the observed capacity afterwards. A null enforcement value gives no assurance.

## Verify and grow image storage

Linux bounds VM images, the private runtime and staging on one ext4 filesystem at `DATA/image-store`. Verify `image_quota.enforced` and `ready`. If unavailable, investigate the mount and free space. On macOS image capacity uses admission checks only. The simulation cannot prove enforcement.

For containers, check rootful Podman with overlay or local `docker`, `dockerd` and `containerd` with overlay2. Trine owns `image-store/podman` or `image-store/docker` and its private configuration. Leave the host's runtime alone. Before upgrading, verify backups, record running apps and stop them using the old installation. Keep the same runtime and directories. Ensure registry access for pinned images. Restart previously running apps and verify their records.

1. On Linux read `readiness.storage.image_quota.limit_mib`. The default is 16384 MiB and small hosts can start lower. Explain how much host capacity the increase permanently reserves. Check that the difference fits `storage.available_mib`.
2. For an observed 2048 MiB limit, a preview could use `{"do":"storage_quota","store":"images","expected_mib":2048,"limit_mib":2560}`. Only increases in multiples of 128 MiB through 1048576 MiB are supported.
3. Send `storage_quota` with the same inputs except `do`, a short `why` and fresh `request_id`. Wait for private owner approval. Follow `change` and verify the new limit, usable capacity and health. On conflict, read `readiness` again. This leaves app data quotas unchanged.

## Grow an app disk on request

1. Check `recovery` and the host's headroom. Read `app` for the complete installed `file` and current revision. Preserve local settings and every service mount. Consult `app_files` for sizes.
2. Increase only the top-level `disk` value, for example from `"2G"` to `"4G"`. Shrinking is unsupported. Send the entire edited text to `preview` as `file` alone. Explain any interruption and wait for required consent.
3. Use `apply` with that exact `file`, a short `why`, a fresh `request_id` and the previous `expected_revision`. On conflict re-read the app. Follow the change and check `app`, `verify_app` and `monitoring`. Leave a stopped app stopped unless the owner requests a start.

## Plan recovery

Check `storage.backup` for repository readiness and read `guide` topic `backups` for remote vault quotas. Check `backup_on_server_disk`. If true, inspect the backup mount. Even separate filesystems may share one physical disk. Compare the source `copy_format` and destination `restore_formats`. Trine can fetch ext4 VM copies and `volume_tar` container archives across runtimes. Read `guide` topic `recovery` before a move.

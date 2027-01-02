# Running Trine with Podman or Docker

On Linux with KVM the installer normally uses the packaged systemd services. Each app gets
its own kernel and the VM runner has a separate user and sandbox. Linux without KVM can run
Trine's standalone supervisor and rootful Podman or Docker. Containers share the host kernel.
Only use images you trust on that host. Keep access to the runtime and its socket private.

## Install

Use a release containing `trine serve` or a full .deb or .rpm built from this branch.
On a fresh Linux host without KVM the installer prefers Podman and uses Docker if already
installed alone. On a host with KVM choose containers explicitly. This example uses a
locally built Debian package and a dedicated data directory.

```sh
sudo env TRINE_ISOLATION=podman TRINE_DATA_DIR=/srv/trine sh install.sh build/packages/trine-amd64.deb
sudo trine doctor
```

Choose rootful Podman with pods and overlay storage, or install `docker`, `dockerd`
and `containerd` locally with overlay2 support. Trine starts private Docker and containerd
processes, or supplies Podman with private storage and configuration. Both need local network
namespaces, Bash, util-linux (including `nsenter` and `losetup`), mount and e2fsprogs.
The installer adds those disk packages when they are missing.
Allow root with CAP_SYS_ADMIN, extended attributes and a free Linux loop device for the
image store plus one per mounted app disk. A restricted container or remote Docker daemon
cannot supply these. On Fedora install `rpm2cpio` and `cpio` first.

Use a dedicated, absolute, root-owned data directory without links or other writers.
The default is
`/var/lib/trine`. The installer records the directory and selected runtime under `/etc/trine`
for later commands. Keep the packaged VM and standalone installations separate.

The installer sets up `trine-standalone.service` when systemd is PID 1. Otherwise it starts
`trine serve` in the background. Configure your init system to start that command as root at
boot. You can also start the installed program in the foreground.

```sh
sudo env TRINE_ISOLATION=docker trine serve --data-dir /srv/personal
```

Use `TRINE_DATA_DIR=/srv/personal` on subsequent client and owner commands for this example.
If you also supplied `--run-dir`, pass the same directory as `TRINE_RUN_DIR` on those commands.
The default is `DATA/run`. [The settings file](access.md#the-settings-file) is `DATA/config.toml`, which every
user can read. The web service and pairing door keep their private state in sibling directories
`DATA-web` and `DATA-door`.

## Ask an agent to verify the server

Pair the agent as usual. Its first calls should be `status` and `readiness`. Look for
`runtime` set to `podman` or `docker`, `shared_host_kernel` true, `quota_ready` true,
`disk_limit_enforced` true and `copy_format` set to `volume_tar`. If the checks fail,
inspect `quota_error` and run `sudo trine doctor`. Also verify
`storage.image_quota.enforced` and `storage.image_quota.ready`. The `systemd` field
indicates whether the packaged systemd services manage the server. A standalone
supervisor can itself be started by systemd.

Use the same commands, such as `trine catalog`, `apply`, `app` and `logs`. Check the
application through its own API or UI as well. For example, create a Miniflux category,
restart the app and verify the category still exists. Owner approval, secret entry and
device revocation work the same way on both kinds of server.

- Services share a private network namespace within one app. Trine checks the app's
  outbound rules and forwards its web port through Unix sockets. No host port is published
  by the runtime. Trine's proxy opens the ports for [devices at home](design.md#an-apps-vm).
  An app listening on all addresses can occupy a port needed by an outbound destination.
  Name lookup then fails for that destination. The port of a device that the app may reach
  is taken from the start, so the app can't listen there itself.
- Podman limits memory across a pod. Docker applies the manifest memory limit to each
  service, so a multi-service app can use more than the listed amount. Watch host memory.
- Initial writable mounts support numeric image UIDs. Images using a named nonroot user
  may need ownership set for that user. Check start-up logs before changing permissions.

## Disk limits

The manifest's `disk` setting caps the sum of an app's kept folders across its services.
Trine creates a sparse ext4 file on the host and mounts it with `nosuid,nodev` before
starting services. Missing prerequisites prevent startup. Each app has a separate disk.
Usable space is smaller than the configured limit because ext4 uses some for metadata.
A [shared folder](design.md#shared-folders) on the server is another such disk, whatever apps have it.
For capacity planning use `readiness.storage.available_mib`. Trine subtracts room for
all existing sparse disks to grow to their limits, 40 MiB per app for logs and a
512 MiB host reserve. A stopped app still needs that room. Preview checks new disk
requests. The engine checks again during deployment and before allocating storage.
A preview cannot predict the size of an image that has never been fetched.

Use `readiness` and `monitoring` to compare `requested_disk_mib`, filesystem usage and
host free space. To grow a disk, read `app`, edit only `disk` in its installed file, run
`apply` with `--preview`, then the same with the current `--expected-revision` and a reason. Verify the change, health and measured capacity. A stopped app has no live usage
sample. Shrink requests are rejected. Undo retains the larger capacity.

## Upgrade an existing server

Keep a verified backup. Record which apps were running and stop them using
the previous installation before stopping the supervisor. Keep the runtime, data and run
directories unchanged. The private runtime cannot take over containers that an older
daemon still manages. Keep the original images available and ensure registry access.
Trine copies existing VM cache files on first use and can download pinned container
images again. Start only the previously running apps and verify a known record in each.

For older directory-based installations the first start also stages existing data on a
new disk. Leave room for the original directory, an archive and the new disk. If the
files do not fit, increase `disk` and try again. Never edit or mount disk files manually.

## Shared storage

Check the service's required paths against its `data` list. Writes outside the following locations can fail with a read-only filesystem error.

| Resource | What Trine does |
| --- | --- |
| Container root | Starts the service with a read-only root. Persistent writes go to the declared `data` folders. |
| Temporary writes | Divides 96 MiB per service between temporary mounts: `/run`, `/tmp`, `/var/tmp`, the folders in `scratch` and image volumes outside `data`. Each mount has its own ceiling. Shared memory gets another 64 MiB. These use memory and can disappear on restart. |
| Images | Allows up to 8 GiB across distinct images in one deployment. Linux also limits the shared image filesystem. |
| Logs | Sets a 4 MiB rotation threshold per container. Trine also keeps at most two 4 MiB files per app. It limits sustained capture to 32 KiB/s and marks dropped output. |
| Copies and backups | Checks staging space before creating a copy. A local backup disk keeps a 512 MiB reserve plus 64 MiB for backup work. Trine leaves a quarter of the remainder, up to 256 MiB, for other apps on each app write. |

### When readiness shows an unknown size

Concurrent checks share an active disk scan. The next check reads current capacity again.
A container runtime query has a one-second deadline. If `runtime_available_mib` is null,
verify the private runtime and retry before planning an install or a resize. A null count
is unknown. Never count it as free space.

To keep reports bounded, Trine skips the image total if the image directory has more
than 16,384 entries or its metadata exceeds 64 MiB. It also skips a local copy total
above 16,384 entries for that app. Storage admission still checks real capacity and
full image metadata. The size limit on each metadata file is 16 MiB.

## Image storage and growth

On Linux, Trine mounts `DATA/image-store.ext4` at `DATA/image-store`. This private ext4
filesystem bounds VM images, downloads, staging, container layers and runtime files.
Podman uses `image-store/podman`. Docker and its containerd use `image-store/docker`.
Daemon sockets live under `RUN/private-runtime`. Keep these private. Trine checks the
mount and runtime identity before writing. A host-wide Docker or Podman cleanup can
damage unrelated apps and will not free space in this store.

The default limit is 16384 MiB. On a new server with at most that much available after
reserves, Trine selects a quarter of the available space, rounded down to 128 MiB steps
with a 1024 MiB minimum. The whole limit must fit. To choose an initial size before
first startup, the owner can put a decimal MiB value in `DATA/image-limit-mib`, a
root-owned file with mode `0600`. Use a multiple of 128 from 1024 through 1048576.

Compare `readiness.storage.image_quota` with `image_cache_mib`. The former reports
physical filesystem usage, usable capacity and free space. The latter estimates the
cost of image layers, including files hidden in later layers. A shared digest counts
once per app and once in the cache. Staging can temporarily use additional space.
A runtime may fetch a digest again after Trine checks its layers. macOS performs
admission checks only and has no hard image filesystem quota.

For growth, read `image_quota.limit_mib` and check the increase fits `storage.available_mib`.
Preview `storage-quota` with `store` set to `images`, `expected_mib` set to the current
limit, and a larger `limit_mib` in 128 MiB steps. The owner approves privately.
Growth is permanent and reserves additional host space. Where Trine itself is in a container that may
not enlarge a disk in use, such as a cloud session, it works only while no app runs. Follow the change and confirm the new limit and
free space in `readiness`. This leaves each app's kept-data limit unchanged.

Trine checks the images of an app in every preview, before the owner is asked. It asks the image's registry for
the packed size of each layer and compares what setting them up takes with the space that is left. If even
the least they can take is too much, the preview is refused. If they probably unpack to more than is left, it has
a `warning`. Both name the limit to ask for, or say that the disk has no room for one. Only Docker Hub, GHCR, Quay
and GitLab.com are asked, for five seconds at most. Without an answer the preview says nothing about size, and
the download checks again. An app's images together still have a limit of 8192 MiB unpacked, which only the
download can measure.

When space is low, compare host capacity, `storage.runtime_available_mib` and
`storage.backup`. Look at each app's `images_mib`, `log_mib` (Trine files only) and
`local_copies_mib`. A missing reading means unknown. Check skipped backups in
`recovery` and verify the retained copy before freeing space. See [the backup vault](backup-vault.md)
for an independently enforced remote repository quota.

## Recover on a different runtime

1. On the source, run `backup` and `restore-drill`. Save the password and recovery kit
   privately. Record a known item you can check in the app after recovery.
2. On a fresh destination, check `readiness` for CPU architecture, image availability,
   host space and `restore_formats`. Review the shared kernel with the owner before
   moving a VM workload to containers. Leave room for the fetched copy, temporary
   extracted data, conversion and the running app.
3. Propose `restore-isolated` with [where the backup is](operations.md#recover-to-a-clean-replacement). The owner types
   the passwords on the destination. Trine converts the downloaded copy as needed, leaving the source
   repository unchanged. A VM uses ext4. Containers use an archive of kept folders.
   Trine maps the service and folder names from the backed-up manifest.
4. Read `change` and `recovery-kit`. Check real records in the restored app before the
   owner confirms the check and approves `reconnect`. Retain the original server and
   backup until the new installation has its own verified backup.

Only declared persistent folders move across runtimes. Temporary VM scratch files are
discarded. Plan for ordinary files, directories and symbolic links with numeric ownership
and permissions. Extended attributes, ACLs and hard-link relationships are outside the
portable format. Unexpected mount paths and unsupported entries can stop conversion.
Keep the source for investigation. Changing the local runtime setting in place does
not migrate live disks.

## Stop or replace a server

To stop it for a while, use `sudo systemctl stop trine-standalone` on a managed install, or
`sudo trine serve --stop` with the same directory options as startup. The apps keep running then,
and the next start takes them over. `--stop --apps` ends them too.

Before you retire a server, verify the last backup and save its password elsewhere. Keep the
data until recovery has been verified on the new one. Then take it away:

```sh
curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sudo sh -s -- remove --all
```

It ends the server and its apps, and deletes the program, the service users, the data folder and its
two siblings. It deletes nothing while something of Trine still runs. Without `--all` the data stays.
Podman or Docker, and packages that the installer added for disks, stay in any case.

## Integration check

On a disposable Linux test VM with a built binary and dashboard, run
`sudo env TRINE_ISOLATION=docker tests/standalone.sh --apps` or select Podman. This creates
service users and tests Miniflux with PostgreSQL as a paired agent. On a host with a private
address it also tests an app with two devices at home, which are network namespaces. To also
exercise backups, supply `TRINE_TEST_BACKUP` with a new repository path on a separate test
disk and install the project's restic version. `TRINE_TEST_RELAY` selects a specific iroh
relay. The test uses a fresh temporary server, never the installed database.

The test fills a service's temporary mount, checks a second app can write, floods
the logs and tries an oversized disk request. To test backup refusal and recovery
as well, use a dedicated, disposable 2 GiB mounted filesystem, place the new
repository directly under its mount point and set `TRINE_TEST_BACKUP_PRESSURE=1`.
This temporarily fills that test filesystem.

For a cross-runtime integration check on disposable servers, use
`tests/trials/portable.py kvm docker` or `tests/trials/portable.py podman kvm` with
`TRINE` pointing to the test binary. The module describes the two fresh instances.
It sets up both owners, pairs through iroh, writes a Miniflux category, backs up, stops
the source and checks the category in the destination's isolated PostgreSQL database.

# Running Trine with Podman or Docker

On Linux with KVM the installer normally uses the packaged systemd services. Each app gets
its own kernel and the VM runner has a separate user and sandbox. Linux without KVM can run
Trine's standalone supervisor and rootful Podman or Docker. Containers share the host kernel.
Only use images you trust on that host. Keep access to the runtime and its socket private.

## Install

Use a release containing `trine serve` or a full .deb or .rpm built from this branch.
On a fresh Linux host without KVM the installer prefers Podman and uses Docker if already
installed alone. On a host with KVM choose containers explicitly. For example, from a checkout
with a locally built Debian package:

```sh
sudo env TRINE_ISOLATION=podman TRINE_DATA_DIR=/srv/trine sh install.sh build/packages/trine-amd64.deb
sudo trine doctor
```

Docker must have a running local daemon. Podman needs rootful pods. Both require local
network namespaces, Bash and util-linux (`nsenter`). A restricted container or remote Docker
daemon cannot supply these. On Fedora install `rpm2cpio` and `cpio` first. Use a dedicated,
absolute, root-owned data directory with no symlinks or other writers. The default is
`/var/lib/trine`. The installer records the directory and selected runtime under `/etc/trine`
for later commands. Keep the packaged VM and standalone installations separate.

The installer sets up `trine-standalone.service` when systemd is PID 1. Otherwise it starts
`trine serve` in the background. Configure your init system to start that command as root at
boot. For a manual foreground run with the installed program and a dedicated folder:

```sh
sudo env TRINE_ISOLATION=docker trine serve --data-dir /srv/personal
```

Use `TRINE_DATA_DIR=/srv/personal` on subsequent client and owner commands for this example.
If you also supplied `--run-dir`, pass the same directory as `TRINE_RUN_DIR` on those commands.
The default is `DATA/run`. Use `DATA/config.toml` for settings. Keep secrets outside that
readable file. The web service and pairing door keep their private state in sibling directories
`DATA-web` and `DATA-door`. When upgrading a custom directory from an earlier development
build, preserve any existing HTTPS and MFA files under the old sibling `trine-web` and move
them to the new web directory while the server is stopped. Check ownership before starting.

## Ask an agent to verify the server

Pair the agent as usual. Its first calls should be `status` and `readiness`. Look for
`runtime` set to `podman` or `docker`, `shared_host_kernel` true, `disk_limit_enforced` false
and `copy_format` set to `volume_tar`. The `systemd` field indicates whether the packaged
systemd services manage the server. A standalone supervisor can itself be started by systemd.

Use the same `catalog`, `preview`, `apply`, `app`, `logs` and `change` tools. Check the
application through its own API or UI as well. For example, create a Miniflux category,
restart the app and verify the category still exists. Owner approval, secret entry and
device revocation work the same way on both kinds of server.

- Services share a private network namespace within one app. Trine checks the app's
  outbound rules and forwards its web port through Unix sockets. No host port is published
  by the runtime. An app listening on all addresses can occupy a port needed by an
  outbound destination. Name lookup then fails for that destination.
- Podman limits memory across a pod. Docker applies the manifest memory limit to each
  service, so a multi-service app can use more than the listed amount. Watch host memory.
- Kept folders consume host storage. The manifest's VM disk size does not cap them.
  Check free space and leave room for a second full copy during restore. Initial writable
  mounts support numeric image UIDs. Images using a named nonroot user may need ownership
  set for that user. Check start-up logs before changing any permissions.
- Copies and backups contain the kept folders as a tar archive. VM copies contain an ext4
  disk. Restore on a host that supports the original format. Switching runtimes does not
  migrate data. Run `backup` and `restore_drill`, then check real records when recovering.
  A restore stages the extracted data before exchanging directories. The filesystem needs
  atomic directory exchange. A rejected or incomplete archive leaves the current data in place.

## Stop or replace a server

Stop apps through MCP first. Verify the last backup and save its password off the server.
A manual supervisor stop can leave app keepers running. Use `sudo systemctl stop trine-standalone`
on a managed install, or `sudo trine serve --stop` with the same directory options as startup.
To retire a managed instance, disable its standalone unit before removing the files installed
under `/usr/local`. Keep the data, configuration, sibling directories and backup repository
until recovery has been verified.

## Integration check

On a disposable Linux test VM with a built binary and dashboard, run
`sudo env TRINE_ISOLATION=docker tests/standalone.sh --apps` or select Podman. This creates
service users and tests Miniflux with PostgreSQL through a paired MCP client. To also
exercise backups, supply `TRINE_TEST_BACKUP` with a new repository path on a separate test
disk and install the project's restic version. `TRINE_TEST_RELAY` selects a specific iroh
relay. The test uses a fresh temporary server, never the installed database.

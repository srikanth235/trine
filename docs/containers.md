# Apps as containers

When a Linux box has `/dev/kvm`, each app still runs in a microVM of its own. That is the stronger
wall: a flaw in an app has to break out of the VM before it can touch the box.

When `/dev/kvm` is missing, Trine runs each app as a container instead. Podman is preferred, because
it needs no daemon of its own. Docker works the same way if Podman isn't there.

`TRINE_ISOLATION=auto` (the default) picks KVM when it can, otherwise Podman, otherwise Docker.
`TRINE_ISOLATION=podman` or `docker` forces a container runtime. `TRINE_ISOLATION=kvm` refuses to
start apps without `/dev/kvm`.

## What stays the same

- One app file, `app.toml`, still describes the app.
- Each service keeps only the folders in `data`. The rest starts fresh.
- Copies before a change, rollback, and backups still work. A copy is a tar of those folders.
- An app has no network of its own. Names it may reach go through Trine's outbound proxy, which
  checks the app file's list and refuses private addresses.
- Health checks still ask the web port, through a Unix socket.

## What is weaker

Containers share the host kernel. A kernel flaw can let an app out, which a microVM is meant to
stop. Treat a container host as a smaller wall than a VM host.

The container runtime is root's. Anyone who can talk to Podman or Docker as root can already do
anything on the box.

## Without systemd

`trine serve` starts the engine, the dashboard, the proxy and the door, and starts a part again if
it ends. `TRINE_DATA_DIR` (or `--data-dir`) is where the database and apps are kept. Without
systemd the sockets live under that folder too, unless `TRINE_RUN_DIR` says otherwise.

```sh
sudo TRINE_DATA_DIR=/workspace/trine trine serve --data-dir /workspace/trine
```

Stop it with `sudo trine serve --stop`.

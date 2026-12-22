# How Trine works

Trine turns a Linux box into a home server that an AI agent looks after. You chat with the agent
you already use: Claude Code, OpenCode, Pi or another. It installs, updates, checks and repairs.
Trine is what makes that safe, and what keeps apps running when no agent is around.

Trine has no chat and no agent of its own.

## The rules

1. **Everything that alters the box is a change.** It is proposed, approved if it has to be, saved
   against, applied, checked, and then kept or undone. It is on record with who did it and why.
2. **An agent can't do harm that can't be undone.** What can be undone, it does by itself. What
   can't, or what widens what an app can reach, the owner approves in the dashboard. That is
   outside the chat, so an agent can't approve its own work.
3. **Apps don't trust each other, and the box doesn't trust apps.** Each app is a microVM without a
   network card. It reaches only what its file lists.
4. **Restarts and backups never need an AI.** Neither does undoing a change that didn't work.
5. **One file describes an app.** `app.toml` is all there is to installing one, and an agent can
   write it.

## The parts

| Folder | What it is | Runs as |
|---|---|---|
| `crates/core` | The contracts: app file, API, `Host`, VM protocol | |
| `crates/engine` | Changes, rules, history, supervision. The only thing that decides | root |
| `crates/host` | The real `Host`: images, disks, systemd units, the outbound proxy | root, proxy unprivileged |
| `crates/web` | HTTP: serves the dashboard, passes `/api` to the engine, passes `<app>.localhost` to apps | unprivileged |
| `crates/trine` | The `trine` program: every subcommand, the MCP server, `trine dev` | whoever runs it |
| `crates/runner` | One app's microVM, with libkrun | a throwaway user per app |
| `crates/guest` | The first program in each VM: mounts, names, services | root in the VM |
| `web` | The dashboard's pages | |
| `skill` | What an agent reads to use Trine well | |
| `apps` | App files Trine ships | |
| `kernel`, `packaging`, `tests` | The guest kernel, packages, tests that boot VMs | |

```
agent ── trine (command or MCP) ─┐
                                 ├─ engine.sock ─ engine ─ Host ─ trine-app@<app>.service ─ microVM
owner ── browser ── trine web ───┘                                      │
                        └────────── web/<app>.sock ─────────────────────┤
                                       internet ── outbound proxy ──────┘
```

The engine trusts nobody because of where they connect from. Each request has a token: the owner's,
from signing in with a password, or an agent's, which has a name. A person or an agent with root on
the box can do anything; Trine's limits are for agents without it.

## What an agent may do

| Free | Needs the owner |
|---|---|
| Install an app that reaches nothing outside | Reaching the internet or another app, or more of it than before |
| Update an image to another tag | Another image repository |
| Memory, disk, CPUs, health path, text | Offering a port to other apps |
| Command, environment, files | The same, when the app has network access or a secret the owner typed |
| Start, stop, restart, a new generated secret | Setting a secret's value; a secret the owner has to type |
| Remove, which keeps the data | Erase |
| Undo, and restore a copy (the present data is copied first) | An undo or restore that gives back reach or a typed secret, or undoes what the owner did |
| Up to 6 changes an hour to one app | More than that |

A change that needs approval waits; nothing of it happens before.

An agent never sees the value of a secret. Known values are cut out of logs and errors.

## A change

1. The app's lock is taken. One change at a time for each app.
2. Images are fetched first, while the app still runs.
3. For anything that touches a running version or its data: stop, copy the disk, continue.
4. The new version starts. It is healthy when every service runs, every `ready` port accepts, and
   the web page's health path answers. It has 3 minutes, or longer when the reason is a big start.
5. If it isn't healthy, the previous file, images and data come back and are checked too.

If the engine is killed at any point, it finishes or undoes what it was doing when it starts again.

## An app's VM

Images are ordinary container images. Their layers are merged, without ever being unpacked on the
host, into one read-only squashfs. In the VM each service gets its image with a fresh writable
layer, and only the folders in `data` are kept. Services share one loopback, and find each other by
name.

There is no network card. Names that the app may reach get an address on the guest's loopback, where
the guest forwards each connection over vsock to the proxy on the host. The proxy checks the name
against the app's list, resolves it itself, and refuses private addresses.

Logs are the console, so they are in the journal.

# How Trine works

Trine turns a Linux box or a Mac into a home server that an AI agent looks after. You chat with the
agent you already use: Claude Code, Codex, Grok Build, OpenCode, Pi or another. It installs, updates, checks and
repairs. Trine is what makes that safe, and what keeps apps running when no agent is around.

Trine has no chat and no agent of its own.

## The rules

1. **Everything that alters the box is a change.** It is proposed, approved if it has to be, saved
   against, applied, checked, and then kept or undone. It is on record with who did it and why.
2. **An agent alone can't do harm that can't be undone.** What can be undone, it does by itself. What
   can't, or what widens what an app can reach, the owner approves: where the agent's app asks them,
   or in the dashboard. All that the dashboard does can be asked for in the chat, except typing a secret.
3. **Apps don't trust each other, and the box doesn't trust apps.** Each app is a microVM without a
   network card, or a container with no network of its own when the box can't make virtual machines.
   It reaches only what its file lists.
4. **Restarts and backups never need an AI.** Neither does undoing a change that didn't work. An
   agent is woken only for what those can't cure.
5. **One file describes an app.** `app.toml` is all there is to installing one, and an agent can
   write it.

## The parts

| Folder | What it is | Runs as |
|---|---|---|
| `crates/core` | The contracts: app file, API, `Host`, VM protocol | |
| `crates/engine` | Changes, rules, history, supervision. The only thing that decides | root |
| `crates/host` | The real `Host`: images, disks, starting apps, the outbound proxy | root, proxy unprivileged |
| `crates/door` | Lets paired devices in from anywhere, over iroh, and is their way to the box | unprivileged |
| `crates/web` | Serves the dashboard and app requests, enforces gateway policies and passes `/api` to the engine | unprivileged, with private web state |
| `crates/trine` | The `trine` program: every subcommand, the MCP server, `trine dev` | whoever runs it |
| `crates/runner` | One app's microVM, with libkrun | a throwaway user per app |
| `crates/guest` | The first program in each VM: mounts, names, services | root in the VM |
| `web` | The dashboard's pages | |
| `skill` | What an agent reads to use Trine well | |
| `apps` | App files Trine ships | |
| `kernel`, `packaging`, `tests` | The guest kernel, packages, tests that boot VMs | |

```
agent ── trine (command or MCP) ─┐
paired device ┄ iroh ┄ trine door┤
                        │        ├─ engine.sock ─ engine ─ Host ─ trine-app@<app>.service ─ microVM
owner ── browser ── trine web ───┘                                      │
                        └────────── web/<app>.sock ─────────────────────┤
                                       internet ── outbound proxy ──────┘
```

A person or an agent with root on the box can do anything; Trine's limits are for agents without it.

## One list of what can be done

`crates/core/src/api.rs` lists each thing that Trine can tell (`Request`) and each that it can do
(`Action`), with one sentence about it and what it takes. All the rest comes from that list:

- The engine accepts an `Action` from anyone who asks, and decides. The dashboard has no way of its own.
- Each is an MCP tool, with that sentence and those arguments.
- Each is a `trine` command, with that sentence as its help.
- The dashboard's TypeScript types are made from it on each build, and so is what it calls a change.

Every dashboard administration task should work through MCP. Check the
[workflow](agent-workflows.md) as well as the generated names. Each private request says why
next to it. For example, an owner types a password directly into the dashboard.

How to use the tools well is the skill, and `trine mcp` brings it along, so it always fits the tools. Agents
that load skills over MCP (Claude Code does) take it from there. The others have the tool `guide`.

Nobody asks every second whether something changed. `News` answers when it did, and the dashboard and
a command that follows a change wait on that.

## Who is asking

| Who | How the engine knows |
|---|---|
| The owner | A session, from signing in with the password |
| An agent on the box | The user it runs as, which the kernel tells for each connection to `engine.sock`. The owner has let that user in |
| An agent elsewhere | The key of the device it runs on, which the owner paired. See [From elsewhere](#from-elsewhere) |

`trine connect-agents` asks the password, lets in the user who runs it, and adds `trine mcp --as NAME`
to that user's agents. In the record they are `claude@ana` or
`codex@ana`. The user is certain. The name before it is what the program says of itself, and earns it
nothing: every program of a user who is let in may do what an agent may, and the limits on how much
count for the user.

This only holds on the engine's own socket. What comes over HTTP all arrives from the web server's
user, so there only a session or a key counts. Root can't be let in as an agent.

A user who can read the owner's browser or password is as good as the owner. So is one with `sudo`.
Agents are best run as a user without either.

## Web gateway

The [gateway](gateway.md) runs as the web service user. Only this service submits
traffic samples to the engine over the local socket. The engine sends back the approved
rules and recent temporary limits, scoped to app installations. The web service checks
new requests locally. Aggregate observations contain enforcement counts, status and
policy versions. A manually blocked address is part of the owner's configuration.

The gateway can read TLS keys, password verifiers, authenticator seeds and replay records.
It cannot approve changes or read the engine database. Dashboard accounts, paired agents
and app gateway users are separate identities. Keep access to the gateway's private state
as narrow as access to the server itself. Back up web credentials and recovery information
separately from app data.

## What an agent may do

| Free | Needs the owner |
|---|---|
| Install an app that reaches nothing outside | Reaching the internet or another app, or more of it than before |
| Update an image to another tag | Another image repository |
| Memory, disk, CPUs, health path, text | Offering a port to other apps |
| Command, environment, files | The same, when the app has network access or a secret the owner typed |
| Start, stop, restart, a new generated secret | Setting a secret's value; a secret the owner has to type |
| Remove, which keeps the data | Erase |
| See who is let in | Letting in an agent or shutting one out; showing a secret that Trine made |
| Undo, and restore a copy or a backup (the present data is copied first) | An undo or restore that gives back reach or a typed secret, or undoes what the owner did |
| Up to 6 changes an hour to one app | More than that |
| Back up now, once an hour | |

A change that needs approval waits; nothing of it happens before.

### Approving in the chat

The owner often isn't at the dashboard but in a chat, on their phone. The program they chat with, not
the model, asks them before a tool runs that can do harm. Trine uses that: its MCP tool `approve` goes
ahead with a waiting change, and is only offered when `trine mcp` was started with `--approve`, which
says that the program asks.

- The tool takes the change's number and `allows`: what the change does and why it needs the owner. That
  has to be Trine's own text, word for word, or nothing happens. So the question shows what will be
  done, and not what an agent says of it.
- When the change would do something else by now, the text is another one, and it is asked again.
- It isn't there for a change that takes more than some 1200 letters to describe, or for a secret that
  has to be typed. That would be in the chat, and so with whoever runs the model. The agent gives the
  owner the link to the page where they type it.
- What touches no app is a change like any other: showing a secret that Trine made or the backup password,
  noting that the owner kept that, letting in an agent and shutting one out. Only the answer to `approve`
  holds the secret, and the record doesn't. A secret that the owner typed is never shown to an agent.
- Turning a waiting change down takes no approval, since nothing happens then.
- An agent that Trine woke can't use it: nobody is there to ask.
- The record says `claude@ana says the owner approved it in the chat`, because that is all Trine knows.

| Agent | How the owner decides |
|---|---|
| Claude Code | It asks before any MCP tool that the user hasn't allowed |
| Codex | It asks before a tool that is marked as destructive. It shows only the first words of `allows`, so those are what needs the owner |
| Grok Build | Auto mode can allow calls on its own. Trine registers `trine mcp --as grok` without `--approve`. The owner decides in the dashboard. |
| OpenCode | It runs every tool. `~/.config/opencode/plugin/trine.js` adds Trine's tools, and has it ask before `trine_approve`. The one file works in OpenCode 1 (1.18.29 or newer) and 2 |
| Pi | It has no such question. `~/.pi/agent/extensions/trine.js` adds Trine's tools and asks |

For the last two, the tools and the question come from one file, so that there is never only the first.

**What this doesn't stop.** Trine can't see who answered. A program told to ask nothing, or whose owner
chose "always allow", lets an agent approve its own changes. So does a shell on the box, for an agent
that was talked into it: it can speak to `engine.sock` itself. It gains all that an owner could allow in
the chat, and that includes erasing apps and their backup. A disk that isn't connected, or a backup store
that keeps old versions by itself, is out of its reach. With `approve = "dashboard"` in `/etc/trine/config.toml`, which only root can change, there is none of this.

Unless the owner approves it in the chat, no reply of Trine's gives an agent the value of a secret, and
known values are cut out of logs and errors. That is no wall against what an agent decides to run. For
an app without network access and without a secret that the owner typed, an agent may change the
command, environment and files by itself, and so have the app print a generated secret in a form that
isn't recognised, or show it on its page. Changing how an app runs needs the owner once it has a typed
secret, or another app is connected to it.

## From elsewhere

Agents also run on the owner's laptop, or in a cloud session that they started from their phone. The box
has no address there, and nothing on the home network should be opened. So both ends call out:
[iroh](https://www.iroh.computer) lets two computers find each other by a public key, through a relay,
and from then on directly where their networks allow it. The relay sees who is connected and how much is
sent. All of it is encrypted between the two ends.

1. The owner has Trine pair something: `trine pair laptop`, the dashboard, or their agent with the tool
   `pair`. They get a code, which works once, for ten minutes. It holds the box's public key.
2. On the other computer, `trine join CODE` or the tool `join` trades it for a key that lasts. That stays in
   `~/.config/trine/key`. From then on `trine`, `trine mcp` and `trine connect` work there.
3. A cloud session begins on a new computer each time, so for those the owner gets a lasting key at once.
   It goes in the variable `TRINE_KEY` in the settings of their environment.

Codex filters the environment of MCP processes. On a remote computer `trine connect-agents`
uses Codex's app server to register Trine with the variable names `TRINE_KEY` and
`XDG_CONFIG_HOME`. This supports both a fresh cloud session and a laptop with a non-default
configuration directory. Codex reads the values when starting the MCP process. Trine keeps
the key value out of the registration.

`trine door` is the box's end. It is a part of its own without rights, because it reads what strangers
send. It decides nothing:

- What comes from a device goes to the engine with the device's token on it, whatever it says. The engine
  takes a password or a code only without a token, so nobody can sign in through the door.
- Only the door may tell the engine where the box is found, because the owner's codes contain that.
- It calls nobody until a code is out or a device is paired, and stops when the last one is shut out. It
  opens no port, and asks no router to.

| | A paired computer | A cloud session |
|---|---|---|
| What its agents may do | The same as those on the box | The same, but `approve` there never erases for good or shows a password: the owner does that in the dashboard |
| The dashboard and the apps | `trine connect` brings them to its browser. The owner signs in as always | No |
| Who can use its key | Whatever runs as that user | Whoever can read the environment's settings, or runs in a session there |

`trine shut-out NAME` ends all of it at once, also what is connected.

The public relays are those of iroh's makers. They are free, come without a promise, and
pass on about 50 KB a second. That is plenty for an agent, and little for pages. `relay` in
`/etc/trine/config.toml` names one of the owner's own, and then nothing of anyone else's is used.

## A change

1. The app's lock is taken. One change at a time for each app.
2. Images are fetched first, while the app still runs.
3. For anything that touches a running version or its data: stop, copy the disk, continue.
4. The new version starts. It is healthy when every service runs, every `ready` port accepts, and
   the web page's health path answers. It has 3 minutes, or longer when the reason is a big start.
5. If it isn't healthy, the previous file, images and data come back and are checked too.

If the engine is killed at any point, it finishes or undoes what it was doing when it starts again.

Of the copies that changes made, the 5 newest are kept for each app, and for a week also the first
of each day (UTC). So a run of changes can't push out the data from before that day. What an app
saved earlier on the same day can still be lost that way, and after a week so can the rest: copies
are not a backup.

Erasing a removed app deletes its data and copies on the box. What the backup has of it stays until
the owner approves an erase with `--backup`, which also works for an app that was erased before.

## Backups

`[backup]` in `/etc/trine/config.toml` names a place: a folder on another disk, or any restic
address. Credentials for it are `NAME=value` lines in `/etc/trine/backup.env`, which only root
reads. Agents can't change either.

```toml
[backup]
to = "/mnt/usb/trine"
```

A folder has to be on another disk than the apps and the system. An unplugged disk leaves an empty
folder behind, so this is how Trine tells.

Each night, between 01:00 and 05:00, each app in turn is stopped, its disk is copied on the box, and
it is started again. The copy goes to the backup with the app's record: its file, image digests and
secrets. A box that was off catches up. An app that can't be copied is left out and said so, and
its older backups are kept. So are those of an app that wasn't healthy, whose data may be damaged.
Otherwise 7 daily, 4 weekly and 6 monthly ones are kept. Trine checks the first backup
and reads back part of the repository each week. When due, this check runs before
adding to existing history or pruning it. Failure preserves the snapshots, reports
the problem and leaves the last successful backup time unchanged.

Before stopping an app, the engine checks the local backup disk and staging space.
Smaller backups go first, with previously skipped apps retried after the others. If
a copy might exceed its allowance, Trine asks restic to estimate the new data after
deduplication. A failed capacity check leaves previous backups in place. The agent
can inspect the current allowance and reason for a refusal in `readiness.storage.backup`.
With [a Trine vault](backup-vault.md), the destination reserves space for every upload
and enforces the owner's ceiling even if two writes race. Trine checks the available
allowance before starting a backup. Other remote destinations need their own quotas.

Linux hosts have a separate [image filesystem](containers.md#image-storage-and-growth).
Its unallocated growth counts against host capacity, even while images are absent.
The engine can request growth through a restricted helper. The helper checks the current
mount, size and free space again. Only the owner can approve shared storage changes.

For retention against deletion through Trine, set `append_only = true` under `[backup]` or
approve a time-limited `lock_backups` proposal. A time lock can be extended up to ten years
from today. During protection Trine skips pruning, blocks repository erasure and verifies
each new app snapshot by restoring it to a separate temporary location without booting it.
Check `recovery` for `verified_at`, missing copies and skipped apps. Plan for storage growth,
temporary space and bandwidth. This covers repository snapshots. Local undo copies still age
out. Use independent storage permissions or retention for protection against direct deletion
by a server administrator. Replacement hosts need their own controls.

Status has a problem when nothing, or one app, wasn't backed up for two days, or the check failed.

A place that doesn't answer is said in the change while Trine tries again: for 20 seconds when it opens
the backup, for 5 minutes while an app is sent. Then the backup ends there, without stopping the other
apps for a copy that has nowhere to go, and starts again within 4 hours.

Trine makes the password of the backup. The dashboard shows it to the owner and asks them to keep it
elsewhere until they say they did. Without it nothing can be read back.

A copy in the backup is restored like one on the box. On a new box, `trine restore-box PLACE --owner`
asks for the passwords and brings every app back, with those that provide something first.
What was paired, the history of changes and the owner's password aren't in the backup.

Restic runs with the lowest priority. The password reaches it through a pipe.

## When restarting doesn't help

Trine restarts apps by itself, without AI. When that isn't enough, it can start the owner's own
agent on the box. This is off until the owner turns it on in `/etc/trine/config.toml`, which only root
can change:

```toml
[wake]
user = "ana"      # an ordinary user, signed in to the tool. Never root
run = "claude"    # or "opencode", "pi", or command = ["program", "argument"]
```

`trine test-wake` tries it. `trine dev --wake` has a pretend agent.

**When.** An app has been down or unwell for 3 minutes, or a change ended `failed`. Never for an app
that someone stopped, during a change, or while a change about it waits for the owner. A problem is
over once its app has been well for 5 minutes, so an app that comes and goes stays one problem.

**How much.** One run at a time. Two for one problem, half an hour apart, and the second only if
something was changed since the first. Six in a day. A run ends after 15 minutes.

**How it runs.** `systemd-run` starts `trine woken` as `trine-wake.service`, as that user, with their
own HOME so that the tool's sign-in works, with limits on memory, CPU and time, without a way to
`sudo`, and with its output in the journal. It is the agent `wake`, with no more rights than any
agent. Its token is made for each run, handed over as a systemd credential, and dead afterwards.

On standalone Linux, the engine opens the credential before dropping to the configured user's
UID and GID. The child uses a clean environment with the selected engine socket and a private
working directory. It cannot gain privileges. It has the same time limit and engine grants.
Systemd's per-job CPU, memory and task limits apply only on packaged VM hosts.

| `run` | How Trine starts it |
|---|---|
| `claude` | `claude -p` with `--tools ""`, `--strict-mcp-config` with `trine mcp`, `--allowedTools mcp__trine`, `--permission-mode dontAsk` |
| `opencode` | `opencode run --agent trine-wake`, in version 1 with `--pure` and in 2 with `--standalone`: an agent that denies everything but `trine_*` |
| `pi` | `pi -p --no-extensions --tools 'mcp__trine__*'`, with an extension that adds `trine mcp` |
| `command` | The program as written, with the prompt as its last argument. What it may do is its own affair |

The first three get Trine's tools and nothing else: no shell, no files. So whatever an app writes in
its log, the woken agent can do no more with it than Trine allows. The prompt is Trine's fixed text
with the app's name, what is wrong and the change's number, never a log line or a reason that someone
wrote. The Trine skill comes with it.

**What the owner sees.** Every run is on record: when, why, how it ended, the changes it made, and
its closing words, shown as the agent's and not Trine's. They are in the dashboard and in
`trine status`.

Trine sends no messages. That would take a service of someone else's, and the owner sees all of it where
they look anyway: the dashboard, and their agent's answer to "How is my server doing?".

## An app's VM

Images are ordinary container images. Their layers are merged, without ever being unpacked on the
host, into one read-only squashfs. In the VM each service gets its image with a fresh writable
layer, and only the folders in `data` are kept. Services share one loopback, and find each other by
name.

There is no network card. Names that the app may reach get an address on the guest's loopback, where
the guest forwards each connection over vsock to the proxy on the host. The proxy checks the name
against the app's list, resolves it itself, and refuses private addresses. An approved `uses` link
also answers the provider's public web name, and sends that traffic to the same shared socket.

On packaged Linux hosts the VM console goes to the separate `trine` journal namespace.
Its 64 MiB shared retention target applies to archived files. Active files can take
the journal over the target. The journal lives in memory and is lost on reboot.
The guest drops lines when a service sustains more than about 15 lines per second.
On macOS the keeper rotates two 4 MiB files per app. See the [storage limits](containers.md#shared-storage)
for container logs, image accounting and backup space.

## Which computers

The guest is the same everywhere: `kernel/config`, and a few options for each processor in
`kernel/config-x86_64` and `kernel/config-aarch64`. Images are those for the box's own processor.

**Linux on x86-64** uses the packaged systemd services and `/dev/kvm` for microVMs.
The [standalone supervisor](containers.md) supports Podman and Docker on hosts with or without
systemd. Its apps share the kernel. The host refuses to start an app over another runtime's
storage format. An agent can inspect the selected runtime and storage limits with `readiness`.

**Linux on 64-bit ARM**, which means a Raspberry Pi 4 or newer. Its own 64-bit system can run virtual
machines as it is. Two things are different there. The 32-bit system runs on a 64-bit kernel, so the
installer looks at the system and not only at the kernel. And the Pi starts with memory limits turned
off: `trine doctor` says how to turn them on. An app's VM never has more than its own memory, but
without them nothing stops a VM that misbehaves.

**A Mac** with Apple silicon and macOS 15 or newer. Nothing of this has run on a real one yet. What
systemd does on Linux, two others do there, in `crates/host/src/launchd.rs` and `keeper.rs`:

| | Linux | Mac |
|---|---|---|
| Trine's own parts | systemd units | launchd jobs: `trine.engine`, `trine.web`, `trine.proxy`, `trine.door` |
| An app | The unit `trine-app@NAME` | The job `trine.app.NAME`, which runs `trine keep NAME` as root. That starts the VM, starts it again when it ends, and keeps its log |
| The VM's user | One that exists while the app runs | A number that no other app has while it runs |
| What the VM may touch | The unit's sandbox | It gets its files already open, and `sandbox-exec` keeps it from all others but its own sockets |
| Makes VMs with | KVM | Hypervisor.framework |
| The data | `/var/lib/trine` | `/var/db/trine` |
| What Trine says | The journal | `/var/log/trine` |

A Mac stops apps while it sleeps. `trine.awake` keeps it awake while it is plugged in, though not when
its lid is closed. With FileVault on, nothing runs after a restart until someone signs in.

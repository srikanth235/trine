# Trine

Trine turns a Linux box, a Raspberry Pi or a Mac into a home server that your AI agent looks after. You
ask the agent you already use, such as Claude Code, Codex, Grok Build, OpenCode or Pi, to install, update or fix an
app. Trine is what makes that safe, and it keeps the apps running when no agent is around.

It is for people who want to self-host and would rather not be the system administrator.

**Trine is early.** Later versions may not be able to take over from this one. Don't keep data on it that
you can't lose.

## What it does

- Each app runs in a small virtual machine of its own, or as a container when the box can't make
  virtual machines. One file, `app.toml`, describes it.
- An app has no network of its own. It reaches only what its file lists.
- Ask your agent to [check the rules you set for each app](docs/operations.md). For example,
  “Keep a backup less than a day old, test a copy every week and ask before updating.”
- [Schedule maintenance](docs/recurring.md), [monitor from a second computer](docs/alerts.md)
  and [prepare for a lost phone](docs/emergency.md). A replacement server can boot recovered
  apps with external connections disabled while you check your data.
- Ask your agent to [protect a web app](docs/gateway.md) with HTTPS, two-factor sign-in,
  request filtering or automatic temporary limits. Check what the web service is enforcing
  and whether your latest backup has passed a restore drill.
- Ask your agent to [review traffic, restrict access or quarantine an app](docs/agent-workflows.md#protection-through-mcp).
  Trine enforces approved rules locally, even after the agent disconnects.
- Every change is on record, with who did it and why. An app that is unwell after a change is put
  back, data included.
- What can't be undone, or lets an app reach further than before, waits until you approve it. Your
  agent's own app asks you, in Trine's words, or you decide in Trine's dashboard.
- Your agents get Trine's tools over MCP, with one command and no token: those on the server, those on
  your laptop, and Claude Code on your phone. Nothing on your network is opened for it.

## What it protects against, and what it doesn't

It protects against an agent's mistakes, and against an agent that was talked into something by a
web page or a log: the harm it can do without you can be undone, from the copies Trine keeps
[for a week](docs/design.md#a-change). It protects your box and your apps from an app that
misbehaves.

It does not protect against:

- **An agent with root.** If your agent runs on the box as a user who can `sudo` without a password,
  or as root, it can do anything, and none of the above holds. Give it a user without that.
- **An agent that you let run without asking.** Trine can't see who pressed "Allow" in the agent's app.
  If you switch those questions off, or choose "always allow" for Trine's `approve`, the agent approves
  its own changes, also erasing an app and its backup for good. So can one that was tricked and has a
  shell on the box. To rule that out, set `approve = "dashboard"` in `/etc/trine/config.toml`.
- **What you have shown in the chat.** An agent can tell you a password that Trine made, if you allow it.
  Whoever runs the AI model then has it too. The dashboard shows the same without that.
- **Anyone who knows your password.** Don't tell it to an agent or type it in a chat.
- **A flaw** in Linux, macOS, the way they run virtual machines, or Trine itself that lets an app out of
  its virtual machine.
- **What you allow.** An app you let reach the internet can send your data there.
- **An agent reading an app's own data.** An agent chooses what an app without network access runs,
  so it can have it print or show its data and the secrets Trine generated for it. A secret you
  typed is safe from this: changing how such an app runs needs you.
- **What an app's page does in your browser.** The limits on what an app reaches hold for the app on
  the box. A page it serves you can still load things from, and send things to, the internet.
- **Losing the disk.** The copies Trine makes before a change are on the same disk. Set up
  `[backup]` in `/etc/trine/config.toml`, to another disk or another place, and keep its password.
- **Someone at a computer you paired.** What runs as you there can do what your agents can. If you lose
  it, shut it out in the dashboard under Agents.
- **Your network.** Trine listens only on the box itself unless you change that. Read
  [docs/access.md](docs/access.md) before you do.

## Install

You need one of these:

- **An x86-64 machine with virtualisation** (`/dev/kvm`), running Debian 12 or newer, Ubuntu 22.04 or
  newer, or a current Fedora. Many rented servers have no virtualisation.
- **A Linux box with Podman or Docker**, including a cloud VM without nested virtualisation.
  The [standalone server](docs/containers.md) runs with or without systemd. Containers share
  the host kernel. Each app gets one hard limit for its persistent folders. Trine also
  [limits temporary writes and logs](docs/containers.md#shared-storage) and checks space
  for images, staging and backups. Trine can restore
  encrypted backups between VM and container hosts. Linux microVMs require the packaged
  systemd services.
- **A Raspberry Pi 4 or newer** with a 64-bit system: Raspberry Pi OS (64-bit), Debian or Ubuntu. Give it
  4 GB of memory or more for the bigger apps, and an SSD: apps write all the time, which wears SD cards
  out. So far this has only been tried on emulated ones.
- **A Mac with Apple silicon** and macOS 15 or newer. **This has not run on a real Mac yet**, so expect
  it to fail. It keeps the Mac awake while it is plugged in, because apps stop when it sleeps.

On that machine:

```sh
curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sudo sh
```

The same line brings a newer version later, and keeps your apps and settings.
[CONTRIBUTING.md](CONTRIBUTING.md) says how to build the packages yourself.

To remove Trine from a Mac: `sudo /usr/local/lib/trine/uninstall`, with `--all` for the apps' data too.

The installer checks the box, installs, and prints a link to set your password.
The standalone container install keeps its configuration at `DATA/config.toml`. By default
that is `/var/lib/trine/config.toml`. Use that path wherever the packaged server instructions
mention `/etc/trine/config.toml`. See the [container guide](docs/containers.md) for setup,
storage requirements and recovery.

## The first five minutes

1. Open the link from the installer and choose a password. On a box without a screen, run `trine set-up`
   there instead. Lost the code? `sudo trine setup-code`.
2. Connect your agents, as below.
3. Ask one: "How is my Trine server doing?" Then: "Install Miniflux."
4. Apps are at `http://NAME.localhost:7474`, on the box and on every computer that runs `trine connect`.

If something is wrong, `trine doctor` says what and how to mend it.

Two more things are worth setting up, both in `/etc/trine/config.toml`: `[backup]`, to
another disk or place, and `[wake]`, which starts your agent when restarting doesn't cure a problem.
Nothing is backed up until `[backup]` is set. The dashboard then shows the backup password: keep it
somewhere other than the server. Without it a backup can't be read.

Linux hosts keep images on a [bounded filesystem](docs/containers.md#image-storage-and-growth).
For a hard backup limit on a second machine, set up a [Trine vault](docs/backup-vault.md).
Your paired agent can inspect both limits and propose a change for you to approve.

## Ask your agent

The catalog is optional. Share a project link or its deployment instructions. Your agent
can [inspect public GitHub files](skill/trine/references/projects.md), check published images
and write a Trine app file. Trine runs compatible container images. Projects that only
publish source need a separate build. Privileged containers and host Docker sockets
are outside the VM model.

- “Can you run https://github.com/sissbruecker/linkding on my server? Show me the plan first.”
- “My bookmarks app keeps restarting. Here’s the project link. Fix it and keep my bookmarks.”
- “Set up my photos privately. How do I know they synced from my phone?”
- “Back up everything and test that you can recover my recipes without replacing them.”
- “Which app is using the space? Check the image cache, logs and backup disk before changing anything.”
- “Check all my apps for updates. Tell me which ones need a database migration.”
- “Uninstall my feed reader but keep the data. Tell me how I can bring it back.”

The [owner workflows](docs/agent-workflows.md#owner-requests-and-operating-guides) cover setup,
daily care, outages and retirement. Your agent can read the [setup skill](skill/trine-setup/SKILL.md)
before connecting. Once connected it can ask Trine for a guide to each job and each catalog app.
You decide privately when to grant access or authorize scheduled work. You can limit an entire
device to inspection or allow it to restart one app until a deadline.

## Connect an agent

**On the server.** As the user your agents run as there:

```sh
trine connect-agents
```

This finds Claude Code, Codex, Grok Build, OpenCode and Pi, asks your Trine password once, and adds Trine to each
as an MCP server (OpenCode from 1.18.29 on, or 2). There is no token to keep: Trine knows agents on the box by
the user they run as. If none of those programs is installed, `trine connect-agents` still lets this user in, and a
custom MCP client can run `trine mcp --as NAME`.
Start the agent again, and ask it something.

**Grok Build.** To connect just Grok, run `trine connect-agents grok`. Check the connection with
`grok mcp doctor trine`. In a fresh chat, ask Grok to check your server. Grok's automatic mode
can allow tools on its own, so Trine leaves approval with you in the dashboard. Follow the link
Grok gives you, then ask it to check the result.

**OpenCode.** Run `trine connect-agents opencode`, start a new session and ask OpenCode to call
`trine_status`. Check the server name and agent identity. OpenCode 2.6.7 can report no servers
in `opencode mcp list` even when the plugin works. Leave automatic approval off so OpenCode
can ask you before it relays an approval to Trine.

**On another computer**, wherever it is. Get a code in the dashboard under Agents, or on the server:

```sh
trine pair laptop --owner
```

It says what to run on the other computer, which is `trine join CODE`. That pairs the two and adds Trine to
the agents it finds there. An agent that has the tools already can do it too: give it the code. Afterwards
`trine connect` opens the dashboard and your apps on that computer.

**From your phone.** Two ways:

- Codex CLI, Grok Build or Claude Code in a cloud environment. Under Agents, choose Cloud sessions. Trine gives
  you a key and the setup command. [Set up the cloud session](docs/access.md#cloud-sessions-such-as-claude-code-on-your-phone)
  and ask your agent to check its identity. A cloud agent cannot approve permanent erasure or password disclosure.
- An agent that runs on the server or on your laptop, with its own way to reach it from the phone, such as
  Remote Control in Claude Code.

The computers find each other through a public relay, which can't read what they say.
[docs/access.md](docs/access.md#from-a-paired-computer) has more.

Another agent that speaks MCP can run `trine mcp --as NAME`. Add `--approve` if it asks you before it
runs a tool.

**Start with your agent.** Try “Show me what restoring yesterday’s copy would change. Wait for me.”
Your agent can inspect the copies and preview the restore over MCP without changing anything.
You can also ask it to install an app, check a backup or revoke a lost computer's access. The
dashboard is another way to manage the same server and review what happened.

Some steps belong to you. When an app needs a password you supply, the agent gives you a private
link to enter it. Keep it out of chat. If you use dashboard-only approval, follow the link to
decide, then ask the agent to check the result. See [what agents can do](docs/agent-workflows.md).

**Approve in the chat.** When the agent wants something that needs you, its app asks whether it may run
Trine's `approve`, and shows what that allows. Say yes, and it goes ahead. Take "once", not "always":
always means that it is never asked again. Claude Code and Codex ask by themselves. OpenCode and Pi
run every tool without asking, so `trine connect-agents` puts a small file in their settings folder that
makes them ask for this one.

## Try it without a server

`trine dev` runs all of Trine on a pretend machine, with no root and no virtual machines. With Rust,
Node and pnpm:

```sh
cargo build && (cd web && pnpm install && pnpm build)
target/debug/trine dev --demo --pages web/dist
```

It prints the address, the password, and how to connect your agents to it.

## Remove

For a standalone container server, follow the [standalone shutdown steps](docs/containers.md#stop-or-replace-a-server).
The package manager handles packaged VM installs.

`sudo apt remove trine` or `sudo dnf remove trine` stops Trine and its apps, and keeps their data in
`/var/lib/trine`. To delete that too, for good: `sudo apt purge trine`, or on Fedora
`sudo rm -rf /var/lib/trine /var/lib/trine-door /etc/trine` after removing.

## More

- [docs/design.md](docs/design.md): how it works and why.
- [docs/access.md](docs/access.md): reaching it from other devices, and the dangers of each way.
- [skill/trine](skill/trine/SKILL.md): what an agent reads.
- `trine --help`: every command.
- [CONTRIBUTING.md](CONTRIBUTING.md): build, test and layout.

Licensed under the [Apache License 2.0](LICENSE).

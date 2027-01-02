# Trine

Trine turns a Linux box, a Raspberry Pi or a Mac into a home server that your AI agent looks after. You
ask in the app you already use, such as Claude, ChatGPT or Grok, to install, update or fix something.
Trine is what makes that safe, and it keeps the apps running when no agent is around.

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
  and [prepare for a lost device](docs/emergency.md). A replacement server can boot recovered
  apps with external connections disabled while you check your data.
- Everyone at home has [one sign-in for all apps](docs/people.md), with a passkey. You say who is an admin, a
  member or a viewer.
- Choose a drive or storage elsewhere, and every app is [backed up](docs/design.md#backups) there each night,
  encrypted.
- Give the server [a free address](docs/access.md#an-address-for-your-home), and everyone at home can open the apps
  in their browser.
- Ask your agent to [protect a web app](docs/gateway.md) with request filtering or automatic temporary
  limits. Check what the web service is enforcing and whether your latest backup has passed a restore drill.
- Ask your agent to [review traffic, restrict access or quarantine an app](docs/agent-workflows.md#protection).
  Trine enforces approved rules locally, even after the agent disconnects.
- Every change is on record, with who did it and why. An app that is unwell after a change is put
  back, data included.
- Your agent asks you in the chat about routine changes. You decide privately on permanent deletion, new network
  access, pairing and credentials, in the dashboard or [on your phone, tablet or
  computer](docs/access.md#from-a-connected-device).
- You talk to it from the Claude, ChatGPT or Grok app, wherever you are, after pasting one message. A
  [plugin](plugin/README.md) tells the app what Trine can do. Nothing on your network is opened for any of it.

## What it protects against, and what it doesn't

Trine checks changes even when a page or log misleads the agent. It keeps [local copies](docs/design.md#a-change)
for recovery and reserves sensitive decisions for the owner.

It does not protect against:

- **An agent with root.** If your agent runs on the box as a user who can `sudo` without a password,
  or as root, it can do anything, and none of the above holds. Give it a user without that.
- **A client that always allows tools.** It can confirm eligible routine changes, including removal
  with data kept. For independent review set `approve = "dashboard"` in `/etc/trine/config.toml`.
- **What you share in chat.** Keep passwords, pairing keys and recovery codes private.
- **Anyone who knows your password.** Don't tell it to an agent or type it in a chat.
- **A flaw** in Linux, macOS, the way they run virtual machines, or Trine itself that lets an app out of
  its virtual machine.
- **What you allow.** An app you let reach the internet can send your data there.
- **Untrusted app code.** An app you install can read the data and credentials you give it.
- **What an app's page does in your browser.** The limits on what an app reaches hold for the app on
  the box. A page it serves you can still load things from, and send things to, the internet.
- **Losing the disk.** The copies Trine makes before a change are on the same disk. Until you
  [set up backups](#the-first-five-minutes), a broken disk takes everything with it.
- **Someone at a computer you paired.** What runs as you there can do what your agents can. If you lose
  it, disconnect it in the dashboard under Agents.
- **Someone who can change Trine's page for your devices.** It is a file on GitHub Pages, and while it is open it
  acts for you. [What that means](docs/access.md#from-a-connected-device), and how to use your own copy.
- **Your home network.** At first only the server itself opens Trine. Once you give it an address, whoever is on
  your network can try the sign-in pages. [docs/access.md](docs/access.md) has the dangers of each way.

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

The same line brings a newer version later. It keeps your apps and settings, unless the
[release notes](https://github.com/srikanth235/trine/releases) say to start fresh, as those of 0.4.1 do.
[CONTRIBUTING.md](CONTRIBUTING.md) says how to build the packages yourself.

**On a rented server,** let your agent do it: install the [skills](#connect-an-agent) and say "Set up Trine on my AWS", or on any
other provider. It says what it would make and what that costs, and waits for your yes. Nothing can connect to the
server from outside. You choose the password in the terminal on the provider's website. "I don't need that server any
more" takes it all away again. The [guide](plugin/skills/trine-setup/references/cloud.md) has the steps. No provider has been
tried from start to end yet.

The installer checks the box, installs, has you choose a password and shows what connects your phone.
The [few settings that no agent may ask for](docs/access.md#the-settings-file) are in `/etc/trine/config.toml`. The
standalone container install has them in its data folder instead, by default `/var/lib/trine/config.toml`. See the
[container guide](docs/containers.md) for setup, storage requirements and recovery.

## The first five minutes

1. Choose a password where the installer asks for it. It is your spare key. Then scan the picture it shows with your
   phone, or open [Trine's page](https://srikanth235.github.io/trine/) on any device and type the code beneath it. That
   device opens with your fingerprint, face or screen lock from then on. So the server needs no screen of its own, and
   can be a rented one. Later: `sudo trine set-up`.
2. There, choose Claude, ChatGPT or Grok. The app opens with a message that connects it. Send that.
3. Ask one: "How is my Trine server doing?" Then: "Install Miniflux."
4. Apps are at `http://NAME.localhost:7474`, on the box and on every computer that runs `trine connect`.
5. Plug in a drive and ask: "Back everything up to the drive I plugged in." Or open Backups on the
   dashboard and choose Set up backups, for storage elsewhere too. Nothing is backed up before that. Then that page
   shows the backup password. Keep it somewhere other than the server, because nobody can read a backup without it.
6. To open the apps on every phone and computer at home,
   [give the server an address](docs/access.md#an-address-for-your-home).

If something is wrong, `trine doctor` says what and how to mend it. Trine can also
[start your agent](docs/design.md#when-restarting-doesnt-help) when restarting an app doesn't cure it.

Linux hosts keep images on a [bounded filesystem](docs/containers.md#image-storage-and-growth).
For a hard backup limit on a second machine, set up a [Trine vault](docs/backup-vault.md).
Your paired agent can inspect both limits and propose a change for you to approve.

## Ask your agent

The catalog is optional. Share a project link or its deployment instructions. Your agent
can [inspect public GitHub files](plugin/skills/trine/references/projects.md), check published images
and write a Trine app file. Trine runs compatible container images. Projects that only
publish source need a separate build. Privileged containers and host Docker sockets
are outside the VM model.

- “Can you run https://github.com/sissbruecker/linkding on my server? Show me the plan first.”
- “My bookmarks app keeps restarting. Here’s the project link. Fix it and keep my bookmarks.”
- “Set up my photos privately. How do I know they synced from my phone?”
- “Back everything up to the drive I plugged in, and test that you can recover my recipes without replacing them.”
- “Let everyone at home open the apps on their phone.”
- “Which app is using the space? Check the image cache, logs and backup disk before changing anything.”
- “Check all my apps for updates. Tell me which ones need a database migration.”
- “Uninstall my feed reader but keep the data. Tell me how I can bring it back.”

The [owner workflows](docs/agent-workflows.md#owner-requests-and-operating-guides) cover setup,
daily care, outages and retirement. Your agent can read the [setup skill](plugin/skills/trine-setup/SKILL.md)
before connecting. Once connected it can ask Trine for a guide to each job and each catalog app.
You decide privately when to grant access or authorize scheduled work. You can limit an entire
device to inspection or allow it to restart one app until a deadline.

## Connect an agent

**In the Claude, ChatGPT or Grok app**, also on your phone. In Trine, on its first page or under Agents, choose the app.
It opens with a message in it, and you send that. If the chat can't reach your server, or to have every chat know Trine,
there is [something to set once](docs/access.md#from-the-claude-chatgpt-or-grok-app) on the app's website.

**An agent on the server itself**, such as the one that Trine [wakes](docs/design.md#when-restarting-doesnt-help) when an app
stays down. As the user it runs as there:

```sh
trine connect-agents
```

This asks your Trine password once and lets that user in. It also teaches Trine to Claude Code, Codex, Grok Build,
OpenCode and Pi, whichever it finds. They all use the `trine` command, and so can any other agent with a shell.
There is no token to keep: Trine knows who asks by the user they run as. To teach Trine to another coding agent,
such as Cursor, use [skills.sh](https://www.skills.sh): `npx skills add srikanth235/trine --global`. That only
adds instructions, the newest ones. `trine connect-agents` is still what lets the user in.

**On another computer**, wherever it is. Run `trine pair laptop --owner` on the server. It says what to run on the
other computer, which does the same there. Afterwards `trine connect` opens the dashboard and your apps on it.
The computers find each other through a public relay, which can't read what they say.
[docs/access.md](docs/access.md#from-a-paired-computer) has more, also for
[cloud sessions](docs/access.md#cloud-sessions-such-as-those-of-claude-code).

**Start with your agent.** Try “Show me what restoring yesterday’s copy would change. Wait for me.”
Your agent can inspect the copies and preview the restore without changing anything.
You can also ask it to install an app, check a backup or revoke a lost computer's access. The
dashboard is another way to manage the same server and review what happened.

Some steps belong to you. When an app needs a password you supply, the agent gives you a private
link to enter it. Keep it out of chat. If you use dashboard-only approval, follow the link to
decide, then ask the agent to check the result. See [what agents can do](docs/agent-workflows.md).

**Review changes.** The agent asks you in the chat for what can be undone, and passes your answer on. For what
can't be, it gives you a link to decide in Trine. For related work, ask your agent for one [reviewable plan](docs/design.md#one-review-for-several-apps).

For sensitive actions, sign in privately. To confirm them from anywhere with your fingerprint, face or screen
lock, [connect your phone, tablet or computer](docs/access.md#from-a-connected-device) once:
`trine pair phone --phone --owner`, with any name. That is for you, in a browser. Without `--phone` it pairs a computer
for the agents there.

For an extra check in the dashboard, open **Agents → Also ask for an authenticator code**
or run `trine owner totp setup` on the server. Use a desktop or mobile authenticator offline,
save the single-use recovery codes somewhere safe and keep all codes out of chat.

## Try it first

**In a cloud session of your agent**, such as Claude Code on the web, or on a computer that you can spare. Install the
[skills](#connect-an-agent) and say "Let me try Trine here." The agent installs the real thing and gives you a code for
your phone. You look around, install an app and approve something. When you are done it asks whether to delete all of it,
and does so after your yes. The [guide](plugin/skills/trine-setup/references/try.md) says what such a session needs and
what you can't see there. Most of all: the agent is root there, so it could get past every approval. Keep nothing in it
that matters.

**On a pretend machine**, to work on Trine or to click around. `trine dev` runs all of Trine on a pretend machine, with no root and no virtual machines. With Rust,
Node and pnpm:

```sh
cargo build && (cd web && pnpm install && pnpm build)
target/debug/trine dev --demo --pages web/dist
```

It prints the address, the password, and how to connect your agents to it.

## Remove

On the server, however it was installed:

```sh
curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sudo sh -s -- remove
```

It stops Trine and its apps and keeps their data. With `remove --all` at the end it deletes the data, the settings and
the local copies too, for good. Backups elsewhere stay. So does Podman or Docker. On your devices, choose Forget this
server. To only stop a server for a while, see [the container guide](docs/containers.md#stop-or-replace-a-server).

## More

- [docs/design.md](docs/design.md): how it works and why.
- [docs/access.md](docs/access.md): reaching it from other devices, and the dangers of each way.
- [plugin/skills/trine](plugin/skills/trine/SKILL.md): what an agent reads.
- `trine --help`: every command.
- [CONTRIBUTING.md](CONTRIBUTING.md): build, test and layout.

Licensed under the [Apache License 2.0](LICENSE).

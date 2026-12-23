# Trine

Trine turns a Linux box, a Raspberry Pi or a Mac into a home server that your AI agent looks after. You
ask the agent you already use, such as Claude Code, Codex, OpenCode or Pi, to install, update or fix an
app. Trine is what makes that safe, and it keeps the apps running when no agent is around.

It is for people who want to self-host and would rather not be the system administrator.

**Trine is early.** There is no published release yet, and things will change without a way to
upgrade. Don't keep data on it that you can't lose.

## What it does

- Each app runs in a small virtual machine of its own, described by one file, `app.toml`.
- An app has no network card. It reaches only what its file lists.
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
- **A Raspberry Pi 4 or newer** with a 64-bit system: Raspberry Pi OS (64-bit), Debian or Ubuntu. Give it
  4 GB of memory or more for the bigger apps, and an SSD: apps write all the time, which wears SD cards
  out. So far this has only been tried on emulated ones.
- **A Mac with Apple silicon** and macOS 15 or newer. **This has not run on a real Mac yet**, so expect
  it to fail. It keeps the Mac awake while it is plugged in, because apps stop when it sleeps.

There is no release to download yet, so build the packages first. [CONTRIBUTING.md](CONTRIBUTING.md)
says what the build needs. It takes a while, mostly for the small Linux kernel that the apps run on.

```sh
git clone https://github.com/srikanth235/trine && cd trine
packaging/build.sh
sudo sh install.sh build/packages/trine-amd64.deb     # Fedora: build/packages/trine-x86_64.rpm
```

For the other two, build on a Linux computer, copy `install.sh` and the package over, and install it
there in the same way:

| For | Build with | Package in `build/packages` |
|---|---|---|
| Raspberry Pi | `MACHINE=aarch64 packaging/build.sh` | `trine-arm64.deb` |
| Mac | `packaging/macos/build.sh` | `trine-macos-arm64.tar.gz` |

To remove Trine from a Mac: `sudo /usr/local/lib/trine/uninstall`, with `--all` for the apps' data too.

The installer checks the box, installs, and prints a link to set your password.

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

## Connect an agent

**On the server.** As the user your agents run as there:

```sh
trine connect-agents
```

This finds Claude Code, Codex, OpenCode and Pi, asks your Trine password once, and adds Trine to each
as an MCP server (OpenCode from 1.18.29 on, or 2). There is no token to keep: Trine knows agents on the box by
the user they run as.
Start the agent again, and ask it something.

**On another computer**, wherever it is. Get a code in the dashboard under Agents, or on the server:

```sh
trine pair laptop --owner
```

It says what to run on the other computer, which is `trine join CODE`. That pairs the two and adds Trine to
the agents it finds there. An agent that has the tools already can do it too: give it the code. Afterwards
`trine connect` opens the dashboard and your apps on that computer.

It downloads the program from a release, and there is none yet. Until then, copy the one for that computer
there from `build/packages` (`trine-linux-x86_64`, `trine-linux-aarch64` or `trine-macos-arm64`) as `trine`.

**From your phone.** Two ways:

- Claude Code in the cloud. In the dashboard under Agents, choose Cloud sessions. You get a key and what
  to put in the settings of your cloud environment. From then on every session there has Trine's tools,
  and asks you before it approves something. It can't erase anything for good or see a password.
- An agent that runs on the server or on your laptop, with its own way to reach it from the phone, such as
  Remote Control in Claude Code.

The computers find each other through a public relay, which can't read what they say.
[docs/access.md](docs/access.md#from-a-paired-computer) has more.

Another agent that speaks MCP can run `trine mcp --as NAME`. Add `--approve` if it asks you before it
runs a tool.

**All of it in the chat.** What you can do in the dashboard, you can ask your agent for: also to erase an
app, turn a change down, tell you a password that Trine made, or let in another agent. Only a secret
that you type yourself, such as your mail password, has to go into the dashboard, so that no AI model
ever sees it. The agent gives you the link.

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

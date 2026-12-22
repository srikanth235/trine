# Trine

Trine turns a Linux box into a home server that your AI agent looks after. You ask the agent you
already use, such as Claude Code, Codex, OpenCode or Pi, to install, update or fix an app. Trine is what
makes that safe, and it keeps the apps running when no agent is around.

It is for people who want to self-host and would rather not be the system administrator.

**Trine is early.** There is no published release yet, and things will change without a way to
upgrade. Don't keep data on it that you can't lose.

## What it does

- Each app runs in a small virtual machine of its own, described by one file, `app.toml`.
- An app has no network card. It reaches only what its file lists.
- Every change is on record, with who did it and why. An app that is unwell after a change is put
  back, data included.
- What can't be undone, or lets an app reach further than before, waits until you approve it in the
  dashboard, or with a code from your phone. An agent can't approve its own work.
- Your agents get Trine's tools over MCP, with one command and no token. So you can also ask from
  the phone app of the agent you use.

## What it protects against, and what it doesn't

It protects against an agent's mistakes, and against an agent that was talked into something by a
web page or a log: the harm it can do without you can be undone, from the copies Trine keeps
[for a week](docs/design.md#a-change). It protects your box and your apps from an app that
misbehaves.

It does not protect against:

- **An agent with root.** If your agent runs on the box as a user who can `sudo` without a password,
  or as root, it can do anything, and none of the above holds. Give it a user without that.
- **Anyone who knows your password**, or the address your messages go to. Don't tell either to an
  agent or type them in a chat.
- **A flaw** in Linux, KVM or Trine itself that lets an app out of its virtual machine.
- **What you allow.** An app you let reach the internet can send your data there.
- **An agent reading an app's own data.** An agent chooses what an app without network access runs,
  so it can have it print or show its data and the secrets Trine generated for it. A secret you
  typed is safe from this: changing how such an app runs needs you.
- **What an app's page does in your browser.** The limits on what an app reaches hold for the app on
  the box. A page it serves you can still load things from, and send things to, the internet.
- **Losing the disk.** The copies Trine makes before a change are on the same disk. Set up
  `[backup]` in `/etc/trine/config.toml`, to another disk or another place, and keep its password.
- **Your network.** Trine listens only on the box itself unless you change that. Read
  [docs/access.md](docs/access.md) before you do.

## Install

You need an x86-64 machine with virtualisation (`/dev/kvm`), running Debian 12 or newer, Ubuntu
22.04 or newer, or a current Fedora. Many rented servers have no virtualisation.

There is no release to download yet, so build the packages first. [CONTRIBUTING.md](CONTRIBUTING.md)
says what the build needs. It takes a while, mostly for the small Linux kernel that the apps run on.

```sh
git clone https://github.com/srikanth235/trine && cd trine
packaging/build.sh
sudo sh install.sh build/packages/trine-amd64.deb     # Fedora: build/packages/trine-x86_64.rpm
```

The installer checks the box, installs, and prints a link to set your password.

## The first five minutes

1. On a box without a screen, open a tunnel from your laptop and leave it running:
   `ssh -N -L 7474:127.0.0.1:7474 you@box`
2. Open the link from the installer and choose a password. Lost it? `sudo trine setup-code`.
3. Connect your agents, as below.
4. Ask it: "How is my Trine server doing?" Then: "Install Miniflux."
5. Apps are at `http://NAME.localhost:7474`.

If something is wrong, `trine doctor` says what and how to mend it.

Two more things are worth setting up, both in `/etc/trine/config.toml`: `[backup]`, to
another disk or place, and `[wake]`, which starts your agent when restarting doesn't cure a problem.
Nothing is backed up until `[backup]` is set. The dashboard then shows the backup password: keep it
somewhere other than the server. Without it a backup can't be read.

## Connect an agent

Install the agent on the box, and sign in to it. Then, as the user it runs as:

```sh
trine connect-agents
```

This finds Claude Code, Codex, OpenCode and Pi, asks your Trine password once, and adds Trine to each
as an MCP server. There is no token to keep: Trine knows agents on the box by the user they run as.
Start the agent again, and ask it something.

Another agent that speaks MCP can run `trine mcp --as NAME`. For one on another computer, see
[docs/access.md](docs/access.md#agents-on-another-computer).

**From your phone.** Use the agent's own way to reach it from there, such as Remote Control in Claude
Code. Trine itself stays on the box.

**Approve from the chat.** Turn on messages on the dashboard's Agents page, or with
`trine messages new`, and subscribe to the address in the [ntfy](https://ntfy.sh) app. When an agent
wants something that needs you, your phone shows what, with a code for that one change. Type the code
in the chat, and it goes ahead. Secrets are still typed in the dashboard only.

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
`sudo rm -rf /var/lib/trine /etc/trine` after removing.

## More

- [docs/design.md](docs/design.md): how it works and why.
- [docs/access.md](docs/access.md): reaching it from other devices, and the dangers of each way.
- [skill/trine](skill/trine/SKILL.md): what an agent reads.
- `trine --help`: every command.
- [CONTRIBUTING.md](CONTRIBUTING.md): build, test and layout.

Licensed under the [Apache License 2.0](LICENSE).

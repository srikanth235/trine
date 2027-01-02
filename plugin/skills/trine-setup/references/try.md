# Try Trine first

**When** — Someone wants to see Trine before they give it a computer, here or on a computer of theirs.

This is the real Trine with real apps, for an hour or a day. At the end you ask whether to delete it all.

## Choose where

- **Here, in your own session in the cloud,** such as Claude Code on the web. You do everything, as below.
- **On a computer of theirs.** They install it in their own terminal, as the [setup guide](../SKILL.md) says, and keep the password to themselves. That way their approvals protect it from you. Go on below at "Show them around". They can open the apps there too.

A chat in the Claude, ChatGPT or Grok app mostly can't run a server. Say so and offer the other two.

## See whether it can run here

Look first, and change nothing yet. If something is missing, name the setting of the session that it takes, and stop. Don't look for a way around it.

| Needed | How to look |
| --- | --- |
| Linux and root | `id -u` says `0` |
| 4 GB of free memory, 10 GB of free disk | `free -m`, `df -h /var/lib` |
| A free loop device, for the apps' disks | `losetup -f` names one |
| Docker or Podman, or the network to install Podman | `command -v docker podman` |
| The way out to the release, the apps' images and the relays | `curl -sSL -o /dev/null -w '%{http_code}\n'` for `https://github.com/srikanth235/trine/releases/latest/download/install.sh`, `https://registry-1.docker.io/v2/`, `https://ghcr.io/v2/` and `https://use1-1.relay.n0.iroh.link/ping`. `200` and `401` are fine |
| No Trine yet | `command -v trine` finds nothing |

Then tell them in a few lines, and wait for their yes:

- You install Trine in this session, and they connect their phone, tablet or computer with a code.
- You are root here, so you could get past every approval. They see how it feels, but it doesn't protect them. They should keep nothing here that matters.
- When the session sleeps, the server is off. When the session is gone, so is everything in it.

## Install it

1. As root:

   ```sh
   curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sh -s -- try
   ```

   It takes a few minutes. It asks for no password, and ends with a short code such as `KWM-TRQ-XPD`.
2. Give them the code and the page at once, because it works for ten minutes: "Open https://srikanth235.github.io/trine/ on your phone, tablet or computer and type KWM-TRQ-XPD." On an iPhone or iPad they add the page to the home screen first. It asks for their fingerprint, face or screen lock and for no password. Were they away? `trine set-up --try` makes a new code, so ask first whether they are ready. It also disconnects a device that used the one before.
3. `trine agents` lists their device once it is in. You are let in too, as `root`.

On every other server a code for a device never goes through a chat, because whoever uses it is the owner. Here there is no other way to show it.

## Show them around

Offer one thing at a time and let them look at it on their device.

1. Something small to install, such as `miniflux`: read its guide, then install it as the `trine` skill says.
2. Something that only they can decide: `trine show-secret miniflux admin_password --why "You asked for it"`. They approve it with their finger, and the password shows on their device and not here.
3. Something that goes wrong: stop the app, or change it and take that back with `trine undo`.

The apps themselves don't open on their device from here, because that takes an address at home. Say so before they look for it. The apps answer in this session, such as at `http://miniflux.localhost:7474`. If you have a browser here, show them a picture of the first page.

If the server is off after the session slept, start it, and the apps come back with it:

```sh
(setsid nohup trine serve </dev/null >/var/log/trine-serve.log 2>&1 &)
```

## Ask, then delete

When they say that they are done, or turn to something else, ask: "Shall I delete Trine from here, with all its apps and what is in them? That can't be undone." Delete only after their yes to that. If they want to keep something, help them export it first. If they don't answer, leave it and say that it is still there.

1. As root:

   ```sh
   curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sh -s -- remove --all
   ```

   On their own computer they run it themselves, with `sudo sh` instead of `sh`.
2. Look whether it is gone: `command -v trine` and `ls -d /var/lib/trine*` find nothing. If it says that something still runs, report that and don't delete by hand.
3. Podman or Docker stays. So do the instructions for agents that `trine connect-agents` wrote, if someone ran it: the folders `trine` and `trine-setup` among the skills.
4. Tell them to choose **Forget this server** on their device: in the menu, or where it says that the server isn't answering.

If they liked it, go on with the [setup guide](../SKILL.md) for a server that stays.

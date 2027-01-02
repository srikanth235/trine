# How Trine works

Trine turns a Linux box or a Mac into a home server that an AI agent looks after. You chat with the
agent you already use: Claude Code, Codex, Grok Build, OpenCode, Pi or another. It installs, updates, checks and
repairs. Trine is what makes that safe, and what keeps apps running when no agent is around.

Trine has no chat and no agent of its own.

## The rules

1. **Everything that alters the box is a change.** It is proposed, approved if it has to be, saved
   against, applied, checked, and then kept or undone. It is on record with who did it and why.
2. **The engine decides how much review a change needs.** A client can confirm eligible routine work.
   The owner decides privately on new network access, credentials, destructive changes and authority.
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
| `crates/host` | The real `Host`: images, disks, starting apps, the proxy between them and the outside | root, proxy unprivileged |
| `crates/door` | Lets paired computers and connected devices in from anywhere, over iroh, and is their way to the box | unprivileged |
| `crates/phone` | The same way to the box for the page on a connected device | that device's browser |
| `crates/web` | Serves the dashboard and app requests, looks after [the address at home](#an-address-at-home), enforces gateway policies and passes `/api` to the engine | unprivileged, with private web state |
| `crates/trine` | The `trine` program: every command, the tools of a woken agent, `trine dev` | whoever runs it |
| `crates/runner` | One app's microVM, with libkrun | a throwaway user per app |
| `crates/guest` | The first program in each VM: mounts, names, services | root in the VM |
| `web` | The dashboard's pages, also for connected devices, and the window in which those show apps | |
| `plugin` | What an agent reads to use Trine well, packed for Claude, ChatGPT and Grok | |
| `apps` | App files Trine ships | |
| `kernel`, `packaging`, `tests` | The guest kernel, packages, tests that boot VMs | |

```
agent ── trine ──────────────────┐
paired laptop ┄ iroh ┄ trine door┤
owner's device ┄┄┄┄┄┄┄┄┄┄┘       │
                        │        ├─ engine.sock ─ engine ─ Host ─ trine-app@<app>.service ─ microVM
owner ── browser ── trine web ───┘                                      │
                        └────────── web/<app>.sock ─────────────────────┤
                            internet and devices at home ── proxy ──────┘
```

A person or an agent with root on the box can do anything; Trine's limits are for agents without it.

## One list of what can be done

`crates/core/src/api.rs` lists each thing that Trine can tell (`Request`) and each that it can do
(`Action`), with one sentence about it and what it takes. All the rest comes from that list:

- The engine accepts an `Action` from anyone who asks, and decides. The dashboard has no way of its own.
- Each is a `trine` command, with that sentence as its help and those arguments as its options. Agents use the same.
- Each that an agent may use is a tool of the [woken agent](#when-restarting-doesnt-help), which has no shell.
- The dashboard's TypeScript types are made from it on each build, and so is what it calls a change.

Every dashboard administration task should work through an agent. Check the
[workflow](agent-workflows.md) as well as the generated names. Each private request says why
next to it. For example, an owner types a password directly into the dashboard.

How to use the commands well is the skill. The chat apps get it as a [plugin](../plugin/README.md), and
`trine connect-agents` puts it where the agents of a computer look. The program carries the same text, so
`trine guide` always fits the commands.

Nobody asks every second whether something changed. `News` answers when it did, and the dashboard and
a command that follows a change wait on that.

## Who is asking

| Who | How the engine knows |
|---|---|
| The owner | A session, from signing in with the password |
| The owner on a phone, tablet or computer they connected | The key of that device, which the owner connected and then signed in on. See [The owner's devices](#the-owners-devices) |
| An agent on the box | The user it runs as, which the kernel tells for each connection to `engine.sock`. The owner has let that user in |
| An agent elsewhere | The key of the chat, or of the paired computer it runs on, which the owner let in. See [From elsewhere](#from-elsewhere) |

`trine connect-agents` asks the password, lets in the user who runs it, and puts the skill where that user's
agents look. In the record they are `claude@ana`, or
`shell@ana` for one that doesn't say its name. The user is certain. The name before it is what the agent says of
itself, and earns it nothing: every program of a user who is let in may do what an agent may, and the limits on how much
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

The gateway has the key of [the server's certificate](#an-address-at-home) and the DuckDNS token.
It cannot approve changes or read the engine database. Keep access to its private state as narrow as
access to the server itself. Nothing in it needs a backup, because a new server gets a certificate of its own.

## People

The household has [one list of people](people.md), and Pocket ID holds it. Trine needed a passkey sign-in that
apps already understand, and one that is small enough to run beside them.

- **Only Trine writes there.** What an app's file says under `[sign_in]` is what Pocket ID is told, at each start
  and again every few watch rounds. Someone who changes a setting in Pocket ID finds it put back. So the file and the
  record of changes stay the truth about who gets in where.
- **It is prepared before anyone reaches it.** A new Pocket ID makes whoever opens it first its administrator.
  Trine claims that on the app's private socket before the web server knows the app.
- **An app that can't ask has the web server ask for it.** The engine sends the rule along with the others each
  second, with a number that goes up when someone lost something. A session holds for the number it began with,
  so a removed person is out within a second, open connections included.
- **A person isn't a place.** A role opens apps and nothing of Trine's. All that [someone's
  device](#apps-on-a-connected-device) may ask the engine is which apps those are, and
  whether someone may decide about a change stays a question of [who is asking](#who-is-asking).
- **The owner's own way in doesn't depend on it.** The dashboard keeps its password, so a broken Pocket ID can
  be put right from there.

Read [people.rs](../crates/engine/src/people.rs) for the rules and [gate.rs](../crates/web/src/gate.rs) for the door.

## What an agent may do

Read status, logs and previews without a decision. For writes, the [engine](../crates/engine/src/approval.rs)
compares the resulting app with its current revision, connections, permissions and data. Read the
reasons in `preview.review` alongside the effects and any additional policy warnings.

| Tier | How to decide | Typical changes requested by an agent |
| --- | --- | --- |
| T0 | Automatic, recorded in history | Display text, or whether the page needs https. Restart a down or unhealthy app within the retry limit. |
| T1 | Confirm once | Start, stop or restart an independent app. Install an isolated catalog app with the exact image digests recorded in the catalog. Its `memory`, `cpus` and `disk` may differ. Connect isolated apps over a low-risk internal link. Grow an app disk, change a probe, run a backup or restore drill, bring back what is missing in a shared folder, or test alerts. |
| T2 | Type the phrase shown. Capitals and spaces around it don't matter | Remove an app while keeping its data, switch to a different pinned catalog image, change CPU or memory, or set a backup age warning. |
| T3 | Private owner review | Erase, restore, replace newer data, interrupt a shared service, install unverified software, change executable configuration or credentials, widen outbound access even to one host, let an app into a shared folder or the home network, or change sensitive links, exposure, gateway protection or containment. |
| T3 | Private owner review | Give the server an address, choose where backups go, pair or revoke devices, grant authority, schedule work, change policy, objectives, shared storage limits or backup protection, confirm checks, access recovery material or use emergency controls. |

The image registry selects the digest when a reference includes both a tag and a digest.
Adding a digest to a tag-only catalog entry therefore needs private owner review.

Undo is evaluated against the state it would restore. A failed deployment still gets the worker’s
automatic recovery. An unexpired, app-specific restart or operate grant covers eligible device
operations. Maintenance uses its approved task and revision. A new private decision stops the job.

### Approving in the chat

The agent asks in the chat, in its own words. The answer to its command has the question and the line that passes
on a yes: `trine approve ID --digest DIGEST`, with `--words` for a phrase. A no is `trine reject ID`. No answer
leaves the change waiting.

The engine takes a yes from an agent only for T1 and T2, from the place that asked, and for the review that the
digest names. It checks the review again and refuses one that has changed since. For T3 the answer has a link to
Trine instead, and no agent can approve it. Only the owner sees a requested secret.

An agent could make up the owner's answer, and Trine can't tell. That is why nothing that can't be undone depends
on it. Set `approve = "dashboard"` in [the settings file](access.md#the-settings-file) to decide on every waiting
change yourself, in the dashboard or on a connected device.

For a second check of T3, under **Agents → Also ask for an authenticator code** or with
`trine owner totp setup` on the server, enroll a desktop or mobile authenticator and save the
single-use recovery codes offline. The private setup response includes a manual key, a QR code
and the same `otpauth://` URI labeled with the dashboard host. Keep all three private.
Once enabled, T3 confirmation also requires a fresh six-digit
code or recovery code. The time code proves possession. The engine checks which change and review
the owner is confirming and records consumed time steps across restarts. On a connected device the owner's
[finger on that change](#the-owners-devices) takes the place of the code.

To confirm from a trusted terminal on the server, run `trine approve ID`. Check the effects
before answering. Enrolled owners enter the code at a hidden prompt. Trine computes RFC 6238
codes locally in 30-second steps, allows one step of clock drift in either direction and rejects
steps already consumed. Five failed checks trigger a delay that grows with further failures.
A missing or blank code leaves the failure count unchanged.
Run `trine owner totp disable` with the owner password and a fresh code to remove the factor.
The seed stays in the engine’s private database. Save recovery codes separately from the server.

### One review for several apps

Run `trine plan ACTIONS --preview`, then the same ordered actions with one reason.
Choose up to eight distinct apps with one apply, start, stop, restart, remove or undo each.
Set up required credentials privately first. The highest tier governs the whole plan. For example,
installing an identity provider with its internal service and connecting three apps needs one
private review because the link carries sign-ins.

Follow the parent with `wait` or `change`. Inspect `children` for individual outcomes. Failure stops
later steps and preserves earlier successes. `plan-cancel` stops before the next step. After completion
or interruption, `plan-rollback` proposes a new plan to undo eligible successes in reverse order.

## An address at home

At first only the box itself opens Trine. [Everyone else at home](access.md#an-address-for-your-home) needs an
`https://` address. On a plain one the whole network could read along, and browsers keep no passkeys there. So
there is no plain address but `localhost`.

- **The name is at DuckDNS, because one token does everything.** With it Trine says that the name leads to the
  box's address on the home network, and shows Let's Encrypt that the name is the owner's. Nothing has to come in
  from the internet for either. At any other name [a proxy](access.md#your-own-web-proxy) of the owner's has to
  answer.
- **One certificate covers the name and all below it.** Let's Encrypt publishes each one, so one for each app
  would tell everyone which apps there are. This way a new app needs nothing either.
- **Nobody else gets an answer.** The web server hangs up unless the visitor's address is one of a home network.
  If the router forwards the port, that still holds, as long as it passes on where visitors come from.
- **The engine decides, the web server does.** The engine tells it each second where to answer. The web server
  runs without root's rights, so it is the one that talks to DuckDNS, Let's Encrypt and visitors.
- **Apps follow.** Those that know their address start again, Pocket ID first, because the others ask it. An app
  that signs people in at another one is led straight to the web server, since many routers don't lead back in.

The tests of [home.rs](../crates/web/src/home.rs) use stand-ins for DuckDNS and Let's Encrypt. None asks the
real ones.

## From elsewhere

The owner mostly talks to their agent in the Claude, ChatGPT or Grok app, wherever they are. Agents also run
on their laptop, or in a cloud session. The box has no address there, and nothing on the home network should be opened. So both ends call out:
[iroh](https://www.iroh.computer) lets two computers find each other by a public key, through a relay,
and from then on directly where their networks allow it. The relay sees who is connected and how much is
sent. All of it is encrypted between the two ends.

1. For a [chat app](access.md#from-the-claude-chatgpt-or-grok-app), the dashboard opens it with a message, and
   `trine pair --owner` gives the same one. It holds the command that installs `trine` where the chat runs and
   joins with a single-use code valid for ten minutes. An agent can propose `pair`, but only the owner sees
   what comes of it.
2. For a computer, the owner runs `trine pair laptop --owner` and there `trine join CODE`. That leaves a lasting
   key in `~/.config/trine/key`. From then on `trine` and `trine connect` work there.
3. A cloud session begins on a new computer each time, so for those the owner gets a lasting key at once.
   It goes in the variable `TRINE_KEY` in the settings of their environment.

A chat is a place of its own kind. The apps can reach no server at home by an address, but all three let the
agent run commands and learn from a plugin. So there it uses the `trine` command as everywhere, and what the
command prints says how to go on.

- **The message carries the command itself.** An agent takes a page that a message points to for somebody
  else's words, and what its owner sent for theirs.
- **One place for each app.** The owner thinks of “my Claude app”, not of chats. The app says what it is called,
  which earns it nothing, and every chat has a key of its own under that name. The record says `chat@claude`.
- **A key for each chat, because the app forgets.** Nothing on the chat's computer has to last, and a message
  that someone finds in an old chat is worth nothing.

`trine door` is the box's end. It is a part of its own without rights, because it reads what strangers
send. It decides nothing:

- What comes from a device goes to the engine with the device's token on it, whatever it says. The engine
  takes a password or a code only without a token, so nobody can start a session through the door. A device
  that was connected as the owner's signs in with its own token, and only itself.
- Only the door may tell the engine where the box is found, because the owner's codes contain that.
- It calls nobody until a code is out or something is paired, and stops when the last one is disconnected. It
  opens no port, and asks no router to.

| | A chat app | A paired computer | A cloud session | The owner's device |
|---|---|---|---|---|
| What its agents may do | Within the place's grant and review rules. Private decisions require a separate owner connection | Within the same rules | Within the same rules. Private decisions as from a chat | No agent can ask from there |
| The dashboard and the apps | No | `trine connect` brings them to its browser. The owner signs in as always | No | The dashboard, as a page of its own, and the apps in [its window](#apps-on-a-connected-device) |
| Who can use its key | That chat, and the maker of the app | Whatever runs as that user | Whoever can read the environment's settings, or runs in a session there | The page, once the owner unlocked it |

Disconnect under Agents, or `trine shut-out NAME`, ends all of it at once, also what is connected.

The public relays are those of iroh's makers. They are free, come without a promise, and
pass on about 50 KB a second. That is plenty for an agent, and little for pages. `relay` in the
settings file names one of the owner's own, and then nothing of anyone else's is used. `phone_page`
does the same for the page on a connected device.

### The owner's devices

A private decision is worth little if it waits until the owner is home. So a phone, tablet or computer can be a
place of the owner, in its browser. `trine pair NAME --phone --owner`, or `pair` with `phone` set, shows only the owner
a picture to scan and a short code to type. The [guide](access.md#from-a-connected-device) has the steps and what the
owner relies on. It was made for phones, so the code and the settings call each such device a phone.

It isn't a paired computer, though it can be the same machine. That one is for agents, and its key never counts as the
owner's. This one is for a person, and no agent can ask from it.

- **The code stands for the whole link.** The picture's link says which server it is and carries a secret, too long to type. Nine
  letters can't say where a server is, and nobody in between should keep a list of codes. So the device and the box
  [work out the same key](../crates/core/src/code.rs) from the letters and the clock. The box waits at the relay under that
  key while the code works. A wrong code leads to no box at all.
- **The page is a file on a website**, `phone_page`. The box has no address that the device could open, and a
  browser keeps a passkey only for an https page. The page reaches `trine door` over a relay. The engine
  believes nothing because it came from that website.
- **The code is the sign-in.** Only the owner gets to see one: in the dashboard, on a device they have connected, or in
  the server's terminal. Making one is a T3 change, with the authenticator code if they use one. So asking for the
  password as well would prove nothing new, and a first device needs none at all. The device sends the public half of
  its passkey along with the code, and from then on what comes with its token is the owner's. A code for a person
  doesn't work without a passkey, so an agent that got hold of one can't use it up. A new password and a lockdown
  end all that. The device stays connected, and then it does take the password and the authenticator code.
- **T3 takes the owner's finger on that change.** That is a fingerprint, a face or the screen lock, such as the PIN of
  Windows Hello. The device's passkey signs `sha256("Trine change ID DIGEST")`, and only when the device has just
  recognised its owner. The number names the change. The digest covers
  what Trine said about it, so a yes to an earlier review doesn't count for a later one. A change begins
  once, so a signature works once.
- **The kept key says how it signs.** Most passkeys are ES256. Many computers with Windows only make RS256 ones, so
  Trine checks both. When the device connects it refuses a key of any other kind. Later it checks a signature in the one way
  that fits the key, whatever the page says about it.
- **That stands in for the authenticator code.** Both prove that the owner has the thing in hand. The
  signature also proves which change it was for, which a code can't. T1 and T2 take no signature, just as
  they take no code in the dashboard.
- **Agents can't use it.** Only the page on that device has the token. The door puts an agent's name on every request that
  comes in as one, and the engine refuses such a token with a name on it. Otherwise whoever got hold of
  that key could ask as an agent and answer as the owner.
- **A page that lies is still a danger.** It holds the token while it is open, and it draws what the owner reads. It
  can't confirm a T3 change without the finger, but it can show one change and have another signed. So
  the page is Trine's own, or a copy that the owner keeps.

| What ends it | Sign-in on the device | Connection |
|---|---|---|
| Sign out there, or a new owner password | ends | stays |
| Lockdown of another device | ends | stays |
| Disconnected, lockdown of this device, or a full lockdown | ends | ends |
| `agent-guard` with `revoke`, which is about agents | stays | stays |

Read [passkey.rs](../crates/engine/src/passkey.rs) for what is checked, [places.rs](../crates/engine/src/places.rs)
for pairing and sign-in, and [auth.rs](../crates/engine/src/auth.rs) for whom a token stands for. The facts
above have tests in the [engine](../crates/engine/src/tests/phone.rs), the [door](../crates/door/src/tests.rs)
and [from an agent's side](../crates/trine/tests/paired.rs).

### Apps on a connected device

Away from home an app has no address that a browser could open. So
[the page for connected devices shows it](access.md#your-apps-on-a-connected-device), and each request of the
app goes through the door that the page has open anyway.

- **The box is the browser's other half.** The page sends a path of the app, with the device's token. The
  [web server](../crates/web/src/window.rs) keeps the app's cookies, translates between the app's address and the
  window's, and follows the sign-in. Then the request takes the same path as one from any browser, with the
  same filter, limits and sessions. An app needs nothing in its file for this.
- **Two websites keep an app from the device's key.** All apps are shown at `phone_window`, and the key, the token
  and what Trine draws are at `phone_page`. A browser lets neither read the other. The window's own helper gets
  one thing from the page, a line on which it asks for paths of the app that is open. It can't name another app.
  The window has one app at a time and forgets it before the next, because a browser would mix up what they keep.
- **An app's programs stay on the device, with the page and not the window.** Relays are slow, and most of what an app
  loads is the same each time. [The page](../web/src/phone/kept.ts) keeps that for each app and gives it back,
  so the next app can't change it. It never runs there. All of it goes when the device is disconnected.
- **The web server vouches.** Whoever has the device is known, so Pocket ID gets a one-time code for that person and
  the app sees an ordinary sign-in. Only the web server may ask the engine for one, and it never passes it on:
  with it a device could make itself a passkey that outlasts the connection.
- **Losing the role or the device ends it within a second.** The rules go to the web server each second, and with them
  which device opens what. What isn't there any more loses its cookies and its open connections, also in apps that sign
  people in themselves.
- **Someone else's device is a place that decides nothing.** The owner connects it for a person. Its token stands for
  nobody who may look at or change anything, and the owner's password doesn't work there. Removing the person
  shuts it out.

The page has the window's address built in, because its own rules say which website it may show. `phone_window` tells the
box the same, so that Trine offers to connect the others' devices only when that is of use. The facts have tests in the
[web server](../crates/web/src/window/tests.rs), the [engine](../crates/engine/src/tests/phone.rs) and
[a browser](../web/phone.mjs).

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

### The address and the place for backups

These two are changes as well. So an agent can propose them, the owner needs no terminal, and both are on record.

- **Neither counts before it works.** Trine first opens the place, or waits until the web server answers at the new
  address. If that fails, or the box loses power meanwhile, the one before goes on.
- **What opens them stays private.** The owner types a storage's keys or the DuckDNS token in the private review.
  No agent can read them, and Trine cuts them out of what programs say.
- **Undo brings back the one before**, with its keys. Only the newest change to each can be undone.

`/etc/trine/config.toml` keeps [what no agent may even ask for](access.md#the-settings-file). Read
[settings.rs](../crates/engine/src/settings.rs) for the rules. [Its tests](../crates/engine/src/tests/settings.rs)
also kill the engine in the middle of both.

## Backups

`trine backup-to` names [the place](#the-address-and-the-place-for-backups): a drive, a folder on another disk, or
any address that restic knows. The first backup begins at once, so the owner sees whether it works.

- **A drive goes by the id of its filesystem**, as in `drive:1A2B-3C4D`, wherever it is plugged in. `drives`
  lists them, with what keeps one from being used. On Linux nobody may be signed in to open a drive, so Trine does
  it when it needs one. It never formats any, and refuses the disk that the box runs from.
- **A folder has to be on another disk** than the apps and the system. An unplugged disk leaves an empty
  folder behind, so this is how Trine tells.

No test opens a real drive yet. They read a list as Linux gives it, and use a simulated drive.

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

For retention against deletion through Trine, use `backup-to` with `--append-only` or
approve a time-limited `lock-backups` proposal. A time lock can be extended up to ten years
from today. During protection Trine skips pruning, blocks repository erasure and verifies
each new app snapshot by restoring it to a separate temporary location without booting it.
Check `recovery` for `verified_at`, missing copies and skipped apps. Plan for storage growth,
temporary space and bandwidth. This covers repository snapshots. Local undo copies still age
out. Use independent storage permissions or retention for protection against direct deletion
by a server administrator. A restored server keeps both, as they were at the last backup.

Status has a problem when nothing, or one app, wasn't backed up for two days, or the check failed.

A place that doesn't answer is said in the change while Trine tries again: for 20 seconds when it opens
the backup, for 5 minutes while an app is sent. Then the backup ends there, without stopping the other
apps for a copy that has nowhere to go, and starts again within 4 hours.

Trine makes the password of the backup. The dashboard shows it to the owner and asks them to keep it
elsewhere until they say they did. Without it nothing can be read back.

A copy in the backup is restored like one on the box. On a new box, `trine restore-box TO --owner`
asks for what opens the place and for the backup password. It brings every app back, with those that
provide something first, and later backups go on there.
What was paired, the address, the history of changes and the owner's password aren't in the backup.

Restic runs with the lowest priority. The password reaches it through a pipe.

## Shared folders

An app's `data` is its own. What several apps should see, or what is on a drive already, goes in
`[folders]` of each app's file. The [guide](../plugin/skills/trine/references/folders.md) says how.

- **One on this server is a disk of its own**, as an app's data is. So it can't fill the disks of apps, and its
  room is promised before it is made. The name is all that ties apps to it, so it stays when they go.
- **One on a drive is a folder at the drive's top.** An app that may write could put a link in the place of a
  folder further down, and the next app would get whatever that leads to.
- **Everything in there is open to each app that has it.** Each app runs as another user of the host, so Trine opens
  what it finds to all of them, and the guest's [kernel](../kernel/folders.patch) does so for new files. What an app
  may do is up to how it gets the folder: an app without `write` gets it read-only. Trine never follows a link in there.
- **The owner agrees** to each folder that an app gets, and to an app that may write where it could only read.

In the backup a folder is a list of files, not an image of its disk. It is sent while apps use it, so nothing has
to stop for a big one. A database in there could be copied halfway, which is why those belong in `data`. A restore
fetches beside the folder first, then moves in what is missing, one name at a time and never in place of something.
Nobody can tell which app's version is right, and this way it can't make anything worse. Folders on a drive aren't
in the backup, because the drive may be bigger than the place for backups, or be that very drive.

The [engine](../crates/engine/src/folders.rs) decides and the [host](../crates/host/src/folders.rs) makes, opens and
fills them.

## When restarting doesn't help

Trine restarts apps by itself, without AI. When that isn't enough, it can start the owner's own
agent on the box. This is off until the owner turns it on in [the settings file](access.md#the-settings-file):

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
| `claude` | `claude -p` with `--tools ""`, `--strict-mcp-config` with `trine woken-tools`, `--allowedTools mcp__trine`, `--permission-mode dontAsk` |
| `opencode` | `opencode run --agent trine-wake`, in version 1 with `--pure` and in 2 with `--standalone`: an agent that denies everything but `trine_*` |
| `pi` | `pi -p --no-extensions --tools 'mcp__trine__*'`, with an extension that adds `trine woken-tools` |
| `command` | The program as written, with the prompt as its last argument. What it may do is its own affair |

The first three get Trine's commands as tools and nothing else: no shell, no files. That is the one place where
Trine speaks MCP, because it is how these programs take tools. So whatever an app writes in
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
layer, and only the folders in `data` are kept. [Shared folders](#shared-folders) are shares of the host (virtiofs)
in a VM and bind mounts in a container. Services share one loopback, and find each other by
name.

There is no network card. Names that the app may reach get an address on the guest's loopback, where
the guest forwards each connection over vsock to the proxy on the host. The proxy checks the name
against the app's list, resolves it itself, and refuses private addresses. An approved `uses` link
also answers the provider's public web name, and sends that traffic to the same shared socket.

**Devices at home.** An app file lists the devices that the app may reach, each with a port, and the
ports where devices find the app at the server's own address. Both take TCP and UDP, and go through
the same proxy.

- *To a device.* Its address is one of loopback inside the app, so the app uses it as it is. Any other
  address fails at once. The proxy checks the list again, and refuses public addresses and the server's own.
- *From a device.* The proxy listens at the server's address at home, and hangs up on callers from
  anywhere else. The app sees the address of each device. When the server gets another address, the
  proxy moves there within ten seconds.
- *A port that is taken.* An app doesn't start while another program has one of its ports at home, and
  Trine says which. If it happens later, `status` says so and the proxy keeps trying.
- *What doesn't get through.* Broadcasts, multicast such as mDNS, and IPv6. On a Mac, ports below 1024.

The server's own firewall has to let these ports in. [`inside.rs`](../crates/core/src/inside.rs) is the
part in the app, in a VM and in a container, and [`home.rs`](../crates/host/src/home.rs) the one in the proxy.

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

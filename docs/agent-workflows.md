# Running a personal cloud through an agent

An owner should be able to say “Install my feed reader, keep it private and tell me how to
sign in” and later ask a different agent “What changed yesterday?” The server holds the history
and enforces the rules. The dashboard gives the owner another way to see and control the work.

Design each administration task for an agent first. It works through the command `trine`, and the
[plugin](../plugin/README.md) or `trine --help` tells it how. It should be able to find the command, explain its
effects, carry it out with the required consent and verify the result. The [engine's rules](design.md#what-an-agent-may-do)
are the same for every agent. The agent never needs host root
access to operate Trine.

## What works today

After the owner [connects an agent](../README.md#connect-an-agent), it starts with `trine status`. `trine guide`
gives the main workflow and lists all guides, such as `app-files` for authoring and `fixing` for a repair.
The names below are commands: `restore-drill` is `trine restore-drill`.

| What the owner asks | What the agent does | How to check the outcome |
| --- | --- | --- |
| “What kind of server is this?” | Run `readiness` and read `guide readiness`. Report the selected runtime, isolation, free disk and copy format. | On a [container host](containers.md), explain the shared kernel and check free space before a restore. A simulated result says nothing about hardware. |
| “Can you run this GitHub project?” | Read `projects`. Inspect the release and deployment files with `github-project`, check each image, write the file and preview it. | Explain compatibility and risk. Stop at preview for a feasibility question. |
| “Install a feed reader.” | Use a matching `catalog` file or write one from upstream deployment docs. Preview it and explain outbound access. Run `apply` with the file and a reason. | Check `app`, give the address and first sign-in steps. A healthy server alone cannot prove the owner can sign in. |
| “Send mail through my provider.” | Declare a typed secret, preview the reach and submit once. Give the owner the change link for private input. | Resume with `wait`. Check the secret's presence and configuration. Report delivery separately if unverified. |
| “Fix the recipes page.” | Read `status`, `app`, `logs` and `changes`. Let an automatic restart finish. Preview only the repair the evidence supports. | Recheck health and recent logs. Report a rolled-back update as an unsuccessful update even if service returned. |
| “Back everything up to the drive I plugged in.” | Run `drives`, then `backup-to` with that drive's `drive:ID`. For a storage address, the owner types its keys in the private review. Trine makes the first backup by itself. | Follow that `backup` in `changes`. Read `recovery` for skipped apps. Ask the owner to keep the backup password elsewhere. |
| “Let everyone at home open the apps.” | Have the owner add a name at duckdns.org. Propose `address` with it. They type the token in the private review, never in chat. | Read `address` in `status`, and have someone open an app at home. A router can [hide the name](access.md#an-address-for-your-home). |
| “Show the films on that drive in Jellyfin.” | Run `drives` for its id. Add the folder to `[folders]` in the app's file, to read only, and preview it. The owner decides. | Have them find a film in the app. Say that a folder on a drive isn't in the backup. |
| “Someone deleted our holiday photos.” | Read `folders` in `status --json` for a copy from before. Preview `restore folder:photos ID/Holidays` and name what comes back. | Have them look in the app. Only files that were missing come back. |
| “Undo yesterday’s update.” | Find the app's latest eligible change. Read `change 7`, then run `undo 7 --preview`. Explain which later writes would be lost. | Run `undo` with a reason if requested. Verify version, data and reach. For a specific saved copy use `restore` with its copy ID. |
| “Change the image or remote backup limit.” | Read `readiness.storage.image_quota` or [`storage.backup`](backup-vault.md). Run `storage-quota images EXPECTED_MIB LIMIT_MIB --preview`, or `vault`, with the limit you observed and the one you propose. Then give a reason instead of `--preview`. | Wait for private owner approval, check `change` and re-read capacity. Images grow in 128 MiB steps on Linux. A vault can also shrink within the server's allowed range. |
| “Which disk is full?” | Read `status`, `readiness.storage` and `readiness.apps`. Compare the app filesystem, scratch limits, image cache, captured logs, local copies and backup destination. | Explain the [affected limit](containers.md#shared-storage). Check `recovery` for skips and retain the last good copy. Verify both free space and app health after a repair. |
| “Could I recover after losing this disk?” | Inspect `status.backup`, skipped apps and each app's copies. Run `backup` if needed. Only record `kept-backup-password` on the owner's word. | Check the last good copy for each app. Use `restore-drill` to test reading a copy in isolation. Use `restore-box` for the complete recovery rehearsal on a fresh server. |
| “Let me ask you from the Claude app on my phone.” | Propose `pair` without a name. The owner approves it in Trine and chooses the app there, which opens with a message to send. They can also do that without you, on Trine's first page. | Check `agents` for the app. In that chat the agent has the `trine` command and starts with what `join` printed. See [From the Claude, ChatGPT or Grok app](access.md#from-the-claude-chatgpt-or-grok-app). |
| “Let my laptop in. I lost the old one.” | Check `agents`, propose `pair` and have the owner run `trine join CODE` privately on the new computer. Propose `shut-out` for the lost device. | Check the resulting list and the new client's identity. A revoked device must lose access on its next request. |
| “Give Sam a sign-in.” | Read `people`. Preview `invite` with their short name and role, and say what they could open. Give the owner the page to decide on. Only they see the link. `set-role` and `remove-person` work the same way. | Read `people` again. `ready` is true once Sam has made a passkey. Say that an app of its own may keep someone in after `remove-person`. |
| “Take this app down.” | Distinguish `stop`, `remove` with retained data and permanent `erase`. Ask which copies to keep when the intent is unclear. | Verify the retained or removed state and what remains in the backup. Never infer permission to erase backups from removal. |

Every change takes `--preview` instead of `--why`. That creates no change. When a proposal is interrupted, look
for its ID in `changes` or `status`, inspect `change` and follow it with `wait` before considering a retry.
A rejected change ends that request.

### Where a person is needed

- The owner sets up access and signs in privately. Browser sessions and refresh requests are
  specific to the dashboard. Trine knows agents by their user on the server or by pairing.
- Check [the tier and required decision](design.md#what-an-agent-may-do) in `preview.review`.
  For what can be undone, the agent asks in the chat and passes the answer on with `trine approve ID --digest D`.
  The engine can't see who gave it, so it never takes one for what only the owner may decide.
- Owners enter and view secrets privately. Never request or relay passwords, pairing codes or authenticator
  codes in chat. A woken agent cannot approve a change.
- When sharing a localhost link, say where to open it. Use the server itself or run
  `trine connect` on a computer paired with a code. A cloud key or a chat lets an agent reach the
  server but cannot open a dashboard for the owner's browser.

### How we check this

[Browser flows](../web/flows.mjs) compare the operations and fields they exercise with the
help of the commands. [Scripted journeys](../tests/trials/journeys.py) run the real commands
against simulated servers and verify outcomes, including recovery through restic. The
[pairing tests](../crates/trine/tests/paired.rs) run a local relay. Use
[signed-in trials](../CONTRIBUTING.md#agent-trials) to check the model's own choices, including
owner prompts and paired access. [App checks](../apps/checks) cover the actual images.
Each answers a different question.

## Owner requests and operating guides

Ask for the outcome in everyday language. An agent can use the [setup guide](../plugin/skills/trine-setup/SKILL.md)
before it can reach the box. Once connected, `trine guide` lists each operator guide and
each catalog app. Read `app-miniflux`, for example, when testing a feed reader. Each app guide names
the exact catalog images, startup dependencies, storage and outbound destinations. Match those to
the installed file before using the advice.

| What the owner wants | Guide topic | What a useful answer establishes |
| --- | --- | --- |
| “Will my old laptop work for this?” | `readiness` | Platform, virtualization, RAM, disk headroom, and whether sleep or power loss will interrupt service. |
| “Just set up Trine on my AWS.” “I don't need that server any more.” | `cloud` | At any provider: what the server needs, its monthly cost, the owner's yes, and later that nothing is left that costs money. |
| “Connect my new computer.” | `connectivity` | The authenticated server and agent identity, a working call through the intended connection, and how to revoke it. |
| “Let someone check on things while I'm away.” | `delegation` | What the device can read, the app it may restart, and when that permission ends. |
| “Install an app and keep it private.” | `deployment` | Storage, network access, the private address, first sign-in and a way back. |
| “The page loads. Will my phone actually sync?” | `verification` | Separate server health, device reachability, login and a real round trip of a disposable item. |
| “Move my photos here.” | `migration` | Source versions, a supported export, a small rehearsal, counts and an agreed point to switch or go back. |
| “Share recipes with my family.” | `people` | Who has a sign-in, what each role opens, and an address that works on their phones, or their devices connected. A role gives nobody the dashboard. |
| “I lost a device or password.” | `secrets` | Revoke lost access, use private recovery and rotate credentials at both ends of each integration. |
| “Back it up and tell me if we miss a night.” | `backups` | A fresh repository copy per app, an age target, skipped apps and private custody of the recovery password. |
| “I deleted something. Can I get it back?” | `recovery` | The right point in time, later writes at risk and whether to undo, restore an app or rebuild a server. |
| “Is anything exposed?” | `security` | Device grants, network reach, image sources and which vendor advisories still need checking. |
| “Keep my recipe app private. Is it still protected?” | `gateway` | Confirm access rules, login controls, observed versions and a working private route. |
| “Is this a flood? Keep my other apps working.” | `protection` | Recent pressure, possible causes, a targeted response, its effect on other users and when it ends. |
| “Why is it slow, and when will space run out?” | `monitoring` | Measured host and guest usage over time, gaps in observations and practical headroom. |
| “My recipes disappeared.” | `incidents` | What failed, when it began, which repairs already ran and whether the original task works again. |
| “Keep everything up to date.” | `updates` | Catalog differences, migration risks, backup coverage, an ordered change plan and a stop after any rollback. |
| “Did the last agent finish that?” | `coordination` | The original request and change, current revision, pending approvals and what can be resumed safely. |
| “Do that after everyone goes to bed.” | `maintenance` | Approved work, time zone, exact start window, whether the work ran, and the resulting change ID. |
| “Uninstall it for now.” | `retirement` | Which apps depend on it, what data and copies remain, how to undo it and which deletions need separate consent. |

## Operating rules

**Projects outside the catalog.** The [projects guide](../plugin/skills/trine/references/projects.md)
works without an app-specific guide. `github-project` makes unauthenticated reads from
`api.github.com` on the agent's computer. `check-image` asks the server for its architecture, then
reads public registry metadata there too. Both need outbound access, and trust that
computer's certificates. A bundle named by `SSL_CERT_FILE`, as behind a company proxy, counts too.
Keep credentials and server data out of these queries. Neither installs or runs repository
code. A custom file goes through the same preview, approval, verification and rollback as
a catalog install. Use the installed file for subsequent repairs.

**How to avoid duplicate work.** Read the app's `revision` before editing. A restart preserves the
revision so the preceding change can still be undone. On a change, supply `--expected-revision`
for an app (zero for a new install) and a unique `--request-id` of 1–96 letters, digits, dots, dashes
or underscores. Omit both on preview. Retry the identical action, reason and revision with the same
ID. Trine records the original change and retry key together. The same authenticated place can
retrieve that change across clients. It cannot replay a one-time secret. A changed request or stale
revision requires a new review. An approval also checks the revision.

**Permission boundaries.** `permissions` reports the authenticated identity and grants. `delegate`
uses a place from `agents`. All clients using that device key or OS account share its grant.
`read_only` permits inspecting all apps, change records and redacted logs. `restart` permits
restarting one app. `operate` also permits starting and stopping it. Both return to read-only
at `expires` (UTC Unix seconds). `normal` restores the usual
agent policy. Restricting access cancels pending work from the place. Already running work
can finish. Use `shut-out` to end access. Changing grants, scheduling, confirming a task,
setting backup age alerts and testing a restore require the owner's private decision.

**Checking the host.** On Linux, `readiness` checks whether the app runners have permission to
use the KVM device. Boot an app to verify that virtualization works. When backups go to a folder,
`backup_on_server_disk` flags one on the system or app filesystem, which is also what an unplugged
disk leaves behind. Another filesystem can still share a physical disk, and `drives` says so. Both
`readiness` checks return `null` in simulation.

**What a check proves.** `verify-app` checks the recorded services and configured HTTP health
route. After the owner performs an app-specific test, `confirm-check` records their private
confirmation for that revision. `recovery` inventories repository copies, including removed apps.
For a named app it shows the twelve newest points and their latest completed drills. A
`restore-drill` fetches the selected copy to separate storage, compares the saved app record,
checks that data was recovered and discards the test copy. It never boots the test data or
changes live routing. A register of successful reads cannot prove that a family photo opens.

**How unattended work runs.** `update-plan` compares installed images with the bundled catalog.
It highlights repository changes, major versions and storage changes. Read upstream release
notes and review changes against the local file. `dependencies` lists startup order and links.
`security-review` reports recorded digests and reach. It cannot certify image provenance or
tell whether a digest has a published vulnerability.

`schedule` accepts `start` and `end` in UTC Unix seconds. Each approval permits one start within a
window of at most 24 hours. The task may finish later. Overlapping windows are refused.

| Task | Other arguments | What happens |
| --- | --- | --- |
| `restart` | `app` | Restarts one wanted app at its approved revision. |
| `backup` | None | Copies the whole box, briefly stopping each app. The nightly backup continues. |
| `update` | `app`, `image` | Requires a backup of this revision. Only an exact newer main catalog patch on the same major and minor release is eligible. The engine preserves settings and other services. |
| `cancel` | `window` | Cancels one pending schedule by its change ID. Omit start and end. |

The engine checks the grant, window and revision again and records the child change atomically
with consuming the window. It skips stale or missed work. Check `maintenance` for the outcome.
`monitoring` records health, disk and memory every five minutes (three seconds in simulation),
keeps up to 2,016 samples for at most a week and returns 48 at a time. Use `before` to page back.
`recovery-target` sets the maximum age of an app's backup in hours. Zero clears the alert.
`notifications` returns problems, waiting approvals, failures among the last 100 changes and
maintenance results. For automatic delivery, see [alerts](alerts.md). A backup age alert
never changes the backup schedule.

## Standing instructions and recovery

Read the guide [operations](../plugin/skills/trine/references/operations.md). These actions
use the ordinary preview and private owner decision path. Verify outcomes using a new agent
session whenever possible.

| Owner request | Commands | What to verify |
| --- | --- | --- |
| “Who can use my photos? Are they safe?” | `objectives`, `gateway`, `objective` | Check the installed revision, named users, fresh enforcement, maximum backup age and last successful drill. |
| “Recover on a new server.” | `recovery-kit`, `export-kit`, `restore-isolated`, `confirm-check`, `reconnect` | Have the owner open a known original before reconnecting that revision. See [replacement recovery](operations.md). |
| “Maintain this app for a month.” | `maintenance`, `recurring`, `change` | Check actual child results and the next opening or stop reason. A permitted task still needs a [bounded plan](recurring.md). |
| “Tell me when it breaks.” | `notifications`, `alerts`, `observe status`, `observe check` | Verify local receipt, acknowledgment and recovery. The observer runs on the paired second computer. |
| “Let me approve from my phone.” Or from a tablet, or from my computer at work. | `agents`, `pair NAME --phone` | `--phone` is for any device that the owner opens Trine on themselves. Without it, `pair NAME` lets in the agents on a computer. The owner approves this one in the dashboard, where Trine shows them a picture to scan and a code to type. It asks for no password there, so the code is for them alone. Check `agents` for the device, then pass on `phone_link` when a private change waits. See [From a connected device](access.md#from-a-connected-device). |
| “Let my partner open our recipes on their phone when they're out.” | `people`, `invite` if they aren't there, `pair NAME --phone --person sam` | `phones` is true in `people`, or the owner has to [set up the second website](access.md#your-apps-on-a-connected-device) first. The role opens the app. Afterwards `agents` lists the device as that person's. |
| “Let me try Trine here first.” | The installer with `try`, later `remove --all` | The [guide](../plugin/skills/trine-setup/references/try.md) says what the session needs. Ask when they are done whether to delete it all, and delete after their yes. |
| “I lost my phone.” | `agents`, then `shut-out` for that phone, or `emergency lockdown DEVICE` if someone may have used it | Give the owner the dashboard `link`, because `phone_link` opens on the phone they lost. Check that it is gone from `agents`, and what a lockdown cancelled. Keep [owner recovery](emergency.md) private. |

## Protection

Start with the guide [protection](../plugin/skills/trine/references/protection.md) and the
`protection` report. The report includes the server clock, backup policy and app rules.
Preview each change and explain the scope and recovery path. Changes to these controls require
private owner approval. Recheck the recorded change and the effective rule afterward.

| Owner request | Agent workflow |
| --- | --- |
| “Pause my agents.” | `agent-guard` with `review` requires private approval of every change. `frozen` blocks agent writes except proposals for a new guard. `revoke` also disconnects agents and invalidates pairing codes. A guard change cancels waiting agent proposals and pending agent schedules. Running work may finish. `normal` restores ordinary grants. |
| “Stop that app reaching more places.” | `firewall` with `locked` prevents expanding destinations and service links. `allowlist` forbids unrestricted HTTPS. `offline` requires no outbound or shared services. First narrow a conflicting file. `manifest` removes the ceiling. These checks apply to restore and undo as well as file changes. |
| “I think an app was compromised.” | Inspect `security-review`, `changes`, `traffic` and `recovery`. `quarantine` stops the app and prevents restart until the owner approves a new firewall policy. It preserves data. Review a recovery point and rotate affected credentials before returning the app to service. |
| “Close access for tonight.” | `web-access` with `closed` blocks new requests until a separate change. `configured` restores the existing route. `temporary` opens that route until `until`, then closes it. Existing streams continue. There is no new login, invitation, router rule or public link. |
| “Can anyone delete my backup?” | Read `protection.backups` and `recovery`. Preview `lock-backups` with an absolute expiry. A lock covers every repository snapshot, including new ones. Check space and read-back results. The owner cannot shorten a lock through Trine. Direct access to the repository remains a separate risk. |
| “Keep tags from moving under me.” | `image-policy` with `pinned` requires a digest for new or changed images, including fetching a tag again. `review` also requires private owner approval of image changes. Existing images keep running. `standard` restores ordinary approval rules. |

### Web gateway

For a request such as “Limit sign-in attempts on my family photos,”
read the guide [gateway](../plugin/skills/trine/references/gateway.md), then run `gateway`.
Use `web-policy` to propose one section and `block-ip` for temporary source blocks.
Check the owner's route and client needs before proposing any restriction. The owner approves
each change privately. Check both `gateway` and `protection` afterwards.
[Gateway operations](gateway.md) covers evidence, prerequisites, automatic limits and
diagnostics. The [request filter](request-filter.md) guide explains its controls in detail.
Who gets into an app is in its file. See [people](people.md).

A healthy guest can still be inaccessible. If an owner reports HTTP 503, compare the
gateway's observed versions and required files with the approved policy. Report missing
data and help restore it. Get a fresh decision before weakening a rule to reopen access.
Use `protection` for the backup target and the last drill on the latest copy. Check
`recovery` for more detail. Rehearsing the owner's actual task is a separate step.

### Recognizing overload

`traffic` shows the latest sample, rules, alerts and up to 30 completed windows in memory.
Filter by app for its counts. The web service exchanges counters and rules about once a second
over the local engine socket. It counts distinct peers up to 512 per window. A reverse proxy
can hide many clients behind one address. Request paths, headers, bodies and IP addresses
stay out of the report. VM outbound counters start over when the proxy restarts.

Trine flags a possible flood at 1,000 requests in a ten-second window, or at 100 requests
when slow responses and server errors together reach 25% of requests. They can overlap.
A peak of 360 concurrent connections also triggers a server alert. `status` and
`notifications` carry the alert for five minutes. Look at recent windows, sample freshness,
health and `monitoring` before suggesting action. Its disk trend extrapolates one to four
hours of observed net growth. Replacements and size changes break the estimate.

With a [host agent](design.md#when-restarting-doesnt-help) configured, the owner can enable
`traffic-watch` per app. Three consecutive high-pressure windows can trigger a read-only
investigation. A traffic run can incur model charges and share observations with the model
provider. Trine allows one such run per hour across the server within the six-run daily budget.
The investigation token can report findings and cannot approve or apply changes. Disable
the watch with `trine traffic-watch APP false`. Ordinary local measurement continues.

For relief, propose `rate-limit` with an app, a shared budget per second and an expiry
within 24 hours. Use the server's UTC Unix seconds. Extra requests get HTTP 429. Set both
numbers to zero to clear the limit. Confirm that another app remains reachable. A local
limit cannot relieve a saturated upstream link. Counts alone cannot prove a DDoS attack.

### Checking an image before deployment

`github-project` reports available publisher, fork, archive, license and last push metadata on
the initial release lookup. `inspect-image` runs on the agent's computer. Install trusted
[Trivy](https://trivy.dev/) and [Cosign](https://docs.sigstore.dev/cosign/system_config/installation/)
binaries on its PATH for the checks you need. No scanner is installed by Trine. Allow space
for layer downloads and the Trivy database under that user's cache directory. A first scan
needs a database download before it can finish.

Use a public `registry/repository:tag` on Docker Hub, GHCR, Quay or GitLab.com. Pass a digest
with the tag for an installed version. `inventory` reads packages and `advisories` checks
known vulnerabilities. It answers in pages of 50. Follow `next_offset` with `--offset`. `signature` checks the expected
GitHub Actions workflow identity and issuer with Cosign, including the signed index when
the tag resolves to one. Obtain the exact workflow and ref from a trusted release process.
Compare the selected platform digest with the deployment. An absent scanner, unsupported
signer or failed check is inconclusive. It starts no image.

## Where an agent still needs help

- The owner installs the host software, pairs computers, connects devices and enters private credentials.
- App-specific sign-in, imports, exports and data checks may require the app's own client.
  Test a migration on a separate target before switching real users. A Compose file carries
  service configuration alone.
- A connected device opens the apps' own pages from anywhere once its page has [a second
  website](access.md#your-apps-on-a-connected-device). The owner sets that up. An app's own phone app needs another
  [working route](access.md) outside the home network.
- Use an independent observer for whole-host outages and an external notification channel for alerts
  while the box is offline.
- For a total loss use `restore-isolated` with private owner input. The original `restore-box`
  path may resume external jobs immediately. Re-establish account access, device grants and
  backup configuration separately.

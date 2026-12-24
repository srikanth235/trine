# Running a personal cloud through an agent

An owner should be able to say “Install my feed reader, keep it private and tell me how to
sign in” and later ask a different agent “What changed yesterday?” The server holds the history
and enforces the rules. The dashboard gives the owner another way to see and control the work.

Design each administration task for MCP first. A client should be able to discover the operation,
explain its effects, carry it out with the required consent and verify the result. Keep the same
[engine rules](design.md#what-an-agent-may-do) across clients. The agent never needs host root
access to operate Trine.

## What works today

After the owner [connects an agent](../README.md#connect-an-agent), start with `status`. Clients
without skill support can call `guide` with topic `overview`, `app_files` or `fixing`.

| What the owner asks | What the agent does over MCP | How to check the outcome |
| --- | --- | --- |
| “Install a feed reader.” | Look up `catalog`, get the named file, `preview` it and explain outbound access. Call `apply` with the file and a reason. | Check `app`, give the address and first sign-in steps. A healthy server alone cannot prove the owner can sign in. |
| “Send mail through my provider.” | Declare a typed secret, preview the reach and submit once. Give the owner the change link for private input. | Resume with `wait`. Check the secret's presence and configuration. Report delivery separately if unverified. |
| “Fix the recipes page.” | Read `status`, `app`, `logs` and `changes`. Let an automatic restart finish. Preview only the repair the evidence supports. | Recheck health and recent logs. Report a rolled-back update as an unsuccessful update even if service returned. |
| “Undo yesterday’s update.” | Find the app's latest eligible change. Read `change`, then call `preview` with `{"do":"undo","id":7}` for change 7. Explain which later writes would be lost. | Call `undo` if requested. Verify version, data and reach. For a specific saved copy use `restore` with its copy ID. |
| “Could I recover after losing this disk?” | Inspect `status.backup`, skipped apps and each app's copies. Run `backup` if needed. Only record `kept_backup_password` on the owner's word. | Check the last good copy for each app. A recovery test uses `restore_box` on a fresh server and a password supplied privately by the owner. |
| “Let my laptop in. I lost the old one.” | Check `agents`, request `pair`, then use the single-use code with `join` on the new computer. Propose `shut_out` for the lost device. | Check the resulting list and the new client's identity. A revoked device must lose access on its next request. |
| “Take this app down.” | Distinguish `stop`, `remove` with retained data and permanent `erase`. Ask which copies to keep when the intent is unclear. | Verify the retained or removed state and what remains in the backup. Never infer permission to erase backups from removal. |

Preview takes the action name as `do` and its usual fields without `why`. Passing just `file`
previews an apply. Preview creates no change. When a proposal is interrupted, look for its ID in
`changes` or `status.waiting`, inspect `change` and follow it with `wait` before considering a retry.
A rejected change ends that request.

### Where a person is needed

- The owner sets up access and signs in privately. Browser sessions and refresh requests are
  specific to the dashboard. Agents authenticate through the socket or pairing.
- Enable `--approve` only in a client that asks the owner on **each** call. Use Trine's exact
  approval text. An auto-allow rule can answer for the owner. For mandatory independent review
  choose [dashboard-only approval](../README.md#connect-an-agent).
- Typed credentials stay out of the model's input. For a generated password, offer the private
  link. Only propose disclosure in chat at the owner's explicit request. The model provider
  would receive the value. Cloud agents cannot approve disclosure or erasure. Unattended agents
  cannot approve changes.
- A localhost link works on the server or a computer running `trine connect`. Check where the
  owner will open the link before saying they can reach it.

### How we check this

[Browser flows](../web/flows.mjs) compare the operations and fields they exercise with the
advertised MCP tools. [Scripted journeys](../tests/trials/mcp.py) drive the real MCP process
against simulated servers and verify outcomes, including recovery through restic. The
[pairing tests](../crates/trine/tests/paired.rs) run a local relay. The
[Codex client test](../tests/trials/codex.py) checks MCP registration and execution. Use
[signed-in trials](../CONTRIBUTING.md#agent-trials) to check the model's own choices, including
owner prompts and paired access. [App checks](../apps/checks) cover the actual images.
Each answers a different question.

## Proposed next steps

These are product proposals. They describe work beyond the current tools.

1. **Make the first installation usable from the owner's device.** Have the agent check pairing,
   effective permissions, disk space and whether the owner can open the returned address. Offer
   an expiring private sign-in or secret-entry link that works from a paired device. Verify with a
   phone and a server on different networks, keeping passwords out of chat and history.
2. **Make retries safe across sessions.** Accept a client request ID and an expected app revision.
   Return the original change on a retry. If another agent changed the app, show a fresh comparison
   before applying. Test a lost reply during restore and two agents updating the same file.
3. **Give owners narrower delegation.** Let an owner grant a particular agent read-only access,
   or restart rights for one app until a deadline. Show the effective grant in `status` and enforce
   it in the engine. Revocation must also cover queued work.
4. **Prove recovery before a disk fails.** Guide backup destination setup and run a restore drill
   in isolation. Report the newest verified data per app, any skipped apps and what would be lost.
   A drill must leave the live app, its routing and its backup unchanged.
5. **Close the maintenance loop.** Give an agent a reviewable list of available updates,
   dependencies, data migrations and expected downtime. Let the owner choose a window and a
   notification channel. Stop a batch after a failed health check and report exactly which
   versions still run. Keep the engine able to supervise apps while the agent is offline.

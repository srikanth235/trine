# Recover after damage or disk loss

**When** — Corruption, a destructive mistake, a failed migration or a lost machine.

## Inspect

Identify the first bad write, the affected apps and whether current data is still accessible. Check `recovery`, `app` and `changes`. Choose the newest known-good copy before the incident. Explain later writes and settings that would be lost.

## Act within the request

Preview `undo` for the latest eligible change or `restore` for an exact copy ID. For a rehearsal run `restore_drill` instead. Read `guide` topic `operations`. On a fresh replacement use `restore_isolated` with the owner’s private backup password. Do not resume external jobs until duplicate deliveries are ruled out.

## Verify and hand off

Verify the restored release and actual data with the owner. A storage drill checks recovery of bytes without booting the app. Test semantic recovery separately. Re-establish owner access, device pairing and backup destination on a replacement. Old history, login and pairings do not travel with app backups.

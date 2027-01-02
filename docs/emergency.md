# Recover access after losing a device

Keep a route to the server that still works if your phone, assistant and dashboard
session are all gone. Arrange a private administrator console or trusted SSH access
from a spare computer. Test it without using the phone. Prepare the one-time key
below while you can sign in.

This procedure needs a running Trine engine and its original database. Keep a
separate recovery kit, backup password and copy of your data for a failed disk or
replacement server. Store each credential privately. An agent can review access
and propose a lockdown without knowing the recovery key.

## Prepare and check an offline key

1. At a private terminal on the server run `trine emergency prepare --owner`.
   Alternatively, let your agent propose `emergency` with `mode` set to `prepare`
   and approve it privately. Trine shows the key once, only to the owner.
2. Save it away from the server and the device you might lose. Anyone with this
   key and administrator access to the server can reset the dashboard password.
   Keep the key out of chat, logs, shell arguments and screenshots. If you miss
   the result or suspect a leak, prepare another key to invalidate the first.
3. From your independent console, run `sudo trine recover-owner drill`. Type the
   key into the hidden prompt. This records the time of a successful check
   and leaves the key usable. Check `trine emergency-status --owner` for
   `key_ready` and `key_checked_at`. A prepared key alone gives no evidence
   that you can still retrieve it.

## If you can still sign in

Inspect `trine agents --owner` and `trine emergency-status --owner` from a trusted
terminal. If nobody can have used the lost device, disconnecting it is enough. It ends
that device's access at once and leaves everything else as it is. A phone, tablet or
computer that you [approve from](access.md#from-a-connected-device) is in that list too, like a
paired computer. This one is named `phone`.

```sh
trine shut-out phone --owner
```

If someone may have used it, lock down instead.

```sh
trine emergency lockdown phone --owner
```

The named pairing or cloud key loses access. Other connected agents retain read
access. If you cannot identify the device or multiple accounts are at risk, omit
the device name to disconnect **all** connected devices, paired computers, chats, cloud sessions
and local agents.

Either form freezes agent writes, signs you out of every dashboard and connected device,
invalidates open setup and pairing codes, rejects requests awaiting approval and
cancels queued and recurring maintenance. This includes jobs approved by the owner.
Existing work may finish. Apps and automatic backups keep running. Sign back in with
your current dashboard password. A device that is still connected asks for it too. If
someone else might know the password, use the offline recovery procedure too.

## If you need to replace the dashboard password

Use your independent terminal on the original server. Run the following command.

```sh
sudo trine recover-owner
```

Review the impact and type `recover`. Enter the offline key and your new dashboard
password at the hidden prompts. This consumes the key, replaces the password and
performs the full lockdown together. It requires neither the old password nor a
connected device. If the connection drops, try signing in with the new password before
retrying. After a successful reset, prepare and check a new offline key, and connect
your devices again.

## Check the outcome before reopening access

- Read `trine emergency-status --owner` and `trine agents --owner`. Confirm
  `agent-guard` is `frozen`, the lost pairing is absent and the recorded
  `last_lockdown` matches what you intended. Check the cancelled requests and
  jobs, then review any work that was already running.
- Check each affected app. Dashboard sign-out cannot revoke an app's own
  credentials, [people's sign-ins](people.md), VPN or SSH access. Revoke these
  separately where needed. Check for data changes and verify your backups.
- [Pair or connect a trusted device](access.md) and verify its identity. Review permissions.
  Use `trine agent-guard review --owner` to require private approval on agent
  changes, or `trine agent-guard normal --owner` when ready for the usual rules.
  To cut off agents and keep your connected devices, `trine agent-guard revoke --owner` is enough.
  Recreate only the maintenance plans you still want.

## What an agent can do

Read `emergency-status` and `agents`. The lists `waiting`, `queued_windows`,
`recurring` and `running` show up to 200 change IDs each. Inspect relevant
changes before recommending action. Preview the exact proposal. For a named
device that is `trine emergency lockdown phone --preview`.
Explain the impact, then give a brief reason with `--why` instead. The owner approves privately. If the lost device is the one they
approve from, give them the dashboard link: `phone_link` opens on that device. A
device paired again under the same name requires a fresh review. After a full
lockdown, the owner verifies the outcome independently.

On a disposable `trine dev` server, an agent can propose
`trine emergency drill`. With private approval, the engine exercises the recovery
transaction with a throwaway key and rolls it back. Inspect `last_drill` for the
simulated cancellations. Check the real offline key separately at the private
terminal. Never ask the owner to send it to the agent.

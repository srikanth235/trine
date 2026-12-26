# Alert delivery and a paired outage observer

A running Trine server can tell you when it needs attention. An observer on a
second computer can tell you when the server stops answering. Each uses its
own receiver and keeps its own record, so you can acknowledge an outage while
the server is offline. Both start disabled. No AI session has to stay open.

## Prepare a receiver you control

Run a local notification service that accepts HTTP POST on IPv4 loopback and
returns a 2xx response when it accepts an event. Have the service display the
alert or deliver it over a route you trust. For an outage observer, choose a
route that still works when the Trine server and its network are down.

The owner sets up the receiver privately on each machine. Put its URL on one
line in a regular file named `alerts.url`, without quotes. An example is
`http://127.0.0.1:8787/trine`. Use a port from 1024 to 65535 and a path
containing letters, digits, dots, underscores, hyphens and slashes. Trine
accepts only the literal address `127.0.0.1`. It uses no DNS, proxy, credentials,
query parameters or redirects.

| Machine | File | Owner |
| --- | --- | --- |
| Server | `/etc/trine/alerts.url` beside `config.toml` | root |
| Second computer | `~/.config/trine/alerts.url` beside the pairing key | The paired user |

Set mode 0600 on each file. Avoid symlinks. The second computer uses
`$XDG_CONFIG_HOME/trine` when set. Keep the directory writable only by its
owner. Use a trusted receiver on a trusted machine. A process that takes over
the same loopback address could also accept notices. Keep the URL, any
downstream notification credentials and the device key out of chat.

## Turn on server alerts with your agent

1. Ask the agent to read `notifications` and confirm `alerts.configured`.
   Preview a delivery test with `{"do":"alerts","mode":"test"}`. The agent
   calls `alerts` with `mode` set to `test` and a short `why`. Approve privately.
   A completed change means the test is queued.
2. Read `notifications` again. Wait for `alerts.test.delivered_at` and
   `alerts.tested`. A 2xx receipt proves acceptance by your local service.
   Check the message on your intended device as well. If the test fails, check
   the receiver and run a new test.
3. Preview and request `alerts` with `mode` set to `enable`. Approve privately
   and check `alerts.enabled`. Automatic delivery is pinned to the tested URL.
4. When an alert arrives, inspect `notifications`. Match the number to
   `alerts.incidents[].id` and check the current problems or waiting changes.
   To acknowledge incident 3, preview `{"do":"alerts","mode":"acknowledge","incident":3}`
   and request the matching change. Acknowledgment stops retries for the
   opening notice. The underlying problem still needs attention. A recovery
   notice follows when that group clears.
5. Use `mode` set to `disable` to stop automatic delivery and cancel pending
   notices. A request already in flight may arrive. To change receivers,
   disable delivery, update the file, repeat the test and enable it again.
   Check `destination_changed` if an enabled receiver stops getting messages.

The server groups active problems by app, groups server-wide problems
together, and groups pending decisions together. Alert configuration changes
do not trigger decision alerts themselves. Another problem in the same group
appears in `notifications` while that incident stays open. The next opening
after the group clears gets a new number. Historical failures remain available
in `notifications`. Clearing an alert condition, including by changing a rule,
does not prove the app's data or login works.

## Watch the server from another computer

Use an always-on computer you control. [Pair it](access.md) using `trine join`
as an ordinary user. A dedicated pairing with read-only access is sufficient.
Install the receiver on that computer and set up its own `alerts.url`.

Before setup, an agent can call `observer_status` on the second computer
without contacting the server or receiver. Check `paired_key_available` for
a readable, well-formed local pairing and `configured` for a valid private
receiver file. Neither field establishes reachability.

**A successful private `trine observe test` arms this device.** It authorizes
checks against that exact pairing and delivery to the tested receiver. An
agent can then run one due probe using `observer_check`. The test itself
checks delivery only. A running observer or scheduled command supplies
ongoing checks.

```sh
trine observe test
trine observe once
trine observe status
```

Confirm the local test arrived and `last_reachable` is true. Run
`trine observe` continuously under the paired account, or schedule
`trine observe once` every minute. An example user service on Linux follows.

```ini
[Unit]
Description=Watch my paired Trine server

[Service]
ExecStart=/usr/bin/trine observe
Restart=on-failure
RestartSec=30

[Install]
WantedBy=default.target
```

Save the unit as `~/.config/systemd/user/trine-observer.service`, check the
binary path, then run `systemctl --user daemon-reload` and
`systemctl --user enable --now trine-observer.service`. Ensure the user's
services stay running after logout if needed.

The observer reads the paired engine's change counter over iroh. It waits
30 seconds between checks, in addition to connection time. Two consecutive
failed probes open one incident. The first successful probe closes it.
Unreachable can also mean a relay problem, a revoked key or a problem with
the observer's own network. A successful probe confirms the paired route to
the engine. Check individual apps separately.

On the second computer, both MCP tools take no arguments. Read `ready` and
`probe_due` before calling `observer_check`. Within 30 seconds of the last
probe the tool reuses its result and returns `probe_performed` as false.
Check `last_checked`, `last_reachable` and `stale`. A missing result or one
over three minutes old is marked stale. A different pairing or receiver
blocks checks until the owner disables the old configuration and tests
the new one. Inspect `pairing_changed` and `destination_changed` to tell
which has changed. Setup, delivery tests, local acknowledgment and shutdown
are private device operations outside MCP. Anyone with shell access to that
account can use its key or modify the local files. Use a dedicated account
and keep access to its shell private. Local status and acknowledgment also
work during an outage.

```sh
trine observe status
trine observe acknowledge 1
```

Stop any scheduled job or user service before running `trine observe disable`.
The server's alert settings and the observer's settings are independent.
Run a new local test before restarting a disabled observer or changing
the pairing or destination. Keep the private
`observer.json` file beside the device key so the observer remembers incidents.

## Receipts and retries

A receiver gets a small JSON object like the following. No app names, log
lines, problem descriptions, account names or credentials are included.

```json
{"source":"observer","event":"opened","incident":1,"at":1750000000,"id":"97bf4f74512242d5aa0117b722691b1e"}
```

The source is `server` or `observer`. The event is `test`, `opened` or
`recovered`. Tests have a null incident. Times are Unix seconds. Deduplicate
by the event's `id`, also sent in the `Idempotency-Key` header. A crash after
the receiver accepts a request and before Trine records its receipt can
cause a retry with the same ID.

Each POST has a two-second deadline. Incident deliveries get up to eight
attempts with increasing delays starting at 30 seconds. Inspect `attempts`,
`retry_at`, `failed_at`, `cancelled_at` and `delivered_at` on a notice.
A null retry time with no delivery after eight attempts needs investigation.
The record holds up to 64 incidents and drops the oldest settled ones first.
If `capacity_reached` is true, read current problems directly and investigate
pending deliveries. A stopped observer or an unavailable receiver cannot
warn you in real time.

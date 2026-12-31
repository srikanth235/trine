# Protecting a self-hosted app with Trine

The agent can ask Trine to protect a specific app. Trine checks new requests locally
even if the agent disconnects. Policies start disabled. The owner approves changes
privately. Keep a trusted recovery path to the dashboard before testing restrictions.

These controls cover HTTP requests that reach Trine. They cannot protect a separate
path to an app, stop a network link filling up, or guarantee that an app is safe.
Trine uses the socket address and ignores forwarded client IP headers for enforcement.
Shared proxies and tunnels can group people under a single address or country.

## A first change through MCP

1. Call `guide` with `topic` set to `gateway`, then `gateway` with `app` set to the
   installed app name. Check the service's sample time, current rules and policy versions.
2. For a new filter on an app called `notes`, call `preview` with these arguments.

```json
{
  "do": "web_policy",
  "app": "notes",
  "section": "filter",
  "policy": "{\"waf\":true,\"per_ip\":8}"
}
```

3. Explain who could lose access. Call `web_policy` with the same app, section and
   policy, a reason in `why`, a new `request_id` and the current `expected_revision`.
   Leave `do` out. The owner checks the proposal and approves in Trine.
4. Check the change and read `gateway` again. Wait for the web service to report the same
   installation and section versions. Try a normal request through the owner's actual route.
   The web service normally exchanges reports once a second. An app stops accepting web
   requests when the service goes more than 15 seconds without fresh rules.
5. To edit or undo the setting, send the entire desired section and the current `version`
   from `apps.notes.versions.filter`. `"{}"` clears that section. Confirm all other rules in
   the same section before submitting. Removing an app and installing a new one with the same
   name gives it a new identity. Review protection again for the new installation.

| Owner's request | MCP operation | What to verify |
| --- | --- | --- |
| Limit sign-in attempts, filter bots, protect the API or limit particular routes | `web_policy` with [filter](request-filter.md) | Test the real routes and legitimate clients. Check refusals and login lockouts. |
| Let only people I know in | `[sign_in]` in the app's file, and [people](people.md) | Read `people` for who opens it. Check `ready` for each person and have one of them sign in. |
| Serve a site over HTTPS | [https](https.md) | Approve exact hostnames, verify certificate status and test the public or private route. |
| Block an address temporarily | `block_ip` | Review the peer, app and expiry. Check `apps[name].blocks`. |
| Use an IP denylist, reputation feed or geographic restrictions | `web_policy` with `sources` | Check `datasets` and test allowed and refused peers. |
| Cache anonymous public static assets | `web_policy` with [cache](request-filter.md) | Check cache counters. Confirm private requests still reach the app. |
| Automatically limit sustained traffic | `web_policy` with `mitigation` | Check `activations`, `web_rule`, `traffic` and the cooldown. |

## Source restrictions and local files

Use `block_ip` with an app, a canonical IPv4 or IPv6 address or CIDR in `address`, and
an absolute Unix timestamp in `until`. Base it on `gateway.now`. Blocks expire within 30
days and survive a restart. Up to 64 can be active per installation. Zero removes the
matching timed entry. Other overlapping rules still apply.

The following example shows decoded `sources` content.

```json
{
  "deny": ["192.0.2.7", "2001:db8::/48"],
  "reputation": true,
  "allow_countries": ["GB", "IE"]
}
```

`deny` allows up to 128 addresses or networks, so an agent can propose a small reviewed
list directly. For larger lists or geography, the owner supplies trusted local files next
to `config.toml` in `/etc/trine/`. Use root ownership, read access for the web service
and no group or other write access. Regular files only. Prepare updates separately and
rename them into place together with the correct permissions. The service checks for
changes on startup and every 30 seconds. Check `ready`, `error`, `entries` and `loaded_at`
before enabling a rule. The load time does not establish the age or accuracy of the source.
The owner chooses a licensed data source and keeps it current. Trine never uploads visitors'
addresses to a reputation service or retrieves arbitrary feed URLs.

| File | Format |
| --- | --- |
| `reputation.txt` | One IP address or network per line. Matching addresses are denied when `reputation` is true. |
| `countries.txt` | One network or address followed by a comma and an uppercase two-letter country code, such as `192.0.2.0/24,GB`. Longest prefix wins. This table takes precedence over the database. |
| `country.mmdb` | A local MaxMind-format Country or City database, up to 96 MiB. Lookups use the country ISO code. The reported count is database nodes. |

Text files accept blank lines and `#` comments. Each permits up to 8 MiB and 150,000
lines. Use network addresses with host bits zero. A zero-length prefix is invalid.
Use either `allow_countries` or `deny_countries`. Unknown locations fail an allowlist.
A denylist refuses only listed matches. Missing required data, malformed files or lookup
errors return HTTP 503 for apps relying on that data. A policy denial returns 403.
Location data estimates a network's country and cannot prove an individual's location.

## Automatic response

A `mitigation` policy like `{"per_second":20,"duration_seconds":300,"cooldown_seconds":900}`
authorizes a shared app-wide limit for future pressure. No agent or additional approval is
needed to activate it. Three consecutive completed windows of about ten seconds must each
show 1,000 requests or at least 100 requests with combined slow and server-error counts of
at least 25%. A request can count as both slow and failed. This signal can also reflect
legitimate demand or an unhealthy app.

The shared limit accepts 1 to 10,000 requests per second for 30 to 3,600 seconds. After
expiry the cooldown lasts 60 to 86,400 seconds. The stricter active manual or automatic
limit applies. Extra requests get 429. Existing streams continue. Trine keeps up to 20
activations per installation with their triggering counts and deadlines. To disarm, replace
`mitigation` with `"{}"`. A manual cap or closure remains in force. A `traffic_watch` that
wakes a read-only agent is independent of this response.

## Verifying protections and backups

`protection` reports `gateway_check` and `recovery_check` for each app. `gateway` also
includes the check next to the observed counters. `stale` means there has been no recent
sample, `pending` means installation or policy versions have yet to match, `attention`
lists problems with requested controls and `observed` confirms matching web policy evidence.
`status` and `notifications` report missing datasets, active login lockouts, a sign-in that
may not work and unconfirmed HTTPS. Inspect `gateway.https` separately for certificate readiness.
A matching policy alone cannot prove public reachability or successful application login.

`recovery_check` shows the latest repository backup, whether it meets an explicit age target
and the latest drill state for that exact copy. An unset target or missing drill is reported
as null. Use `recovery` for details. A successful storage drill checks bytes. Verify the
owner's real task separately, and keep recovery keys and a copy off the server.

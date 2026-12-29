# Protect a web app and verify its gateway

**When** — The owner asks for HTTPS, MFA, filtering, caching, IP blocks or automatic flood relief.

Read `gateway` with optional `app` first. Inspect `apps[name]`, `https`, `datasets`, `sample_at`
and `stale`. Understand the owner's route, recovery access and API clients. All IP decisions
see the socket peer. A proxy or tunnel can group users. Never infer an individual attacker from
a shared address. Only Trine web requests are covered. Network saturation needs upstream help.

## Propose the minimum change

Use `web_policy` with `app`, one `section`, and `policy` as a **JSON string** containing the
whole replacement section. Preserve other fields within it. Pass `version` from
`apps[name].versions[section]` when present, otherwise omit it. On a conflict read again.
An explicit `"{}"` clears that section, including any protection it provided. Each example
below shows the decoded content. For example, to enable only the WAF on a fresh app use
`{"app":"notes","section":"filter","policy":"{\"waf\":true}"}`.

- `filter` can combine `{"waf":true,"bots":"block","per_ip":8,"endpoints":[{"path":"/api","per_second":20,"per_ip":4}],"login":{"path":"/login","failures":5,"window_seconds":60,"ban_seconds":300}}`.
  Limits are requests per second. Login lockouts count upstream 401 and 403 responses per peer.
  Confirm the actual login path and failure status. Bots can be `off`, `block` or `challenge`.
  A browser test can break native clients. These are local heuristics.
- For API rules add `"api":[{"path":"/api/create","methods":["POST"],"max_bytes":8192,"schema":{"type":"object","required":["title"],"properties":{"title":{"type":"string","maxLength":100}},"additionalProperties":false}}]`
  inside `filter`. Schema validation is optional. Verify methods, prefixes and limits with the owner first.
- `sources` example `{"deny":["192.0.2.0/24"],"reputation":true,"allow_countries":["US","CA"]}`.
  Use only one of `allow_countries` and `deny_countries`. Unknown locations fail an allowlist.
  Check for a loaded local reputation file or country database before requiring it. A missing
  required dataset closes the app. No feed URL is fetched. For temporary blocks use `block_ip`
  with `app`, canonical `address` (IP or CIDR) and Unix `until` within 30 days of `gateway.now`.
  Use zero to remove that timed block.
- `identity` example `{"users":["alex"],"session_minutes":60}`. Check HTTPS and private owner
  access first. The owner enrolls each name locally with `sudo trine enroll alex` and can revoke
  with `sudo trine unenroll alex`. Never request a password, authenticator seed or code. The
  additional login can interrupt mobile apps. Keep application authentication.
- `cache` example `{"paths":["/assets/"],"seconds":300}`. Only use for anonymous static files
  the origin explicitly marks public. Never select personal content. The TTL is a ceiling.
- `mitigation` example `{"per_second":20,"duration_seconds":300,"cooldown_seconds":900}`.
  After three consecutive high-pressure windows the server applies the approved shared
  limit, expires it and waits through cooldown. No model or further approval is needed.
  This can slow legitimate users. Check `activations`, `web_rule` and `traffic`. The stricter
  active manual or automatic limit wins. For a one-time shared cap use `rate_limit` instead.

## Manage HTTPS

Use `https` with the exact `url` from `gateway.https`, listener `port`, `mode` and optional
comma-separated `hosts` copied from `eligible_hosts` (e.g. `notes:17`). Include every intended
app, and the one that others sign people in at. Omitting hosts selects only the dashboard. Require the owner's agreement to exposure
and disclosure of names to the CA. Use `local` for owner-installed certificates or `staging`
then `production` for automatic Let's Encrypt issuance and renewal. Confirm DNS and forwarding
of raw TCP 443 first. Staging certificates are untrusted. To stop the listener use `disabled`
with its `port` and omit `url` and `hosts`. Retain a private recovery route.

## Verify

The `protection` report includes `gateway_check` and `recovery_check`. Look for stale or
pending versions, login lockouts, missing enrollments and unavailable local data. A 503
can come from a missing required file even when the guest is healthy. Restore the data
without weakening the rule. Check the backup age target and latest copy's drill separately.

Preview the action and explain any risk of lockout. Wait for the owner's private dashboard
decision. Read `gateway` again. Compare the installation, approved versions and web service's
`observed` versions and check HTTPS runtime status. Recheck after propagation. Report stale
or missing evidence and distinguish a simulation from a real deployment. Test the expected
client route and access denial with synthetic data. No live flood or credential guessing.

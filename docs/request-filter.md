# Filtering web requests to an app

Use the `gateway` report to inspect a web app's current `filter` rules. To change them, preview
`web_policy` for that app with `section` set to `filter`. Use `apps[name].versions.filter` for
`version` when present. Put the complete desired JSON object in `policy` as an encoded string
of up to 8,192 bytes. Explain how the changes affect clients before asking the owner to
approve privately. Replacing the section clears omitted options. Use `{}` to disable all
request filtering in this section.

Here is a policy for a hypothetical app with a sign-in route and a JSON endpoint for creating
notes. Check an app's actual paths, media types and client behavior before proposing a policy.

```json
{
  "waf": true,
  "bots": "block",
  "per_ip": 30,
  "endpoints": [
    {"path": "/api", "per_second": 60, "per_ip": 10}
  ],
  "login": {"path": "/login", "failures": 5, "window_seconds": 60, "ban_seconds": 300},
  "api": [{
    "path": "/api/notes",
    "methods": ["POST"],
    "max_bytes": 8192,
    "schema": {
      "type": "object",
      "required": ["title"],
      "properties": {"title": {"type": "string", "minLength": 1, "maxLength": 100}},
      "additionalProperties": false
    }
  }]
}
```

Every field at the top level is optional. Limits and login failures are based on the client
address seen by Trine. A shared proxy can cause different users to share the same limit.
Rules apply to new HTTP requests. Trine never examines the contents of established WebSockets.

## Paths and limits

- Paths start with `/` and omit the trailing slash except at the root. Use ASCII letters, digits,
  dots, underscores, hyphens and tildes. A prefix matches the named path and its descendants.
  For example, `/api` also covers `/api/notes` and leaves `/apiary` alone. Matching is case
  sensitive, ignores query strings and decodes percent escapes once. Trine rejects ambiguous
  paths such as encoded separators or dot segments when filtering is enabled. Review aliases
  and case handling in the actual app.
- The longest matching prefix wins independently in `endpoints` and `api`. Each list allows
  up to 16 distinct prefixes. A narrower prefix **replaces** the broader rule in its list.
  The top-level `per_ip` still applies.
- `per_ip` counts requests per client per second. An endpoint's `per_second` is shared by all
  clients. Use 1 to 10,000 requests per second per limit. Zero disables an individual limit.
  Each endpoint needs at least one positive limit. Excess requests receive HTTP 429.
- `login` counts HTTP 401 and 403 replies from the app on the configured path. Set
  `failures` from 1 to 100, `window_seconds` from 1 to 3,600 and `ban_seconds` from 1 to
  86,400. At the threshold, new requests from the same client to that login path receive
  HTTP 429 until the ban expires. Apps signaling failure by redirect or a success status
  need their own detection. A failed sign-in and a permission denial can look the same.

## Firewall and bot checks

`waf` enables local checks for suspicious paths, query strings, override headers, methods,
common injection signatures and exposed configuration files. It inspects JSON, text,
form-encoded, XML and untyped bodies up to 256 KiB. Oversize or compressed bodies selected
for inspection are refused. Binary, multipart and other opaque media still stream directly
unless an API rule requires validation. This is a small fixed set of checks. It can miss
harmful input and reject legitimate text. Keep the app's own input checks enabled.

`bots` defaults to `off`. The `block` mode refuses a missing or recognizable automated
User-Agent with HTTP 403. Some legitimate sync clients, uptime checks and command-line
tools will also match. Clients can disguise their User-Agent.

The `challenge` mode requires **every visitor** to complete a local browser check. Open the
app in a browser over HTTPS with JavaScript and cookies enabled. Press Continue within
two minutes to receive a ten-minute, host-only, HTTP-only secure cookie bound to the client
address. The app never receives that cookie. This is a basic interaction check. Automated
browsers can complete it. Keep authentication enabled and avoid challenge mode on apps
requiring unattended API access.

## JSON API protection

An API rule permits only its listed methods. Choose from `GET`, `HEAD`, `OPTIONS`, `POST`,
`PUT`, `PATCH` and `DELETE`. The first three cannot carry bodies. Set `max_bytes` from 0 to
262,144. Any nonempty body must be uncompressed UTF-8 JSON with distinct field names and
the media type `application/json` or `application/*+json`. Streaming uploads, protocol upgrades,
method overrides and trailers are incompatible with a protected API route.

For writes, adding `schema` requires a body conforming to that schema. The local JSON Schema
subset supports `object` with `properties`, `required` and `additionalProperties` (default true),
`array` with `items`, `minItems` and `maxItems`, `string` with `minLength` and `maxLength`, and
`integer`, `number`, `boolean` and `null`. Integer tokens must fit a signed or unsigned 64-bit
integer. Declare every required field in `properties`. Schemas allow at most six levels and
128 nodes across the section. Unsupported keywords, including remote references, are refused.

## Caching public files

Trine checks each request before serving a cached file. To enable caching, preview a separate
`web_policy` for the `cache` section with its own version. An example decoded policy is
`{"paths":["/assets/"],"seconds":300}`. Use 1 to 16 directory prefixes and a lifetime from
1 to 3,600 seconds. Only select directories that are public to every visitor.

Trine considers anonymous GET requests for JavaScript, CSS, PNG, JPEG, GIF, WebP, AVIF,
ICO, WOFF and WOFF2 files. It skips apps where [Trine asks who comes](people.md), query strings, credentials, cookies,
custom headers, conditional requests, ranges, upgrades and requests carrying a body.
The app must return HTTP 200 with the correct media type, an exact positive Content-Length
up to 1 MiB and `Cache-Control: public, max-age=N` with a positive lifetime. Trine excludes
responses with cookies, private caching directives or unrecognized headers. The only
supported `Vary` value is `Accept-Encoding`.

The configured lifetime caps the origin's `max-age` and `s-maxage`. Trine accounts for time
already spent in transit and the origin's Date and Age headers. Entries stay separate by
installation, revision, policy versions, host, scheme, path and accepted encoding. The cache
holds up to 128 entries and 16 MiB of file data in memory across all apps. A slow file can
still reach the browser without being cached. Check the cache hit, miss and store counts
in `gateway`. Clearing the section with `{}` stops reuse on Trine. A browser can still hold
its own copy under the app's caching rules.

## Verify the result

Check `gateway` after activation. Compare a legitimate request and a harmless request expected
to be refused, such as a method absent from the allowlist. Look for changes in the per-app
counters. They include filter hits, refusals, rate limits, bot matches, browser checks, failed
logins, lockouts and the current number of active lockouts. The counters omit client addresses,
request paths and request bodies.

Counters, limits, login bans and browser checks live in memory. A web service restart or a
filter policy change resets them. If the bounded client or inspection capacity is exhausted,
new requests that need those resources receive HTTP 503. Review impact on legitimate users
before increasing limits or disabling a rule.

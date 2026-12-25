# Require two factors before opening an app

The Trine gateway can ask for a password and a six-digit authenticator code before it
forwards a browser request to an app. The app still handles its own accounts, permissions
and sign-out. Enabling this gate can interrupt mobile clients, API calls, webhooks and
shared links that need direct access. Check these with the owner first.

## Prepare the server and enroll a person

1. Choose a canonical [HTTPS address](https.md) for the dashboard. Keep the HTTP listener
   on loopback. The dashboard and every protected app must be reachable at trusted HTTPS
   addresses under that name. If a local reverse proxy handles TLS, preserve the host
   header and only forward HTTPS requests to Trine. Keep any alternate path to the app
   private. Keep a paired computer or server terminal available for recovery.
2. On a private server terminal, run `sudo trine enroll alex`. Use a separate gateway
   password. Choose a unique passphrase of at least 12 characters excluding outer spaces
   and at most 256 bytes. The terminal asks twice with echo off.
3. Add the displayed Base32 setup key to an authenticator as a time-based code using
   SHA-1, six digits and a 30-second interval. Keep both devices' clocks accurate. Keep
   the key and password out of chat, screenshots, command arguments and recordings.
   Repeat with a distinct name for each person. The owner can share just the names
   with the agent.

Enrolling an identity grants no access on its own. Gateway identities are separate
from dashboard owners and paired agents.

## Let the agent manage access over MCP

Read `gateway` and check the current `identity` section and `versions.identity` for
the app. Preview a complete replacement. For example, to give Alex access to the
notes app for an hour per sign-in, use these arguments for `preview` on first setup.

```json
{
  "do": "web_policy",
  "app": "notes",
  "section": "identity",
  "version": 0,
  "policy": "{\"users\":[\"alex\"],\"session_minutes\":60}"
}
```

Use the current version on later changes. Include all the people who should retain
access. The limit is 32 names and the allowed session lifetime is 1 to 1440 minutes.
Call `web_policy` with the same arguments, omitting `do` and adding a short `why`.
The owner reviews the proposal privately. Check the result, then read `gateway`
again to verify that the web service has picked up the new version. For this
example, wait for `apps.notes.observed.versions.identity` to match
`apps.notes.versions.identity` and check that the sample is fresh.

- `apps.notes.observed.identity.missing_enrollments` counts people on this app's
  approved list whose credentials are missing, unreadable or unsafe. The owner
  should check enrollment and file permissions privately if this is above zero.
  The check reports only a count and returns zero when the gate is disabled.
- `apps.notes.observed.identity.unexpired_sessions` counts unexpired sessions.
  A revoked entry can remain in that count until the next request or expiration.

Verify the result in a private browser window. Opening the app redirects to the
**dashboard hostname**. Check the HTTPS address before typing either factor. A
successful sign-in returns to the app's home page. The app may still require its
own login. A missing or unreadable identity record prevents sign-in.

## Revoke access and recover

- To sign out of the gateway for one app, visit `/_trine/auth/logout` on that app
  and confirm. Sign out of the app itself too on a shared device.
- To change who can open one app, replace its identity policy. Saving a new version
  requires everyone on that app to sign in again. **An empty policy `{}` removes the
  gate entirely.** To close access to everyone, restrict the route or stop the app.
- To revoke a person's gateway credentials for all apps, run `sudo trine unenroll alex`
  and confirm the name. Also remove that name from policies before reusing it.
- To replace a lost authenticator or password, run `sudo trine enroll alex` again.
  Both factors change together. Previous sessions fail on their next request.
  Existing connections, including WebSockets, can continue until disconnected.
- If sign-in fails, open the app again and use the next code. Trine accepts a code
  once per person across all apps, even across web service restarts. Finish within
  five minutes without switching networks. A shared reverse proxy can make multiple
  people share the same attempt limits. Wait a minute after too many attempts.

## What stays on the server

Only the dashboard origin collects credentials. Trine checks the browser's origin
and a private cookie before accepting the form. A one-time redirect valid for
30 seconds must return to the same browser and app. Trine keeps sessions in memory,
sets secure HTTP-only host cookies and removes its cookies before forwarding requests
and responses. Restarting the web service ends every session.

The server stores a salted Argon2id verifier and the authenticator key under
`/etc/trine/identities`. The directory is mode 0750 and each record is mode 0640,
owned by root with the web service group. The web service keeps a per-user replay
counter in its private mode 0700 directory, `/var/lib/trine-web` on Linux or
`/var/db/trine-web` on macOS. Protect these locations and any copies. App backups
alone cannot restore gateway credentials.

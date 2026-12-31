# Handle logins and rotate credentials

**When** — First access, an expired token, a lost device or a service password change.

## Inspect

Identify which service issues the credential and every consumer. Inspect `app` for names and presence only. Use private owner entry for supplied credentials. A value already pasted in chat must be treated as exposed. For a lost device that had access to Trine, first follow `connectivity`.

## Act within the request

Preview `set_secret` or a manifest change. Coordinate the issuer and consumers, using overlapping credentials where supported. Changing a database container’s initial password variable may lock the app out of an existing database. Keep a rollback path until the replacement works.

## Verify and hand off

Have the owner test a new session and revoke the old credential at its source. Check dependent services and failed logins. Report any outstanding revocation. Never echo a supplied secret or place it in a reason or app file.

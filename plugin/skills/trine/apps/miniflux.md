# Miniflux

Compare `catalog` for `miniflux` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/miniflux/miniflux:2.3.7@sha256:7dee4a95e5b8a954f95568d5ac9dac4571e7ff41a4432cbe9d59d5f8e4b0a58a` | `db` | — |
| db | `docker.io/library/postgres:18.7@sha256:5bf055c7e002b432aea71501b03b09c53097f68e4456a87529efb48637fae579` | — | `/var/lib/postgresql` |

The app may reach `https`.

## First use

People sign in with Pocket ID. Read the `people` guide to let someone in. Each person gets an account of their own at their first sign-in, and admins manage it. The database must be ready before the web service and its schema migrations. Only if Pocket ID can't be repaired, the comment in its file says how to turn the app's own login on.

## Prove the workflow

Subscribe to a known public HTTPS feed, refresh, mark a test item read and check from a new session. Distinguish one failed publisher from a service failure. Avoid logging private feed URLs.

## Update and recovery

Preserve PostgreSQL at `/var/lib/postgresql` with its compatible major. Take an OPML export too. It cannot restore read state or credentials. After recovery check subscriptions, read flags and the next refresh separately from `/healthcheck`.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

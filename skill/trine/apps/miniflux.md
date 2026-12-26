# Miniflux

Compare `catalog` for `miniflux` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/miniflux/miniflux:2.3.6@sha256:80e9be0525e4aa9f73af94eeead7aa95bbbde719539ca0622ff9c344c6c7e4bf` | `db` | — |
| db | `docker.io/library/postgres:18.7@sha256:5bf055c7e002b432aea71501b03b09c53097f68e4456a87529efb48637fae579` | — | `/var/lib/postgresql` |

The app may reach `https`.

## First use

Sign in as `admin` from Secrets. The database must be ready before the web service and its schema migrations.

## Prove the workflow

Subscribe to a known public HTTPS feed, refresh, mark a test item read and check from a new session. Distinguish one failed publisher from a service failure. Avoid logging private feed URLs.

## Update and recovery

Preserve PostgreSQL at `/var/lib/postgresql` with its compatible major. Take an OPML export too. It cannot restore read state or credentials. After recovery check subscriptions, read flags and the next refresh separately from `/healthcheck`.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

# Uptime Kuma

Compare `catalog` for `uptime-kuma` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/louislam/uptime-kuma:2.5.13-slim@sha256:4028be66c425621731407e992343d486f7b74e4e28956de032ce85552285beaa` | — | `/app/data` |

The app may reach `https`.

## First use

Sign in as `admin` via Secrets. Use an approved public HTTPS target. Ping and private home network targets are unavailable.

## Prove the workflow

Create a disposable monitor and wait for two intervals. Check history. For delivery testing obtain permission for one test message and confirm it at the destination. Never print webhook URLs.

## Update and recovery

Keep `/app/data` and its database. Pause duplicate alerts during migration. Verify intervals, history and notification destinations before enabling delivery. `/` tells you nothing about the monitored sites.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

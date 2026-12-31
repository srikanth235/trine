# Actual Budget

Compare `catalog` for `actual` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/actualbudget/actual:26.12.0@sha256:8d54b6672b0f006b24280899baa16feb84f68b4e79b14040aaaed4227ebe3316` | — | `/data` |

The app has no outbound network access.

## First use

The page works at `*.localhost` and at `https://` addresses. At another `http://` name it stops with a SharedArrayBuffer error. `page_problem` in `catalog` and `app` says when that applies here.

An admin signs in first and becomes the owner of the server. Until then Trine turns everyone else away. There is no server password. Actual knows people by their name in Pocket ID, so if Pocket ID has to start over, the same names open the same accounts. The owner shares a budget from its menu, under User Access Management. Keep financial data and any encryption passphrase private.

## Prove the workflow

Create a test account and one small fictitious transaction. Sync, reopen from a second client and compare the balance. Resolve any divergent offline changes before reconnecting a restored server.

## Update and recovery

Keep `/data` together, including server configuration and budget files. Save a separate encrypted export and the owner's keys before migrating. `/health` does not prove a client can decrypt a budget.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

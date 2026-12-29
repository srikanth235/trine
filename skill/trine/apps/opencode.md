# OpenCode

Compare `catalog` for `opencode` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/anomalyco/opencode:2.6.7@sha256:4904d08514cf5013bff093dbeafdd683bfb0ab32ac491aa68346b27516db2da0` | — | `/root` |

The app may reach `https`.

## First use

The page works at `*.localhost` and at `https://` addresses. At another `http://` name it says “Can't reach OpenCode” instead of asking for the password. `page_problem` in `catalog` and `app` says when that applies here.

Choose Use password with the value in Secrets. Keep access private. The owner connects a provider privately and sets spending limits. Never put model credentials into a chat or app file.

## Prove the workflow

Use a disposable project under `/root`. Create a harmless file and reopen it after an authorized restart. With consent make a minimal provider request, checking connectivity and quota. A response from `/` only proves the web UI answers.

## Update and recovery

Only `/root` persists. Protect backups as credentials. Review extensions and workspace instructions as untrusted before resuming a restored session. Keep the guest isolated from the host, management socket and other app data.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

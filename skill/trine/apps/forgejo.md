# Forgejo

Compare `catalog` for `forgejo` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `data.forgejo.org/forgejo/forgejo:17.0.4-rootless@sha256:c983feb402213102f5e07dc75df515722ec6f43dc4bef2416cee34d49a699cf7` | — | `/var/lib/gitea` |

The app has no outbound network access.

## First use

Sign in as `owner` with the password in Secrets. Registration is closed. Use the HTTP Git URL through the private connection. SSH is unavailable.

## Prove the workflow

Create a private disposable repository. Commit an empty README, push and clone into a fresh directory. Compare the commit ID. Check an issue and an attachment if those matter. Keep tokens out of clone URLs.

## Update and recovery

Preserve `/var/lib/gitea` and the database together. Suspend pushes, webhooks and jobs before cutover. Verify repositories, LFS objects and permissions separately from `/api/healthz`. Never replay hooks on a trial copy.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

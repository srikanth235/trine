# Forgejo

Compare `catalog` for `forgejo` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `data.forgejo.org/forgejo/forgejo:17.0.5-rootless@sha256:721c0b67b67233cb5055ecd9203867aeb96a55d6a40b9011636649ee709ca9c9` | — | `/var/lib/gitea` |

The app has no outbound network access.

## First use

Sign in as `owner` with the password in Secrets. Registration is closed. Use the HTTP Git URL through the private connection. SSH is unavailable.

## Prove the workflow

Create a private disposable repository. Commit an empty README, push and clone into a fresh directory. Compare the commit ID. Check an issue and an attachment if those matter. Keep tokens out of clone URLs.

## Update and recovery

Preserve `/var/lib/gitea` and the database together. Suspend pushes, webhooks and jobs before cutover. Verify repositories, LFS objects and permissions separately from `/api/healthz`. Never replay hooks on a trial copy.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

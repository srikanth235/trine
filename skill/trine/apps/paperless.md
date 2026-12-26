# Paperless-ngx

Compare `catalog` for `paperless` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/paperless-ngx/paperless-ngx:3.6.3@sha256:51992fd0d2b070a52c55b389025ee13d80991f05828f3c07b360e15d6a58b517` | `db`, `broker` | `/usr/src/paperless/data`, `/usr/src/paperless/media` |
| db | `docker.io/library/postgres:18.7@sha256:5bf055c7e002b432aea71501b03b09c53097f68e4456a87529efb48637fae579` | — | `/var/lib/postgresql` |
| broker | `docker.io/valkey/valkey:9.2.2-alpine@sha256:63acba13b60aa26caba528dd1db935fc635607daf043cd49f76162187059784c` | — | `/data` |

The app has no outbound network access.

## First use

Sign in as `admin` via Secrets. Use Upload. The catalog supports OCR in English, German, French, Italian and Spanish.

## Prove the workflow

Upload a synthetic one-page PDF with a unique phrase. Wait for processing, search for it and download the original. Check queue and OCR logs for a failed import without quoting document contents.

## Update and recovery

Preserve `/usr/src/paperless/data`, `/usr/src/paperless/media` and PostgreSQL together. Let workers drain first. Bring PostgreSQL and Valkey up before consumers. Verify permissions and search after recovery. `/accounts/login/` cannot confirm indexing.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

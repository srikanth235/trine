# Immich

Compare `catalog` for `immich` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/immich-app/immich-server:v4.0.1` | `database`, `redis` | `/data` |
| machine-learning | `ghcr.io/immich-app/immich-machine-learning:v4.0.1` | — | `/cache` |
| redis | `docker.io/valkey/valkey:9.2.2-alpine` | — | — |
| database | `ghcr.io/immich-app/postgres:19-vectorchord1.5.0` | — | `/var/lib/postgresql` |

The app may reach `huggingface.co:443`, `us.aws.cdn.hf.co:443`.

## First use

Sign in privately as `admin@immich.localhost`. Check available storage for originals, derivatives and database growth. First searches may wait for model downloads to the allowed Hugging Face hosts.

## Prove the workflow

Upload a synthetic image. Reopen the original on a second client, check thumbnails, album membership and then search. Check job queues before diagnosing delayed indexing. Keep phone originals until a recovery test succeeds.

## Update and recovery

Keep `/data` and PostgreSQL with compatible extensions at one point in time. Start the database and Valkey before the server. Model cache can be rebuilt. `/api/server/ping` does not validate originals or search. Never change the database major to resolve a slow job.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

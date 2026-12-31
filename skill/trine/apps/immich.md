# Immich

Compare `catalog` for `immich` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/immich-app/immich-server:v4.0.1@sha256:f77527b0defb6cb2a031913d654664096258383d80888cae77c15661b9593907` | `database`, `redis` | `/data` |
| machine-learning | `ghcr.io/immich-app/immich-machine-learning:v4.0.1@sha256:0d8d2f2fcb6da353f4b1ed033300f96748b4a22153bea0d7c47f95053637ccc5` | — | `/cache` |
| redis | `docker.io/valkey/valkey:9.2.2-alpine@sha256:63acba13b60aa26caba528dd1db935fc635607daf043cd49f76162187059784c` | — | — |
| database | `ghcr.io/immich-app/postgres:19-vectorchord1.5.0@sha256:a1c18549fff597b92a7b7dbe25aac3f0a284195b2ca49d89a5fb15a1a226e0c3` | — | `/var/lib/postgresql` |

The app may reach `huggingface.co:443`, `us.aws.cdn.hf.co:443`.

## First use

People sign in with Pocket ID. Read the `people` guide to let someone in. Each member gets a library of their own at their first sign-in, and admins manage the server. Viewers aren't let in, because Immich has no read-only role. The phone app signs in the same way once its server address is set. Check available storage for originals, derivatives and database growth. First searches may wait for model downloads to the allowed Hugging Face hosts. Only if Pocket ID can't be repaired, the comment in its file says how to turn the app's own login on.

## Prove the workflow

Upload a synthetic image. Reopen the original on a second client, check thumbnails, album membership and then search. Check job queues before diagnosing delayed indexing. Keep phone originals until a recovery test succeeds.

## Update and recovery

Keep `/data` and PostgreSQL with compatible extensions at one point in time. Start the database and Valkey before the server. Model cache can be rebuilt. `/api/server/ping` does not validate originals or search. Never change the database major to resolve a slow job.

Review `update_plan` and `recovery` first. Use `verify_app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

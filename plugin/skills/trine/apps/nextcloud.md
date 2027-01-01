# Nextcloud

Compare `catalog` for `nextcloud` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/library/nextcloud:35.0.4-apache@sha256:8c1f902eaa3790823facb734357a6697d606ef483a19a9db2b4999635085cfe1` | `db`, `cache` | `/var/www/html` |
| db | `docker.io/library/postgres:18.7@sha256:5bf055c7e002b432aea71501b03b09c53097f68e4456a87529efb48637fae579` | — | `/var/lib/postgresql` |
| cache | `docker.io/valkey/valkey:9.2.2-alpine@sha256:63acba13b60aa26caba528dd1db935fc635607daf043cd49f76162187059784c` | — | `/data` |

The app may reach `apps.nextcloud.com:443`, `garm3.nextcloud.com:443`, `github.com:443`, `release-assets.githubusercontent.com:443`.

## First use

People sign in with Pocket ID. Read the `people` guide to let someone in. Admins in Trine are admins here. Viewers aren't let in, because Nextcloud has no read-only role. The first start takes a few minutes. It fetches the app `user_oidc` from Nextcloud's app store, which signs people in. If that didn't work, the page says so above its password form, and Nextcloud tries again every 5 minutes. Then check the log and the hosts under `outbound`.

It can also hold the folders that other apps play from, so that people put films in from any computer. Give them to the service `app` at `/shared/Films` and so on, with `write`. The `folders` guide says how. They show up in Files for everyone, under those names. An admin can limit who sees one under Administration settings, External storage. More apps, such as Calendar and Contacts, are under Apps. Phone and computer apps ask for this app's address and sign in through the browser. On an iPhone, use Pocket ID's "Use another device" there. Only if Pocket ID can't be repaired, `admin` signs in at `/login?direct=1`. The password is under Secrets on the app's page.

## Prove the workflow

Upload a small test file, open it on a second device, change it and check the older version under Versions. Share it with one other person. Put a file in a shared folder from outside and see it in Files.

## Update and recovery

Keep `/var/www/html` and PostgreSQL from one point in time. Sign-ins in Valkey can be lost. Updates go one major version at a time, never two, and can't be undone without a backup of both. Check Administration settings, Overview afterwards, and that `user_oidc` is still on. Shared folders aren't in this app's backup. A missing one can't be opened, and comes back whole. Never delete the database to solve a sign-in problem.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

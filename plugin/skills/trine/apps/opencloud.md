# OpenCloud

Compare `catalog` for `opencloud` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/opencloudeu/opencloud:9.1.2@sha256:f0ca354de614f4196ce67e9a2bd896baf3b08e77fe5794ba3c7905b056cf0d66` | — | `/var/lib/opencloud` |

The app has no outbound network access.

## First use

It only works at an `https` address. If this server has none, `trine address` gives it one: see the `networking` guide. Or propose Nextcloud, which also works without. People sign in with Pocket ID. Read the `people` guide to let someone in. Admins in Trine are admins here, looked up at each sign-in. Viewers aren't let in. Everyone has a folder of their own, under Personal. For a folder people share, an admin makes a space under Spaces and adds people to it, or the whole group `members`. Phone and computer apps ask for this app's address and sign in through the browser. There is no password to fall back on: if Pocket ID is down, nobody can sign in, but the files are safe.

## Prove the workflow

Upload a small test file, change it on a second device and check the older version under Versions. Make a space, add one member, and check that they see it and that someone else doesn't.

## Update and recovery

Keep `/var/lib/opencloud` whole, and with its extended attributes. They say who owns a file and what it belongs to. In a copy without them, everyone's folders are gone, although the files are there. Files lie in `storage/users`, under their own names. A file put there from outside must belong to user id 1000, or it never shows up. If files lie in a shared folder, don't start the app while that folder is missing: people would get new, empty folders. `/status.php` says nothing about files. If it doesn't start and the log says `Failed service 'search'`, the search index is broken. Only the folder `search` has to go then. OpenCloud makes a new one and the files stay as they are.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

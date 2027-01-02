# Audiobookshelf

Compare `catalog` for `audiobookshelf` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/advplyr/audiobookshelf:3.0.1@sha256:75bb72d40f0bc36791f24c3a1aef95cd4ddab3e1e39ad5eab9ea4fca91a9ef69` | — | `/config`, `/metadata`, `/podcasts` |

The app may reach any site over https.

## First use

People sign in with Pocket ID. Read the `people` guide to let someone in. Admins manage it. Members and viewers listen. Their place in Audiobookshelf follows their group at each sign-in. Audiobooks come from the shared folder `audiobooks`. Read the `folders` guide to fill it, or to use one on a drive. Books show up within the hour. An admin can look at once with Scan Library, on the Books library. For podcasts an admin adds a library of that kind, at `/podcasts`. The phone app signs in with Pocket ID too, once it has this app's address. Its pages lie at `/audiobookshelf`. Only if Pocket ID can't be repaired, the comment in its file says how to let the user `owner` in with a password.

## Prove the workflow

Put one short audio file in a folder of its own in the shared folder, scan, and play it. Close the page, open it on a second device and check that it goes on where it stopped. Check that a viewer doesn't see Settings.

## Update and recovery

Keep `/config` and `/metadata` together. The first has the accounts, the libraries and where everyone stopped. The books themselves are in the shared folder and not in this app's backup. If that folder is missing, books are marked as missing and come back with it. Don't remove missing books before the folder is there again. The file sets the sign-in up inside Audiobookshelf. If a new version has moved that code, it doesn't start, and says so in its log: go back to the version before.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

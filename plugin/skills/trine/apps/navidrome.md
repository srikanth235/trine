# Navidrome

Compare `catalog` for `navidrome` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/deluan/navidrome:0.66.0@sha256:3df0fca81d2b81d3ccff31ab654dff091f87925aaf88ff1724fc4a6baed2e04f` | — | `/data` |
| sign-in | `quay.io/oauth2-proxy/oauth2-proxy:v7.15.6@sha256:c3415e8660af553f5e18f5d90db050614c02493c0ac6260ac59442f6d9b12048` | `app` | — |

The app has no outbound network access.

## First use

An admin signs in first, with Pocket ID, and becomes the administrator. Until then Pocket ID tells everyone else that they aren't allowed in. Members after that are plain users, and viewers aren't let in. An administrator can make another one under Settings, Users. Music comes from the shared folder `music`, which Jellyfin plays too. Read the `folders` guide to fill it, or to use one on a drive.

Phone apps that speak Subsonic can't use Pocket ID. Whoever wants one sets a password under their name in Navidrome and types it in the phone app, with the same name. Never ask for it. When someone is removed from Trine, remove them under Settings, Users too. Otherwise their phone app keeps working.

## Prove the workflow

Play a track in the browser. Then play one in a phone app, with its own password. Check that a second person sees their own playlists.

## Update and recovery

Keep `/data` and the secret `key` together. Without the key, all phone passwords are lost. If the music folder is missing, songs are hidden and come back with it. `/ping` says nothing about the music folder. After many wrong passwords from a phone, even the right one is refused for a while.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

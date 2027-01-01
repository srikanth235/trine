# Jellyfin

Compare `catalog` for `jellyfin` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/jellyfin/jellyfin:12.4@sha256:fea863d0cd9ec445985d9c75fc6ed64e38a1d2766cf0c250a33d553f4fc1b771` | — | `/config`, `/cache` |
| door | `docker.io/library/nginx:1.30.9-alpine@sha256:83cc137be6094da4a311e2882a048eb15d463ff06250f4c05dd611d27468bdce` | `app` | — |

The app may reach `api.themoviedb.org:443`, `image.tmdb.org:443`, `www.omdbapi.com:443`.

## First use

Jellyfin has accounts of its own. Single sign-on exists only as add-ons that its makers don't make. The account `owner` is there from the start. Its password is under Secrets on the app's page. Send the owner there and never ask for it. The owner adds people under Dashboard, Users, and decides which libraries each one sees.

It plays what is in the shared folders `films`, `series` and `music`, and can't change it. Read the `folders` guide to fill them, or to use those on a drive. Change them before installing if you can: the libraries are made at the first start, one for each folder. Add a later one under Dashboard, Libraries. On a TV, choose Quick Connect and type its code in Jellyfin on a phone that is signed in. TVs don't find this server by themselves, so type its address once.

## Prove the workflow

Play a short film in the browser and on one TV or phone. Stop halfway and go on with it on the other. If it stutters, look at the processor while it plays: a film the device can't show is converted, which is slow here because Trine gives apps no graphics card.

## Update and recovery

Keep `/config`. It has the accounts and what everyone watched. `/cache` can be rebuilt. Films are in the shared folders and not in this app's backup. If a folder is missing, its films stay listed and come back with it. The page answers 503 until Jellyfin is ready. `/health` inside says so too early. It doesn't start with less than 2 GiB free on its own disk, and says so in its log: raise `disk`, or clear `/cache`.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

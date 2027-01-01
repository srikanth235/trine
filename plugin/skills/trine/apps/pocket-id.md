# Pocket ID

Compare `catalog` for `pocket-id` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/pocket-id/pocket-id:v3.5.0@sha256:4d77342345b9c2a8019e22d1364d71a02a3d1a04d3ff9e49d8d15bdefdd37a89` | — | `/app/data` |

The app has no outbound network access. It shares the port `pocket-id` with the apps that people sign in to.

## First use

It keeps everyone's sign-in, and Trine looks after it. Never set it up through its own pages, and never use its `api` secret. Use `people`, `invite`, `set-role` and `remove-person`, and read the `people` guide. The first person is the owner.

A passkey works only at the address it was made at. If people will open apps on their own phones at home, give the server [an address](../references/networking.md#open-the-apps-on-everyones-phone-at-home) before you invite them.

## Prove the workflow

Read `people`. `ready` is true for whoever has a passkey. Ask one of them to open an app and sign in. A healthy Pocket ID doesn't prove that an app accepts it.

## Update and recovery

Keep `/app/data` with its secret `key`. Without either, nobody's passkey works and everyone needs a new link. Before you propose another `address`, say that everyone needs a new link then too. While Pocket ID is down nobody new gets into any app, so plan its restart and update apart from the others. After a restore read `people` and look for anyone who shouldn't be there.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

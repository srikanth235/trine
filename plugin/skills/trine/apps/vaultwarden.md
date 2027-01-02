# Vaultwarden

Compare `catalog` for `vaultwarden` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/vaultwarden/server:1.38.0@sha256:56a42f2a8c00a9cdc4ba9e4bcbbe752799d2fa602544b380aa487ca1013ff950` | — | `/data` |

The app has no outbound network access.

## First use

Its web vault refuses every `http://` address, also `http://vaultwarden.localhost:7474`, with “All URLs must use HTTPS”. Read `page_problem` in `catalog` or `app`. If it is there, tell the owner before installing, and give the server an address first with the `networking` guide.

Each person chooses Single sign-on, signs in with Pocket ID and sets a master password for their own vault. Pocket ID gets them in, the master password opens the vault. Nobody can recover it, so they keep it somewhere safe. `/admin` takes the token from Secrets, which only the owner uses. Verify a secure browser context before entrusting real credentials.

## Prove the workflow

Use a disposable vault item with fictitious contents. Sync a second client, unlock it and compare the item. Check an attachment if needed. Keep master passwords, tokens, two-factor codes and recovery material outside the conversation.

## Update and recovery

Preserve all of `/data` including database, keys, attachments and sends. Keep a separate encrypted export and offline recovery codes. Check access before reconnecting clients. `/alive` cannot prove the vault decrypts. Never weaken authentication to regain access.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

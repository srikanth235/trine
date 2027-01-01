# AdGuard Home

Compare `catalog` for `adguard-home` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `docker.io/adguard/adguardhome:v1.0.3@sha256:3b4649c9b1488ba0f4aca57c9a054bf70af1d712d34accd061c7d6fb7e450eb5` | — | `/opt/adguardhome/conf`, `/opt/adguardhome/work` |
| door | `docker.io/library/nginx:1.30.9-alpine@sha256:83cc137be6094da4a311e2882a048eb15d463ff06250f4c05dd611d27468bdce` | `app` | — |

The app may reach `dns.quad9.net:443`, `adguardteam.github.io:443`. Devices at home may use its port 53, without signing in.

## First use

An admin opens it. Trine signs them in to AdGuard Home's only account, so nobody needs its password. It does nothing until devices ask it for names. Either the owner enters this server's home address, which `status` shows, as DNS server in the router, for everyone, or on one device to try it. The address under its Setup guide, `127.0.0.1:5300`, only works inside the app. Its DHCP server can't work here.

If port 53 is taken on the server, `status` says so. Often that is `systemd-resolved` or another name server, which the owner has to move. The server's own firewall has to let port 53 in.

Warn the owner first, and let them write the router's old DNS settings down. While this server is off, nothing at home finds a website. Try it with one device for a day. Don't enter a second DNS server beside it, because devices then go around the block list. A block list or name service from another host needs that host under `outbound` and a rule `[/host/]127.0.0.1:53` under Settings, DNS settings, upstream servers.

## Prove the workflow

From a device at home, ask this server for `example.com` and for `doubleclick.net`. The first gives an address, the second `0.0.0.0`. See both in the Query Log, with that device's address.

## Update and recovery

Keep `/opt/adguardhome/conf`. `/opt/adguardhome/work` has the query log and statistics. They say which sites the home visits, so don't quote them in chat. Updates stop name lookups at home for a moment, so agree on a time. If the app doesn't come back, the owner puts the router's old DNS settings back first and looks for the cause afterwards.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

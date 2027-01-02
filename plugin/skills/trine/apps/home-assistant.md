# Home Assistant

Compare `catalog` for `home-assistant` with the installed `app` file before using these defaults. Follow the installed version when it differs.

## Catalog defaults

| Service | Image | Starts after | Persistent paths |
| --- | --- | --- | --- |
| app | `ghcr.io/home-assistant/home-assistant:2026.12.4@sha256:c3df3045f5b54ba0d889fe0f584284fb0c0feb249e2cfd93c1908e831d6cbfea` | — | `/config` |

The app may reach `alerts.home-assistant.io:443`, `brands.home-assistant.io:443`, `vector.openstreetmap.org:443`.

## First use

Home Assistant has accounts of its own. It has no single sign-on. The account `owner` is there from the start. Its password is under Secrets on the app's page. Send the owner there and never ask for it. They set home, country and time zone under Settings, System, General, and add people under Settings, People. The phone app asks for this app's address.

Devices aren't found by themselves, because their announcements don't get into the app. Ask the owner which devices they have. Each one needs its address at home, which should stay the same: the owner fixes it in the router. Put the address and port in `home.reach` in the app's file, as the `networking` guide says, then add the device under Settings, Devices & services. Most integrations ask for an address. HomeKit devices can't be added this way. Zigbee and Z-Wave sticks can't be used, because Trine gives apps no USB. A Zigbee or MQTT bridge with a network address works. An integration that uses its maker's cloud needs that host under `outbound`.

## Prove the workflow

Add one device that does no harm, such as a lamp. Switch it on and off, and check that its state follows when it's switched by hand. Restart the app and check again. Make one automation by time, to see that the time zone is right.

## Update and recovery

Keep `/config` whole, with its hidden `.storage`. It has accounts, devices and automations, and also keys to devices, so never quote it in chat. Read the release notes before an update: integrations change often. After one, look under Settings, System, Repairs. `/manifest.json` says nothing about devices. Home Assistant has no limit on wrong passwords here, so set a login limit in `gateway` if it's reachable from outside.

Review `update-plan` and `recovery` first. Use `verify-app` after changes and distinguish the owner's test from the server probe. Clean up only the agreed test items.

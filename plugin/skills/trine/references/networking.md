# Open apps at home, let them reach devices there, and find out why something can't be reached

**When** — Someone wants an app on a phone or computer at home, an app has to do with a device there, an app doesn't open, or a service can't connect.

## Open the apps on everyone's phone at home

Offer this when someone wants it. With a `localhost` address in `trine status`, only the server itself opens apps, and a computer that runs `trine connect`. A free address opens them in any browser at home, without a warning and with nothing to install. Nobody away from home gets in.

1. At [duckdns.org](https://www.duckdns.org) the owner signs in, adds a name of their own such as `ana`, and leaves the page open for the token at its top. They tell you only the name.
2. Once you have the name, propose it. They decide in Trine, so don't ask here first: `trine address ana.duckdns.org --why "Open the apps on everyone's phone at home"`.
3. Give them the link. They type the token there, never in the chat. Tell them which apps restart, which ones Trine opens without asking who someone is (an app can still have its own login), and that everyone with a passkey needs a new link.
4. It takes some minutes. Repeat `trine wait ID` while it is still going. If it failed, its last step says why, and nothing has changed.
5. In `status.address.served`, `ready` and `found` become true. Have the owner open an app on a phone in the home Wi-Fi. `trine app NAME` gives its address, such as `https://immich.ana.duckdns.org`.
6. `invite` everyone with a passkey again, as the `people` guide says.

| It doesn't open, or the change failed | Do |
| --- | --- |
| `found` is false | The router hides names that lead home. The owner allows `ana.duckdns.org` in its settings, under DNS rebind protection |
| The port is taken | Propose the same name with `--port 8443`, which is then part of each address |
| DuckDNS doesn't know the name with that token | The owner looks at duckdns.org whether it was added. Propose the same name again, and the owner types it anew |
| `ready` and `found` are true | The phone is on mobile data, a guest network or a VPN. Or the server's firewall keeps the home network out, and the owner has to let it in on that port |

`trine address localhost --why "…"` takes it back, and so does `undo`.

If the owner runs a web proxy, any name works: `trine address home.example.org --proxy --why "…"`. docs/access.md says how to set the proxy up. Who gets in is then up to the proxy.

An app's own phone app takes the same address. Trine neither brings nor sets up those. Away from home, connect their devices with the `connectivity` guide: then the apps open in a browser there.

## Let an app and a device at home reach each other

An app has nothing to do with the home network until its file says so:

```toml
[home]
reach = ["192.168.1.20:80", "192.168.1.21:6668/udp"]   # the app talks to these devices
answer = ["53:5300/udp"]                               # devices talk to the app
```

- `reach` takes the address of a device and its port, with `/udp` if it isn't TCP. The owner finds the address in the router's list of devices, and has the router always give out the same one. Names don't work.
- `answer` opens a port at the server's own address. `53:5300/udp` passes what comes to port 53 on to port 5300 inside the app, and `8883` is the same port on both sides. Inside, 53 isn't free, so have the app listen on another one. `status` shows what to enter in a device or the router.
- Name only what the app's docs ask for. Trine shows the owner each device and port. Whoever is at home can use a port in `answer` without signing in to Trine, so say whether the app asks for a password there.
- An app can't search the home for devices, and can't use USB or Bluetooth sticks. Add devices in the app by their address.

The server's own firewall has to let the ports in `answer` in, which the owner sets on the server. If a port is taken, Trine says so: choose another and set it in the devices as well, or have the owner stop the program that has it.

## When something can't be reached

Tell apart the browser's way to Trine, what the app may reach outside, and the ports that apps share. Check `status`, `dependencies`, `verify-app` and the logs of the service. `localhost` on a phone is the phone itself. A connected device opens apps from anywhere if `people` has `phones` true. Without that, the owner's shows only changes and status.

Preview the narrowest host and port. Never give an app internet access because people can't open it. Check from the device in question, and that nothing else became reachable. Nobody needs an agent's key to open an app.

# HTTPS for selected Trine apps

Paired computers already use encrypted connections through iroh. Use the extra
HTTPS listener only if the owner wants a browser to reach the dashboard and
selected apps by DNS name. It starts disabled. Keep a paired computer or local
console available while changing the public route.

## Choose who can reach the server

The owner sets the canonical `url` and the original HTTP `listen` address in
`/etc/trine/config.toml` and [restarts the services](access.md). The HTTP
listener must stay on loopback. Never forward that port to the internet.

| Mode | HTTPS listener | Certificate |
| --- | --- | --- |
| `disabled` | Closed | Existing keys remain on the server |
| `local` | IPv4 loopback on the chosen port | The owner supplies a matching certificate and key |
| `staging` | All IPv4 interfaces on the chosen port | Automatic issuance and renewal through Let's Encrypt's test service. Browsers will reject its certificates by default |
| `production` | All IPv4 interfaces on the chosen port | Automatic issuance and renewal through Let's Encrypt |

The HTTPS port must be between 1024 and 65535 and different from the HTTP
port. **Both ACME modes can make the dashboard and selected apps publicly
reachable.** Review who can connect and how each site authenticates users.
Let's Encrypt receives every approved DNS name. Production certificates
can disclose these names in public certificate transparency logs.

## Set up automatic certificates

For a public domain that the owner controls, use a configuration like this.

```toml
listen = "127.0.0.1:7474"
url = "https://home.example.org"
```

1. Point the dashboard and selected app names at the server's public address.
   For example, the notes app needs `notes.home.example.org`. Route external TCP
   443 to the chosen HTTPS port, such as 8443, on the server. The challenge
   uses TLS-ALPN-01. An upstream proxy that terminates TLS interferes with it.
   Keep the extra port firewalled against unintended clients. Check any IPv6
   records separately since the listener uses IPv4.
2. Have the agent read `gateway`. Use its exact configured `url` and
   `eligible_hosts` entries. The agent should preview and explain which names
   will become reachable and which will be sent to the certificate authority.
   For example, if the installation IDs are 7 and 12, the `preview` arguments
   would look like this.

   ```json
   {"do":"https","mode":"staging","port":8443,"url":"https://home.example.org","hosts":"notes:7,photos:12"}
   ```

3. After reviewing the preview, call `https` with the same fields, omitting
   `do` and adding a short `why`. The owner decides privately. Omit `hosts` for
   the dashboard alone. A new installation with an old name needs a new
   approval. The listener only accepts TLS clients that send an approved name.
4. Check the change and read `gateway` again. The setting records consent.
   Inspect `https.observed` for the actual listener, domains, certificate state
   and any error. `waiting` means issuance is pending. `deployed` means a new
   or cached certificate is loaded. Confirm the expected certificate, dates
   and names from a trusted client. Never enter credentials through a
   certificate warning.
5. After successful staging, repeat the proposal in `production` and verify
   normal browser trust for each approved name. The web service manages renewal
   while enabled and keeps its account and certificate cache across restarts.
   Leave DNS and port forwarding in place for future validation. Adding or
   removing names may require a new order and counts against issuance limits.

## Use an existing certificate locally

For private testing or an independently provisioned certificate, set a URL
such as `https://home.test:8443`. Arrange local DNS resolution to loopback and
use the same port for the `local` proposal. The leaf certificate must cover
the dashboard and every selected app name. A client must independently trust
its issuer. Install `fullchain.pem` with the leaf first and an unencrypted
`privkey.pem` in the web service's private HTTPS folder.

- Linux uses `/var/lib/trine-web/https`, owned by `trine-web`.
- macOS uses `/var/db/trine-web/https`, owned by `_trineweb`.

Use mode 0700 on the private directories and 0600 on both regular files.
Avoid symlinks. Keep certificates and keys out of chat, manifests and MCP
arguments. The owner handles renewal in local mode. Restart the web service
after replacing the files. Check for `certificate: local` in the observed
status and verify trust from the client.

## Let apps sign people in at another app

An app that uses a sign-in app such as Pocket ID must reach it at the address the browser
uses. Once you approve the link between them, Trine opens that one address to the app. The
app sees the same certificate as a browser and has to trust it.

- **Trine's listener serves the sign-in app.** Include it in `hosts`. The connection stays on
  the server. It needs no DNS and doesn't depend on your router.
- **The listener is on, but leaves the sign-in app out.** The address doesn't work for other
  apps, and the preview of an app that needs it says so.
- **The listener is off.** Trine looks the name up on the server and connects there. See
  [your own reverse proxy](access.md#reverse-proxy-with-your-own-domain-and-https).

Running apps follow a change of the `https` setting within a second or two. They learn a new
`url` only when they start, so restart them after you change it.

Apps refuse `staging` certificates, and `local` ones from an issuer they don't know. The web
rules of the sign-in app hold for other apps too. If you close its page or put a gateway login
in front of it, they can't sign anyone in.

## Troubleshooting and shutdown

If an order fails, check all selected DNS names, forwarding, firewall rules,
system time and free space in the private directory. ACME retries with backoff.
If the web service stops receiving fresh rules from the engine for 15 seconds,
the HTTPS listener suspends until it gets another update.

To close the additional listener, preview `{"do":"https","mode":"disabled","port":8443}`,
then request private approval of the corresponding `https` change and verify
that the observed listener is off. Existing upgraded connections may finish.
Closing the listener does not revoke issued certificates, change DNS records,
remove router rules or stop a separate reverse proxy.

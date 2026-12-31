# Reaching Trine from other devices

Out of the box Trine listens on `127.0.0.1:7474`: only the box itself can reach it. The dashboard
is at `http://localhost:7474` and each app one name below, such as `http://miniflux.localhost:7474`.

Pick one of the ways below. The first three open nothing on your network, and are the ones to start with.

| Way | Works for | Encrypted | Who can reach the sign-in page |
|---|---|---|---|
| [A chat app](#from-the-claude-chatgpt-or-grok-app) | asking your agent, anywhere. Not the dashboard or the apps | yes | nobody |
| [Paired computer](#from-a-paired-computer) | a laptop or desktop, anywhere | yes | only the computers you paired |
| [Your phone](#from-your-phone) | seeing how things are and approving changes, anywhere, and [your apps](#your-apps-on-the-phone) with a second website | yes | only the phones you paired |
| Home network | every device at home | **no** | everyone on your network |
| VPN | your devices, anywhere | yes | everyone on your VPN |
| [Built-in HTTPS](https.md) | browsers with DNS access to selected names | yes | everyone who can reach the HTTPS listener |
| Reverse proxy | any browser | yes | everyone who can reach the proxy |

The settings are in `/etc/trine/config.toml`. After a change:

```sh
sudo systemctl restart trine-engine trine-web trine-door
trine doctor
```

On a Mac, the first is
`for part in engine web door; do sudo launchctl kickstart -k system/trine.$part; done`.

Two things hold for every way:

- `url` is the only address Trine answers to, besides `localhost`. Anything else is refused.
- Each app needs its own name below `url`. Use a DNS name for the box and point each app name
  you want to use at it. A wildcard DNS record can cover all the app names.

**Some apps need an `https://` address.** Vaultwarden's page refuses every `http://` one, also
`http://vaultwarden.localhost:7474`, so it needs [built-in HTTPS](https.md) or a
[reverse proxy](#reverse-proxy-with-your-own-domain-and-https). The pages of Actual Budget and Pocket ID work at
`*.localhost`, but not at a plain `http://` name on a home network or VPN. Trine says so before it installs such
an app, and beside its address afterwards. You can install it first and set up HTTPS later.

Trine refuses what one app's page tries to write to another app. Over plain HTTP your browser says
less, so a page can still make it open another app's pages, though not see them.

## From the Claude, ChatGPT or Grok app

You look after the server by chatting, in the app on your phone, on your computer or on its website.
You paste one message, and there is nothing to install.

**This is newer than Trine 0.3.0.** It comes with the next release.

1. The first time, let the app's own computer reach the internet:

   | App | Setting |
   |---|---|
   | Claude | Settings, Capabilities: turn on “Allow network egress” and choose “All domains” |
   | ChatGPT | Settings, Data controls, Work network access: turn on “Allow public internet access”. Then chat under Work |
   | Grok | None that we know of |

2. In the dashboard under Agents, choose Copy message. Or run `trine pair --owner` on the server.
3. Paste it in a new chat and send it. The agent connects and tells you how the server is.

**A new chat needs a new message.** The app gives each chat a computer of its own, which knows nothing of the
last one. A message works once, for ten minutes, but the chat stays connected. All chats of an app are one line
under Agents, and Disconnect there ends them all. Trine keeps the 20 newest of each app.

**When you have to decide**, the agent asks you in the chat for what can be undone, such as removing an app
with its data kept. What can't be, or what lets an app reach further, only you can decide, in Trine itself.
For that the agent gives you a link. It opens anywhere once you have [connected your phone](#from-your-phone),
and until then only on the server.

**How it gets here.** The app runs the `trine` command on its maker's computer. That calls out to your server
like a [paired computer](#from-a-paired-computer) does, through a relay that can't read along.

**Dangers.**

- The app's maker can read the chat, with all that your server answers there, and has the key of that chat on
  its computers. The key does what an agent may. It never opens the dashboard.
- Trine can't see who typed the answer that the agent passes on. To decide everything in Trine itself, set
  `approve = "dashboard"` in the server's settings.
- Whoever uses a message first is let in with it. Paste it only in a chat of your own.

## From a paired computer

Ask a connected agent to pair a laptop, or run `trine pair laptop --owner` on the server. Approve the new device and run the command Trine
gives you on the laptop. With Trine already installed, that command is `trine join CODE`. A
code works once for ten minutes. The command offers to register Trine with the agents it finds.
To connect one agent later, run `trine connect-agents codex` or `trine connect-agents grok`
on that laptop. Keep the code out of chat.

**For Codex and other agents**, start a fresh conversation and ask which Trine server and
identity they see in `status`. A paired Codex client should see `codex@laptop` and Grok Build
should see `grok@laptop`. For OpenCode, run `trine connect-agents opencode` and check for
`opencode@laptop` in a fresh session. Codex starts
`trine mcp --as codex` locally and speaks MCP over standard input and output. Trine reads the
device key, connects through iroh to `trine door` on the server and sends requests to the
engine. The engine checks the device on every request. For the client on the server itself,
Trine uses a local Unix socket.

If this computer needs an HTTP proxy to reach the iroh relay, set `HTTPS_PROXY` in the
environment that starts the CLI. For a server without systemd, set it where `trine serve` starts. The Codex and Grok registrations pass proxy variables at
launch. Re-run `trine connect-agents codex` or `trine connect-agents grok` to update an older
registration. A local guide lookup can succeed offline. Use `status` to test the connection.

**For a browser**, run this on the paired laptop:

```sh
trine connect
```

Open `http://localhost:7474` there while it runs. Browsers lead `*.localhost` to your own computer by
themselves, so apps work too. If one doesn't open in Safari, use Firefox or Chrome. Change nothing on the
box.

The laptop can be Linux or a Mac with Apple silicon. On Windows, use WSL.

**How they find each other.** Both call out to a relay, which brings them together. Where their networks
allow it, they go on without it. No port is opened, and the box calls no relay as long as nothing is
paired. A relay sees which two are connected, from where, and how much they send, but can't read it. The
public ones belong to the makers of [iroh](https://www.iroh.computer), who promise nothing about them.
Without a direct way they are slow, about 50 KB a second: enough for agents, but an app's page can take a
minute. To use one of your own, and nothing of theirs:

```toml
relay = "https://relay.example.org"
```

Things that you paired before then need pairing again, because their keys say where to look.

For a relay on the same computer, list its exact loopback host in `NO_PROXY` or `no_proxy`
if your environment uses an HTTP proxy. For example, a test relay on `127.0.0.1` needs
`127.0.0.1` in that list. Trine keeps using the proxy for remote relays.

**Dangers.** Whatever runs as you on the laptop can use its key, `~/.config/trine/key`, and do what your
agents may. It still needs your password for the dashboard. If you lose the laptop, disconnect it: on your
phone or in the dashboard under Agents, or with `trine shut-out laptop --owner`.

**With SSH instead**, if you have that set up:

```sh
ssh -N -L 7474:127.0.0.1:7474 you@box
```

## From your phone

Your agent asks you before it does something serious, such as erasing an app or opening it to the internet.
Connect your phone once, and the agent's link opens that change on it wherever you are. You read what would
happen and confirm with your fingerprint, your face or the phone's screen lock. Then the agent carries on.
It takes no open port, no domain, no VPN and no app to install.

**This is newer than Trine 0.3.0.** It comes with the next release.

**To connect it**, you need a screen besides the phone, because the phone scans a picture there.

1. In the dashboard under Agents, choose Connect your phone. Or run `trine pair phone --phone --owner` on the
   server. Or ask your agent to connect your phone and approve that in the dashboard.
2. Point the phone's camera at the picture and open the link. It works once, for ten minutes.
3. On an iPhone, add the page to the home screen first, then open it from there. Safari and the home screen
   don't share what they keep, and Safari forgets it after a while.
4. Connect with your fingerprint, face or screen lock. The phone makes a passkey for Trine, which locks what it
   keeps. Then sign in with your Trine password, and with a code if you use an
   [authenticator](design.md#approving-in-the-chat).

You need a current Chrome or Safari and a phone with a screen lock. The page is Trine's own, at
`https://srikanth235.github.io/trine/`.

**From then on** you see there what the dashboard shows and can approve any change. Your agent gives you the
phone's link first. On an iPhone a link in a chat opens in Safari. Open Trine from the home screen instead:
the change waits there too.

Trine opens on the phone with your fingerprint, face or screen lock. It asks for your password again only
after you sign out there, change it or [lock Trine down](emergency.md). The phone stays connected until you
disconnect it.

**What others see.** The page is a file on GitHub Pages. GitHub sees that a browser loaded it, and from where.
What follows the `#` in a link stays on the phone. What the page and your server say to each other goes
through [relays](#from-a-paired-computer), like a paired computer's, but always, because a browser has no
direct way. They see who is connected and how much is sent, but can't read it. Your server takes nothing
from that website. It believes only your phone's own keys.

**Dangers.**

- While Trine is open on the phone, whoever holds it can look around and make ordinary changes. What needs
  your private review needs your finger, face or screen lock each time. If you lose the phone,
  [disconnect it](emergency.md#if-you-can-still-sign-in).
- **Whoever can change that page could misuse it while it is open on your phone.** It could read what you see,
  make ordinary changes, and show you one thing while you confirm another. The same goes for any other page at
  `srikanth235.github.io`. That is why it is Trine's own and not some other service's. You still rely on
  Trine's GitHub account and on GitHub. To rely on neither, [build a copy](../web/phone.sh), put it on an
  https address that serves nothing else and say where, in the server's settings:

```toml
phone_page = "https://trine-phone.example.org/"
```

It is the address of a folder and ends in `/`. Restart Trine as [above](#reaching-trine-from-other-devices)
and pair your phones again: a passkey belongs to one website. With a [`relay` of your own](#from-a-paired-computer)
you need a copy too, built for that relay. Trine's page may only call the public ones, so the server refuses
to pair a phone until `phone_page` names yours.

### Your apps on the phone

Choose **Open** at an app, and it fills the screen of the phone, at home or away. You needn't sign in to the
apps that use [the one sign-in](people.md): your server knows whose phone it is. The owner's phone opens them
as the first admin. **Trine** at the top leads back.

**Trine's own page can't do this yet.** It takes a second website, and so far you have to provide both. An app
is somebody else's program. On a website of its own, the browser keeps it away from your phone's key and from
what Trine shows. So the second one needs an https address that differs from the page's in more than the folder,
with nothing else there. Then [build the page](../web/phone.sh) for it:

```sh
TRINE_WINDOW=https://apps.example.org pnpm --dir web build:phone
```

Put `web/phone` where your page is, and what is in `web/window` at the top of the second website. Then name both
in the settings and restart Trine:

```toml
phone_page = "https://trine-phone.example.org/"
phone_window = "https://apps.example.org"
```

From then on the others at home can [connect their phones](people.md#on-their-own-phones) too.

It is for looking something up or adding an entry, not for films or a first upload of all your photos: the
public relays pass on about 50 KB a second. So the first time a large app such as Immich or Actual takes a
minute or more to open. Its programs stay on the phone after that, and it opens in a few seconds. What you see
in it doesn't stay there. Besides that:

- One app is open at a time in each browser. What you typed and didn't save is gone when you leave it.
- Links that lead out of the app open in the browser. Addresses that an app shows for other programs to use,
  such as Forgejo's for a clone, don't work elsewhere.
- Miniflux and Forgejo ask for one tap on their sign-in button the first time, and Actual each time.
- Actual sends an entry to the server about a second after you make it. Wait for that before you leave it.
- An app's own phone app, such as Immich's, can't use this way. It needs [HTTPS](https.md) or a
  [VPN](#vpn-such-as-tailscale).

This has been tested in Chromium over the public relays, with Immich, Actual, Forgejo, Miniflux, Mealie and Uptime
Kuma in containers. It hasn't been tested on an iPhone yet.

## Cloud sessions, such as those of Claude Code

A cloud session of a coding agent runs on a new computer each time, so it gets a key that lasts. Run
`trine pair cloud --cloud --owner` on the server. It tells you three things to put in the settings of your
cloud environment: the variable `TRINE_KEY`, a line for the setup script, and a host that its network has
to allow.

**For Codex CLI**, set `TRINE_KEY` in the environment where Codex runs. With Trine installed,
run `trine connect-agents codex` in the setup script. Setup can run before the variable is
available. Start a new session and ask Codex to call Trine's `status`. For the example above,
the server should report `codex@cloud`. A cloud key gives access to MCP through iroh. It
cannot open the dashboard or the apps in a browser. To decide from the phone you chat on, connect
[the phone itself](#from-your-phone) too.

If Codex reports an unpaired computer, check that the variable reaches the Codex process.
Re-run `trine connect-agents codex` after upgrading an older registration. A current Codex
CLI with `app-server` support is needed. The registration lists `TRINE_KEY` and
`XDG_CONFIG_HOME` under `env_vars`. Never paste the key into chat, command arguments or
Codex settings.

**For Grok Build**, run `trine connect-agents grok` in setup. Set `TRINE_KEY` in the cloud
environment before starting Grok. The registration uses variable names so Grok can pass the
key and `XDG_CONFIG_HOME` to Trine at launch. Keep the key out of chat and configuration files.
Use `grok mcp doctor trine` to check tool discovery, then ask Grok for Trine's `status` in a
fresh chat. Check for `grok@cloud`. A successful tool listing alone cannot confirm pairing.
For private decisions, follow the change link on your connected phone, on the server or on a paired
computer.

**For OpenCode**, run `trine connect-agents opencode` in setup. Set `TRINE_KEY` in the cloud
environment before starting OpenCode. Ask it to call `trine_status` and check for
`opencode@cloud`. Keep the key out of chat and the plugin file.

**Dangers.** Everyone who can see the settings of that environment has the key, and so has everything
that runs in its sessions. So make an environment of its own for this if you share yours. The key grants
agent access. Every agent needs private owner approval for permanent deletion and pairing.
`trine shut-out cloud --owner` ends the key.

## Home network

The owner can approve an agent's `web_access` proposal to close an app or temporarily open
its existing route to everyone who can reach it. A `rate_limit` proposal sets one expiring
HTTP budget across all clients of that app. These apply to new web requests and leave the
dashboard available. Keep app sign-in and network controls in place.
See [gateway controls](gateway.md) and [request filtering](request-filter.md).

```toml
listen = "0.0.0.0:7474"
url = "http://home.lan:7474"
```

`home.lan` and every name below it (`*.home.lan`) must lead to the box. Names ending in `.local`
don't work for this. Ways to do it:

- your router's or Pi-hole's DNS, if it can answer for all names below one. In dnsmasq:
  `address=/home.lan/192.168.1.10`
- a public service that answers with the address in the name, such as
  `url = "http://192-168-1-10.sslip.io:7474"`. It needs the internet, you rely on someone else's
  DNS, and some routers refuse such answers.

Open the port if the box has a firewall:

```sh
sudo ufw allow from 192.168.1.0/24 to any port 7474        # Ubuntu, Debian
sudo firewall-cmd --permanent --add-port=7474/tcp && sudo firewall-cmd --reload   # Fedora
```

**Dangers.** This is plain HTTP. Anyone on the network, including a guest or a hacked television,
can read your password, your session and what you do in your apps. Never forward this port from
your router to the internet.

## VPN, such as Tailscale

Listen on the box's address in the VPN, so that nothing else can connect:

```toml
listen = "100.101.102.103:7474"                    # `tailscale ip -4`
url = "http://100-101-102-103.sslip.io:7474"
```

Tailscale's own names (`box.your-tailnet.ts.net`) have no names below them, so apps can't use them.
Use `sslip.io` as above, or a domain of yours with a `*` record pointing at the VPN address.

**Dangers.** Everyone and everything on your VPN can reach the sign-in page. The VPN encrypts the
way; the browser still calls it "not secure", and [some apps](#reaching-trine-from-other-devices) don't work
without HTTPS.

## Built-in HTTPS

Trine can serve the dashboard and selected apps on a separate HTTPS port. Keep the original
HTTP listener on loopback. Ask your agent to read `gateway`, review the names with you and
preview an `https` proposal. You decide privately. Keep a paired computer connected so you can
still administer the server if the public address fails.

For automatic certificates, you need public DNS and a route from TCP 443 to Trine's HTTPS
port. Both staging and production can make the dashboard and selected apps reachable from
the internet. First check that each app [asks who comes](people.md). For local testing, you can supply your own certificate and
keep both listeners on loopback. Follow the [HTTPS guide](https.md) for setup and shutdown.

## Reverse proxy with your own domain and HTTPS

If you already run a reverse proxy, leave Trine's extra HTTPS listener disabled. Keep Trine
on `127.0.0.1` and have the proxy on the box handle HTTPS. The proxy determines which app
names are reachable through this route. Review its rules separately.

```toml
url = "https://home.example.org"
```

You need DNS records for `home.example.org` and `*.home.example.org`, and a certificate for both.
A certificate for `*` needs the DNS challenge.

With [Caddy](https://caddyserver.com/docs/caddyfile), built with your DNS provider's module:

```
{
    servers {
        strict_sni_host on
    }
}
home.example.org, *.home.example.org {
    tls {
        dns <provider> <api token>
    }
    reverse_proxy 127.0.0.1:7474
}
```

With nginx:

```nginx
map $http_upgrade $connection_upgrade { default upgrade; '' close; }
server {
    listen 443 ssl;
    server_name home.example.org *.home.example.org;
    ssl_certificate     /etc/letsencrypt/live/home.example.org/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/home.example.org/privkey.pem;
    client_max_body_size 0;
    if ($ssl_server_name != $host) { return 421; }
    location / {
        proxy_pass http://127.0.0.1:7474;
        proxy_set_header Host $host;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_read_timeout 1h;
    }
}
```

An app that signs people in at another app, such as Pocket ID, opens that app's address from the
server. Trine looks the name up there and connects to your proxy, wherever it is. Try it on the server:

```sh
curl -I https://pocket-id.home.example.org
```

Many home routers don't lead back in. If this fails, add the name to `/etc/hosts` on the server with
your proxy's address, such as `127.0.0.1 pocket-id.home.example.org`. This works for every app that
is linked to it.

Trine lets such an app send only TLS for that one name. What it asks for inside is up to your proxy.
`strict_sni_host` and the `421` line above refuse a request for any other site. Keep them if the
proxy serves more than this app.

**Dangers.** If the internet can reach it, so can everyone on the internet. They can try passwords
on your dashboard, and attack every app's sign-in and its bugs. Trine slows wrong passwords down,
but behind a proxy all visitors count as one, so an attacker can also make you wait. Use a long
password. Better, let only your VPN or home network reach the proxy.

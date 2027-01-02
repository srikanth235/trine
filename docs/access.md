# Reaching Trine from other devices

At first only the server itself can open Trine, at `http://localhost:7474`, and each app one name below it, such
as `http://miniflux.localhost:7474`. Each way below opens it a little further. None opens anything on your router,
and you can use several.

| Way | Works for | Who can reach the sign-in page |
|---|---|---|
| [A chat app](#from-the-claude-chatgpt-or-grok-app) | asking your agent, anywhere. Not the dashboard or the apps | nobody |
| [An address for your home](#an-address-for-your-home) | the dashboard and your apps, in any browser at home | everyone on your home network |
| [Connected device](#from-a-connected-device) | you, in the browser of a phone, tablet or computer, anywhere: seeing how things are, approving changes, and [your apps](#your-apps-on-a-connected-device) with a second website | only the devices you connected |
| [Paired computer](#from-a-paired-computer) | the agents on a laptop or desktop, anywhere, and the browser there | only the computers you paired |
| [Your own web proxy](#your-own-web-proxy) | any browser, if you already run one | everyone your proxy lets in |

All of them are encrypted.

**Connected or paired?** A connected device is for a person. You open Trine in its browser, and nothing is installed.
A paired computer is for agents. It has the `trine` program, and agents there use your server with it. One computer
can be both.

## An address for your home

Everyone at home can then open your apps in a browser, such as `https://photos.ana.duckdns.org`, with nothing to
install. It is free. The name comes from [DuckDNS](https://www.duckdns.org) and the certificate from
[Let's Encrypt](https://letsencrypt.org).

1. Open [duckdns.org](https://www.duckdns.org), sign in there and add a name of your own.
2. In the dashboard under The server, choose Open it to everyone at home. Or tell your agent the name, or run
   `trine address ana.duckdns.org --why "For everyone at home"`.
3. Trine shows what will change and asks you, not your agent, for the token from that page.

It takes some minutes. If it doesn't work, Trine says why and nothing has changed. The dashboard moves to the new
address too, and `http://localhost:7474` goes on working on the server. Apps that know their own address restart.
Passkeys belong to an address, so everyone needs [a new sign-in link](people.md) after it.

**Nobody away from home gets in.** The name leads to the server's address on your home network, which means nothing
elsewhere, and Trine answers only to computers there. From then on Trine looks after it: it tells DuckDNS when your
network gives the server another address, and renews the certificate.

**If it doesn't open**, `trine status` and the dashboard say what Trine knows about it.

- *Many routers hide names that lead home.* They call it DNS rebind protection. Allow the name in the router's settings.
- *Another program has port 443.* Choose another with `--port 8443`. Then it is part of the address.
- *The server has a firewall.* Let your home network in, such as with
  `sudo ufw allow from 192.168.1.0/24 to any port 443`.

`trine address localhost --why "…"` takes the address back. So does undoing the change.

**Dangers.**

- Whoever is on your home network can try the sign-in pages, also a guest. Keep guests on the guest network, and
  check that each app [asks who comes](people.md).
- DuckDNS and Let's Encrypt learn the name and your server's address at home. So can anyone, because both publish
  them. They don't learn which apps you have. Whoever has the DuckDNS token could lead the name elsewhere, so keep it
  like a password.
- Both are run by others, who promise nothing. Without DuckDNS the name stops working, without Let's Encrypt the
  certificate ends within three months. The other ways don't need them.

**Some apps need it.** Vaultwarden's page refuses every `http://` address, also `http://vaultwarden.localhost:7474`.
Trine says so before it installs such an app, and beside its address afterwards.

## From the Claude, ChatGPT or Grok app

You look after the server by chatting, in the app on your phone, on your computer or on its website.

1. Open Trine, on [a connected device](#from-a-connected-device) or on the server. On its first page, or under Agents,
   choose **Claude**, **ChatGPT** or **Grok**. The app opens in a new chat with a message in it.
2. Send the message. The agent connects and tells you how the server is.

If the app opens without the message, go back and tap it once more, or paste: Trine has copied the message too. That
can happen when you have to sign in to the app first. None of the three apps promises that such a link works, and
Trine has not tried them on a real phone yet. With only a terminal on the server, `trine pair --owner` prints the
message.

**If the chat says that it can't reach the server**, the app's own computer may not use the internet. Allow it once, on
the app's website. The [plugin](../plugin/README.md) is optional: with it you can say “my server” in any chat, and the
chat knows what to do.

| App | Setting | Plugin |
|---|---|---|
| Claude | Settings, Capabilities: turn on “Allow network egress” and choose “All domains” | Plugins, Add, Add marketplace: `srikanth235/trine` |
| ChatGPT | Settings, Data controls, Work network access: turn on “Allow public internet access”. Then chat under Work | Plugins, Skills, Create: upload `trine-skill.zip` |
| Grok | None that we know of | Skills, Import: `trine-skill.zip` |

`trine-skill.zip` is in the [latest release](https://github.com/srikanth235/trine/releases/latest).

**A new chat needs a new message.** The app gives each chat a computer of its own, which knows nothing of the
last one. A message works once, for ten minutes, but the chat stays connected. All chats of an app are one line
under Agents, and Disconnect there ends them all. Trine keeps the 20 newest of each app.

**When you have to decide**, the agent asks you in the chat for what can be undone, such as removing an app
with its data kept. What can't be, or what lets an app reach further, only you can decide, in Trine itself.
For that the agent gives you a link. It opens anywhere once you have [connected a device](#from-a-connected-device),
such as your phone, and until then only on the server.

**How it gets here.** The app runs the `trine` command on its maker's computer. That calls out to your server
like a [paired computer](#from-a-paired-computer) does, through a relay that can't read along.

**Dangers.**

- The app's maker can read the chat, with all that your server answers there, and has the key of that chat on
  its computers. The key does what an agent may. It never opens the dashboard.
- Trine can't see who typed the answer that the agent passes on. To decide everything in Trine itself, set
  `approve = "dashboard"` in [the settings file](#the-settings-file).
- Whoever uses a message first is let in with it. Send it only in a chat of your own.

## From a paired computer

This lets the agents on another computer use your server. To only open Trine there yourself, without installing
anything, [connect it](#from-a-connected-device) instead.

Run `trine pair laptop --owner` on the server, or ask a connected agent to pair a laptop and approve it. Trine
gives you a command for the laptop. With Trine already installed, that is `trine join CODE`. A code works once,
for ten minutes. Keep it out of chat.

Agents on the laptop then use the command `trine` as they would on the server. The command teaches it to those it
finds, by putting its skill in their folders. `trine connect-agents codex` does that later for one more. Ask in a
fresh conversation which server and identity they see: `trine status` says `claude@laptop` for Claude Code, and
`shell@laptop` for an agent that doesn't say its name. Codex asks you
before it runs `trine`, because its sandbox keeps programs off the network.

If this computer needs an HTTP proxy to reach the iroh relay, set `HTTPS_PROXY` where the agent runs. For a server
without systemd, set it where `trine serve` starts. A guide can be read offline, so use `trine status` to test the
connection.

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
minute. To use one of your own, and nothing of theirs, name it in [the settings file](#the-settings-file):

```toml
relay = "https://relay.example.org"
```

Things that you paired before then need pairing again, because their keys say where to look.

For a relay on the same computer, list its exact loopback host in `NO_PROXY` or `no_proxy`
if your environment uses an HTTP proxy. For example, a test relay on `127.0.0.1` needs
`127.0.0.1` in that list. Trine keeps using the proxy for remote relays.

**Dangers.** Whatever runs as you on the laptop can use its key, `~/.config/trine/key`, and do what your
agents may. It still needs your password for the dashboard. If you lose the laptop, disconnect it: on a
connected device or in the dashboard under Agents, or with `trine shut-out laptop --owner`.

**With SSH instead**, if you have that set up:

```sh
ssh -N -L 7474:127.0.0.1:7474 you@box
```

## From a connected device

Your agent asks you before it does something serious, such as erasing an app or opening it to the internet.
Connect your phone, tablet or computer once, and the agent's link opens that change on it wherever you are. You read
what would happen and confirm with your fingerprint, face or screen lock. Then the agent carries on.
It takes no open port, no domain, no VPN and no app to install.

**To connect one**, you need the dashboard or a terminal of the server on another screen, because Trine shows a picture
and a short code there.

1. In the dashboard under Agents, choose Connect a device. Or run `trine pair phone --phone --owner` on the
   server, with any name for the device: `--phone` is for a tablet or computer too. Or ask your agent to connect it
   and approve that in the dashboard.
2. On a phone or tablet, point the camera at the picture and open the link. On a computer, open the page that Trine
   names beside the code and type the code there. It works once, for ten minutes. If the code finds nobody, check that
   the clocks of both are right, or use the picture: it doesn't need them.
3. On an iPhone or iPad, add the page to the home screen first, then open it from there. On a Mac with Safari, choose
   File, Add to Dock, open it from the Dock and type the code there. Safari and such an icon don't share what
   they keep, and Safari forgets it after a while.
4. Connect with your fingerprint, face or screen lock. The device makes a passkey for Trine, which locks what it
   keeps. That is all: it asks for no password.

**The code is the key.** Whoever uses it first gets in as you, so give it to nobody and never paste it in a chat. You
can make one on any device that is connected already, on the server, and in its terminal. For the devices of the others
at home there are [codes of their own](people.md#on-their-own-devices), under People.

The page is Trine's own, at `https://srikanth235.github.io/trine/`.

**What it needs.** A current browser, and a way to unlock the device that the browser can use for passkeys:

| Device | What confirms it's you | From which version on |
|---|---|---|
| iPhone or iPad | Face ID, Touch ID or the code | iOS or iPadOS 18 |
| Android | Fingerprint, face or screen lock | A current Chrome |
| Mac | Touch ID or the Mac's password | macOS 15. In Chrome, save the passkey in iCloud Keychain, not in the Chrome profile |
| Windows | Windows Hello: fingerprint, face or PIN | Windows 11 24H2 with the updates since February 2026, in Chrome or Edge 147 or Firefox 148 |
| Linux | Mostly nothing that a browser can use | Approve on another device, or [pair the computer](#from-a-paired-computer) and run `trine connect` |

Where the browser can't do it, the page says so and the code stays unused. These versions are what
[others found](https://www.corbado.com/blog/passkeys-prf-webauthn). Trine itself was tried in Chromium with a made-up
fingerprint sensor so far, and not yet on a real iPhone, Mac or computer with Windows.

**From then on** you see there what the dashboard shows and can approve any change. Your agent gives you the
link for your connected devices first. On an iPhone a link in a chat opens in Safari. Open Trine from the home screen
instead: the change waits there too.

Trine opens there with your fingerprint, face or screen lock. It asks for your password only after you changed it or
[locked Trine down](emergency.md), once. The device stays connected until you disconnect it under Agents, or choose
**Forget this server** on it. You find that in its menu, and on the page that says your server isn't answering.

**What others see.** The page is a file on GitHub Pages. GitHub sees that a browser loaded it, and from where.
What follows the `#` in a link stays on the device. What the page and your server say to each other goes
through [relays](#from-a-paired-computer), like a paired computer's, but always, because a browser has no
direct way. They see who is connected and how much is sent, but can't read it. Your server takes nothing
from that website. It believes only the keys of your own devices.

Whoever runs the relay could also try to guess a code that waits there. There are 512 billion, each try is slow on
purpose, and after ten minutes it starts from nothing. To get through half of them in that time takes hundreds of
thousands of graphics cards. A right guess would let them in as you, and use the code up, so yours stops working. If a
code that you typed correctly doesn't work, look under Agents for a device you don't know and disconnect it. The
picture and its link can't be guessed at all.

**Dangers.**

- While Trine is open there, whoever holds the device can look around and make ordinary changes. What needs
  your private review needs your fingerprint, face or screen lock each time. Whoever knows the PIN or password of
  the device can give that too, so connect only a device and an account on it that are yours alone. If you lose it,
  [disconnect it](emergency.md#if-you-can-still-sign-in).
- **Whoever can change that page could misuse it while it is open on your device.** It could read what you see,
  make ordinary changes, and show you one thing while you confirm another. The same goes for any other page at
  `srikanth235.github.io`. That is why it is Trine's own and not some other service's. You still rely on
  Trine's GitHub account and on GitHub. To rely on neither, [build a copy](../web/phone.sh), put it on an
  https address that serves nothing else and say where, in [the settings file](#the-settings-file):

```toml
phone_page = "https://trine-phone.example.org/"
```

It is the address of a folder and ends in `/`. Restart Trine and connect your devices again: a passkey belongs to one website. With a [`relay` of your own](#from-a-paired-computer)
you need a copy too, built for that relay. Trine's page may only call the public ones, so the server refuses
to connect a device until `phone_page` names yours.

### Your apps on a connected device

Choose **Open** at an app, and it fills the page, at home or away. You needn't sign in to the
apps that use [the one sign-in](people.md): your server knows whose device it is. The owner's devices open them
as the first admin. **Trine** at the top leads back.

**Trine's own page can't do this yet.** It takes a second website, and so far you have to provide both. An app
is somebody else's program. On a website of its own, the browser keeps it away from your device's key and from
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

From then on the others at home can [connect their devices](people.md#on-their-own-devices) too.

It is for looking something up or adding an entry, not for films or a first upload of all your photos: the
public relays pass on about 50 KB a second. So the first time a large app such as Immich or Actual takes a
minute or more to open. Its programs stay on the device after that, and it opens in a few seconds. What you see
in it doesn't stay there. Besides that:

- One app is open at a time in each browser. What you typed and didn't save is gone when you leave it.
- Links that lead out of the app open in the browser. Addresses that an app shows for other programs to use,
  such as Forgejo's for a clone, don't work elsewhere.
- Miniflux and Forgejo ask for one tap on their sign-in button the first time, and Actual each time.
- Actual sends an entry to the server about a second after you make it. Wait for that before you leave it.
- An app's own phone app, such as Immich's, can't use this way. At home it can use
  [the address for your home](#an-address-for-your-home).

This has been tested in Chromium over the public relays, with Immich, Actual, Forgejo, Miniflux, Mealie and Uptime
Kuma in containers. It hasn't been tested on an iPhone yet.

## Cloud sessions, such as those of Claude Code

A cloud session of a coding agent runs on a new computer each time, so it gets a key that lasts. Run
`trine pair cloud --cloud --owner` on the server. It tells you three things to put in the settings of your
cloud environment: the variable `TRINE_KEY`, a line for the setup script, and a host that its network has
to allow.

Setup can run before the variable is there. Start a new session and ask for `trine status`: the server should
report `claude@cloud`, or `shell@cloud` for another agent. If it says that the computer isn't paired, check
that the variable reaches the session. Never paste the key in a chat, a command or a file.

A cloud key does what an agent may. It cannot open the dashboard or the apps in a browser. To decide on the device
you chat on, connect [the device itself](#from-a-connected-device) too.

**Dangers.** Everyone who can see the settings of that environment has the key, and so has everything
that runs in its sessions. So make an environment of its own for this if you share yours. The key grants
agent access. Every agent needs private owner approval for permanent deletion and pairing.
`trine shut-out cloud --owner` ends the key.

## Your own web proxy

If you run one already, such as Caddy or nginx, it can answer at a name of your own and pass it on to Trine. That is
also the way to put your apps on the internet, which Trine doesn't do by itself.

1. Point `home.example.org` and `*.home.example.org` at your proxy, with a certificate for both. One for `*` needs the
   DNS challenge.
2. Have the proxy pass them on to port 7474 on the server, as below. On another computer, it also needs Trine to listen
   on the network: set `listen` in [the settings file](#the-settings-file) to the server's address there, and let only the
   proxy reach it.
3. Run `trine address home.example.org --proxy --why "My own proxy answers there"`, or ask your agent, and approve it.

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

Many routers don't lead back in. If this fails, add the name to `/etc/hosts` on the server with
your proxy's address, such as `127.0.0.1 pocket-id.home.example.org`. This works for every app that
is linked to it.

Trine lets such an app send only TLS for that one name. What it asks for inside is up to your proxy.
`strict_sni_host` and the `421` line above refuse a request for any other site. Keep them if the
proxy serves more than this app.

**Dangers.** If the internet can reach it, so can everyone on the internet. They can try passwords
on your dashboard, and attack every app's sign-in and its bugs. Trine slows wrong passwords down,
but behind a proxy all visitors count as one, so an attacker can also make you wait. Use a long
password. Better, let only your home network reach the proxy.

## The settings file

`/etc/trine/config.toml` holds only what no agent may even ask for, such as how changes are approved. All of it is
optional, and the file says what each line does. After a change:

```sh
sudo systemctl restart trine-engine trine-web trine-door
trine doctor
```

On a Mac, the first is `for part in engine web door; do sudo launchctl kickstart -k system/trine.$part; done`.

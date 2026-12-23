# Reaching Trine from other devices

Out of the box Trine listens on `127.0.0.1:7474`: only the box itself can reach it. The dashboard
is at `http://localhost:7474` and each app one name below, such as `http://miniflux.localhost:7474`.

Pick one of the ways below. The first opens nothing on your network, and is the one to start with.

| Way | Works for | Encrypted | Who can reach the sign-in page |
|---|---|---|---|
| SSH tunnel | a laptop or desktop | yes | only who can sign in over SSH |
| Home network | every device at home | **no** | everyone on your network |
| VPN | your devices, anywhere | yes | everyone on your VPN |
| Reverse proxy | any browser | yes | everyone who can reach the proxy |

The settings are in `/etc/trine/config.toml`. After a change:

```sh
sudo systemctl restart trine-engine trine-web
trine doctor
```

On a Mac, the first is
`sudo launchctl kickstart -k system/trine.engine && sudo launchctl kickstart -k system/trine.web`.

Two things hold for every way:

- `url` is the only address Trine answers to, besides `localhost`. Anything else is refused.
- Each app needs its own name below `url`, so `url` has to be a name, not an IP address, and every
  name below it has to lead to the box too (a "wildcard").

Trine refuses what one app's page tries to write to another app. Over plain HTTP your browser says
less, so a page can still make it open another app's pages, though not see them.

## SSH tunnel

On your laptop, with Trine installed there (Linux):

```sh
trine connect you@box
```

On macOS or Windows, or without `trine`:

```sh
ssh -N -L 7474:127.0.0.1:7474 you@box
```

Then open `http://localhost:7474`. Change nothing on the box. Browsers lead `*.localhost` to your
own computer by themselves, so apps work too. If one doesn't open in Safari, use Firefox or Chrome.

The port has to be the same on both ends.

## Home network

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
way; the browser still calls it "not secure", and some apps refuse features without HTTPS.

## Reverse proxy with your own domain and HTTPS

Trine stays on `127.0.0.1`, and a web server on the box does HTTPS in front of it.

```toml
url = "https://home.example.org"
```

You need DNS records for `home.example.org` and `*.home.example.org`, and a certificate for both.
A certificate for `*` needs the DNS challenge.

With [Caddy](https://caddyserver.com/docs/caddyfile), built with your DNS provider's module:

```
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

**Dangers.** If the internet can reach it, so can everyone on the internet. They can try passwords
on your dashboard, and attack every app's sign-in and its bugs. Trine slows wrong passwords down,
but behind a proxy all visitors count as one, so an attacker can also make you wait. Use a long
password. Better, let only your VPN or home network reach the proxy.

## Agents on another computer

The easiest is not to need this: run the agent on the box, and reach the agent from elsewhere with its
own app or website. Otherwise there are two ways.

**MCP over SSH.** Works from any computer, and there is no token. On the box, as the user you sign in
as, run `trine connect-agents` once, which lets that user in. Then on the laptop:

```sh
claude mcp add --scope user trine -- ssh you@box trine mcp --as laptop --approve
```

Codex has the same `mcp add trine -- …`. So have OpenCode and Pi, but leave out `--approve` there: they
run tools without asking you, and then you decide in the dashboard. This needs an SSH key, because
there is nowhere to type a password.

**`trine` on the laptop** (Linux), over the tunnel or any of the addresses above. Trine can't tell who
runs it there, so this needs a token:

```sh
export TRINE_URL=http://localhost:7474    # your `url`, if not the tunnel
trine add-agent laptop --owner --save     # asks your password
claude mcp add --scope user trine -- env TRINE_URL=$TRINE_URL trine mcp --approve
```

Everything that runs as you on the laptop can read the token.

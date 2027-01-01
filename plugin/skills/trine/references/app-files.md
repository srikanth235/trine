# Writing app files

Start from the project's official deployment documentation for the version you install.
Use the `projects` guide for public GitHub links and apps without a catalog entry.

```toml
name = "miniflux"                 # its name in every command and in its address
title = "Miniflux"
about = "A quiet feed reader."    # one sentence
website = "https://miniflux.app"
first_use = "Sign in as admin. The password is under Secrets on the app's page."  # told to the owner after installing
memory = "512M"                   # for the whole app
disk = "2G"                       # can grow later, so start small
# cpus = 1

[web]                             # leave out if it has no web page
port = 8080                       # the port inside the container
health = "/healthcheck"           # answers below 400 without signing in; "/" if not given
# needs_https = "always"          # only when its page doesn't work at an http:// address, see below

# [sign_in]                       # one sign-in for the household, see "One sign-in for everyone"

[network]                         # leave out if it needs nothing outside
outbound = ["https"]              # any public site on port 443, or "smtp.example.com:587" for one place

# [folders]                       # files that other apps or a drive have: see the guide `folders`
# films = { from = "drive:1A2B-3C4D/Films" }
# [home]                          # devices in the home network: see the guide `networking`
# reach = ["192.168.1.20:443"]

[secrets]                         # names: lowercase, digits, underscores
database = { generate = 32 }      # Trine makes it
admin = { generate = 20, about = "Password for the user admin" }
mail = { about = "Password of the mail account" }   # no `generate`: the owner types it in

[services.app]
image = "docker.io/miniflux/miniflux:2.2.5"
after = ["db"]                    # waits until db is ready
[services.app.env]                # {{url}} is the app's own address
BASE_URL = "{{url}}"
DATABASE_URL = "postgres://miniflux:{{secret.database}}@db/miniflux?sslmode=disable"
RUN_MIGRATIONS = "1"
CREATE_ADMIN = "1"
ADMIN_USERNAME = "admin"
ADMIN_PASSWORD = "{{secret.admin}}"

[services.db]
image = "docker.io/library/postgres:17.5"
data = ["/var/lib/postgresql/data"]
ready = 5432                      # ready when this port accepts
[services.db.env]
POSTGRES_USER = "miniflux"
POSTGRES_PASSWORD = "{{secret.database}}"
POSTGRES_DB = "miniflux"
```

A value in `env` is one line. Longer settings go in `files`.
`{{…}}` works in `env` and in `files` (`[services.app.files]`, `"/etc/app.conf" = """…"""`), not in `command`.
Unknown fields are errors. `trine check FILE` finds mistakes without asking the box.

## From a compose file

| Compose | app.toml |
|---|---|
| `image: postgres:17` | `docker.io/library/postgres:17.5`. The registry and an exact tag are needed. `user/name` is `docker.io/user/name` |
| `volumes:` with data | `data = ["/path/in/container"]`. Skip `/etc/localtime` and the like |
| `volumes:` with files that other apps or a drive have too | `folders`. See the guide `folders` |
| `tmpfs:`, or a folder it only writes temporary files to | `scratch = ["/etc/app"]`. `/run`, `/tmp` and `/var/tmp` work without it. Use it when an app stops with "Read-only file system" |
| `volumes:` with a config file | `files`, with the text itself |
| `ports: "80:8080"` | `web.port = 8080`, for the web page. A port that devices at home need, such as DNS, goes in `home.answer`. See the guide `networking` |
| `depends_on` | `after`, and `ready` on the service it names |
| `environment`, `env_file` | `env`. Passwords and keys become `{{secret.name}}` |
| public address setting | `"{{url}}"` |
| `command` | `command = ["…"]`. It keeps the image's entrypoint |
| `healthcheck` | Its path becomes `web.health`, its port `ready` |
| `restart`, `networks`, `container_name` | Leave out |
| `privileged`, `devices`, `network_mode: host`, the Docker socket | Not possible. Tell the owner that this app doesn't fit |

- Services reach each other by name, as in compose. They share one loopback: two can't listen on the same port.
- Only what is in `data`, or in a shared folder, is kept. Look through the image's docs for every path it writes to that matters.
  Postgres: `/var/lib/postgresql/data` up to 17, `/var/lib/postgresql` from 18 on. Check where its image puts `PGDATA`.
- `web.health` is asked with `Host: localhost` and without signing in. A protected API answers 401; pick another path.
- `web.needs_https` is for a page that doesn't work at an `http://` address. Use `"always"` when the page itself
  refuses `http://`, also at `http://NAME.localhost:7474`. Use `"except_localhost"` when it only needs what browsers
  keep for secure pages, such as Web Crypto or SharedArrayBuffer: they count `*.localhost` as secure. Leave it out
  when only extras such as passkeys or copy buttons need https. It blocks nothing. If the server's address doesn't
  suit the page, Trine says so in the preview, `catalog`, `status` and `app`. Pass that on before installing. The way
  out is `trine address`: see the `networking` guide. A healthy app doesn't prove that its page works in a browser.
- Everything outside is blocked until `outbound` lists it, and everything at home until `home` does. An app that works alone needs no network.
  List single places when they are known, `https` when the app fetches from anywhere.
- To use another app's port: that app has `provides = { smtp = 587 }`, this one `uses = ["smtp"]` and connects to
  `smtp.trine.internal:587`. If the provider has a web page, its public URL is reachable too, so a client that
  must use that URL (for example an OIDC issuer) can keep it. When that URL is HTTPS, the client gets the same
  certificate as a browser. If the owner's own proxy answers there, check that the server itself can open it.
  `NAME.trine.internal` leads straight to the app.
- Anything outside needs the owner's approval once. Say what it is for in `--why`.
- For authenticated mail, use the app's documented settings for the server, port, encryption and account.
  Check the installed version. For example, Immich 2.4.1 reads `notifications.smtp` from the file named
  by `IMMICH_CONFIG_FILE`. It does not translate arbitrary configuration fields into environment variables.
  Reference `{{secret.mail}}` and declare `mail` with only `about`. Include that configuration and the
  single outbound destination in one proposal. Preserve existing settings and explain if a configuration
  file will disable editing them in the app. A healthy app alone doesn't confirm mail delivery.
- Memory: take the project's figure. Without one, 256M for a small Go or Rust app, 512M with Postgres, 1G or more for
  Java, Ruby or machine learning.

## One sign-in for everyone

Everyone here has one sign-in, which `pocket-id` keeps. An app says with `[sign_in]` how it uses that. Without it
the app has only its own accounts, and Trine lets anyone who reaches its address see its page.

**The app knows OpenID Connect (OIDC).** Look in its docs for that. It then talks to Pocket ID itself.

```toml
[sign_in]
callbacks = ["/oauth2/oidc/callback"]     # its redirect paths, exactly as its docs give them
who = ["admin", "member"]                 # this is the default. Add "viewer" only if the app has a read-only role

[secrets]
sign_in = { generate = 32, about = "What the app shows Pocket ID" }

[services.app.env]
OIDC_ISSUER = "{{sign_in.url}}"           # some apps want this with /.well-known/openid-configuration after it
OIDC_CLIENT_ID = "miniflux"               # always the app's own name in Trine
OIDC_CLIENT_SECRET = "{{secret.sign_in}}"
```

- The groups are `admins`, `members` and `viewers`, in the claim `groups` with the scope `groups`. The claim `role` is
  `admin` or `user`, with the scope `profile`. Map `admins` to the app's administrator if it can.
- Have it make an account at the first sign-in, turn off its own login and registration, and start with Pocket ID right away.
- `first_is_admin = true` is for an app that makes whoever comes first its administrator. Until an admin has signed in,
  Trine turns everyone else away.
- A callback of its phone or computer app works too, such as `"app.immich:///oauth-callback"` or `"http://127.0.0.1"`.
- An app whose page signs in from the browser alone has nowhere to keep a secret. Its docs speak of a public client
  or PKCE. Leave out the secret `sign_in` then.
- Trine sets up Pocket ID for the app, and needs no `uses`.

**It doesn't.** Leave out `callbacks`. Trine then asks people to sign in before they get to the page, and passes on
nothing until they have. Turn the app's own login off if it can be, or people sign in twice. Give it `who = ["admin"]` if everyone in it
shares one account. Its phone apps, API clients, webhooks and public pages stop working from outside: say so before installing.

Everyone uses the app by the name in `people`. An app with accounts from before needs its docs' way of linking them.

## Check that the tag exists

Never guess a tag. Check the release and run `trine check-image` with the full versioned
image. It checks registry metadata for the server's CPU and returns a pinned reference. It
cannot establish publisher trust. If checking manually, query the registry.

```sh
curl -s -o /dev/null -w '%{http_code}\n' https://hub.docker.com/v2/repositories/library/postgres/tags/17.5
T=$(curl -s 'https://ghcr.io/token?scope=repository:OWNER/NAME:pull' | cut -d'"' -f4)
curl -s -o /dev/null -w '%{http_code}\n' -H "Authorization: Bearer $T" \
  -H 'Accept: application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json' \
  https://ghcr.io/v2/OWNER/NAME/manifests/TAG
```

200 means that it exists. No `latest`, `stable` or `main`: they move without a change on record.

## First sign-in

Best: the app makes an admin from `env`, with a generated secret.

Many apps give the admin account to whoever opens them first, or start with a default password. Don't leave that open.
Run the app's own command line or API from a script in `files`, before the web page is up:

```toml
[services.app]
command = ["sh", "/trine/start.sh"]   # `files` can't be run as programs, so name the shell
```

The script makes the account, then ends with `exec` and the image's usual command (read it from the image or its
Dockerfile). If it needs the running app, start the app on another port first: nothing outside reaches it. Then stop it,
write a marker in a `data` folder, and start it on the real port. Some entrypoints ignore `command`; check that yours
passes it on.

Only if the app offers no way at all: the first visitor signs up. Say so in `first_use`, and have the owner do it right
away. Never write a default password in the file without telling the owner to change it.

## Updating

1. Compare the tag in `trine app NAME` with the project's releases. Look through the list of releases for breaking
   changes, new settings and required stops on the way, and open only the notes that have them.
2. Go one major version at a time, checking the app in between.
3. Change one image per change. Leave the database alone when you update the app.
4. **Postgres, MariaDB and MySQL**: a new minor version (17.4 to 17.5) is only a new tag. Postgres can't read the data
   of another major version: changing 16 to 17 won't start and is put back. It needs a dump and a load, which Trine
   doesn't do, so stay on the major version unless the app requires more, and tell the owner.
   MariaDB and MySQL upgrade their data themselves, one major version at a time, and can't go back except by `undo`.
5. If Trine put the old version back, check its health and read `trine logs NAME` for the reason.
   Report what happened and stop. Ask the owner before trying another version.

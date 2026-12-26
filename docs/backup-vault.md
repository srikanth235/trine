# Set a hard limit on remote backups

Use a Trine vault on a second computer when you control both ends. It serves one
encrypted restic repository over REST. Each vault has a hard ceiling chosen on the
backup computer and an active limit that the owner can change through Trine. Use
one directory, user, password and port per vault. Keep a separate verified copy
until you have restored a known record from this one.

## On the backup computer

Install the Trine binary. Choose a private directory on a reliable local filesystem
and leave space on that disk for other users, filesystem metadata and recovery.
Run these commands as a dedicated unprivileged user with a private home directory.
The example has a 20 GiB ceiling. Generate the password once.

```sh
umask 077
mkdir -m 700 "$HOME/trine-backup"
openssl rand -hex 32 > "$HOME/trine-backup/rest-password"
trine backup-vault "$HOME/trine-backup/repository" 127.0.0.1:8473 20480 "$HOME/trine-backup/rest-password"
```

The server runs in the foreground. Supervise the last command under that user
and use absolute paths. Keep the password file private, outside the repository.
Use a new directory or an existing Trine vault. Only this process should write there.
The directory has its own layout. Always address it through the REST server,
including for restores. An existing restic directory needs its own migration.

The listener accepts loopback IPs only. On the app server use a persistent, authenticated
SSH tunnel with a verified host key, or put a trusted HTTPS proxy on the backup machine.
For example, after setting up access to the backup host, run on the app server

```sh
ssh -NT -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 \
  -L 127.0.0.1:8473:127.0.0.1:8473 backup-user@backup.example.org
```

With a proxy, require TLS, pass the authorization and range headers, and preserve
request bodies and methods under the same base path. Disable request buffering to
disk or give the proxy its own disk limit. Keep credentials out of URLs and logs.
Agent pairing over iroh does not create a backup tunnel.

## On the app server

Put the following in `/etc/trine/config.toml` or the standalone `DATA/config.toml`.
Use the trailing slash. With a proxy use a URL such as `rest:https://backup.example.org/home/`.

```toml
[backup]
to = "rest:http://127.0.0.1:8473/"
vault = true
```

Privately transfer the REST password to the owner. In the same directory as the
configuration, create a root-owned `backup.env` with mode `0600`. Set
`RESTIC_REST_USERNAME=trine` and `RESTIC_REST_PASSWORD` to the generated value
on separate lines. Restart the engine or standalone supervisor.

The REST password gives full repository access, including deletion and quota
changes within the ceiling. Keep it away from agents. The dashboard's **backup
password** encrypts the content. Store that separately off the server. Recovery
on another computer needs both credentials, the repository address and a working
connection. Trine's retention controls govern its own actions. An independent
immutable copy protects against theft of repository credentials.

## Ask the paired agent to check or resize it

Routine status checks refresh the vault report in the background and reuse it for up to 20 seconds.
An existing warning stays visible during a refresh. For a current answer use `readiness`.
A resize needs a fresh check at proposal and approval, and the vault checks the expected size
when applying it.

1. Call `readiness`. In `storage.backup` check `kind` is `vault`, `enforced` and
   `ready` are true and read `limit_mib`, `maximum_mib`, `used_mib`,
   `repository_free_mib` and `app_write_limit_mib`.
2. For example, to reduce a new 20 GiB vault to 16 GiB, call `preview` with
   `{"do":"storage_quota","store":"vault","expected_mib":20480,"limit_mib":16384}`.
   Submit `storage_quota` with the same arguments except `do`, and include `why`.
   Wait for the owner in the dashboard. Read `change` and a fresh `readiness`.
3. Run `backup` and check `recovery` for skipped apps. Verify a known record
   with an isolated restore. If space runs out, keep the last good snapshots,
   review usage and request more space. Raising the maximum requires the
   operator of the backup computer to change its startup command.

The active limit persists across restarts. Each upload reserves rounded filesystem
blocks and an allowance for metadata before data is accepted. In-flight writes
count too. A full vault refuses writes with HTTP 507. Recovery reads and a small
pool of restic locks remain possible. The service accepts objects up to 64 MiB
and up to 131,072 regular objects. It charges for metadata, so usage can exceed
the encrypted payload size. The quota bounds writes through this service. It
does not reserve physical disk space against other programs.

Resizing requires 5 MiB above current usage. Trine leaves 4 MiB for backup work
and budgets a quarter of the rest, up to 256 MiB, for other apps when planning an
app write. A whole vault shares one hard quota across its snapshots. A failed
preflight or an unavailable vault prevents a new backup. Other REST servers,
S3 and SFTP use the destination's own quota controls. Leave `vault` unset for them.

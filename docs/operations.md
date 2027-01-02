# Check an app and recover a server

Ask your agent to read `guide` with topic `operations`. A new agent can read the same evidence
on any paired computer. It doesn't need your previous chats. You keep control of decisions,
account credentials and checks that require opening private data.

## Example for a family album

> Keep our photos private. Check for a backup less than a day old and a recent restore drill.
> You may schedule a weekly storage check. Ask before changing the app.

1. Ask the agent to check `objectives`, `people` and `recovery` for the installed album.
   A missing rule is reported as `unset`. Review the current revision and [who opens it](people.md).
2. Preview an `objective` for the album with `access="sign_in"`, `backup_hours=24`,
   `drill_days=7` and `repairs="drill"`. Approve privately. If the album's file ever stops asking
   people to sign in, Trine then refuses new web requests to it.
3. Check for a current gateway sample, and that `status` reports no problem with the server's
   [address](access.md). Sign in from an intended device. An `attention` result lists missing evidence or drift. A `met` result describes
   the requested Trine checks. It cannot establish that a specific person can still open
   their photos. Ask what was actually tested.
4. Check backup storage and [schedule the drill](recurring.md). Approve its windows,
   run limit and end date separately. The engine rechecks each job. A successful drill
   verifies data from a retained repository copy. It does not boot a replacement or
   validate an individual photo.
5. [Enable notifications](alerts.md) on the host and arm a second paired machine to
   notice an outage. [Prepare an emergency key](emergency.md) while you have access.

An objective belongs to one installation. Replacing it requires its current `version` and
all desired fields. `configured` keeps existing access rules. `closed` refuses new web
requests. `clear` removes the objective's restrictions while leaving other policies in force.
If you omit the list of repairs, scheduled app tasks are prohibited. A whole-server backup
has its own policy. Review existing schedules when changing a rule.

## Prepare before a disk fails

Keep a repository on independent storage. Use `recovery-kit` to check the inventory,
latest copy of each app, last successful drill and whether you confirmed keeping the
backup password. Ask for `export-kit`. Save the one-time private result off the server.
It includes where your backup is and how to recover. Refresh it after changes.
Keep the backup password, storage credentials, owner emergency key and second-factor
recovery material separately. Test retrieving them from a spare device.

## Recover to a clean replacement

1. Disconnect the old server, including its background jobs. Install a compatible Trine
   release on an empty host and set up a new owner privately. Give it no address yet and
   leave `listen` as it is, so that only the server itself opens it. Keep web proxies away.
   Pair a trusted computer. Protect access to the paired computer and the server.
2. Plug in the drive with the backup, or have the keys of its storage ready. Use a copy of
   the repository if you have one. Ask your agent to preview `restore-isolated` with that place
   as `to`, such as `drive:` and the id from `drives`, or its address. You type the storage's
   keys and the old backup password in the private review. Later backups go to the same place.
   The quicker `restore-box` can resume network activity immediately.
3. Read `recovery-kit` and compare it to the saved inventory. Investigate every missing,
   unhealthy or stopped app. Retry the isolated restore for missing apps. Each restored app
   has its own data, services and secrets. Its original outbound access and links to
   other apps are withheld. Local jobs inside a guest may still run. An app that requires
   an external service may be unable to start fully.
4. Use `trine connect` on the paired computer. Open a known original through the app.
   For an album, check an original file, its size and its contents. If you cannot verify
   the data, stop and keep the old repository intact. Do not authorize a guessed result.
5. Review access rules and set up trusted devices again. The app repository does not carry
   over dashboard credentials, gateway policies, agent grants, schedules or confirmations.
   For each verified app, approve `confirm-check` with `check="restored_data"` and its
   current `revision`. This records your observation. It cannot inspect private data for you.
6. Rule out duplicate senders, sync jobs and webhooks. Preview and approve `reconnect`
   for that exact revision, providers before dependent apps. Review the expected network
   access and possible restart. Check the record again after reconnecting. A revision
   change requires a fresh check.
7. Backups, `backup-to` and `address` are refused while any app is isolated. After the last one
   reconnects, the automatic backup waits at least five minutes so you can verify the apps.
   You can start a manual backup immediately. Give the server [its address](access.md) again.
   Verify sign-in, backups and alerts. Take a fresh backup before retiring the old copy. Revoke
   lost devices and rotate exposed secrets.

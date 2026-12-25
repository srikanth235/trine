# Check an app and recover a server

Ask your agent to read `guide` with topic `operations`. A new agent can read the same evidence
on any paired device. It doesn't need your previous chats. You keep control of decisions,
account credentials and checks that require opening private data.

## Example for a family album

> Keep our photos private. Check for a backup less than a day old and a recent restore drill.
> You may schedule a weekly storage check. Ask before changing the app.

1. Ask the agent to check `objectives`, `gateway` and `recovery` for the installed album.
   A missing rule is reported as `unset`. Review the current revision and each user.
2. To require a second login, [set up HTTPS and gateway users](gateway.md). Enroll them
   privately. Preview an `objective` for the album with `access="mfa"`, the exact user names
   in `users`, `backup_hours=24`, `drill_days=7` and `repairs="drill"`. Approve privately.
   A different allowed group closes new web access until the rule and policy agree.
3. Check for a current gateway sample and HTTPS certificate. Sign in from an intended
   device. An `attention` result lists missing evidence or drift. A `met` result describes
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

Keep a repository on independent storage. Use `recovery_kit` to check the inventory,
latest copy of each app, last successful drill and whether you confirmed keeping the
backup password. Ask for `export_kit`. Save the one-time private result off the server.
It includes your backup location and recovery instructions. Refresh it after changes.
Keep the backup password, storage credentials, owner emergency key and second-factor
recovery material separately. Test retrieving them from a spare device.

## Recover to a clean replacement

1. Disconnect the old server, including its background jobs. Install a compatible Trine
   release on an empty host and set up a new owner privately. Leave the HTTP listener on
   loopback with a matching localhost URL. Keep reverse proxies and public forwarding off.
   Pair a trusted computer. Protect access to the paired computer and the server.
2. Attach a copy of the encrypted repository. Configure the backup location and storage
   credentials privately. Ask your agent to preview `restore_isolated` with the repository
   address as `to`. Enter the old backup password in the private approval prompt. The
   original `restore_box` path can resume network activity immediately.
3. Read `recovery_kit` and compare it to the saved inventory. Investigate every missing,
   unhealthy or stopped app. Retry the isolated restore for missing apps. Each restored app
   has its own data, services and secrets. Its original outbound access and links to
   other apps are withheld. Local jobs inside a guest may still run. An app that requires
   an external service may be unable to start fully.
4. Use `trine connect` on the paired computer. Open a known original through the app.
   For an album, check an original file, its size and its contents. If you cannot verify
   the data, stop and keep the old repository intact. Do not authorize a guessed result.
5. Review access rules and set up trusted devices again. The app repository does not carry
   over dashboard credentials, gateway policies, agent grants, schedules or confirmations.
   For each verified app, approve `confirm_check` with `check="restored_data"` and its
   current `revision`. This records your observation. It cannot inspect private data for you.
6. Rule out duplicate senders, sync jobs and webhooks. Preview and approve `reconnect`
   for that exact revision, providers before dependent apps. Review the expected network
   access and possible restart. Check the record again after reconnecting. A revision
   change requires a fresh check.
7. Verify sign-in, backup storage and alerts again. Normal repository backups and Trine's
   additional HTTPS listener are blocked while any app is staged. After the last app
   reconnects, the automatic backup waits at least five minutes so you can verify the apps.
   You can start a manual backup immediately. Take a fresh backup before retiring the old copy. Revoke lost devices and rotate exposed secrets.

# Plan patches and database migrations

**When** — A routine upgrade, a security fix or an app version that has fallen behind.

## Inspect

For an unlisted app, read `projects`. Use the installed file and publisher's release notes
to identify candidates. A missing catalog match tells you nothing about available updates.

Start with `update-plan` without an app to inventory the box. For each candidate read `update-plan` with the app, `dependencies`, `recovery` and `app-files`. Compare installed image references with the catalog. Read authoritative release notes for every required intermediate version. A different catalog tag can be older.

## Act within the request

Plan one app at a time in dependency order. Keep the installed file, secrets and database major version. Rehearse migrations separately. Back up first, explain downtime and preview the minimal change. Use `schedule` with task `update` only for a reviewed, newer catalog patch in the same major and minor release after backing up this revision. For a change now use `apply` with the current `--expected-revision`.

## Verify and hand off

Verify the running image and the owner’s task. A rollback means the requested patch is still missing. Stop the batch. Do not try another version until the owner agrees.

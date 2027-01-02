---
name: apps
description: Use when adding or updating a shipped Trine catalog manifest, its images, startup order, persistent data or app checks.
metadata:
  internal: true
---

# Catalog apps

Start with the [catalog rules](../../../apps/README.md), the upstream image documentation for the
chosen release and a comparable [manifest](../../../apps/miniflux.toml). Check what Trine supports
in the [parser](../../../crates/core/src/manifest.rs).

- Pin exact image versions and check availability on the architectures you claim. List every durable
  folder. A fresh writable layer can hide a missing data path until the next start.
- Check who can claim the first account. Generate credentials where possible and explain first sign-in.
  Keep owner-supplied secrets out of the file.
- Everyone has [one sign-in](../../../docs/people.md). Read `[sign_in]` in the
  [guide for app files](../../../plugin/skills/trine/references/app-files.md#one-sign-in-for-everyone), turn off the app's own
  login and try it as an admin and as a member. Say in the file how to get in when Pocket ID is down.
- Explain the least network access the app needs. A dependency inside the same VM can use its service
  name. Check ordering, readiness and an unauthenticated health path.

Run `cargo test -p trine-core --test apps` for [manifest rules](../../../crates/core/tests/apps.rs).
Add a [check](../../../apps/checks) that signs in, saves an item and finds it after restart.
Run `apps/check.sh NAME` on the prepared emulated host. For updates use
`apps/check.sh NAME SERVICE=OLD_TAG` and inspect writes outside the declared data paths.
A healthy endpoint alone cannot establish that an upgrade preserved an owner's data.

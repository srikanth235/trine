# The apps Trine ships

One file per app, `NAME.toml`. What a file may say is in `crates/core/src/manifest.rs` and, with
examples, in `plugin/skills/trine/references/app-files.md`.

## What we ask of a file

- Start from the app's own container documentation for the version you name.
- Pin the official image by exact tag and digest. Use the multi-platform index for Linux
  amd64 and arm64. Verify both platforms before updating the manifest and app guide.
- Every folder that matters is in `data`. Nothing else is kept. Files that people bring, such as films,
  are in `[folders]`, without `write` unless the app has to change them.
- Nobody but the owner can make the first account. If the app gives it to whoever comes first, make it
  from the file, before the web page is up.
- Passwords and keys are generated secrets.
- People sign in with Pocket ID. An app that can do that itself names its `callbacks` under `[sign_in]`,
  makes an account the first time someone comes, and takes who is an admin from the groups `admins`,
  `members` and `viewers`. Its own sign-in is off, and a comment says how to turn it on when Pocket ID
  is down. For an app that can't, `[sign_in]` without `callbacks` makes Trine's web server ask who
  comes. Say in `first_use` whom the app lets in.
- The least network reach that makes the app useful, with a comment that says why. An app without any
  has a line that starts `# No network.`
- `health` is a path that answers below 400 without signing in.
- `first_use` is what the owner does first, and it is true.
- `needs_https` is what a browser showed. Open the page and sign in at `http://NAME.localhost` and at
  another `http://` name. `always` is for a page that fails at both, `except_localhost` for one that
  fails only at the other name. `check.sh` has no browser, so it can't find this out.

`cargo test` checks what it can of this.

## Add or update one

1. Write `NAME.toml`.
2. Write `checks/NAME.sh` with two functions: `seed` signs in and makes something, `verify` signs in
   and finds it again. The check has no Pocket ID. Where the app's own sign-in is off, `checks/NAME.sed`
   turns it on in a copy of the file.
3. Run it for real: `apps/check.sh NAME`. It installs the app on an emulated box, stops and starts it,
   and lists what it wrote outside `data`. Look through that list.
   Then sign in with Pocket ID in a browser, as an admin and as a member.
4. For an update, also start from the version before: `apps/check.sh NAME app=OLD_TAG`, where `app` is
   the service.

`check.sh` needs root, `tests/host.sh build`, `kernel/build.sh build/vmlinux` and internet for the
images. It is slow: minutes for a small app. Run one at a time.

## Left out

- **A mail server** (Stalwart and others): mail needs ports open to the internet and to mail programs,
  and Trine opens none.
- **Jellyfin**: nothing can put films or music into it yet.
- **A static site**: nothing can put a folder into an app, and the Zola image has no git.

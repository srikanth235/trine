# Give people a sign-in and choose what they open

**When** — The owner asks to let someone in, to share an app with the household, to change what someone may do, to help someone who lost their phone, or says that a person can't sign in.

Each person has one sign-in for every app here, a passkey that the app `pocket-id` keeps. Trine decides who
there is. Never add people, groups or apps through Pocket ID's own pages or its API.

## Look first

Read `people`. It lists each person with `role` and `ready`, and in `opens` which roles get into which app.
`there` is false when Pocket ID isn't installed. An app that needs it brings it along: `apply` then proposes
both in one plan. If someone has no passkey yet, `ready` is false and they need a link.

Check that the address in `status` works for them. With `localhost` a link opens only on the server, or on a computer
that runs `trine connect`. First [open the apps to everyone at home](networking.md#open-the-apps-on-everyones-phone-at-home),
or connect their phones with the `connectivity` guide if `phones` is true.

## Let someone in

1. The first person is the owner, as `admin`. Everyone after that is a `member` unless the owner says otherwise.
   - `admin` runs the apps, and gets into all of them.
   - `member` uses the apps for the household.
   - `viewer` opens only the apps that have `viewer` in `opens`. Say so if that is none.
2. Preview `invite` with `person` (a short name such as `sam`) and `role`. `title` is what to call them. Leave out
   `email` unless the owner gives one. Say which apps they could open.
3. Submit it. The owner decides privately and gets the link, which works once within 24 hours. It is for that
   person alone. Never ask for it, and never offer to pass it on.
4. Read `people` again later. `ready` turns true when they made their passkey.

For a lost or new phone, `invite` the same `person` again without the other fields. The old passkey still works. If
someone else may have the phone unlocked, use `remove-person` and invite them afresh. That makes a new sign-in: ask each
app's guide whether it knows them again.

## Change or take away

Use `set-role` or `remove-person`. The last admin stays. Where Trine itself asks who comes, and on a phone of theirs that
is connected, it holds at once and open pages end. `remove-person` disconnects their phones too. Anywhere else an app
with its own sign-in keeps someone in until it next asks. Tell the owner, and how to end the sessions in that app. What the person has in the apps stays.

## When someone can't sign in

Read `status` for a problem of `pocket-id`, then `app` for both apps. Then `people`: a role that isn't in `opens` for
that app is turned away on purpose. Someone who isn't `ready` needs a new link. Until an admin has signed in to
an app with `first_is_admin`, everyone else is turned away there. After a new address, everyone needs a new link.
Never turn on an app's own login to get around this unless Pocket ID can't be repaired and the owner agrees.

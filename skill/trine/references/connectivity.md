# Connect a chat or a device and prove its identity

**When** — Another chat app, a new client, a failed connection, a lost laptop or phone, or an owner who decides away from home.

## Inspect

Confirm the intended server with `status`, then read `agents` and `permissions`. Check the account and device suffix. A local CLI talks to the engine socket. A paired MCP process uses iroh. A cloud key cannot open the dashboard. A phone in `agents` is the owner's own, or with a `person` that person's. No agent runs there and it takes no grant.

## Act within the request

For a new computer, preview `pair`, ask the owner to approve privately and have them run `trine join CODE` on the intended client. Supply cloud keys only through private environment settings. Preserve a known working owner path.

## Connect a chat

The owner can look after the server from a chat in the Claude, ChatGPT or Grok app, wherever they are. In Trine under Agents they copy a message and paste it in a new chat. It works once, for ten minutes, and each new chat needs its own. When they ask you for it, preview `pair` without a `name`, call it with a short `why` and give them the link. Only they see the message. Never ask for it here, and don't pass it on.

If you are that chat, the message has the command to run, `join CODE --as NAME`, where NAME is your app: `claude`, `chatgpt` or `grok`. What it prints says how to go on. If the download or the connection is refused, the app keeps you off the internet: tell the owner to turn on “Allow network egress” with “All domains” under Settings, Capabilities in Claude, or “Allow public internet access” under Settings, Data controls, Work network access in ChatGPT. Then they copy a new message for a new chat. Don't look for another way in.

## Connect the owner's phone

Offer this when the owner wants to approve from anywhere, or once when a private decision waits and they can't open the dashboard. On the phone they see the server and approve any change. If `people` has `phones` true, **Open** at an app shows it there too, signed in.

1. Preview `pair` with a `name` and `phone` set to true. Call it with a short `why`.
2. Give the owner the link. Approving shows a picture that the phone scans, so they open the link on another screen: on the server, or on a computer running `trine connect`. On the server they can run `trine pair NAME --phone --owner` instead.
3. They scan the picture within ten minutes, follow the page on the phone and sign in there with their Trine password. On an iPhone they add the page to the home screen first and open it from there.
4. Check `agents` for the phone. From the next change on, `phone_link` in an answer says that the owner is signed in on a phone. Without it, they haven't finished or have signed out.

The picture, its link, the password, codes and fingerprints stay between the owner and Trine. Never ask for one in chat, and never open the phone's page yourself.

## Connect someone else's phone

Offer this when someone at home wants their apps away from home, or when the server has no HTTPS address. They needn't use their sign-in link for it.

1. Read `people`. When `phones` is false, Trine's page for phones can't show apps yet. The owner has to set up a second website first, as in docs/access.md under "Your apps on the phone". Say so and stop. Don't suggest the owner's own way in instead.
2. If the person isn't listed, `invite` them first. Say which apps their role opens.
3. Preview `pair` with a `name` such as `sams-phone`, `phone` set to true and their `person`. Call it with a short `why`.
4. Give the owner the link. The person scans the picture there within ten minutes. Whoever scans it is that person from then on.
5. Check `agents`: the phone is there with that `person`. It sees their apps and nothing of the server, and can't decide a change. `shut_out`, or `remove_person`, ends it.

## When a device is lost

Read `agents` for its exact name. `shut_out` with that `name` ends its access at once and leaves the rest alone. Prefer `emergency` with `mode="lockdown"` and `device` when someone may use the device or know the password. It also freezes agent writes, cancels what waits and signs the owner out everywhere. Read `guide` topic `operations` for that. If the lost device is the owner's phone, `phone_link` leads to it. Give the dashboard `link` instead.

## Verify and hand off

Check `status` in a fresh conversation and verify the device list after revocation. A tool listing alone proves no live connection. Check proxy exclusions for a local relay. Do not solve a pairing problem by exposing the dashboard.

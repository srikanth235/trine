# Connect a chat or a device and prove its identity

**When** — Another chat app, a new client, a failed connection, a lost device, or an owner who decides away from home.

## Inspect

Confirm the intended server with `trine status`, then read `trine agents` and `trine permissions`. `you` says who you are there, such as `claude@laptop`. On the server `trine` talks to the engine directly, elsewhere through a relay that can't read along. A cloud key cannot open the dashboard. What has the kind `phone` in `agents` is a connected device: a phone, tablet or computer on which a person opens Trine in a browser. It is the owner's own, or with a `person` that person's. No agent runs there and it takes no grant.

Ask yourself who will use the new device. Agents on a computer: pair it, which installs `trine` there. A person in a browser: connect it with `--phone`, also when it is a computer. One computer can be both, under two names.

## Act within the request

For a new computer whose agents should use this server, run `trine pair laptop --why "…"`, ask the owner to approve privately and have them run `trine join CODE` on the intended client. Supply cloud keys only through private environment settings. Preserve a known working owner path.

## Connect a chat

The owner can look after the server from a chat in the Claude, ChatGPT or Grok app, wherever they are. In Trine, on its first page or under Agents, they choose the app. It opens with a message in it, which they send. The message works once, for ten minutes, and each new chat needs its own. They don't need you for that. When they ask you all the same, run `trine pair --why "…"` without a name and give them the link. Only they see the message there. It belongs in the new chat, not in this one.

If you are that chat, connect it as [the skill says first](../SKILL.md#first-in-a-chat-of-the-claude-chatgpt-or-grok-app). If the download or the connection is refused, the app keeps you off the internet: tell the owner to turn on “Allow network egress” with “All domains” under Settings, Capabilities in Claude, or “Allow public internet access” under Settings, Data controls, Work network access in ChatGPT. Then they choose the app in Trine again, for a new chat. Don't look for another way in.

## Connect a device for the owner

Offer this when the owner wants to approve from anywhere, or once when a private decision waits and they can't open the dashboard. In the browser of their phone, tablet or computer they then see the server and approve any change. If `people` has `phones` true, **Open** at an app shows it there too, signed in.

1. Run `trine pair phone --phone --why "…"`, with a name that says what it is, such as `tablet`. `--phone` is right for every kind of device.
2. Give the owner the link. Approving shows a picture to scan and a short code to type on the new device, so they open the link on another screen: a device that is connected already, the server, or a computer running `trine connect`. On the server they can run `trine pair NAME --phone --owner` instead.
3. Within ten minutes they scan the picture with the phone or tablet, or open the page that Trine names on a computer and type the code. They follow the page, which locks itself with their fingerprint, face or screen lock. It asks for no password: whoever uses the code is the owner there. On an iPhone or iPad they add the page to the home screen first and open it from there. Many computers with Linux have nothing that the page can lock itself with: then another device has to do.
4. Check `agents` for the device. From the next change on, `phone_link` in an answer says that the owner can decide on one. Without it, they haven't finished, or have to enter their password there once because they changed it.

The picture, its link, the password, codes and fingerprints stay between the owner and Trine. Never ask for one in chat, and never open that page yourself.

## Connect a device for someone else

Offer this when someone at home wants their apps away from home, or when [an address at home](networking.md#open-the-apps-on-everyones-phone-at-home) won't work. They needn't use their sign-in link for it.

1. Read `people`. When `phones` is false, Trine's page for connected devices can't show apps yet. The owner has to set up a second website first, as in docs/access.md under "Your apps on a connected device". Say so and stop. Don't suggest the owner's own way in instead.
2. If the person isn't listed, `invite` them first. Say which apps their role opens.
3. Run `trine pair sams-phone --phone --person sam --why "…"`. It can be a tablet or computer too.
4. Give the owner the link. The person scans the picture there within ten minutes, or types the code. Whoever does is that person from then on.
5. Check `agents`: the device is there with that `person`. It sees their apps and nothing of the server, and can't decide a change. `shut-out`, or `remove-person`, ends it.

## When a device is lost

Read `agents` for its exact name. `shut-out` with that `name` ends its access at once and leaves the rest alone. Prefer `emergency` with `--mode lockdown` and `device` when someone may use the device or know the password. It also freezes agent writes, cancels what waits and signs the owner out everywhere. Read `trine guide operations` for that. If the lost device is the one the owner approves from, `phone_link` leads to it. Give the dashboard `link` instead.

## Verify and hand off

Check `status` in a fresh conversation and verify the device list after revocation. Reading a guide proves no connection. Check proxy exclusions for a local relay. Do not solve a pairing problem by exposing the dashboard.

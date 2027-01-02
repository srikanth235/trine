# One sign-in for everyone at home

Each person has one sign-in for all the apps: a passkey on their phone or computer. It is kept by
[Pocket ID](https://pocket-id.org), an app on your server like the others. Trine installs it along with
the first app that asks who comes, and it is the only one that changes anything in it.

## Give everyone their sign-in

1. Install an app such as `miniflux`. If Pocket ID isn't there, Trine proposes both together.
2. Make your own sign-in first, on the dashboard under **People**. The first person is the owner, so they
   are an admin. Until they have opened their link, nobody can get into any app.
3. Invite the others there, or ask your agent: “Give Sam a sign-in.” You get a private link for each person. It
   works once, within 24 hours, and signs them in so that they can make a passkey.

Send each link only to its person. Whoever opens it first is that person on your server from then on. If
someone loses their phone, use **New link**. Their old passkeys keep working until you remove the person.

Browsers keep passkeys only for `https://` addresses and for `localhost`. Until your server has
[an address for your home](access.md#an-address-for-your-home), a link opens only on the server itself or on a
computer that runs `trine connect`. Trine says so when a link is asked for and with the link. Your own connected
device shows no link then, because it couldn't open there. For people with their own phones and computers, give your
server an address before you invite them, or connect their devices.

## On their own devices

Once [the page for connected devices shows apps](access.md#your-apps-on-a-connected-device), the others can open theirs
from anywhere, in the browser of a phone, tablet or computer.
Your server needs no address for this.

1. Invite them first. They needn't open the link for this.
2. On the **People** page choose **Connect a device** at their name. Or ask your agent: “Connect Sam's phone.”
3. Let them point their phone's camera at the picture, or type the code on a computer, and follow the page. It works
   once, for ten minutes. Whoever uses it is that person on your server, so show it to nobody else.

They see the apps that their role opens, already signed in. Of the server they see nothing, and they can't change or
approve anything there. The device stays connected until you disconnect it under **Agents** or remove the person.

## Who opens what

| Role | What they can do |
| --- | --- |
| Admin | Runs the apps. Gets into every app that asks who comes, as its administrator where it has one. |
| Member | Uses the apps for the household, with an account of their own in each. |
| Viewer | Opens only the apps that can show things without letting people change them. |

An app's file says who it is for, under [`[sign_in]`](../plugin/skills/trine/references/app-files.md#one-sign-in-for-everyone).
`trine people` and the People page list everyone and what each role opens. A role is about the apps. It
gives nobody the dashboard, and says nothing about agents or the owner's own devices.

There are three ways in, and the app's file decides which one holds:

- **The app signs people in itself.** Immich, Forgejo, Miniflux, Mealie, Paperless-ngx, Actual, Vaultwarden,
  Nextcloud, OpenCloud, Audiobookshelf and Navidrome send people to Pocket ID and make them an account of
  their own.
- **Trine asks at the door.** Uptime Kuma and AdGuard Home know nothing of single sign-on. Trine's web server sends
  people to Pocket ID before it passes anything on, and lets that browser in for a day. Only a browser can
  get through: a program that calls such an app gets 401. Opening `/_trine/out` at any of these apps signs out
  of all of them.
- **The app has accounts of its own.** Jellyfin and Home Assistant can't ask Pocket ID, and TVs and their phone
  apps would not get past a door. The owner signs in with the password on the app's page in Trine and adds the
  others there. Whoever you remove here has to be removed there too.

## When something changes

- **You remove someone, or change their role.** Trine's own door asks them again at once, and ends the connections
  they have open. An app that signs people in itself goes by the change when they next sign in there. To
  cut them off at once, also end their sessions in that app. What they have in the apps stays.
- **Their connected device loses an app at once**, whichever way that app signs people in. Removing someone
  disconnects their devices as well.
- **Pocket ID is down.** Nobody new gets in, and `status` says why. The dashboard has a password of its own, so you can
  still put it right. Most apps keep a first account for this case: the comment in their file says how to turn it on.
- **The server gets another address**, or its first. Passkeys belong to an address, so everyone needs a new link.
- **You restore a backup of Pocket ID.** People and passkeys are as they were then. Trine puts back what the
  apps need. Check `people` for anyone who should not be there.

There is always an admin: Trine refuses to remove the last one, or to make them something else.

## Ask your agent

Agents use `people`, `invite`, `set-role` and `remove-person`, and `pair` with `phone` and `person` for someone's phone, tablet or computer.
All but the first wait for your private decision, and only you see an invitation link or the picture and code for a device. An
agent should never ask for either.

> Give Sam a sign-in as a member, and tell me what they can open.

The agent reads `people`, previews `trine invite sam member`, submits it and gives you the
page to decide on. Afterwards it reads `people` again: `ready` turns true once Sam has made a passkey. The engine's
rules are in [people.rs](../crates/engine/src/people.rs) and the door in [gate.rs](../crates/web/src/gate.rs).

# Rent a server, and give it back

**When** — Someone wants Trine on a server they rent, at any cloud provider, or doesn't want that server any more.

"Set up Trine on my AWS" is all they should have to say. The steps are the same at every provider. How each is done there you find in the help of the provider's own command and in its current documentation.

## What the server needs

Use the provider's command that is already signed in on this computer. Check which account, project and region it uses. If there is none, they can paste what you write into the shell on the provider's website. Never take keys or tokens in the chat.

Then look whether the account has each of these. If one is missing, say which, and stop before making anything.

| Needed | What to look for |
| --- | --- |
| System | Ubuntu 24.04 or Debian 12, on x86-64 |
| Size | 2 processors and 4 GB of memory, or 8 GB for photos or many apps. Not a size that bills long work on top |
| Separation | Nested virtualisation, if they want to pay for it: then `/dev/kvm` is there and each app runs in a virtual machine of its own. Without it apps are containers and share the server's kernel |
| Disk | An encrypted SSD with 40 GB more than their data, that can grow, and goes when the server goes |
| Way out | Any https address, and DNS. That usually takes a public address |
| Way in | None at all: no SSH and no web port. Trine calls out, and their devices meet it there. New networks often have SSH open, so give this server firewall rules of its own |
| First start | A script that runs as root then: user data, custom data or cloud-init |
| The owner's terminal | One on the provider's website that works with nothing open. Read what it needs, such as a role for the server or a password for root, because that often has to be there from the start. If it uses SSH, allow that only from the addresses that the provider names for it |
| No rights | The server can't do anything in the account. If its terminal needs a role, that role can do only that |
| One tag | `trine-server=NAME` on everything you make, or a group or project that holds nothing else. It is how all of it is found again |

It needs no domain, no web address and no certificate, so don't ask about them.

Say early what won't work. They open apps in a browser, through Trine. A phone's own app for one, such as Immich's, can't reach a server that nothing can connect to. Offer a computer at home for that.

## Agree on it

Choose for them, and ask at most one thing that changes the plan, mostly how much data they have. The rest, such as backups and who else gets in, comes after Trine runs.

Tell them in a few lines: the provider, region, size, disk and how apps are kept apart. Add what it costs a month from today's price list, with the disk, the address, tax and traffic. Then wait for their yes. Anything bigger, or a second server, needs another one.

## Make it

1. Look for the tag first, so there is never a second one by accident. Make only what you agreed on, and note the ID of each thing. If it stops halfway, take away what you made.
2. Give it this for its first start. The installer ends with a one-time set-up code, so what it says goes to a file for root and not to the boot log, which others may read.

   ```sh
   #!/bin/sh
   export HOME=/root DEBIAN_FRONTEND=noninteractive
   says() { echo "trine-install: $*" >/dev/console; }
   says started
   # A new system can still be updating itself, or have no network yet.
   for try in 1 2 3 4 5; do
       curl -fsSL -o /root/trine-install.sh https://github.com/srikanth235/trine/releases/latest/download/install.sh &&
           sh /root/trine-install.sh >/root/trine-install.log 2>&1 && says ready && exit
       says "try $try failed"
       sleep 30
   done
   says "failed: $(tail -n 1 /root/trine-install.log)"
   ```

3. Making a server can answer with a root password. So never print that answer: take only the IDs from it. The owner gets the password by mail, or sets one on the website.
4. Read the provider's boot log until it says `trine-install: ready`, mostly within ten minutes. Where you can't read one, wait that long. If it failed, the owner finds why in `/root/trine-install.log` there.
5. Give the owner the link to the terminal on the provider's website and one line to type there: `sudo trine set-up`. They choose a password for Trine. Then it shows a picture and a short code, and one of them is enough: a phone scans the picture, a computer takes the code.
6. Go on with connecting yourself, as in the setup guide. Back up to a place outside this server, and better outside this account.

Whoever can use the cloud account can do anything on its servers, past every approval in Trine. That includes you now. So make no way in for yourself: no SSH key, no command sent through the provider, no copy of the disk. Once Trine is connected, suggest that they end your access to the account.

## Give it back

1. Ask the provider for everything with the tag. Don't go by memory. Look for the server, disks, copies of disks, addresses, firewall rules and roles, and for storage that backups go to.
2. Ask what they want to keep. Without a backup or an export everything in the apps is lost. Offer a last `backup`, check with `recovery` that no app was left out, and have them confirm that they kept the backup password. Then the apps can come back on another server.
3. Show the list, say that deleting it can't be undone, and wait for their yes to that list. Storage with backups stays, unless they ask for that too. To only pause, stop the server: its disk and address still cost money.
4. Delete what is on the list and nothing else, the server first. Leave anything without the tag alone, also if it looks related.
5. Ask the provider again. Say that nothing is left, or what still costs money, such as the backups.
6. They can remove Trine's page from their devices, and end your access to the account if it is still there.

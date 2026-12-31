# Fixing apps

For a project link or an app without its own guide, read `projects`. Compare the installed
version with the project's deployment instructions for that version. Repair the smallest
confirmed difference in the installed file. An unrelated catalog entry can share its name.

Look first: `trine app NAME`, `trine logs NAME --lines 300`, `trine changes NAME`. Find the *first* error in the logs;
the ones after it often follow from it. In an app with several services, begin with the one that others wait for.

Healthy means: every service runs, every `ready` port accepts, and `web.health` answers below 400.
After a start it has 3 minutes for that.

If Trine already restarted the app and fresh logs and health checks show it working again,
report what happened and stop. Only preview a change when the app still needs a repair.
To preview a restore: `trine restore NAME COPY --preview`, with the exact ID from the app's saved copies.

| You see | Cause | Do |
|---|---|---|
| Down again and again. Exit 137, "Out of memory", "Killed" | `memory` is too small | Raise `memory` by half, or double it when it is small. Not more than the box has free |
| Broken since a change | That change | `trine undo ID --why "…"`, or fix the one setting if the logs name it |
| Unwell, no recent change, worked before | It hangs | `trine restart NAME --why "…"`, once. If it comes back, look for the reason in the logs |
| "corrupt", "checksum", "invalid page", "malformed" | Damaged data | `trine restore NAME COPY --why "…"`, with the newest copy from before the first such error |
| "no space left", disk full | `disk` is too small | Raise `disk`. It can't shrink again |
| "connection refused" to another service at start | It isn't ready yet | Add `ready` to that service and `after` to this one |
| "no such host", "network unreachable", timeouts to the outside | Not in `outbound` | Add that `host:port`, if the app really needs it. The owner approves |
| "password authentication failed" for the database | The database keeps the password it was first made with | Undo the change of that secret. A new value in the file doesn't change it inside the database |
| "permission denied" on a data folder | Wrong path in `data`, or the image expects another user | Compare `data` with the image's docs |
| "address already in use" | Two services on one port | Move one by its own setting. They share one loopback |
| Logs fine, but not healthy | `web.port` or `web.health` is wrong, or needs signing in | Find the port and a health path in the app's docs |
| "database files are incompatible" | Major version of the database changed | Back to the old tag |
| "doesn't exist" for an image | Wrong image name or tag | Check it with the registry |

**Which copy?** Copies "before change N" are from right before it, nightly ones from the night. Take the newest from
before the trouble began, and tell the owner what is lost since. If that one is bad too, take the one before it.
A copy brings the file of its time along, with the old `memory` and versions. If it fails for a reason that you had
fixed since, such as too little memory, it is put back: tell the owner, because Trine can't restore the data alone.
With no copy from before the damage, change nothing more and tell the owner: another try can make it worse.

**Undo or fix forward?** Undo when the owner needs the app now, when you don't know the reason, or when data may be
harmed. Fix forward when the logs name one setting.

If nothing here fits, say what you saw instead of trying things. A good report has the first error line, when it began,
what changed before that, and what you tried.

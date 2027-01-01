# Share folders between apps, and use what is on a drive

**When** — Films, music, photos or files are on a drive already, or more than one app should see them. Or something in a shared folder went missing.

What an app keeps in `data` is for that app alone. A shared folder is in the file of each app that has it:

```toml
[folders]
films = { from = "drive:1A2B-3C4D/Films" }   # a folder that is on a drive
photos = { size = "200G", write = true }     # or one on this server

[services.app]
folders = { "/media/films" = "films", "/media/photos" = "photos" }   # where the service sees them
```

| | `from`, on a drive | `size`, on this server |
| --- | --- | --- |
| Which one | A folder at the top of the drive. `trine drives` gives its id | The name. Apps that name the same one share it. The first makes it |
| Room | What the drive has | Its own disk. The largest `size` that an app asks for counts, and it only grows. Check `readiness.storage` |
| Backup | Never | Each night, unless one app's file says `backup = false` |
| Afterwards | Unplugged, the app stops working until the drive is back | It stays when the app is removed |

## Give one to an app

1. **Find it.** With a drive, take the id from `trine drives`. If the folder's name isn't right, the preview lists those at the drive's top. Spelling counts.
2. **Decide who may change it.** Without `write` the app only reads, which is enough to play or show files. An app that may write can also delete, and `undo` doesn't bring that back.
3. **Edit the file.** Give the folder a path of its own, never inside a path of `data`. Then preview, and propose it. The owner decides in Trine, because the app gets to see their files.
4. **Tell the app.** Most need the path once more in their own settings, such as a library at `/media/films`. Check that it finds a file that the owner knows.

Files on the owner's computer or phone get in through an app that takes files and has the same folder with `write`, or on a drive that they plug into the server. Trine copies none itself.

Every app that has a folder can read all of it, whoever put it there. So keep private files of different people in an app that has accounts, and never put a database in there: a copy made while it is in use may not open again.

## Bring something back

`trine status --json` lists under `folders` what the backup has of each. Name the folder, a copy, and what is missing:

`trine restore folder:photos b1a2b3c4d5/Holidays/2024 --why "Bring back the photos that were deleted"`

Without the part after the id, everything that is missing comes back. A file that is there stays as it is, also when it is newer or damaged: to get the old one, the owner first moves it away in an app. What came from a drive isn't in the backup.

## Take it away

Take the lines out of the app's file, and the app no longer sees the folder. Its files stay. Once no app names it, not even a removed one, `trine erase folder:photos --why "…"` deletes it for good. Propose that only when the owner asked for it.

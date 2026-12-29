# Space Hunter

A fast, portable Windows tool that shows where a drive's space went and what can be done to get it back.

- **Scan** a Volume in seconds by reading the NTFS MFT directly (with admin rights), or by walking folders in parallel otherwise.
- **See** where space went: an Overview first, then a table and a map of the folders that stay in sync, plus a breakdown by kind of file, all measured in Allocated Size.
- **Compare** with an earlier Scan, and see what grew.
- **Find duplicates**: files with the same contents. At least one copy always stays, and nothing is ticked for you.
- **Reclaim** space with a reviewed Cleanup Plan: Removable Categories (temp files, caches of browsers and apps, shader caches, downloaded AI models, developer junk), Tunables (pagefile, hibernation file, System Restore), and your own Custom Rules. Every action has a Risk Level.
- **Private**: Space Hunter connects to the internet only when you check for updates or download one. No telemetry.

Windows 10 1809+ / Windows 11, x64 and ARM64. Written in Rust with [GPUI](https://gpui.rs).

![The Overview of a drive: a ring with a list of what is on it, what can be freed, what takes the most space, and what grew](docs/images/overview.png)

*The screenshots show made-up data.*

## Download

Get the file for your PC from [Releases](https://github.com/SVGamage/space-hunter/releases). There is nothing to install.

- `space-hunter-x64.exe` for most PCs
- `space-hunter-arm64.exe` for PCs with an ARM processor ("System type" in Settings > System > About says which one you have)

**This is an early version, and it deletes files, some of them for good.** Have a backup of what matters to you.

**Windows will warn you.** The files are not signed yet, so Windows shows "Windows protected your PC" before the first start. A PC with Smart App Control, or one that a company manages, may not start it at all. Check the file first: the output of this has to match its line in `SHA256SUMS` from the same release.

```powershell
Get-FileHash space-hunter-x64.exe
```

For versions whose notes don't say otherwise, the [GitHub CLI](https://cli.github.com) can also prove that GitHub built the file from this repository:

```powershell
gh attestation verify space-hunter-x64.exe --repo SVGamage/space-hunter
```

If it's right, "More info" in the warning offers to run it. If it isn't, delete the file.

**Update:** use "Check for updates" in "Settings and About". See [Updates](#updates). Versions up to 0.6.0 can't do that: replace the file with the new one by hand.

**Remove:** first put changed Windows settings back in the app, if you want that. Then delete the file, `space-hunter.toml` and `space-hunter.log` (also `.log.1`) next to it, and the folders `%APPDATA%\SpaceHunter` and `%LOCALAPPDATA%\SpaceHunter`.

## Use

1. **Scan** a Volume. Without administrator rights this walks the folders. "Normal user, Scan faster" at the top offers "Restart as administrator", which makes it faster and more complete on NTFS. *All Volumes* shows how full each one is, and the free space of all of them.
2. **Look around.** The *Overview* names the largest folders. *Files* shows the folders as a table and as a map, or with "By kind" what kinds of file take the space. On the map, the colour is the kind that takes the most of a folder. Double-click a folder to go into it. The strip below has the details of what is selected.

   ![Files: a table of folders, a map of them coloured by kind of file, and below them the details of the selected folder](docs/images/files.png)

3. **Find** files and folders by name, size, age or kind, or start with one of the ready-made lists such as "Largest files". An old date means that a file was not modified for long, not that nobody uses it.
4. **See what no file takes up.** "Unaccounted" is space that Windows counts as used, but that is in no file. Click the figure to see what it consists of, such as the file table or space kept for Windows updates. As administrator the list is more complete.
5. **See what grew.** After each Scan, Space Hunter saves a small Snapshot. From the second Scan on, *What grew* shows which folders and large files grew, shrank or are gone since an earlier one, the biggest growth first. If the drive filled up noticeably over at least two weeks, it also says when it would be full at this pace. "Show in Files" leads to an entry.
6. **Duplicates** finds files with the same contents, when you start a search. Tick the copies that can go; they become one entry in the Cleanup Plan. See [Duplicates](#duplicates).
7. **Clean up.** The entries are in three tabs: *Safe*, *Review* and *Expert*. Tick what should go, or use "Select all Safe". Nothing is ticked at first, and nothing is deleted before you have seen the whole Cleanup Plan and chosen "Clean now".

![Clean up: a tab for each Risk Level, the things that can be cleaned, and the Cleanup Plan beside them](docs/images/clean-up.png)

- **Safe** items can be made again and are deleted for good. Other files go to the Recycle Bin, with exceptions such as `Windows.old`; the "What happens" column says which it is.
- **Windows settings**, such as the hibernation file, have to be confirmed one by one. Most can be put back later. What a change deletes, such as old restore points, can't.
- Each cleanup is written to `space-hunter.log`.

**Save a list.** "Export…" in *Files*, *Find* and *What grew* saves the rows as a spreadsheet (CSV) or as a page to read or print (HTML), and shows the first rows before you save. See [Exported files](#exported-files).

### Keys

| Key | |
|---|---|
| Tab, Shift+Tab | Next and previous control |
| Arrows | Move in a table; right and left open and close a row |
| Enter | Go into the folder; in *Find* and *What grew*, show the entry in *Files* |
| Backspace | Go up one folder |
| Delete | Add the selected file or folder to the Cleanup Plan |
| Ctrl+C | Copy its path |
| Ctrl+F | Find files and folders |
| Ctrl+S | Save the rows of *Files*, *Find* or *What grew* as a file |
| Ctrl+I | Show or hide the details in *Files* |
| Ctrl+K | Go to a page or a Volume, or start a Scan |
| Ctrl+1, Ctrl+2 to 9 | All Volumes, and each of them |
| Ctrl+Tab | Next page of the Volume |
| Alt+Left | Back |
| Space | Tick or untick in *Duplicates* and *Clean up* |

If what is selected was scrolled out of sight, Space and Delete only bring it back. Press again to tick or add it.

### Settings

"Settings and About" has five parts: General, Protection and rules, Snapshots, Updates, and About. It can create `space-hunter.toml`, a commented file for the theme, folders to protect, and Custom Rules. It is kept next to the `.exe`, or in `%APPDATA%\SpaceHunter` if that folder can't be written to. The app works without it, and never changes it by itself: use "Open in Notepad", then "Load again".

### Updates

1. **"Check for updates"** in "Settings and About" asks GitHub for the newest version. Space Hunter never looks by itself, so press it now and then.
2. **"Download"** fetches the new version and checks it. You can go on working, and nothing is replaced yet.
3. **"Restart and update"** closes Space Hunter and starts the new version under the same name and in the same folder, so shortcuts keep working. Your Scans and the ticks in the Cleanup Plan are lost, and it asks first. If the new version doesn't start, the old one comes back.

**What GitHub learns:** your IP address, the time and which file, as with any website. Space Hunter sends its name, but not its version, and nothing about your PC.

**What is checked:** each update has to be signed with a key that only the maintainer has, and that is not on GitHub. Anything else is not installed. Because of this check, an update doesn't get the mark that Windows gives to files from the internet, so "Windows protected your PC" doesn't appear again. If Space Hunter says that a download is not from its makers, please [report it](SECURITY.md).

**When it can't update itself**, it says why. Then download the file from [Releases](https://github.com/SVGamage/space-hunter/releases) and replace the old one by hand. This is so

- as administrator, where it never connects to the internet. Start it normally instead. If User Account Control is off, that isn't possible.
- in a folder where you may not change files, such as `C:\Program Files`.
- if a proxy wants a password, or a program on the PC reads secure connections.
- if another window has updated it already. Close this window and start Space Hunter again.
- if the newest release has no `update.txt`.

**If only a file such as `space-hunter-x64.exe.1234.old` is left**, an update was broken off halfway, for example by a power cut. That file is your old version: remove everything after `.exe` from its name, and it starts again. If the app is there too, it deletes the `.old` file itself, unless it runs as administrator. The same goes for a file ending in `.part`, which is an unfinished download.

### Duplicates

"Search for copies" reads the files on a drive that have the same size as another, and lists those with the same contents. Space Hunter reads what is in your files only for this, and when it cleans up copies that you ticked. It keeps no contents, and the list is gone when you scan again or close the window.

- **One copy always stays.** The last one of a group can't be ticked. Right before a copy goes, it is compared byte by byte with one that stays, and is left alone if they differ.
- **You choose.** Space Hunter suggests which copy to keep and says why, but ticks nothing. "Tick all but the suggested" does it for all groups in the list.
- **Copies go to the Recycle Bin**, so the space is free only after you empty it. On a drive without a Recycle Bin, such as a USB stick, you can look at copies but not remove them.
- **Some places are left out:** folders synced by OneDrive and similar services, Protected Paths, app data, programs, projects, game libraries and backups. The page lists them before you search. If OneDrive backs up your Documents, Pictures and Desktop, those are left out too.
- **Some files are never offered:** other people's, encrypted ones, and those with several hard links, where removing one frees nothing.

A search can take minutes on a large drive, and longer on a hard disk. You can stop it, or search only one folder.

### Snapshots

A Snapshot holds the names and sizes of all folders, and of the files from 1 MiB. One made as administrator also lists what other users of the PC have. Snapshots are kept in `%LOCALAPPDATA%\SpaceHunter\Snapshots`, at most six per drive and none older than a year if you scan regularly, a few MB each. They never leave your PC. Network drives get none.

"Settings and About" shows how many there are and can delete them all. To save none, put this into `space-hunter.toml`:

```toml
[snapshots]
save = false
```

### Exported files

A file goes where you say, and nowhere else. It lists names of folders and files, after a Scan as administrator also those of other people who use the PC, so think before you send it to someone. If the folder you choose is synced by OneDrive or a similar service, Space Hunter asks first.

The CSV file is made for Excel on your PC: UTF-8 with a byte order mark, and between the columns whatever Windows' region settings say, a comma in most countries and a semicolon in others. The dialog "Export" shows which, and offers the other ones. A script should not guess it.

| Column | In | |
|---|---|---|
| Path | Files, Find, What grew | The full path, always in quotes |
| Extension | By kind | With its dot, or `(none)` |
| Kind | all | Folder or File; By kind: the kind of file, such as Video |
| Level | Files | 0 for the folder on screen, 1 for what is in it, and so on |
| Allocated Size (bytes) | Files, Find, By kind | What it takes up on the drive |
| Logical Size (bytes) | Files, Find, By kind | How large its content is |
| Files | Files, Find, By kind | How many files are in it; 1 for a file |
| Modified (local time) | Files, Find | Such as `2026-12-23 14:05:59` |
| Notes | Files, Find | Such as No access, Link, Cloud, Compressed |
| State | What grew | Changed, New, Gone, Not compared, Smaller changes |
| Change (bytes) | What grew | How much it grew; less than 0 if it shrank |
| Now (bytes), Before (bytes) | What grew | Its Allocated Size in both Scans |
| Not compared (bytes) | What grew | The part that only one of the two Scans could look into |

- **The size of a folder includes everything in it.** Adding up the whole column counts most files many times. Keep the rows of one Level instead; files directly in the folders above it are not in that sum. Or save "Folders and files" with all levels, and keep the rows of Kind "File": that is the full sum.
- A file with several hard links takes up its space once. Its further paths have an Allocated Size of 0 and a note.
- Characters that can't be seen or that turn text around, such as a line end in a name, are written as `\u{a}`.
- Later versions may add columns, but only at the end.
- The HTML page has at most 5,000 rows, of folders the largest ones, and says that there are more. The CSV file has all of them, and Excel shows the first 1,048,576 lines.
- The file gets its name when it is complete. If the PC loses power while saving, a file ending in `.part` can stay behind. You can delete it.

## Docs

- [GLOSSARY.md](GLOSSARY.md): the project's vocabulary
- [docs/adr/](docs/adr/): architectural decisions
- [docs/roadmap.md](docs/roadmap.md): roadmap and implementation plans
- [docs/releasing.md](docs/releasing.md): how a release is made
- [CHANGELOG.md](CHANGELOG.md) and [SECURITY.md](SECURITY.md)

## Build

```
cargo build --release
cargo test
cargo xtask <task>
```

This needs the Visual Studio C++ tools and the Windows SDK.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The licences of everything that is built in are on the "Settings and About" page.

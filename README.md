# Space Hunter

A fast, portable Windows tool that shows where a drive's space went and what can be done to get it back.

- **Scan** a Volume in seconds by reading the NTFS MFT directly (with admin rights), or by walking folders in parallel otherwise.
- **See** where space went: an Overview first, then a treemap and a tree table that stay in sync, plus a breakdown by file type, all measured in Allocated Size.
- **Compare** with an earlier Scan, and see what grew.
- **Reclaim** space with a reviewed Cleanup Plan: Removable Categories (temp files, caches of browsers and apps, shader caches, downloaded AI models, developer junk), Tunables (pagefile, hibernation file, System Restore), and your own Custom Rules. Every action has a Risk Level.
- **Offline**: no network access, no telemetry.

Windows 10 1809+ / Windows 11, x64 and ARM64. Written in Rust with [GPUI](https://gpui.rs).

![The Overview of a drive: one bar for what is on it, then what takes the most space, what grew, and what can be freed](docs/images/overview.png)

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

**Update:** replace the file with the new one. Space Hunter never looks for updates, because it never connects to a network.

**Remove:** first put changed Windows settings back in the app, if you want that. Then delete the file, `space-hunter.toml` and `space-hunter.log` (also `.log.1`) next to it, and the folders `%APPDATA%\SpaceHunter` and `%LOCALAPPDATA%\SpaceHunter`.

## Use

1. **Scan** a Volume. Without administrator rights this walks the folders; "Restart as administrator" makes it faster and more complete on NTFS.
2. **Look around.** The *Overview* names the largest folders. *Files* shows all folders and the treemap, or with "By kind" what kinds of file take the space. Double-click a folder to go into it. The panel at the right has the details of what is selected.

   ![Files: a table of folders, a treemap coloured by file type, and details of the selected folder](docs/images/files.png)

3. **Find** files and folders by name, size, age or kind, or start with one of the ready-made lists such as "Largest files". An old date means that a file was not modified for long, not that nobody uses it.
4. **See what no file takes up.** "Unaccounted" is space that Windows counts as used, but that is in no file. Click the figure to see what it consists of, such as the file table or space kept for Windows updates. As administrator the list is more complete.
5. **See what grew.** After each Scan, Space Hunter saves a small Snapshot. From the second Scan on, *What grew* shows which folders and large files grew, shrank or are gone since an earlier one, the biggest growth first. "Show in Files" leads to an entry.
6. **Clean up.** Entries are ordered by risk. Tick what should go, or use "Select all Safe". Nothing is ticked at first, and nothing is deleted before you have seen the whole Cleanup Plan and chosen "Clean now".

![Clean up: things that can be cleaned, ordered by Risk Level, and the Cleanup Plan](docs/images/clean-up.png)

- **Safe** items can be made again and are deleted for good. Other files go to the Recycle Bin, with exceptions such as `Windows.old`; the "What happens" column says which it is.
- **Windows settings**, such as the hibernation file, have to be confirmed one by one. Most can be put back later. What a change deletes, such as old restore points, can't.
- Each cleanup is written to `space-hunter.log`.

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
| Ctrl+I | Show or hide the details in *Files* |
| Ctrl+K | Search all pages and Scans |
| Ctrl+1, Ctrl+2 to 9 | All Volumes, and each of them |
| Ctrl+Tab | Next page of the Volume |
| Alt+Left | Back |
| Space | Tick or untick in *Clean up* |

### Settings

"Settings and About" can create `space-hunter.toml`, a commented file for the theme, folders to protect, and Custom Rules. It is kept next to the `.exe`, or in `%APPDATA%\SpaceHunter` if that folder can't be written to. The app works without it.

### Snapshots

A Snapshot holds the names and sizes of all folders, and of the files from 1 MiB. One made as administrator also lists what other users of the PC have. Snapshots are kept in `%LOCALAPPDATA%\SpaceHunter\Snapshots`, at most six per drive and none older than a year if you scan regularly, a few MB each. They never leave your PC. Network drives get none.

"Settings and About" shows how many there are and can delete them all. To save none, put this into `space-hunter.toml`:

```toml
[snapshots]
save = false
```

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

# Changelog

What changed for people who use Space Hunter. The notes of each release are taken from here.

## Unreleased

Space Hunter has a new look: every page gives its answer first, in one large figure. It also fixes keys and clicks that could tick or untick something you didn't mean.

**It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- *All Volumes* shows the free space of all your drives together, and a ring for how full each one is.
- *What grew* says when a drive would be full if it goes on like this, such as "At this pace C: is full in about 5 months". It says so only if the Snapshot is at least two weeks old and the drive filled up noticeably since.
- *Export* shows the first rows before you save.

Changed:

- White cards, rings and one blue on all pages, light and dark. The blue no longer follows the accent colour of Windows. Windows contrast themes still replace all colours.
- The open drive is on top in the sidebar with its pages, and the other drives are below it.
- The *Overview* has a ring with a list beside it, instead of a bar.
- The map in *Files* shows folders and opens the large ones. The colour is the kind of file that takes the most of a folder. A double-click goes in, down to single files. The colours of the kinds are new.
- Details in *Files* are in a strip below the list and the map, no longer at the right. Ctrl+I still hides them.
- *Clean up* has three tabs, Safe, Review and Expert, with the Cleanup Plan beside them. In Safe, one tick box takes a whole group.
- *Export* is a dialog instead of a page.
- "Settings and About" has five short parts.

Fixed:

- The space bar in *Clean up* and *Duplicates*, and Delete in *Files* and *Find*, act only on what you can see. In 0.8.0 they also ticked, unticked or added a selected row that was scrolled out of sight. Now the first press only brings it back into sight. Nothing was deleted without being listed in the last look.
- After Escape took the highlight away, these keys still acted on the row that had it. Now they do nothing.
- In the last look, a double-click on "Take out" also took out the next entry, which had moved up.
- If two programs were in the way of one entry, such as the old and the new Teams, one click on "Clean anyway" agreed for both. Now each one asks.
- After "Scan again", the free space shown for a drive could still be the one from before.

Not checked yet:

- A screen reader, a contrast theme chosen in Windows itself, 150% and 200% scaling, and Windows 10.
- The new pages on real drives of other people. The pictures for checking the look were made with made-up data.

## 0.8.0 (2026-12-28)

Space Hunter now finds duplicates, and fixes a fault that could take more to the Recycle Bin than you saw in the list. **Please update, also if you don't need duplicates.**

**It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- *Duplicates* finds files with the same contents on a drive. You tick which copies can go, and at least one of each always stays. Right before a copy goes to the Recycle Bin, it is compared byte by byte with one that stays.
- Until now Space Hunter never read what is in your files. A search for duplicates does, only when you start it. It keeps no contents and sends nothing anywhere.

Good to know:

- A search leaves out folders synced by OneDrive and similar services, app data, programs, projects, game libraries and backups. If OneDrive backs up your Documents, Pictures and Desktop, they are left out too. The page lists what it leaves out before you start.
- Space Hunter looks whether each copy really arrived in the Recycle Bin, and removes no more copies if one didn't.
- Copies only ever go to the Recycle Bin. On a drive without one, such as a USB stick, you can look at them but not remove them.

Fixed:

- Moving a saved web page such as `page.htm` to the Recycle Bin no longer takes the folder `page_files` next to it along, nor the other way round. Windows does that unless told not to. The folder was not in the list, and if it didn't fit in the Recycle Bin, Windows could delete it for good. **All versions up to 0.7.0 do this.**
- Files on exFAT drives can be moved to the Recycle Bin. Until now they were skipped with an error.
- If one window has updated the app, another one that is still open no longer puts an older version back. It says that you have to start Space Hunter again.
- An update that lacks a part of Windows is undone, and the old version comes back. Until now Windows showed an error, and Space Hunter took the new version for running.
- These two first help with the update after this one, because the version that runs does the replacing.
- What is left of a download that was broken off, for example by a power cut, is deleted at the next start.

Not checked before this release:

- Removing duplicates by hand, step by step: putting a copy back from the Recycle Bin, a file that is open in a program, a hard disk, a USB drive pulled out during a search, and a OneDrive folder. Automatic tests cover the search and the cleanup on NTFS and exFAT, with the real Recycle Bin. **Try it first with files made for it.**
- Whether the copy that is suggested to keep is the one you would keep. Nothing is ticked for you, so look before you tick.
- The code that removes copies and the code for updates were reviewed by an AI that hadn't written them, not by a second person. What was fixed after that was not reviewed again.
- A screen reader and a Windows contrast theme on the new page.

## 0.8.0-rc.1 (2026-12-28)

A test version, to try out *Duplicates* before 0.8.0. **If you only want to use Space Hunter, wait for 0.8.0.** It deletes files, some of them for good. Have a backup of what matters to you.

New since 0.7.0:

- *Duplicates* finds files with the same contents on a drive. You tick which copies can go, and at least one of each always stays. Right before a copy goes to the Recycle Bin, it is compared byte by byte with one that stays.
- Until now Space Hunter never read what is in your files. A search for duplicates does, only when you start it. It keeps no contents and sends nothing anywhere.

Good to know:

- Try it first with files made for it, not with your only photos.
- A search leaves out folders synced by OneDrive and similar services, app data, programs, projects, game libraries and backups. The page lists them before you start.
- Test versions are never offered by "Check for updates". From this one, it is meant to find 0.8.0 when that is out.

Fixed:

- Moving a saved web page such as `page.htm` to the Recycle Bin no longer takes the folder `page_files` next to it along, nor the other way round. **All versions up to 0.7.0 do this.**
- Files on exFAT drives can be moved to the Recycle Bin. Until now they were skipped with an error.
- An update never replaces a newer version, and one that lacks a part of Windows is undone.

Not checked before this release:

- A real cleanup of duplicates from the app's window, a search on a hard disk, a USB drive pulled out during a search, and a OneDrive folder. This version is there to try them.
- Whether the copy that is suggested to keep is the one people would keep.
- The new code was reviewed by an AI that hadn't written it, not by a second person. What was fixed after that was not reviewed again.
- A screen reader and a Windows contrast theme on the new page.

## 0.7.0 (2026-12-27)

Space Hunter can now update itself. **Update by hand one last time:** 0.6.0 and older can't do it yet, so download this version and replace the file.

**It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- *Updates* in "Settings and About", also in the list behind Ctrl+K. "Check for updates" asks GitHub for the newest version and shows what is new in it. "Download" fetches it, and "Restart and update" replaces the app and starts it again under the same name.
- Every update has to be signed with a key that only the maintainer has. Anything else is not installed.
- If the new version doesn't start, the old one comes back.

Changed:

- Until now Space Hunter made no connections at all. Now it connects to the internet only when you check for updates or download one, and only to GitHub, which sees your IP address as any website does. It never looks by itself, and never connects as administrator.

Good to know:

- As administrator, or in a folder such as `C:\Program Files`, Space Hunter can't update itself, and says so.
- After an update Windows doesn't warn as it does before the first start, because Space Hunter has checked the file itself. The README says more.
- The files are still not signed for Windows, so Windows warns before the first start. The README says how to check them.

Not checked before this release:

- A real update from the app. This is the first version that others can be updated to: 0.7.0-rc.1 is meant to find it. If that goes wrong, update by hand.
- The code that checks, downloads and replaces the app was not reviewed by a second person.
- Updating behind a proxy, from a USB stick, with Smart App Control, and on Windows 10.
- A screen reader and a Windows contrast theme on the new part of the page.

## 0.7.0-rc.1 (2026-12-27)

A test version, to try out updating before 0.7.0. **If you only want to use Space Hunter, wait for 0.7.0.** It deletes files, some of them for good. Have a backup of what matters to you.

New since 0.6.0:

- *Updates* in "Settings and About": check for a newer version, download it, and restart into it. Every update has to be signed with a key that only the maintainer has.
- Space Hunter connects to the internet only when you check for updates or download one, only to GitHub, and never as administrator. Versions up to 0.6.0 made no connections at all.

Good to know:

- Until 0.7.0 is out, "Check for updates" says that the newest release can't be installed from here. That is right: it finds 0.6.0, which can't be installed this way. Test versions are never offered.
- When 0.7.0 is out, this version is meant to find it, download it and restart into it. Please report it if that goes wrong.

Not checked before this release:

- A real update. This version is there to try the first one.
- The code that checks, downloads and replaces the app was not reviewed by a second person yet.
- Updating behind a proxy, from a USB stick, with Smart App Control, and on Windows 10.
- A screen reader and a Windows contrast theme on the new part of the page.

## 0.6.0 (2026-12-26)

Space Hunter now explains the space that no file takes up, and can save what it shows as a file. **It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- *Unaccounted Space* has a page of its own. It says what the space consists of that Windows counts as used and no file takes up: the file table, folder indexes, journals, space kept free for Windows updates, extra data streams, deleted files that are still open, restore points. Each part says how sure its size is, and what is left over is called "Not explained", with what it can be. The figure above each page and the hatched part of the bar in the Overview lead there.
- As administrator the list is more complete. Without administrator rights it shows what Windows tells anyone, and names the rest.
- *What grew* also shows which parts of Unaccounted Space changed.
- *Export*: "Export…" or Ctrl+S in *Files*, *Find* and *What grew* saves the rows as a CSV file for a spreadsheet, or as an HTML page to read or print. For folders you choose how many levels, and whether files are listed too. The README names every column.
- Before saving, Space Hunter says what the file gives away, and asks once more if the folder is synced by a cloud service. It still connects to nothing.

Changed:

- Snapshots have a new format. Space Hunter still reads the old ones, but 0.5.0 and older don't list the new ones.

Fixed:

- Screen readers say how much is free when they come to that part of the bar in the Overview.

Good to know:

- An exported file lists the names of your folders and files, after a Scan as administrator also those of other people who use the PC. Look at it before you give it to someone.
- In an exported list the size of a folder includes everything in it, so adding up all rows counts files more than once. The README says which rows to keep.
- As administrator, Space Hunter saves only to a real folder, not through a link.
- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- This is the first version with a GitHub attestation: anyone can check that the files were built by GitHub from this repository.

Not checked before this release:

- The dialog for saving a file while Space Hunter runs as administrator.
- An exported file with unusual names in Excel and LibreOffice, printing the page from a browser, and a USB stick pulled out while saving. Automated tests check the contents of the files, a full disk and an exFAT disk.
- Restore points in *Unaccounted Space* on a real PC, and the page for an exFAT stick or a network drive.
- The new entries that *Clean up* got in 0.5.0, in a real cleanup.
- The code that decides what is deleted was not reviewed by a second person since 0.5.0 changed it.
- A screen reader, a real Windows contrast theme, 150% and 200% scaling, Windows 10, and use by hand on an ARM64 PC.

## 0.5.0 (2026-12-25)

Space Hunter can now find files and folders on a scanned drive, and *Clean up* knows many more kinds of things. **It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- *Find*: a page for each scanned drive that finds files and folders by name, size, age and kind, without reading the drive again. Five buttons answer the usual questions: largest files, large and not modified for a year, recently modified, empty files, empty folders. Ctrl+F leads there.
- What is found can be shown in *Files* or File Explorer, or added to the Cleanup Plan, one entry at a time. *Find* itself deletes nothing.
- *Clean up* knows 31 more kinds of things: shader caches (DirectX, NVIDIA, Intel), the web caches of Teams, Discord, Slack and VS Code, downloaded AI models (Hugging Face, Ollama, LM Studio, PyTorch), and build output and downloads of .NET, Maven, Gradle, Flutter, CMake, Python, Go, Cargo, Dart, Unity, Unreal, Terraform, Playwright, Puppeteer, Cypress and Electron.
- They are recognised by more than their name. A folder called `build` is listed only if something beside it or in it shows that it is build output. Stores that were moved to another drive with a variable such as `OLLAMA_MODELS` are found there.
- A long Risk Level in *Clean up* has headings by group, with a sum. They can be closed.
- Custom Rules can ask for what is inside a folder: `requires_child`, `without_child` and `nothing_but`. `requires_sibling` can be a pattern such as `*.csproj`.

Changed:

- "Select all Safe" includes the new Safe entries. After that, games and apps start more slowly once, while they make their shaders again, and builds download their packages again.
- Built-in entries come before Custom Rules. If you have a rule for a folder that is built in now, such as Unity's `Library`, that folder is listed under the built-in entry, and an age limit in your rule no longer counts for it.
- `{`, `}`, `*` and `?` in `requires_sibling` have a meaning now.

Fixed:

- An empty folder that was added to the Cleanup Plan stays if something was put into it since the Scan. Up to 0.4.0 that went to the Recycle Bin with it.
- Screen readers can open menus and explanations, such as "Compared with" on the *What grew* page.
- With the keyboard, a page in a low window scrolls to the control that has the focus every time, not only the first time.

Good to know:

- "Not modified for a year" is not "not used for a year": opening a file doesn't change its date, and copies can keep an old one.
- AI models, Python environments, final build output and the local Maven repository are *Review*: they go to the Recycle Bin if they fit, because some of them may be the only copy.
- Not every new entry was seen on a real PC yet. Hugging Face, LM Studio, PyTorch, Cypress, Ollama with models in it, and the project folders are taken from the documentation of their makers.
- Empty files and folders free almost no space, and some programs need theirs.
- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- This version was built while the repository was private, so it has no GitHub attestation. `SHA256SUMS` has the checksums.

Not checked before this release:

- The new entries of *Clean up* on a real drive, compared with Explorer, and a real cleanup of them. Automated tests find and delete made-up folders only.
- Whether each program starts again, and keeps you signed in, after its cache was deleted.
- *Find* on a real drive, compared with Explorer.
- The code that decides what is deleted was not reviewed by a second person.
- A screen reader, a real Windows contrast theme, 150% and 200% scaling, Windows 10, and use by hand on an ARM64 PC.

## 0.4.0 (2026-12-25)

The window now starts with answers. **Space Hunter deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- *Overview*: the first page after a Scan shows what takes the most space, what grew and what can be freed, under one bar for the whole drive. Nothing is ticked for you.
- The pages of a drive are in the sidebar: *Overview*, *Files*, *What grew* and *Clean up*. File types are now a switch inside *Files*.
- *Clean up* is ordered by risk: Safe, Review, Expert. Each entry says in its row what it is.
- Once something is ticked, a bar at the bottom of the other pages shows what the Cleanup Plan frees.
- The last look before cleaning adds up what is deleted for good and what goes to the Recycle Bin. The report shows the free space before and after.
- Ctrl+K, or the field in the title bar, lists all pages and Scans to search in. It never cleans anything.
- Windows contrast themes are supported, and nothing moves if "Animation effects" is off in Windows.

Changed:

- "Scan" opens the drive's page, which shows how the Scan is going.
- The treemap has plain colours with thin gaps. Files too small to draw are grouped by folder.
- Larger titles, calmer surfaces, and an accent colour that can be read in the dark theme.
- The details panel says how much an entry grew since the Scan it is compared with.

Good to know:

- An empty folder that you add to the Cleanup Plan by hand is not checked again before it goes. What was put into it since the Scan goes to the Recycle Bin with it. Earlier versions do this too.
- The file is about 3 MB larger than before, because of the search field.
- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- This version was built while the repository was private, so it has no GitHub attestation. `SHA256SUMS` has the checksums.

Not checked before this release:

- The new window with a real drive: so far it was only looked at with made-up data.
- A real cleanup, or a Windows setting changed and put back, from the new window. Automated tests cover both.
- *What grew* after several days, compared with Explorer.
- A screen reader, a real Windows contrast theme, 150% and 200% scaling, Windows 10, and use by hand on an ARM64 PC.

## 0.3.0 (2026-12-24)

Space Hunter can now show what grew on a drive since an earlier Scan. **It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- *What grew*: a new tab shows which folders and large files grew, shrank or are gone since an earlier Scan. It opens the folders that hold most of the growth, and "Show in Files" leads to an entry.
- For that, a Snapshot is saved after each Scan of a drive in or at your PC: the names and sizes of all folders, and of files from 1 MiB. They take a few MB each, stay in your profile on this PC, and can be deleted under "Settings and About". `[snapshots] save = false` in `space-hunter.toml` turns that off.

Fixed:

- After a cleanup or other changes, the used and unaccounted space of a Scan could be worked out from an older figure for the free space.

Good to know:

- The first Scan with this version has nothing to compare with.
- A folder that was moved or renamed appears twice: gone, and new.
- What one of the two Scans could not open is not called growth. It is shown as "not compared".
- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- This version was built while the repository was private, so it has no GitHub attestation. `SHA256SUMS` has the checksums.

Not checked before this release:

- *What grew* in everyday use: so far it was tried with made-up data, small test disks, and two Scans of one real drive right after each other. Nobody has yet compared its answer after a few days with Explorer.
- By hand: a real drive scanned as administrator and compared with a Snapshot made without, a USB stick that gets another letter, a full drive, and two windows at once.
- A screen reader, a Windows contrast theme, and use by hand on an ARM64 PC. 150% and 200% scaling were only simulated.

## 0.2.0 (2026-12-24)

A new look for the whole window. **Space Hunter deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

New:

- A sidebar lists all drives and how full they are, so you can go from one to another. Each scanned drive keeps its tab, folder and selection.
- The table and the treemap are side by side. The treemap has headings for the folders, a legend and calmer shading.
- A panel shows the details of the selected file or folder: its sizes, its full path, which kinds of file take the space in it, and what you can do with it. Ctrl+I hides or shows it.
- *Clean up* shows the Risk Level of each item as a label, and always keeps "Review and run" in sight. The last look before cleaning starts with what you have to confirm; the report starts with what went wrong.
- The settings page is sorted into parts, with problems in the settings file at the top.
- The window uses the Windows accent colour, and on Windows 11 its title bar and sidebar let the desktop background shine through.
- With the keyboard or a screen reader, a page now scrolls to the button you are on.

No question, warning or confirmation was taken away.

Fixed:

- Each "Scan again" kept the memory of the Scan before it until the app was closed.

Good to know:

- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- This version was built while the repository was private, so it has no GitHub attestation. `SHA256SUMS` has the checksums.

Not checked before this release:

- A screen reader, a Windows contrast theme, and use by hand on an ARM64 PC. 150% and 200% scaling were only simulated.

## 0.1.0 (2026-12-24)

The first release, as a preview. **It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

- Shows where the space of a drive went: folders, a treemap, and kinds of file. With administrator rights it reads the file table of an NTFS drive directly, which is much faster.
- Cleans up temporary files, caches, old Windows versions, developer leftovers and what your own rules name. You see the whole plan before anything is deleted.
- Shrinks Windows' own space users, such as the hibernation file, the pagefile and System Restore. Most of these changes can be put back.
- Never connects to a network.

Good to know:

- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- This version was built while the repository was private, so it has no GitHub attestation. `SHA256SUMS` has the checksums.

Not checked before this release:

- **A real cleanup started from the app's window.** Automated tests delete real files on GitHub's test machines, but nobody has yet run a cleanup in the app on a PC in use.
- Changing a Windows setting from the app's window and putting it back. Automated tests did this for the Recycle Bin limit, the pagefile and the System Restore limit; not for the others.
- Windows 10, a screen reader, 150% and 200% scaling, and use by hand on an ARM64 PC.
- The code that restarts the app as administrator, builds the Cleanup Plan and runs it has been reviewed by nobody but its author.

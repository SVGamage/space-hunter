# Space Hunter — Design

Agreed 2026-12-18. Vocabulary: [GLOSSARY.md](../../../GLOSSARY.md). Decisions: [docs/adr/](../../adr/).

## Product

A portable Windows desktop tool for power users that shows where a Volume's space went and gets it back. Rust; open source (MIT OR Apache-2.0); it connects only when the user checks for updates or downloads one (ADR 0007, from 0.7.0; until then not at all).

## Scanning

- Start screen: every Volume with used/free space; pick one to Scan, or "Scan all".
- MFT Scan when elevated on NTFS; parallel Walk Scan otherwise (FAT/exFAT, network, not elevated). Both produce the same in-memory tree (ADR 0001).
- Headline size is **Allocated Size**, hard links counted once; Logical Size is a second column.
- v1 keeps Scans in memory only; the data layout must allow a **Snapshot** ("what grew since last time") in v1.1.

## Views

All Volumes, with a ring for how full each one is. For each scanned Volume: an Overview; Files, with a tree table (Allocated Size, Logical Size, file count, % of parent, last modified) and a map of the folders (squarified, flat colours), linked by selection, and a breakdown by kind of file; Find; what grew; Duplicates; Clean up. Export is a dialog of Files, Find and What grew. Settings and About. How they look: R167 to R180, at the end.

## Getting space back

- **Removable** Categories (built-in, declarative data in `core`):
  - Windows Safe: user/system Temp, Recycle Bin, `SoftwareDistribution\Download`, Delivery Optimization cache, crash dumps and WER reports, thumbnail cache.
  - Windows Review: `Windows.old`, old installers in Downloads.
  - Windows Expert: component store cleanup via DISM `/StartComponentCleanup`.
  - Graphics Safe: shader caches of DirectX, NVIDIA and Intel.
  - Browsers Safe: Chrome, Edge, Firefox, Brave caches, all profiles.
  - Apps Safe: web caches of Teams, Discord, Slack and VS Code.
  - AI models Review: Hugging Face, Ollama, LM Studio, PyTorch. Safe: Hugging Face's transfer data.
  - Developer Safe: `node_modules`, Cargo `target` and registry, .NET `obj`, npm/pnpm/yarn/pip/NuGet/Gradle/Go/Electron caches, Unreal's derived data, Terraform providers, test browsers.
  - Developer Review: .NET `bin`, Maven `target` and repository, Flutter/Gradle/CMake `build`, Python environments, Dart packages, Unity's `Library`.
- **Tunables**, applied by the app through official interfaces (`powercfg`, WMI `Win32_PageFileSetting`, `vssadmin resize shadowstorage`, DISM), each showing current value → proposed value → space gained, a "requires reboot" flag and one-click revert where Windows allows: pagefile size, hibernation file, System Restore quota, Reserved Storage, Recycle Bin maximum size, WSL/Docker virtual disk compaction.
- **Custom Rules**: user TOML patterns that mark paths Removable with a chosen Risk Level.
- **Risk Levels**: Safe / Review / Expert. **Protected Paths** cannot be touched, not even by Custom Rules.
- Nothing destructive happens outside a **Cleanup Plan**; running one writes a log.
- Safe Categories delete permanently; Review/Expert and hand-picked items go to the Recycle Bin; the plan shows "freed now" and "freed after emptying Recycle Bin" (ADR 0005).
- A folder that was empty in the Scan goes only if it is still empty when the cleanup reaches it.
- Locked files are skipped and reported; warn before cleaning an open browser's cache. Never kill processes; no delete-on-reboot in v1.

## Platform

- Windows 10 1809+ and Windows 11, x64 and ARM64.
- UI: GPUI + gpui-component, pinned to an exact version; all logic in `space-hunter-core` with no UI dependency (ADR 0002).
- Starts non-elevated; relaunches itself elevated when needed (ADR 0004).
- Follows Windows light/dark, contrast themes, and "Animation effects"; the blue is its own, not the accent colour of Windows (R168); English only, strings in one place.
- Settings and Custom Rules: `space-hunter.toml` next to the `.exe` if writable, else `%APPDATA%\SpaceHunter\`.
- Portable single `.exe`, static CRT.

## Performance targets (acceptance criteria)

- MFT Scan of ~2M entries < 5 s on NVMe.
- Walk Scan disk-bound, all cores.
- ≤ 64 bytes per entry in memory; names in one shared pool.
- 60 fps at 4K while navigating map and tree.
- Cold start to drive list < 400 ms (was 300 ms; GPUI and the graphics driver alone take about 300 ms; R44).
- `.exe` < 20 MB.

## Engineering

- Cargo workspace: `space-hunter-core`, `space-hunter-app`, `xtask`.
- `core` built test-first. Main correctness check: MFT Scan and Walk Scan produce identical trees on small real NTFS virtual disks built in Windows CI.
- Benchmarks track the performance targets on synthetic trees.

## Scan details decided while planning (2026-12-18)

- Allocated Size counts the default data stream only (as Explorer does); alternate data streams are out of scope for v1. Exception: a WOF-compressed file (CompactOS, `compact /exe`) also counts its `WofCompressedData` backing stream, because that is where its compressed contents live (Explorer's "Size on disk" agrees).
- When a file has several hard links, the one whose full path sorts first is counted; the others are shown but add nothing.
- "≤ 64 bytes per entry" means the node record; names live in the shared pool and are measured separately.
- Walk Scans do not enter cloud folders that have no local copy (`RECALL_ON_OPEN`), so the sync provider is never asked to fetch anything.
- Walk Scans ask Windows for a file's real allocation (a metadata query, never its contents) when the folder listing can't be trusted: sparse, compressed or WOF files, and files listed with content but zero allocation. Cloud placeholders and links are never queried.
- WOF-compressed files are not marked sparse; the sparse default stream is how WOF stores them, not something the user sees.
- A file small enough to live inside its MFT record has an Allocated Size of its Logical Size rounded up to 8 bytes, which is what Windows' directory listings report (Explorer's "Size on disk" shows 0).
- Scans never follow junctions or symbolic links; they appear as zero-size leaves.
- Scans never open file contents, so cloud placeholders (OneDrive) are never downloaded; a placeholder's Allocated Size is what is actually on disk. From 0.8.0 a search for Duplicates reads files, only when the user starts it, and never cloud files (R130, R133).
- NTFS metadata files (`$MFT`, `$LogFile`, …) are excluded from the tree; the difference between the Volume's used space and the tree total is reported as **Unaccounted Space**.
- Folders a Walk Scan cannot open are kept as flagged, zero-size nodes, and the Scan continues.

## Cleanup details decided while planning (2026-12-19)

- User and system Temp: only entries whose last write is older than 24 hours are removed (R16).
- `node_modules` (next to a `package.json`), Cargo `target` (next to a `Cargo.toml`) and the pnpm store are Safe and deleted permanently; the pnpm store's estimate can overstate what is freed because its files are hard-linked into `node_modules` (R17).
- `Windows.old` is Review but deleted permanently, with backup/restore privileges enabled only while that item runs, and only after explicit confirmation (R18; amends ADR 0005).
- Recycle Bin capacity comes from the per-Volume `BitBucket` registry key (`MaxCapacity`, `NukeOnDelete`), defaulting to 5% of the Volume; a recycle that would not fit is refused, never turned into a permanent delete (R19).
- The Delivery Optimization cache is cleaned by deleting files in its folders; files the service holds open are skipped (R20).
- DISM component store cleanup has no estimate; what it freed is the change in the Volume's free space, and it cannot be cancelled once started (R21).
- Every registered cloud sync root (OneDrive and other cloud-filter providers) is a Protected Path, whole subtree (R22).
- The cleanup log records one line per plan target, one per skipped entry (capped at 1 000 per item), and totals; not one line per deleted file (R23).

## Tunable details decided while planning (2026-12-23)

- WMI is reached through the official `windows` crate, enabled for WMI only (R24).
- Every Tunable is Expert, needs confirmation in the Cleanup Plan and is never part of a "select all Safe" action (R25).
- Pagefile: only the initial size is lowered; the maximum stays at least as large as the file is today. The initial size covers RAM ÷ 8, 1.25 × (peak committed memory since startup − RAM), and RAM + 257 MB when complete crash dumps are on. Removing the pagefile or moving it to another Volume is never offered, nor is a change that saves less than 1 GiB (R26).
- Hibernation: Reduced (recommended; keeps Fast Startup) or Off (R27).
- System Restore: the limit can be lowered to 10%, 5% (recommended) or 3% of the Volume, never below 320 MB and never turned off. The item warns that old restore points may be deleted for good (R28).
- Reserved Storage is on or off, with its gain shown as unknown (R29).
- The Recycle Bin limit (5%, 3% or 1% of the Volume) frees nothing now, and a limit below what the bin holds is refused (R30).
- Only virtual disks registered by WSL or in Docker Desktop's default folders are compacted, and only while unused. The app never stops WSL or Docker, and leaves sparse, compressed, encrypted, fixed-size and differencing disks alone (R31).
- Revert restores the value from before Space Hunter's first change, and does nothing if something else changed the setting since, unless the user insists (R32). Even then it deletes no restore points without the user agreeing to it, and never sets a Recycle Bin limit, Windows' default included, below what the bin holds.
- A change is refused when it would now lose something the user was not told about when confirming it.
- Revert records are always in `%APPDATA%\SpaceHunter`, also for a portable install, so that runs with and without admin rights find the same ones.
- Per-user Tunables (Recycle Bin limit, virtual disks) are blocked when the app runs as a different account from the one signed in (R33).

## App details decided while planning (2026-12-23)

- GPUI and gpui-component come from crates.io, pinned to exact versions. The app follows the latest stable Rust, as GPUI does; `space-hunter-core` stays at 1.85 (R34).
- The app never asks for admin rights on its own. "Restart as administrator" is offered where it helps; the new window scans the same Volume, and a Cleanup Plan is not carried over (R35).
- "Scan all" scans the fixed Volumes one after another. A Cleanup Plan belongs to one Volume (R36).
- The treemap shows files coloured by kind. What is too small to draw is merged into a "smaller items" area, never left out (R37).
- No view deletes anything directly: hand-picked items go into the Cleanup Plan. The app never opens or runs a file it lists (R38).
- Nothing is ticked at first. "Select all Safe" covers the built-in Safe Categories, not Custom Rules (R39).
- Before a run, a dialog lists every item. Each one that needs confirmation has its own tick box, there is no "confirm all", and a confirmation is dropped when its item changes (R40).
- After a run the Scan is marked as out of date and "Scan again" is offered. The app never restarts Windows (R41).
- The app never rewrites `space-hunter.toml`; it can create it from a template and open it in Notepad. Theme is `[ui] theme`. There is no rule editor in v1 (R42).
- Closing the window during a cleanup asks first, then cancels and waits for the current step (R43).

## Release details decided while planning (2026-12-24)

- The repository becomes public with the first release (R45).
- A release is two bare files, `space-hunter-x64.exe` and `space-hunter-arm64.exe`, and `SHA256SUMS`; no zip (R46).
- The first release is 0.1.0. It was marked as a pre-release at first; the owner made it a regular release on 2026-12-24, and later versions are regular ones too. 1.0.0 comes when others have used it and nothing serious is open (R47).
- Only GitHub builds releases, from a tag on `main`, as a draft that a person tries and publishes. Each file gets a GitHub attestation (R48).
- The first release is not signed, and the README says so. Signing through the SignPath Foundation is applied for after it (R49).
- All licence texts are inside the `.exe`, on the About page (R50).
- The icon is a small treemap with one rectangle lifted out (R51).
- There is no installer, Microsoft Store or winget version. The About page shows the address of the releases as text; the app opens no browser (R52). From 0.7.0 the app can update itself (R154).
- Before the first release, done by hand: a real cleanup, one Windows setting changed and put back, a look at Windows 10 1809, and an independent review of Plan 4's Tasks 4, 7 and 12 (R53).
- Exception for 0.1.0: it is released while the repository is private, without an attestation and without the checks of R53. Its release notes say so.

## Snapshot details decided while planning (2026-12-24)

- A Snapshot is saved by itself after every finished Scan of a fixed or removable Volume, unless `[snapshots] save = false` or less than 1 GiB is free where it would be kept (R54).
- It holds every folder, and files from 1 MiB. A file that was smaller before can't be told from a new one, and the app says so (R55).
- At most six are kept per Volume: the newest, and the oldest one under a day, a week, a month, three months and a year old (R56).
- They are always in `%LOCALAPPDATA%\SpaceHunter\Snapshots`, which is a Protected Path (R57).
- A Snapshot lists names of folders and files, those of other users included when made as administrator. The README and the settings page say so, and the page can delete all Snapshots; that is no Cleanup Action (R58).
- A Volume is recognised by its serial number and file system, not its letter (R59).
- What either Scan couldn't open is not called growth. It is left out of the change, all the way up, and shown on its own (R60).
- The tab "What grew" compares with the newest Snapshot at least 20 hours old, else with the oldest; others can be chosen. Nothing can be put into the Cleanup Plan from there (R61).
- Not in this version: recognising moved or renamed folders, comparing two Snapshots, charts over time, keeping one forever, exporting (R62).
- It is released as 0.3.0, after the checks by hand of R53 (R63; it was to be 0.2.0 until the redesign got a version of its own).

## Look decided while planning the UI redesign (2026-12-24)

Built for 0.2.0. The next section and the last one change parts of it. Where they differ, the later one counts.

- A sidebar lists all Volumes with their fill, next to one raised content area. Opening a Volume never starts a Scan by itself (R64).
- Every scanned Volume keeps its tab, folder and selection until its next Scan (R65).
- Mica shows behind the title bar and sidebar only from Windows 11 22H2, and only when the app is as light or dark as Windows; otherwise a solid colour is there (R66).
- The accent colour is for the main button, selection, ticks and keyboard focus only. Bars are neutral; a Volume shows the warning colour from 90% full, and the danger colour with the words "Almost full" from 95% (R67).
- Table and treemap are side by side. Name, Share of folder and Allocated Size come first and are never out of sight (R68).
- The treemap has headings for the folders directly inside the shown one, flatter cushions and a legend. Areas within a folder stay true to each other; those of two folders can differ slightly from their true ratio (R69).
- A details panel shows the selected entry and what can be done with it. It can be hidden, for as long as the window is open (R70).
- Narrow windows first hide the details panel, then shrink the sidebar to icons, then put the treemap under the table. The minimum stays 720 × 480 (R71). In a window that is narrow and low, a notice above the tabs leaves room for the table only, so the treemap is not shown there.
- Segoe UI Variable on Windows 11, Segoe UI on Windows 10; body text 14 px, contrast at least 4.5 : 1 (R72).
- The redesign drops, merges or softens no question, warning or confirmation (R73).
- It is released as 0.2.0, before the Snapshots (R74, changed by the owner on 2026-12-24).

## Interface decided while planning the UI revamp (2026-12-24)

Built for 0.4.0. Where these differ from the section above, these count. The last section changes parts of R75, R79, R80 and R81.

- Every scanned Volume gets an Overview. It shows on one page what takes the most space, what grew and what can be freed, under one bar for the whole Volume, with one main button (R75).
- A Volume's pages are in the sidebar under it, not in tabs, with the Overview first after a Scan. File types becomes a switch inside Files. A click still never starts a Scan (R76, changes R64).
- Every planned feature has a place, which appears only when the feature is built (R77).
- The large figure on the Overview counts the Safe Categories only. Review stands apart, Windows settings are not counted, unknown sizes are named, and nothing is ticked (R78).
- Once something is chosen, a bar on Overview, Files and What grew shows the Cleanup Plan of that Volume. Clean up has its own panel for it (R79).
- Clean up is grouped by Risk Level: Safe, Review, Expert. No question, tick or confirmation is dropped, merged or softened (R80).
- Text sizes are 12, 14, 16, 20, 28 and 40 px. Surfaces are calmer, and the accent is lightened in the dark theme until it can be read. Table rows stay at 32 px (R81, changes the sizes of R72).
- The treemap is flat: plain colours with thin gaps. Headings and legend stay (R82, changes R69). Files that are too small to draw are one area for each folder, with its name on it if there is room.
- Ctrl+K opens a list of pages and commands. It never ticks, runs or deletes anything (R83).
- There is little motion, and none when Windows' animation effects are off. Windows contrast themes are supported (R84).
- Order of releases: 0.4.0 UI revamp, 0.5.0 Find and More Categories, 0.6.0 Unaccounted Space and Export, 0.7.0 Updates, 0.8.0 Duplicates, 0.9.0 Redesign, 0.10.0 Compress folders (R85, changed by R165 and R180).

## Find decided while planning (2026-12-24)

Released in 0.5.0.

- Find is one page for each scanned Volume, with a text field, menus for What, Kind, Size, Modified and Where, and five ready-made views. It opens with the largest files (R90).
- Text is looked for in names, not in paths, whatever the case. `*` and `?` make a pattern for the whole name (R91).
- At most 10,000 rows are listed. The count and the total are of everything found (R92).
- "Old" means not modified for a long time, and the page says what that misses. The app never calls a file unused (R93).
- An empty folder has nothing but empty folders in it, as far as the Scan could look. Protected Paths are left out and counted (R94).
- Entries go into the Cleanup Plan one at a time, as Review; there is no way to select all (R95).
- Totals count nothing twice (R96).
- After a cleanup the results stay, marked as out of date, and nothing can be added from them (R97).
- Not in this version: looking inside files, regular expressions, times of creation or access, several Volumes at once, saved searches, matching paths, selecting several entries (R98).

## More Categories decided while planning (2026-12-24)

Released in 0.5.0.

- A new Category ships only with a page of the vendor that names the folder, or two independent sources and a look at a real installation. Otherwise it is left out (R100).
- Safe is only what a tool fetches or builds again without anything of the user in it. AI models, Python environments, the local Maven repository, Unity's `Library` and final build output, Maven's `target` included, are Review (R101). Cargo's `target` stays Safe (R17).
- A store that shares files between its items is offered as a whole (R102).
- Moved stores are found through a fixed list of environment variables, and only together with a fixed subfolder or something that proves what the folder is (R103).
- Of an app's folder only the named web cache folders are cleaned, never the folder around them (R104).
- Program Files stays closed, so Steam's shader cache is left out (R105).
- Built-in Categories come before Custom Rules, also where a new one covers the folders of a user's own rule (R106).
- "Select all Safe" includes the new Safe Categories (R107).
- Inside a Risk Level (R80) with more than about twelve rows, Clean up gets headings by group with sum and count that can be closed. The largest comes first (R108).
- A folder that a variable points at is emptied only if nothing else is in it than the store's own folders (`nothing_but`, added while building).
- Links are not followed, so a store moved with a junction is not found (R109).

## Unaccounted Space decided while planning (2026-12-24)

The owner confirmed these on 2026-12-26. They become 0.6.0.

- Unaccounted Space is shown as parts. Each says how sure its size is: exact, "at least" or "about". The last line is "Not explained", and parts and remainder are always the total (R110).
- Nothing is scaled or cut to fit. Parts that add up to more than the total leave a remainder with a minus sign, "Counted too much" (R111).
- Without administrator rights the parts that Windows tells anyone are shown, and the rest is named (R112).
- Alternate data streams are one sum, only after an MFT Scan. No file gets a different Allocated Size (R113).
- The file table is shown without the small files stored inside it, which the Scan already counts (R114).
- Restore points are a part only where the Scan did not see their files (R115).
- Reserved Storage counts only as far as it is still empty (R116).
- The only next steps are ones the app already has, and following a link ticks nothing (R117).
- A Snapshot also keeps the parts, in version 2 of its format. Version 1 stays readable; an older Space Hunter does not list version 2 files (R118).
- The explanation can be opened at any size, not only above 1% of the used space (R119).
- It is a page of the Volume with a way back, not one in the sidebar (decided while building).

## Export decided while planning (2026-12-24)

The owner confirmed these on 2026-12-26, with an addition to R122. They become 0.6.0.

- What is on screen can be saved as CSV or as one HTML page. Folders start with three levels (R120).
- The CSV is made for Excel: UTF-8 with a byte order mark, and the list separator of Windows' region settings, which the user can change (R121).
- Sizes are plain bytes in CSV and readable text in HTML. A further path of a hard-linked file counts 0. The size of a folder includes everything in it, so the page and the README say how to add up a column without counting twice (R122).
- The full path is the first column, always in quotes, so that no name can become a formula. There is no column with the bare name (R123).
- The HTML page has at most 5,000 rows and says what was left out. CSV has no limit, and the page warns when Excel can't show all rows (R124).
- Times are local, as on screen (R125).
- Before saving, the app says what the file gives away, and asks once more if the folder is synced by a cloud service (R126).
- As administrator, files are written only to a real folder, never through a link (R127).
- There is no export from the command line (R128).
- "Export" was a page of the Volume with a way back. Since the Redesign it is a dialog over the view, with a preview of the first rows (R179). Closing it ends the choices, but not the writing (decided while building).
- Not in this version: `.xlsx`, JSON, pictures of the treemap, charts, clickable paths, the Cleanup Plan or its result, regular exports, remembering the last choices (R129).

## Updates decided while planning (2026-12-26)

The owner confirmed these on 2026-12-26. They become 0.7.0, and everyone with 0.6.0 or older updates by hand one last time (R165).

- The app connects only when the user presses "Check for updates" or "Download", and only to GitHub. Nothing happens at start or in the background (R154, ADR 0007).
- Every update is signed with a key that only the owner has and that is not on GitHub. The app refuses everything else (R155).
- The app knows two keys, one for daily use and one spare (R156).
- One small signed file, `update.txt`, names version, date, files with size and SHA-256, and what is new (R157).
- As administrator the app doesn't connect, and so can't update itself (R158).
- "Download" and "Restart and update" are two clicks, and nothing is replaced before the second (R159).
- The old version stays until the new one runs, and is put back if it doesn't (R160).
- The file keeps its name, folder and processor type (R161).
- The download gets no "from the internet" mark, because the app has checked the signature. The README says so (R162).
- GitHub sees the IP address, the time and the file. The app sends nothing about itself but its name (R163).
- Not in this version: checks by themselves, going on with a broken-off download, going back to an older version, test versions, updating as administrator (R164).
- An independent review of what checks, fetches and replaces comes before the release (R165).

## Duplicates decided while planning (2026-12-24)

The owner confirmed these on 2026-12-27, with changes to R131, R136, R137, R140 and R141. They become 0.8.0.

- Files are read only when the user starts a search on a scanned Volume. Contents and hashes are never saved or logged (R130).
- Left out are Protected Paths, cloud folders, app data, projects, programs, game libraries and backups. The user can choose one folder instead, but Protected Paths and cloud folders stay out. The page names what it leaves out before the search (R131).
- Files from 1 MiB, or another limit chosen on the page (R132).
- Other users' files, cloud files, encrypted files, files with several hard links or with further data streams are never offered (R133).
- Each copy is compared byte by byte with one that stays, right before it goes (R134, ADR 0008).
- At least one copy always stays, whatever else is in the Cleanup Plan (R135).
- The app suggests which copy to keep, with the reason, and ticks nothing (R136).
- Copies go to the Recycle Bin only. On a drive without one they can be looked at but not ticked (R137).
- The search compares with XXH3, 128 bits. Safety rests on R134, not on the hash (R138).
- The search runs with low priority and lets go of a file that another program wants (R139).
- Not in this version: hard links instead of copies, several Volumes at once, folders that are the same, similar pictures, keeping results after the next Scan, a rule in the settings file, exporting the groups (R140).
- 0.8.0 is not released without an independent review of the code that removes copies (R141).
- The `.exe` may grow by at most 0.4 MB. The owner decides about the limit of 20 MB if that is not enough (R166).

## Redesign decided while planning (2026-12-29)

The owner confirmed these on 2026-12-29, and changed R173 and R180 the same day. Built for 0.9.0, not released yet. Where these differ from the sections above, these count. The [plan](../plans/2026-12-29-redesign.md) has the reasons, the drawings, and what was built differently from them.

- White cards with round corners on a grey ground, one large figure per page, a ring for how full a Volume is and how far a task is. The Overview has a ring with a list beside it that says everything the ring shows (R167, changes R75, R81 and the sizes of R72). Text sizes are 12, 13, 14, 15, 18 and 26 px, figures 32 and 52 px.
- One fixed blue instead of the accent colour of Windows. Windows contrast themes still replace all colours (R168, changes R67).
- Blue means "you can do this" or "you are here", and amounts: bars are blue. At most one filled blue button per page is in sight (R169, changes R67).
- No Mica. The ground is a plain colour (R170, ends R66).
- The font stays Segoe UI (R171).
- The nine kinds of file have new colours, which can also be told apart with the common kinds of colour blindness (R172).
- The map shows folders, each in the colour of the kind that takes the most of it. The folders directly inside the shown one are groups with a heading, and in them a folder is opened for as long as most of its pieces have room for a name. What is too small becomes "smaller items"; no space is left out. A click selects, a double-click goes in, down to single files (R173, changes R37, R69 and R82).
- Details are in a strip below list and map, not at the right. Ctrl+I hides it. In a window below 960 px wide or 620 px high it has only the name, the size and the buttons (R174, changes R70 and R71).
- Clean up has three tabs, Safe, Review and Expert, with the Cleanup Plan beside them. Only in Safe does a group have a tick box for all of it (R175, changes the layout of R80).
- The Risk Level stays "Review" (R176).
- No question gets lost: R38 to R43 and R73 stay. In the last look, each item that needs confirmation has its own tick box, above the rest, and "Clean now" stays off until each is ticked (R177).
- The app still never writes the settings file. Settings show what is set, with "Open in Notepad" (R178).
- New: the free space of all Volumes, when a Volume is full at this pace, and a preview in Export. The pace is shown only if the Snapshot is at least 14 days old, the Volume grew by at least 1% of its size, and it would be full within 24 months (R179).
- It becomes 0.9.0, and Compress folders 0.10.0. It is built on one branch that goes to `main` when all of it is done (R180, changes R85 and R165).
- Keys act only on what is selected and can be seen. For a selected row that was scrolled away, Space, Delete and the menu key only bring it back into sight. A double-click on a button that goes away never hits the one that takes its place (decided while building).

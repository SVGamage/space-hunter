# Roadmap

Spec: [docs/superpowers/specs/2026-12-18-space-hunter-design.md](superpowers/specs/2026-12-18-space-hunter-design.md). One plan per subsystem; each ends in working, testable software.

1. **Core scan engine**: tree, Volumes, Walk Scan, MFT Scan, fixtures, benchmarks, `scan` example CLI. → [plan](superpowers/plans/2026-12-18-core-scan-engine.md)
2. **Cleanup engine**: Categories, Custom Rules, Risk Levels, Protected Paths, Cleanup Plan, deletion, log. → [plan](superpowers/plans/2026-12-19-cleanup-engine.md) (implemented; see status below)
3. **Tunables**: pagefile, hibernation, System Restore, Reserved Storage, Recycle Bin quota, VHDX compaction, revert. → [plan](superpowers/plans/2026-12-23-tunables.md) (implemented; see status below)
4. **GPUI app**: drive list, treemap, tree table, by-type view, Cleanup view, elevation relaunch, settings, theming. → [plan](superpowers/plans/2026-12-23-app.md) (implemented; see status below)
5. **Release**: portable `.exe` for x64/ARM64, size and startup checks, GitHub releases. → [plan](superpowers/plans/2026-12-24-release.md) (0.1.0 to 0.8.0 published; see status below)
6. **UI redesign**: sidebar with all Volumes, table and treemap side by side, details panel, calmer colours. → [plan](superpowers/plans/2026-12-24-ui-redesign.md) (released as 0.2.0; see status below)
7. **Snapshots** (was "v1.1"): "what grew" since an earlier Scan. → [plan](superpowers/plans/2026-12-24-snapshots.md) (released as 0.3.0; see status below)

## Next plans (2026-12-24)

Written. All but Compress folders and the Redesign are released; the Redesign is built, not released. The owner confirmed the rulings of the UI revamp on 2026-12-24, and with them the order and the version numbers (R85). Those of Find and More Categories were confirmed on 2026-12-25, those of Unaccounted Space and Export on 2026-12-26. Those of Updates were confirmed on 2026-12-26 too, and it comes before Duplicates (R165). Those of Duplicates were confirmed on 2026-12-27, with changes and one more (R166). Those of the Redesign were confirmed on 2026-12-29, and it comes before Compress folders (R180). The rulings of Compress folders are proposals until the owner confirms them.

8. **UI revamp** (0.4.0): an Overview for each Volume, its pages in the sidebar, a calmer look, contrast themes. With mockups. → [plan](superpowers/plans/2026-12-24-ui-revamp.md), R75 to R85 (released as 0.4.0; see status below)
9. **Find** (0.5.0): by name, size, age and kind; largest, old, recent, empty. → [plan](superpowers/plans/2026-12-24-find.md), R90 to R98 (released as 0.5.0; see status below)
10. **More Categories** (0.5.0): graphics caches, AI models, more developer tools, apps. → [plan](superpowers/plans/2026-12-24-more-categories.md), R100 to R109 (released as 0.5.0; see status below)
11. **Explain Unaccounted Space** (0.6.0): its parts, and how sure each one is. → [plan](superpowers/plans/2026-12-24-unaccounted-space.md), R110 to R119 (released as 0.6.0; see status below)
12. **Export** (0.6.0): CSV and a printable page. → [plan](superpowers/plans/2026-12-24-export.md), R120 to R129 (released as 0.6.0; see status below)
13. **Duplicates** (0.8.0): compared by content, one copy always stays. → [plan](superpowers/plans/2026-12-24-duplicates.md), R130 to R141 and R166 (released as 0.8.0; see status below)
14. **Compress folders** (0.10.0, after the Redesign): only if its first task, a go/no-go test, passes. → [plan](superpowers/plans/2026-12-24-compress.md), R142 to R153
15. **Updates** (0.7.0, before Duplicates): check, download and restart into a new version from the app. Changes ADR 0003. → [plan](superpowers/plans/2026-12-26-updates.md), R154 to R165 (released as 0.7.0; see status below)
16. **Redesign** (0.9.0): every page gives its answer first; white cards, rings, one blue. With drawings of all 52 screens. → [plan](superpowers/plans/2026-12-29-redesign.md), R167 to R180 (built, not released; see status below)

**Found while planning, up to 0.4.0:** a cleanup did not check that an empty folder picked by hand is still empty. What was put into it since the Scan went to the Recycle Bin with it. Fixed with Find (Task 5) in 0.5.0.

## Plan 1 status (2026-12-18)

Implemented and CI-green (Windows x64 + ARM64, NTFS/exFAT/WOF fixture equivalence). Rulings R1–R15 are recorded in the plan and spec.

**Still required by Plan 1's "Done when":** a release `scan` example run on a real NVMe machine to confirm the < 5 s / 2M-entry MFT target (CI runner: 1.45M entries in 10.2 s, disk-bound).

**Known follow-ups (from reviews, deferred):**
- MFT chunk-buffer pool is unbounded (≈ (9 + threads) × 4 MiB); bound it or document.
- Don't call `mft_scan` from inside the global rayon pool ("Scan all" must use plain threads).
- Bound the MFT read by the boot-sector volume size rather than the quota-limited `total_bytes`.
- `list_volumes()` misses folder-mounted volumes; `free`/`total` mix quota and disk-wide figures.
- Expose MFT damaged/bad record counts in `ScanResult`; make `ntfs` module non-public API.
- Walk: re-read the listing class flag once per folder; R14 costs one query per zero-allocation file on SMB shares that report 0 for everything.
- ~~Unaccounted Space breakdown (metafiles, `$I30`, `$Extend`, ADS) so the UI can explain it.~~ Done in 0.6.0.
- Bench's bytes/entry assert reduces to `size_of::<Node>() <= 64`; add an in-memory MFT parse benchmark; build() peak ≈ 2.5× final.
- Test gaps: FAT32 fixture, tree edge cases (non-root `parent()`, orphan subtrees).
- Example/xtask polish: progress thread drop guard, arg parsing, `$CARGO`, fixture `destroy` error reporting.

## Plan 2 status (2026-12-23)

All ten tasks, plus fixes from two safety reviews, are merged to `main` and CI-green (Windows x64 + ARM64, and the elevated `fixtures` job with the end-to-end cleanup).

**Still required by Plan 2's "Done when":**
- The by-hand checks on a real machine: `--list` estimates against Explorer, and one `--plan safe --run`.

**Known follow-ups (from reviews, deferred):**
- The recycle fixes made after the third review (pinned parent folders, shortfall reporting, late cancel) have not had an independent review.
- Recycling creates a hidden temporary file in each parent folder for the length of the shell call. Where the user may delete from a folder but not create in it, its contents are skipped as access denied.
- Something added inside a folder between measuring it and the shell's recycle call goes along with that folder. `IFileOperation` would allow a per-item check.
- The FAT/exFAT delete fallback has no test.
- A catch-all Custom Rule such as `{volume}\**` claims folders before built-in Categories deeper down reach them.
- Browser cache folders are not Protected Paths, because their templates contain globs.
- The app (Plan 4) must add `[protect]` paths with `ProtectedPaths::add_resolved(.., Protect::Hard)` and build the index for each run.
- Speed: the landing check costs about 70 µs per file, and the log syncs twice per target; batch both if large plans feel slow.

## Plan 3 status (2026-12-23)

All eleven tasks are merged to `main` and CI-green. The fixes from a first review (by the author of the code) are merged and CI-green too. The tests that change real settings run only in CI (`SPACE_HUNTER_TUNABLE_TESTS`); on 2026-12-24 the Recycle Bin limit, the pagefile and the System Restore limit were changed and put back there.

**Still required by Plan 3's "Done when":**
- Task 8 Step 1: `tunables C:` as administrator on Windows 11, to confirm that `Win32_ShadowStorage` and the DISM functions work on a client Windows. If the first does not, the fallback is the VSS COM interface.
- The by-hand checks on a real machine: hibernation, pagefile with restarts, System Restore, Reserved Storage, Recycle Bin limit and a WSL disk, each changed and reverted; and the listing on Windows 10 1809.

**Known follow-ups:**
- No independent review yet.
- Hibernation: check on a clean Windows install whether `HibernateEnabled` can be missing, so that `HibernateEnabledDefault` counts.
- Whether a disk is in use is only a hint while listing; compacting checks it for certain. Check the hint with WSL running.
- Docker or WSL disks behind a link (a folder moved to another drive with a symlink) are listed as blocked, and Docker disks moved in its settings are not found.
- Reading the facts opens a DISM session every time when elevated, twice for each change; cache it if the app feels slow.
- WMI calls that time out leave their thread behind, and a change given up on may still happen. The revert record is kept for that case.

## Plan 4 status (2026-12-24)

All fifteen tasks are merged to `main` and CI-green (x64, ARM64 and the `fixtures` job). The speed targets are met on the author's PC, except that the very first start of a new `.exe` took 747 ms; the figures are in Task 15 of the plan.

**Still required by Plan 4's "Done when":**
- A real cleanup with "Select all Safe", and one Windows setting changed and put back, from the app. So far this was only done with made-up data.
- An independent review of Tasks 4, 7 and 12.

**Still to be checked by hand:** Narrator, 150% and 200% scaling, Windows 10 1809, the Windows settings as administrator.

**Known follow-ups:**
- Sorting a table and "Show in File Explorer" need the mouse.

## UI redesign status (2026-12-24)

All nine tasks are merged to `main` and CI-green. It was published as [0.2.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.2.0) on 2026-12-24, as a regular release, before the Snapshots, which become 0.3.0.

Measured on the author's PC with made-up data: start 370 ms (0.1.0: 366 ms, median of 7 each), at 4K with 118,767 files 142 fps while scrolling, 99% of frames under 10.5 ms, 192 MB of memory. With 1.7 million files, holding an arrow key runs at 137 fps, but single frames took up to 24 ms, over the 16 ms that the plan asked for. The `.exe` is 14.3 MiB.

**Still open:**
- Someone or something other than who built it checks that no confirmation or warning of 0.1.0 is missing (the list is in Task 7 of the plan). The present tests of them all pass unchanged.
- To be looked at by hand: Narrator from Scan to review, a Windows contrast theme, Windows 10 1809. 150% and 200% scaling were only simulated.
- A cleanup was gone through in the new window with made-up data only.

## Snapshots status (2026-12-24)

Tasks 1 to 7 are merged to `main` and CI-green, the tests on real NTFS and exFAT disks included. They were published as [0.3.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.3.0) on 2026-12-24. The owner decided to release before the checks of Task 8, Step 1; the notes name what was not checked. The repository was still private, so there is no attestation.

Measured on the author's PC:

| | Target | 2 million made-up entries | `C:`, 1.66 million entries |
|---|---|---|---|
| Making and packing a Snapshot | < 1 s with saving | 0.19 s | 0.10 s, and 0.08 s to pack again and save |
| Comparing | < 0.5 s | 0.09 s | 0.07 s |
| A loaded Snapshot in memory | < 40 MB | 21 MB | not measured |
| Its file | | 8.8 MB | 3.4 MiB |

Two Scans of `C:` right after each other, without administrator rights, differed by 3.3 MiB: the first Snapshot itself.

The `.exe` is 15.6 MB (limit 20 MB). With made-up drives it starts in about 355 ms, as an older build does (three rounds of 7 starts each). Right after a long build, single starts took up to 453 ms.

**Still open:**
- Task 8, Step 1: using it on a real PC over at least two days, and comparing two folders by hand with Explorer.
- A real drive scanned as administrator against a Snapshot made without. The `fixtures` job in CI checks this on a small disk.
- By hand: a USB stick that gets another letter, a full drive, two windows at once. Tests cover the first two.

## UI revamp status (2026-12-25)

All eleven tasks are merged to `main` and CI-green. They were published as [0.4.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.4.0) on 2026-12-25; the notes name what was not checked. The repository was still private, so there is no attestation. The figures are at the end of the plan: start about 355 ms, 126 to 128 fps while scrolling at 4K (142 before), `.exe` 18.6 MB of at most 20.

**Still open:**
- By hand: a real drive, Narrator, a Windows contrast theme, 150% and 200% scaling, Windows 10 1809.
- One or two people who don't know the app find out what fills their drive, and what can go.
- The `.exe` had 1.4 MB left for the later plans, and has about 1 MB after Find. Look for what to leave out.

## Find status (2026-12-25)

Tasks 1 to 9 are merged to `main` and CI-green, the tests on real NTFS and exFAT disks included. They were published as [0.5.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.5.0) on 2026-12-25; the notes name what was not checked. The repository was still private, so there is no attestation. The figures are at the end of the plan.

**Still open:**
- Task 10, Steps 1 and 2, on a real drive: the ten largest files and a search for `*.iso` against Explorer, and twenty empty folders opened by hand. Is each one really empty, hidden files included?
- Narrator, from Ctrl+F to an entry in the Cleanup Plan.
- While typing with 1.7 million files, 4 of 1,218 frames took longer than the 16 ms of the plan, at most 21.6 ms.
- Someone other than the author reviews Task 5, because it decides what is deleted.
- What is put into a folder between the last check and the move to the Recycle Bin still goes with it. `IFileOperation` would allow a check for each item (see Plan 2).

## More Categories status (2026-12-25)

Tasks 1 to 5 and 7 are merged to `main` and CI-green, the ARM64 build included: 55 Categories, 31 of them new, and headings by group in a long Risk Level. They were published as [0.5.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.5.0) on 2026-12-25; the notes name what was not checked. The repository was still private, so there is no attestation. What differs from the plan, and the figures, are in the plan. AMD's shader cache is left out, because nobody has looked at a real one.

**Still open:**
- Task 6: a look at real installations of Hugging Face, LM Studio, PyTorch, Cypress and Ollama with models, and at real project folders of .NET, Maven, Gradle, Flutter, CMake, Python, Unity, Unreal and Terraform. These entries rest on the pages of their makers.
- Task 6, Step 3, in a virtual machine: delete one entry of each heading with the app, start the tool, and see that it works and nobody is signed out.
- The listing on a real drive (`cleanup -- C: --list`), five targets compared in Explorer, and a real cleanup of one Safe and one Review entry, all by the owner.
- `windows.thumbnail_cache` has no source that names its files.
- Someone other than the author reviews the table and the new checks before deleting.

## Export status (2026-12-26)

Tasks 1 to 7 are merged to `main` in [#25](https://github.com/SVGamage/space-hunter/pull/25) and CI-green, the tests on a full Volume and on exFAT included. They were published as [0.6.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.6.0) on 2026-12-26; the notes name what was not checked. Step 1 of Task 8 is measured.

| | Target | 2 million made-up entries | `C:`, 1.63 million entries, not as administrator |
|---|---|---|---|
| Everything as CSV | < 10 s, `C:` < 5 s | 2.9 s, 336 MB | 2.1 s, 251 MB |
| Counting its rows | | 0.13 s | 0.05 s |
| Folders, 3 levels | | 0.07 s | 0.06 s |
| The HTML page of the largest | < 0.5 s | 0.03 s | 0.03 s |
| Memory besides the Tree | < 30 MB | 12.8 MB | 6.5 MB |
| Stopping | < 0.2 s | 0.6 ms | 0.3 ms |

**Still open:**
- ~~The dialog for saving as administrator (Task 4, Step 0).~~ It works in 0.6.0, tried by the owner on 2026-12-27.
- Task 8, Steps 2 to 5, by the owner: the CSV of nasty names in Excel, also with a semicolon as list separator, and in LibreOffice; saving as administrator to a normal folder, a junction and a synced folder; printing 5,000 rows from Edge; Narrator; Windows 10 1809; a USB stick pulled out while saving, and the target open in Excel.

## Unaccounted Space status (2026-12-26)

All tasks are merged to `main` in [#24](https://github.com/SVGamage/space-hunter/pull/24) and CI-green. They were published as [0.6.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.6.0) on 2026-12-26; the notes name what was not checked. An MFT Scan left nothing unexplained on the NTFS test disk and on the CI runner's own `C:`. What differs from the plan, and the figures, are in the plan.

**Still open:**
- A Scan of the owner's PC as administrator, compared with `fsutil volume allocationreport C:`. It is also the first with restore points: the runner has none.
- An exFAT stick, a network drive, Windows 10 1809, and a Volume with Reserved Storage off, once by hand.

## Redesign status (2026-12-29)

Tasks 1 to 14 of the [plan](superpowers/plans/2026-12-29-redesign.md) are built on the branch `plan-redesign`, not merged to `main` and not released. It becomes 0.9.0 (R180). All 52 drawn screens, or the nearest state of the app, were compared with pictures of the app with made-up data, light and dark, and each page once in a contrast theme and at 720 × 480. No page has the old look.

**Still open (Task 15):**
- A comparison of every question, warning and confirmation of 0.8.0 with the new pages, by someone or something that didn't build them.
- Start, scrolling at 4K, the map, memory and the `.exe` measured.
- By hand: Narrator, a real contrast theme, 150% and 200% scaling, 720 × 480, Windows 10, a real drive.
- One or two people who don't know the app find out what fills their drive, and what can go.

## Duplicates status (2026-12-28)

Tasks 1 to 8 are merged to `main` in [#33](https://github.com/SVGamage/space-hunter/pull/33), whose checks in CI were all green. There the shell recycles a file that is held open, on x64 and ARM64, a search with a cleanup works on small NTFS and exFAT disks, and a file that is only online is not read. The parts of the core that need no Windows pass their 549 tests on Linux, first run on 2026-12-27; a CI job does that from now on. macOS was not tried. ADR 0008 says why copies are compared again before they go. The x64 `.exe` is 17.5 MB, because the owner chose a compiler setting that makes less important parts small (Task 0 of the [plan](superpowers/plans/2026-12-24-duplicates.md)).

Two older faults were found on the way and are fixed in 0.8.0: recycling a saved web page took the folder `page_files` next to it along, unlisted, and files on exFAT couldn't be recycled. All versions up to 0.7.0 have the first one. The owner decided to fix it with 0.8.0, not with a 0.7.1.

**Reviewed on 2026-12-28** by a separate AI session that hadn't written the code: Tasks 4 and 5, and the update code. It found no way to lose the last copy or to install something unsigned, and eight smaller problems. Seven are fixed in [#35](https://github.com/SVGamage/space-hunter/pull/35); see the plan and below. The owner decided the same day that this is the independent review that R141 and R165 ask for. The seven fixes themselves were not reviewed again. In CI, a recycled file says that it is in the real Recycle Bin, on x64, ARM64 and exFAT.

[0.8.0-rc.1](https://github.com/SVGamage/space-hunter/releases/tag/v0.8.0-rc.1) was published on 2026-12-28 as a pre-release, signed with the owner's main key, for the checks by hand below. It was the first run of the release workflow since #35 changed it, and the workflow works: GitHub's proof for both files names the tag, the commit and a machine of GitHub's own. The owner tried the draft and said that it works, without details. [0.8.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.8.0) was published on 2026-12-28. Its notes name what was not checked. The owner tried the draft and said that it works, without details. An update from 0.7.0 to it was not reported yet.

**Still open:**
- By hand: a real run from the window, one copy put back from the Recycle Bin, a file open in a program, a USB drive pulled out, a hard disk, a OneDrive folder. Twenty suggestions looked at on a drive with photos.

## Updates status (2026-12-27)

Tasks 1 to 8 are merged to `main` in [#28](https://github.com/SVGamage/space-hunter/pull/28) and CI-green. The owner's two public keys are in the app. [0.7.0-rc.1](https://github.com/SVGamage/space-hunter/releases/tag/v0.7.0-rc.1) was published on 2026-12-27 as a pre-release, the first one signed for updates. The owner tried it: the check connects, and says as it should that 0.6.0 can't be installed from the app. The final version, [0.7.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.7.0), was published on 2026-12-27 too, signed with the owner's main key; the notes name what was not checked. The same day the owner's 0.7.0-rc.1 updated itself to 0.7.0, the first real update. The owner decided to publish without the independent review that R165 asks for first. The update code made the `.exe` 0.10 MB larger (19.5 MB of at most 20).

**Still open:**
- The review of 2026-12-28 found these, fixed after 0.7.0: signing didn't show which commits are new; GitHub's proof was made by another job than the one that built the files, so it didn't say on whose machine that was; a new version that lacks a DLL counted as running while Windows showed its error; and in two rare cases an older version could replace a newer one. Not fixed: a power cut between the two renames leaves only the `.old` file. A way without that gap worked in a trial on NTFS, but it is a new way to replace the app, for a rare case that the README describes.
- Task 9: the start time against 0.6.0. On 2026-12-27 the author went through the code again, which doesn't count as an independent review. No way was found to install something unsigned. Four things were fixed after 0.7.0: signing trusted a tag that could be moved; a second window could put an older version back, or leave none if the new one didn't start; and a broken-off download was never deleted.
- After an update: that the file keeps its name, a shortcut still works, and no `.old` file stays. The owner reported that the update worked, without these details.
- By hand: no connection, a connection that breaks off, a proxy, a USB stick, `C:\Program Files`, Smart App Control, Windows 10, Microsoft Defender, Narrator, a Windows contrast theme.

## Plan 5 status (2026-12-24)

Later the same day the owner made 0.1.0 a regular release, and said that the checks due before the next release are done: a real cleanup from the app's window, a Windows setting changed and put back, Windows 10, and the independent review. No details were written down. The repository was still private then, so 0.2.0 has no attestation either.

Tasks 1 to 5 are merged to `main` and CI-green: licence texts, icon and version, `cargo xtask dist`, the release workflow, and what users read. A rehearsal of the workflow built and checked both files, and it refused a wrong tag and a commit that is not on `main`.

[0.1.0](https://github.com/SVGamage/space-hunter/releases/tag/v0.1.0) was published on 2026-12-24 as a pre-release: x64 and ARM64 files with `SHA256SUMS`, built and drafted by the workflow. The owner decided to release it while the repository is private and without the checks by hand, so it has no attestation, and until 2026-12-26 only people with access could download it. Its notes name what was not checked.

**Still open:**
- All checks by hand, first of all a real cleanup from the app's window. [releasing.md](releasing.md) has the list, including what Plans 2, 3 and 4 left for a real machine.
- The independent review of Plan 4's Tasks 4, 7 and 12.
- ~~Making the repository public.~~ Done on 2026-12-26, after a search of the history, pull requests, comments and releases. A ruleset protects `main`. Still to be set on GitHub: private vulnerability reporting, immutable releases, and protection of the tags `v*`.
- ~~Attesting files.~~ 0.6.0 is the first release with an attestation, for both files. Its contents name the right repository and tag, and commit `faa0efd`. On 2026-12-27 the history was rewritten to change commit messages, so the tag now points to `c70f077`, with the same files. Checking a downloaded file with `gh attestation verify` is still to be done.
- Someone other than the author downloading and starting a release.
- Applying to the SignPath Foundation for signing, which is possible now that the repository is public.

# Duplicates Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** On a scanned Volume, the user finds files with the same contents, sees where each copy is, and puts the ones they don't need into the Cleanup Plan. At least one copy always stays.

**Architecture:** A new module `duplicates` in `space-hunter-core` picks candidates from the `Tree`, compares samples, then whole files, and returns groups. Picking, grouping and suggesting are pure and run on every OS; only the reading is Windows code. The ticked copies become one item of the Cleanup Plan. While that item runs, each copy is compared byte by byte with one that stays, both held so that nobody can change them, right before it goes to the Recycle Bin. The app gets one self-contained view.

**Tech Stack:** Rust as before. `xxhash-rust` 0.8 (pure Rust, BSL-1.0) becomes a direct dependency of the core; the app already contains it through `notify`, so no new crate gets into the `.exe`.

**Spec:** [docs/superpowers/specs/2026-12-18-space-hunter-design.md](../specs/2026-12-18-space-hunter-design.md), section "Getting space back". Terms: [GLOSSARY.md](../../../GLOSSARY.md). Decisions that matter here: ADR 0007 (connects only for updates) and ADR 0005 (what is recycled).

> **Where it sits** comes from the [UI revamp plan](2026-12-24-ui-revamp.md): this plan needs "a destination named Duplicates for a scanned Volume", with room for a table. If the revamp is not built, it is a tab in `ui/volume.rs` between "What grew" and "Clean up".

## Rulings (confirmed by the owner on 2026-12-27)

With changes to R131, R136, R137, R140 and R141, and R166 as a new one. The code was looked at again that day: all that this plan builds on is still there after 0.7.0.

- **R130 Files are read only when the user starts a search.** Until now the app has never read the contents of the files it scans. A search belongs to one scanned Volume. The contents and hashes are never saved or logged. *Why: reading takes minutes, and it is a promise worth keeping visible.*
- **R131 It looks where copies are the user's own business.** Left out: Protected Paths, `AppData`, folders whose name starts with a dot, folders a Category or Custom Rule covers, project folders (with `.git`, `.hg` or `.svn` in them), program folders (with both an `.exe` and a `.dll` directly in them), game libraries (`steamapps`, `XboxGames`) and backups (`FileHistory`, `WindowsImageBackup`). The user can instead choose one folder; then only what is below it counts, and that folder itself is not left out for its kind. Protected Paths stay out even then, and so do folders that OneDrive or another cloud service syncs. **The page says that about cloud folders before the search,** because with OneDrive's backup that can be all of Documents, Pictures and Desktop, and "nothing found" would mislead. *Why: identical files are normal in those places, and removing one breaks a program or a project.* The price is that the default finds much less, see "What was checked".
- **R132 From 1 MiB;** 64 KiB, 10 MiB and 100 MiB can be chosen on the page and are not remembered (R42). *Why: on the author's `C:` that is a tenth of the files of 64 KiB for two thirds of the possible gain.*
- **R133 Some files are never offered.** Other users' profiles, also as administrator: a copy that stays with one person is no help to the other. Cloud files, downloaded or not. Encrypted files, because the copy that stays might not be encrypted. Files with several hard links, because removing one path frees nothing; they do count as a copy that stays. The same goes for files with further data streams, which the copy that stays may not have.
- **R134 Before a copy goes, it is compared byte by byte** with a copy that stays, during the run. *Why: files can have changed since the search, and then no hash has to be trusted.* The price: the run reads twice what it removes, about as long as the search took for those files.
- **R135 At least one copy always stays, whatever else is in the Cleanup Plan.** A copy that lies in anything else the plan removes does not count as staying. The page doesn't let the last one be ticked, the plan leaves it out, and the run checks again. There is no "remove anyway" here; in the Files tab the user can still pick any file by hand.
- **R136 The app suggests which copy to keep, and ticks nothing.** The suggestion comes with its reason. A copy is known by its name in any language: "holiday - Kopie" is "holiday" with something added. Two commands make hundreds of groups workable: "Tick all but the suggested" for the groups in the list, and "Tick the copies in this folder". *Why: this is like "Select all Safe" (R39): one deliberate click.*
- **R137 Copies go to the Recycle Bin only.** Unlike other Review items, this one can't be switched to permanent delete. *Why: it is the first version of a feature that judges personal files.* The price: what doesn't fit in the bin has to wait; the page shows what the bin can take. **On a drive without a Recycle Bin, or with it turned off, nothing can be ticked:** the page says so before the search and shows the groups to look at. For the app every removable drive is one without.
- **R138 The search uses XXH3 with 128 bits, not SHA-256.** *Why: it was 15 times as fast here, and R134 means that safety doesn't rest on it.* It is not made to resist someone who builds two files on purpose; those would be listed, and refused in the run. If the owner wants the list itself to resist that, BLAKE3 costs a few small crates and half the speed. If R134 is refused, it has to be BLAKE3.
- **R139 It gives way.** Low I/O priority, one file at a time on hard disks, and a file is let go at once when another program wants it for itself.
- **R140 Not in this version:** swapping copies for hard links, comparing across Volumes, whole folders that are the same, similar pictures, keeping results after the next Scan, a rule in the settings file, exporting the groups.
- **R141 It is released as 0.8.0 (was 0.7.0; changed by R165), after an independent review of Tasks 4 and 5, and not without it.** *Why: a mistake here can cost someone their only copy.* The update code (Tasks 2 to 4 of the [Updates plan](2026-12-26-updates.md)) is reviewed before 0.8.0 too, which is the first version that people get through it. The order is confirmed with the UI revamp plan.
- **R166 The `.exe` may grow by at most 0.4 MB.** It is at 19.5 MB, and `cargo xtask audit` refuses 20 or more. Find, the page most like this one, added 0.4 MB. So before anything is built, Task 0 tries what smaller compiler settings save and what they cost. If it still doesn't fit, or leaves nothing for Compress folders, the owner decides about the limit; it is not raised on the way.

## Global Constraints
- User files are never opened with write access, not even to compare them: that alone makes Windows decompress a file that is stored compressed (tried for the [Compress plan](2026-12-24-compress.md)).
- Core stays at Rust 1.85 (no let-chains) and builds on macOS and Linux. Candidates, grouping and suggestions have no Windows code.
- No new crate in the finished app: `cargo xtask licenses` adds nothing, and `cargo xtask audit` keeps passing.
- A cloud placeholder's contents are never read. Whether a file is one is decided from its attributes before any read, on a thread that holds `ExposePlaceholders`.
- The search changes nothing on the Volume, last access times included.
- Tests work on files they make in a temporary folder. The shell, the Recycle Bin and sync roots are touched only where today's tests do (`SPACE_HUNTER_SYSTEM_TESTS`, `fixtures`).

## Review Focus
1. **The last copy is lost.** → Task 4 `one_copy_always_stays` (random plans); Task 5 `kept_copy_gone_keeps_the_target`, `kept_copy_changed_keeps_the_target`, `kept_copy_in_another_item_does_not_count`, `kept_copy_cannot_change_while_the_other_goes`.
2. **Two paths of one file are taken for two copies.** → Task 3 `hard_links_are_one_copy`; Task 5 `link_made_since_the_search_is_left`.
3. **A cloud file is downloaded.** → Task 3 `placeholders_are_never_read` (CI), `cloud_attributes_stop_before_reading`.
4. **Copies that something needs are offered.** → Task 1 `projects_programs_and_app_data_are_left_out`, `other_profiles_are_left_out`, `chosen_folder_still_honours_protected_paths`.
5. **Different files are called the same.** → Task 2 `differ_only_outside_the_sample`; Task 3 `changed_while_reading_is_left_out`; Task 5 `same_size_different_bytes_is_left`.
6. **The search gets in the way.** → Task 3 `another_program_gets_its_file_at_once`, `access_time_is_not_changed`; Task 6 `cleaning_stops_the_search`.

## What was checked before planning (2026-12-24)
### In the code

| Question | Answer |
|---|---|
| What does the `Tree` know? | Logical and Allocated Size, last change, flags. **Not** the file id, the number of links, creation time, or the attributes hidden, system and encrypted. |
| Can hard links be told from the `Tree`? | Only half. `EXTRA_LINK` marks the further paths, not which file they belong to, and the counted path has no mark. The link count and file id must come from the opened file. |
| Which cloud files are marked? | `NodeFlags::CLOUD` goes by the attributes alone. A downloaded cloud file has no mark (`walk_policy::is_cloud` says so). Registered sync roots are `Protect::Hard`, which keeps those out as well. |
| Where can a check go in a run? | `run.rs`, function `paths`: it writes `TARGET begin` for one `PlanTarget` and then calls `hooks.recycle`. For a file, `shell::recycle_target` sends it before it returns, so handles held around that call cover the move. |
| Which order does a run have? | Permanent deletes first, then recycling in plan order. So a Safe Category can remove a copy that was to stay before this item starts. |
| What else can stop it? | A path from 260 units is `SkipReason::TooLong`, some names are `UnsafeName`. An item that doesn't fit in the bin does not run at all (`PlanWarning::RecycleOverflow`). |

### With a throwaway program, on files made for it
On one PC with 12 threads, while other programs were busy. Speeds are therefore rough; each hash ran twice over 1 GiB in memory.

| One thread | GB/s |
|---|---|
| SHA-256, Windows (CNG) | 0.24–0.26 |
| SHA-256, crate `sha2` 0.11 | 0.15–0.20 |
| BLAKE3, crate `blake3` 1.8 without its C code (`pure`) | 2.0–2.7 |
| XXH3 with 128 bits, crate `xxhash-rust` 0.8 | 3.9–4.7 |

| Question | Answer |
|---|---|
| Is SHA-256 fast enough? | Not here. Reading and hashing one 1 GiB file ran at 0.21 GB/s, the speed of the hash. CPUs with SHA instructions are much faster, but the app can't count on them. |
| Do several threads help on an SSD? | Yes: 512 files of 1 MiB with SHA-256: 1 thread 60–170 files/s, 4 threads 620–670, 8 threads about 1,100. Three samples of 16 KiB each: 1 thread 770 files/s, 8 threads 5,500. |
| Can a held file be moved? | With reading and deleting shared: yes, and nobody can open it to write meanwhile. With only reading shared, nobody can write, rename or delete it. Asking for that fails if somebody has it open to write. |
| Does reading change the last access time? | Yes. Setting it to -1 on the handle right after opening prevents that. It needs the right to write attributes. |
| Does an open file get in the way? | A program that wants the file for itself fails, even when everything is shared. With an oplock on the handle, the app is told, closes the file, and the other program's open succeeded after 0.2 ms without an error. |
| Are WOF-compressed files read unpacked, and can an SSD be told from a hard disk without administrator rights? | Yes to both. `StorageDeviceSeekPenaltyProperty` answered for three Volumes, all of them SSDs. |

### How much there is, from a Walk Scan of three Volumes (sizes only, no file was opened)
"At most" means: every file with the same Logical Size as another is a copy. The true amount is lower. Of what R131 leaves out, the count skipped app data, dot folders, `node_modules`, `steamapps`, projects and programs.

| | Files from 1 MiB that share a size | To read at most | Gain at most |
|---|---|---|---|
| 1.7 million entries, all but Protected Paths | 6,210 | 29.7 GB | 18.2 GB |
| the same, with most of what R131 leaves out | 703 | 2.6 GB | 1.7 GB |
| 2.3 million entries, all but Protected Paths | 1,693 | 11.8 GB | 8.0 GB |
| the same, with most of what R131 leaves out | 25 | 0.4 GB | 0.2 GB |
| 0.3 million entries, all but Protected Paths | 1,548 | 7.0 GB | 4.7 GB |
| the same, with most of what R131 leaves out | 0 | 0 | 0 |

From 64 KiB instead of 1 MiB, the second row becomes 6,838 files, 3.9 GB to read and at most 2.6 GB of gain. **On a developer's PC the feature gains little with safe defaults.** Its use is on drives with photos, videos and downloads, which could not be tried. The owner should know this before deciding on the order.

### Read, not tried
- [CreateFile](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew): not sharing writing fails if the file "has a file mapping with write access" too. That closes the gap of a program that writes through memory.
- The same page describes `FILE_FLAG_OPEN_NO_RECALL` as being for remote storage systems. Nothing was found that promises it works for OneDrive. So the attributes decide, and the flag is only added on top. [Microsoft's guidance for drivers](https://learn.microsoft.com/en-us/windows-hardware/drivers/ifs/placeholders_guidance) says the same: don't read files with `RECALL_ON_DATA_ACCESS`.
- [SetFileTime](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfiletime) documents the -1 for the last access time.
- [I/O priority hints](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_io_priority_hint_info) depend on the drivers. [Oplocks](https://devblogs.microsoft.com/oldnewthing/20130415-00/?p=4663) are meant for programs that read in the background.
- [Block cloning](https://learn.microsoft.com/en-us/windows/win32/fileio/block-cloning): on ReFS, ordinary Windows copies can share their space since 2024. Removing one then frees less than its Allocated Size, or nothing.

**Not known:** whether the shell recycles a file that is held as planned (only a plain rename was tried; Task 5 starts with it); how long a search takes on a hard disk or a USB drive; how much an antivirus program slows it down (it usually scans what is opened); whether placeholders stay placeholders (CI, Task 3).

### Task 0: Room in the `.exe` (R166)
**Files:** `Cargo.toml` (only if a setting is worth it), this plan.

- [x] **Step 1: Try** `opt-level = "s"` and `"z"`, each for all crates and then only for those where speed doesn't matter, against today's `3`. For each: the size of the `.exe`, the start (limit 400 ms), a Scan of made-up data, the longest frame while scrolling. Nothing is changed for good in this step.
- [x] **Step 2: Write the figures down here,** with a recommendation. The owner decides on a setting that makes anything slower.
- [x] **Step 3: Commit** the setting, if there is one, by itself: `git commit -m "build: a smaller .exe"`

**Measured (2026-12-27),** on the commit after 0.7.0, x64. "Mixed" is `"s"` for everything but the core, the app, GPUI and what lays out, draws and searches (`taffy`, `cosmic-text`, `swash`, `rayon`, `memchr`, `hashbrown`, `xxhash-rust`, `smallvec`), which stay at `3`.

| | `3` (today) | Mixed | `"s"` | `"z"` | `2` |
|---|---|---|---|---|---|
| `.exe`, MB | 19.57 | 16.96 | 14.62 | 12.48 | 18.97 |
| Start, median of 7, ms | 345, 359 | 344 | 355, 343 | 344 | 358 |
| Build a Tree of 2 million entries, ms | 1500 | | 1680 | 1580 | |
| Sort 1 million names, ms | 48.6 | | 79.4 | 108.5 | |
| Kinds of 2 million files, ms | 221 | | 230 | 294 | |
| Treemap layout, ms | 16.1 | | 19.5 | 33.1 | |
| Find 24 Categories, ms | 56.5 | | 76.9 | 104 | |
| Search 1 letter, ms | 65 | | 60 | 91 | |

In the window with made-up data, `3` against Mixed: the wheel over 100,000 rows 120 against 107 to 113 frames a second, the mouse over the treemap 141 against 128 to 141, holding Down 137 against 135 (5 runs each in turns). In some runs either setting drew only 29 frames a second: GPUI draws less often while its window isn't in front, which it wasn't here.

**With Duplicates built,** the `.exe` is 20.07 MB at `3`, which is 0.51 MB more than 0.7.0 and over the limit of 20 MB: `cargo xtask dist` refuses it, so CI would fail. Mixed makes it 17.43 MB.

**Recommendation:** Mixed. It leaves 2.5 MB for Compress folders and what comes later. Only the wheel is measurably slower, by about 7%. `"s"` for everything saves twice as much, but sorting takes 60% longer.

**Decided by the owner (2026-12-27): Mixed.** The finished x64 `.exe` is 17.48 MB, and `cargo xtask dist` accepts it.

### Task 1: Candidates
**Files:**
- Create: `crates/space-hunter-core/src/duplicates/mod.rs`, `crates/space-hunter-core/src/duplicates/places.rs`
- Modify: `crates/space-hunter-core/src/lib.rs`, `src/cleanup/path.rs`, `src/cleanup/shell.rs`

**Interfaces.** Uses `Tree`, `ProtectionIndex::cursor`, `Finding`, `Environment`. New:
```rust
pub struct SearchOptions { pub under: NodeId, pub min_size: u64 }  // the root: everywhere
pub struct Candidates { /* files by Logical Size, those that share it with none left out */ }
impl Candidates {
    pub fn files(&self) -> usize;
    pub fn bytes(&self) -> u64;                       // to read at most
    pub fn left_out(&self, why: Place) -> LeftOutPlace; // folders, and their Allocated Size
}
pub struct LeftOutPlace { pub folders: u64, pub allocated: u64 }
pub enum Place { Protected, Cloud, AppData, OtherUser, Cleaned, Project, Program, Library, Backup }
pub fn candidates(tree: &Tree, env: &Environment, protection: &ProtectionIndex,
    findings: &[Finding], options: &SearchOptions) -> Candidates;
```
- **Notes:**
  - One pass with an explicit stack, as in `cleanup::find`. A folder's own children decide whether it is a project or program folder, so this costs no extra pass.
  - Skipped files: `EXTRA_LINK`, `REPARSE`, `CLOUD`, `SYNTHETIC`, Logical Size 0 or below the limit, and what `Cursor::may_delete` refuses.
  - Findings leave out only their folders. A Category that matches single files, such as old installers in Downloads, doesn't hide them here: `CleanupPlan` keeps targets apart anyway.
  - The profile folders in `protect::PROFILE_SELF_ONLY` and the Volume root are never taken for program folders: Downloads often has an `.exe` and a `.dll`.
  - Cloud folders are those in `env.sync_roots`. They are Protected Paths as well, but are counted by themselves, so that the page can name them.
  - Other users: every entry of `env.users` but `current_user`. If the current user is not known, all profiles are left out.
  - With `under` set, rules look only at folders below it, not at `under` or above it. Protected Paths and other users count everywhere.
  - `is_unsafe_name` moves from `shell.rs` to `path.rs`, so that a copy that can't be recycled is known as such while searching.
- [x] **Step 1: Write the failing tests.** `only_shared_sizes_are_candidates`, `small_links_and_cloud_files_are_not`, `projects_programs_and_app_data_are_left_out`, `downloads_with_a_dll_is_no_program`, `other_profiles_are_left_out`, `unknown_user_leaves_out_all_profiles`, `folders_of_findings_are_left_out_but_not_files`, `chosen_folder_may_be_a_project`, `chosen_folder_still_honours_protected_paths`, `cloud_folders_stay_out_and_are_named`, `what_was_left_out_is_counted_once`, `deep_tree_does_not_overflow`.
- [x] **Step 2: See them fail, implement.** Then run the tests on every OS.
- [x] **Step 3: Commit.** `git commit -m "feat(core): files that could be duplicates"`

**Built (2026-12-27).** Dot folders count as `Place::AppData`. A folder named like one of the user's own (Desktop, Documents, Downloads and so on) is never a program folder, whatever lies in it.

### Task 2: From candidates to groups
**Files:**
- Create: `crates/space-hunter-core/src/duplicates/search.rs`, `crates/space-hunter-core/src/duplicates/suggest.rs`
- Modify: `crates/space-hunter-core/Cargo.toml`

**Interfaces,** new:
```rust
pub trait Contents: Sync {
    /// Calls `each` with the pieces of `part`; what it says about the file was true before and after.
    fn read(&self, path: &[u16], part: Part, each: &mut dyn FnMut(&[u8])) -> Result<Facts, Unread>;
}
pub enum Part { Sample, Whole }
pub struct Facts { pub file: FileId, pub logical: u64, pub allocated: u64, pub links: u32, pub more_streams: bool }
pub struct FileId { pub volume: u64, pub id: u128 }
pub enum Unread { InUse, AccessDenied, Cloud, Encrypted, System, Changed, Gone, Other(u32), Cancelled }
pub struct SearchProgress { /* files and bytes: done, and at most to do; phase */ }
pub fn search(tree: &Tree, from: Candidates, contents: &dyn Contents, lanes: usize,
    progress: &SearchProgress, cancel: &CancelToken) -> Option<Duplicates>;   // None: cancelled
pub struct GroupId(u32);
pub struct FileCopy { pub node: NodeId, pub allocated: u64, pub stays: Option<Stays> }
pub enum Stays { HardLinked, MoreStreams, PathTooLong, UnsafeName }  // can't be ticked, and why
impl Duplicates {
    pub fn groups(&self) -> impl ExactSizeIterator<Item = GroupId>;  // most to gain first
    pub fn copies(&self, g: GroupId) -> &[FileCopy];
    pub fn logical(&self, g: GroupId) -> u64;
    pub fn gain(&self, g: GroupId) -> u64;
    pub fn group_of(&self, node: NodeId) -> Option<GroupId>;
    pub fn unread(&self) -> &[(Unread, u64)];                        // how many files each
}
pub enum Why { NotInDownloads, NameWithoutCopyMark, OlderChange, ShorterPath, First }
pub fn suggested(d: &Duplicates, tree: &Tree, g: GroupId) -> (NodeId, Why);
```
- **Rules:**
  - Stage 1: same Logical Size. Stage 2: same XXH3 of three pieces of 16 KiB: start, middle and end. Stage 3: same XXH3 of the whole file. Files up to 48 KiB skip stage 2. After each stage, files that are alone drop out.
  - `lanes` plain threads take files from a shared list, not rayon's pool. Each holds one buffer of 1 MiB, so memory doesn't grow with file sizes. `cancel` is looked at after each piece.
  - The hash is kept only while searching. Same `FileId` twice is one copy: the path first in order is listed. Two copies must have different ids. A file whose Logical Size isn't the one in the `Tree` is `Changed`.
  - A group needs two copies, at least one of which can be ticked. `gain` is the Allocated Size of all copies that can go, less the largest if none has to stay: an amount that is reached whichever one the user keeps.
  - Allocated Size, not Logical Size, is what counts everywhere: a compressed or sparse copy gives back less. The group shows both if they differ.
  - More streams: any named stream but `Zone.Identifier`. That mark only says a file was downloaded; others can hold data that the copy that stays doesn't have.
  - `suggested`: a copy that has to stay wins. Else the first difference decides: not in Downloads, Desktop or a folder named Temp; no copy mark in the name; older last change; shorter path; first in order. It is only about the location and the name, so the page calls it a suggestion, never "original".
  - A name has a copy mark if it contains the whole name of another copy in the group and more (without the extension, whatever the case), or if it ends in a number in brackets, `(1)`. No list of words in any language is needed: ` - Copy`, ` - Kopie` and `Copie de ` are all "more".
- [x] **Step 1: Write the failing tests,** with `Contents` in memory: `same_contents_make_a_group`, `differ_only_outside_the_sample`, `differ_only_in_the_last_byte`, `small_files_are_read_once`, `one_file_twice_is_one_copy`, `two_paths_of_one_file_and_a_copy`, `unread_files_are_counted_not_guessed`, `size_differs_from_the_scan`, `gain_holds_whichever_copy_is_kept` (random), `group_that_has_to_stay_whole_is_not_listed`, `lanes_do_not_change_the_result`, `cancel_stops_within_one_piece`, `progress_ends_at_its_total`, `suggestion_is_stable_and_has_a_reason`, `copy_marks_in_names`, `copy_marks_in_other_languages`.
- [x] **Step 2: See them fail, implement.** `xxhash-rust = { version = "0.8.21", default-features = false, features = ["xxh3"] }`. Check that it builds with Rust 1.85: the crate names no lowest version. Then run the tests on every OS, `cargo xtask licenses` (no change).
- [x] **Step 3: Commit.** `git commit -m "feat(core): group files with the same contents"`

**Built (2026-12-27),** with small departures: `Contents::read` hands out its pieces through a function that returns `ControlFlow`, so that a cancelled search stops in the middle of a file. `Facts` has no Allocated Size, because the Scan has it. `Why` also has `HasToStay`. A file that grew since the Scan is no longer read.

### Task 3: Reading files without getting in the way
**Files:**
- Create: `crates/space-hunter-core/src/duplicates/read.rs` (Windows only)
- Modify: `crates/space-hunter-core/src/fs/mod.rs`, `src/volume.rs`, `src/cleanup/run.rs` (its test type `SyncRoot` moves to where both can use it)

**Interfaces,** new:
```rust
pub struct OnVolume { /* … */ }                       // implements Contents
impl OnVolume { pub fn new(volume: &VolumeInfo) -> Self; }
pub fn lanes(volume: &VolumeInfo) -> usize;           // volume.rs
pub(crate) struct FileFacts { /* attributes, tag, id, sizes, times, links */ }
pub(crate) fn file_facts(h: &Handle) -> io::Result<FileFacts>;   // fs/mod.rs, also for Task 5
```
- **Opening a file, in this order:**
  1. `open_entry` with `FILE_READ_ATTRIBUTES` only: no data is touched. On a thread with `ExposePlaceholders`; if that can't be had, the search doesn't start.
  2. Leave it if `is_cloud`, a link, encrypted, a system file, or a folder, or if `final_path` isn't the path in the `Tree`.
  3. Open it to read, sharing everything, with `FILE_FLAG_OPEN_REPARSE_POINT`, `FILE_FLAG_OPEN_NO_RECALL`, `FILE_FLAG_SEQUENTIAL_SCAN` and `FILE_FLAG_OVERLAPPED`. Check the attributes and the file id **again on this handle**: a file can become a placeholder between the two.
  4. Last access time -1, if the right to write attributes is there. Without it, open again without that right, and go on.
  5. Low I/O priority. Ask for an oplock (read and handle caching). When it breaks, close the file: `Unread::InUse`. File systems without oplocks go on without.
  6. After reading, compare size, last write and change time with those before: different means `Changed`.
- **Notes:**
  - `lanes`: 1 if the disk has a seek penalty, if it doesn't say, or if the Volume is removable; else the smaller of 8 and the number of cores. With one lane, files are read in path order. Network Volumes are not searched.
  - No backup privilege, also as administrator: what the user may not open stays closed.
  - An antivirus program can refuse a file (`ERROR_VIRUS_INFECTED`). That is `Other`, counted like the rest.
- [x] **Step 1: Write the failing tests.** `reads_what_was_written`, `hard_links_are_one_copy`, `compressed_and_sparse_files_equal_plain_ones`, `other_streams_are_noticed_but_not_the_download_mark`, `junction_in_the_path_is_left_out`, `changed_while_reading_is_left_out`, `locked_file_is_in_use`, `another_program_gets_its_file_at_once`, `access_time_is_not_changed`, `read_only_and_unwritable_attributes_still_read`, `cloud_attributes_stop_before_reading` (a file with the offline attribute). Behind `SPACE_HUNTER_SYSTEM_TESTS`: `placeholders_are_never_read`. It makes a real placeholder without data (`CfCreatePlaceholders`) in a registered temp folder, with no provider behind it, searches, and checks that it still has `RECALL_ON_DATA_ACCESS` and an Allocated Size as before. The sync root needs a hydration policy that allows files without data. Where Windows has no cloud filter, the test says that it was skipped.
- [x] **Step 2: See them fail, implement.** Then run the tests, clippy for x64 and ARM64. Look in the CI log whether the placeholder test ran; if it was skipped on both runners, try a real OneDrive folder by hand before Task 6.
- [x] **Step 3: Commit.** `git commit -m "feat(core): read files without changing or blocking them"`

**Built (2026-12-27).** `OnVolume::new()` takes no Volume; `volume::lanes` says how many files to read at a time. `placeholders_are_never_read` runs only in CI. It passed there on 2026-12-27 on x64 and ARM64: files that are only online are refused before they are read, and stay as they were. The test can no longer skip itself where the cloud files filter is missing, so the pass counts.

### Task 4: Copies in the Cleanup Plan
**Files:**
- Modify: `crates/space-hunter-core/src/cleanup/{find,plan,basket,mod}.rs`, and every `match` on `Source` or `ChoiceId` in the app (`ui/cleanup.rs`, `ui/review.rs`)

**Interfaces,** new:
```rust
Source::Duplicates, ChoiceId::Duplicates            // one item, however many copies
pub struct PlanTarget { /* as before */ pub copy_of: Option<CopyOf> }
pub struct CopyOf { pub staying: Arc<[Vec<u16>]> }   // the group's copies that are not ticked
Sources { /* as before */ pub duplicates: Option<&'a Duplicates> }
Built { /* as before */ pub held_back: Vec<NodeId> }
impl Basket {
    pub fn tick_copy(&mut self, d: &Duplicates, node: NodeId, on: bool) -> Result<(), LastCopy>;
    pub fn tick_all_but_suggested(&mut self, d: &Duplicates, tree: &Tree, groups: &[GroupId]) -> usize;
    pub fn tick_in_folder(&mut self, d: &Duplicates, tree: &Tree, folder: NodeId) -> usize;
    pub fn follow_duplicates(&mut self, now: Option<&Duplicates>);
    pub fn has_copy(&self, node: NodeId) -> bool;
}
impl CleanupPlan { pub(crate) fn covers(&self, path: &[u16]) -> bool; }  // is it in any target?
```
- **Rules:**
  - The item is Review, recycled, and its disposal is fixed: `set_disposal` gives `PlanError::DisposalFixed`, also when it is set through the basket (R137).
  - `Basket::build` adds it last, when all other targets are known. For each group, the copies that stay are those that are neither ticked nor covered by the plan. If there is none, the group's ticked copies go to `held_back`, not into the plan. The basket keeps the ticks, so taking out the other item brings them back.
  - Copies that another item covers go with that item and count once.
  - Bulk commands never tick the last copy of a group. In a folder that holds all copies of a group, `tick_in_folder` leaves the suggested one. They return how many they ticked.
  - `follow_duplicates`, after another search of the same Scan: ticks stay for copies that are still in a group; if all of one are ticked, the group's ticks go.
  - `Answers` compares the whole action, so it notices a changed `copy_of` by itself.
- [x] **Step 1: Write the failing tests.** `copies_are_one_recycled_item`, `cannot_be_deleted_for_good`, `last_copy_cannot_be_ticked`, `copy_that_has_to_stay_cannot_be_ticked`, `picked_folder_with_the_kept_copy_holds_back_the_group`, `category_and_custom_rule_with_the_kept_copy_do_too` (whole folder, contents, with an age filter), `held_back_copies_return`, `covered_copies_count_once`, `bulk_ticks_leave_one`, `another_search_keeps_valid_ticks`, `one_copy_always_stays`: on random trees, groups, picks, rules and tick orders, every group with a ticked copy in the plan has a member that no target covers.
- [x] **Step 2: See them fail, implement.** Then run the tests. All present tests of `plan.rs` and `basket.rs` pass unchanged but for the new field.
- [x] **Step 3: Commit.** `git commit -m "feat(core): put extra copies into the Cleanup Plan"`

**Built (2026-12-27).** `Basket` can also untick (`follow_duplicates`, `tick_copy` with `false`) and says why a copy can't be ticked (`CannotTick`). A ticked copy that something else in the plan removes goes that way and counts once.

### Task 5: The check right before a copy goes
**Files:**
- Create: `crates/space-hunter-core/src/cleanup/copies.rs` (Windows only)
- Modify: `crates/space-hunter-core/src/cleanup/{run,mod}.rs`, `crates/space-hunter-app/src/{strings.rs,ui/run.rs}`

**Interfaces,** new:
```rust
SkipReason::LastCopy                                 // "No other copy with the same contents was found"
CleanupProgress { /* as before */ pub compared: AtomicU64 }  // bytes
pub(crate) struct Held { /* the handles of the target and of the copy that stays */ }
pub(crate) fn hold_copy(target: &PlanTarget, copy: &CopyOf, going: &dyn Fn(&[u16]) -> bool,
    cancel: &CancelToken, progress: &CleanupProgress) -> Result<Held, NotHeld>;   // NotHeld: Skip(SkipReason) or Cancelled
```
- **Where:** in `paths`, after `TARGET begin` is on disk and before `hooks.recycle`. `Held` lives until that call has returned. `RunHooks` gets the function as a field, like the others. A target with `copy_of` in an item that isn't recycled is refused.
- **Rules:**
  1. Open the target to read, sharing reading and deleting but not writing. The attributes come first and last access times stay as they are, as in Task 3. `file_facts`: a regular file at its planned path, not cloud, exactly one link, no streams that matter. Else it is skipped with the reason that fits.
  2. For each path in `staying` that `going` (= `CleanupPlan::covers`) doesn't cover: open it sharing **only reading**. From then on nobody can change, rename or delete it. It must be at its path, not covered at its final path, not cloud, and have another file id.
  3. Compare the size, then every byte. The first copy that is the same is enough; a different or unreadable one leads to the next. With none, the target stays: `LastCopy`.
  4. Recycle while both are held.
  - It doesn't matter whether a file changed since the search. If both are the same now, nothing is lost.
  - `going` covers all items of the plan, also those that then don't run. That can hold back a copy without need, never the other way round.
  - Blocks of 1 MiB on an SSD, 8 MiB on a hard disk, where every switch between the two files costs a seek. Cancelling ends it after the current block, and the target stays.
  - The run page says "Comparing with the copy that stays", with the bytes. The log gets one line per target, `COPY of <path>`, so that the user can find the copy that stayed.
- [x] **Step 1: Find out whether the shell recycles a file held like this.** A test in the group that uses the real Recycle Bin, in CI. If it doesn't, close the target's handle right before the call, keep the copy that stays held, and write the gap down here: the target could then be changed in the last milliseconds, and the changed version would be in the Recycle Bin.
- [x] **Step 2: Write the failing tests.** `copy_goes_and_the_other_stays`, `kept_copy_gone_keeps_the_target`, `kept_copy_changed_keeps_the_target`, `next_staying_copy_is_tried`, `same_size_different_bytes_is_left`, `kept_copy_in_another_item_does_not_count` (also when a Safe item removed it a moment ago), `link_made_since_the_search_is_left`, `kept_path_is_now_a_link_to_the_target`, `junction_above_the_kept_copy_is_refused`, `kept_copy_cannot_change_while_the_other_goes` (a fake `recycle` tries to write, rename and delete it), `target_open_for_writing_is_locked`, `cancel_while_comparing_keeps_the_target`, `permanent_delete_of_a_copy_is_refused`, `compressed_target_needs_room_for_its_length`.
- [x] **Step 3: Run to verify they fail, then implement.**
- [x] **Step 4: Fixture test in CI,** `fixture_duplicates_end_to_end` in `tests/cleanup.rs` (`#[ignore]`d): make copies in a folder of its own on the NTFS and exFAT disks, one of them compressed and one hard-linked, scan, search, tick by the suggestion, run, and check that every group still has a file with its contents.
- [x] **Step 5: Commit.** `git commit -m "feat(core): compare byte by byte before a copy goes"`

**Built (2026-12-27),** with departures: `hold_copy` is called directly, not through `RunHooks`, as it touches only the two files. It also gets the size of a block. A target that is gone is no error, as elsewhere. The target may still be renamed while it is compared, so its path is looked at once more after that; between then and the shell there are some milliseconds left. `a_held_copy_goes_to_the_real_bin` (Step 1) passes in CI on x64 and ARM64: the shell recycles a file that is held like this, so nothing has to be closed before the call. A compressed file is not wrongly reported as deleted for good either. `fixture_duplicates_end_to_end` (Step 4) passes on the NTFS and the exFAT disk. Its first run found that no file on exFAT could be read or recycled: exFAT answers the question for a reparse tag with error 87. The plain attributes are used there now.

**Reviewed by the author (2026-12-27),** which is not the independent review of R141. No way was found to lose the last copy of a ticked file. Two things were fixed:
- The shell took `page_files` along with `page.htm` (and the other way round), neither compared nor measured. This is as old as recycling itself. `FOF_NO_CONNECTED_ELEMENTS` prevents it; `a_web_page_and_its_folder_go_one_by_one` tries it with the real Recycle Bin, in CI only, and passed there on x64 and ARM64 on 2026-12-27.
- A file saved to the target's path after the comparison would have been sent instead. The gap was longer than the milliseconds named above, as the Recycle Bin is asked for its size in between. The file's number is now looked at right before the shell call (`another_file_in_its_place_is_not_sent`).

**Reviewed by another session (2026-12-28),** a separate AI that hadn't written the code, at commit `f6584f6`. It found no way to lose the last copy. Fixed after it:
- The bin's room was read once per run. If the bin filled up or was turned off meanwhile, Windows could delete copies for good, and the run went on. Now the room is read before each target, and the file that was compared is asked whether it is in the bin (`Held::is_in_bin`). The first one that isn't stops the item.
- A file saved to the target's path in the last moment can still be sent, because the shell only takes paths. The same question notices it, and the report says so.
- "Tick the copies in this folder" ticked groups that the filter hides, and "Tick all but the suggested" reversed a choice made by hand. Both act on the list as the filter is typed, and a group whose suggested copy is ticked is left as it is.

### Task 6: Searching in the app
**Files:**
- Create: `crates/space-hunter-app/src/session/duplicates.rs`, `crates/space-hunter-core/examples/duplicates.rs`
- Modify: `src/session/{mod,jobs,cleanup,run,testing}.rs`, `src/strings.rs`

**Interfaces:**
- `System` gets `duplicates: Arc<RunSearch>` (`Fake` has contents in memory). `Slot` gets `Duplicates(root)`.
- `Cleanup` gets `duplicates: Searching`, an enum, so that results go with their Scan like the ticks do:
  `NotYet`, `Running { progress, started }`, `Done(Arc<Big<Duplicates>>)` or `Failed(String)`.
- `cargo run --release --example duplicates -- D: --under <folder> --min 1M` prints counts and times, no names, unless `--names` is given.
- **Notes:**
  - A search needs the Findings, so it starts `find` first if that hasn't run.
  - "Scan again", closing the window and starting a cleanup cancel the search. A search can't start during a run. After one, the result goes with the rest of `Cleanup` (R41).
  - A new search with other options replaces the result when it is done, and the ticks follow (`follow_duplicates`). A cancelled one leaves the earlier result.
- [x] **Step 1: Write the failing tests.** `nothing_is_read_before_the_user_asks`, `search_waits_for_the_findings`, `cancelled_search_keeps_the_earlier_result`, `scan_again_drops_it`, `cleaning_stops_the_search`, `after_a_cleanup_it_is_out_of_date`, `late_results_are_dropped`, `network_volumes_have_none`, `drive_without_a_bin_can_be_searched_but_not_ticked`, `held_back_copies_are_known_to_the_page`.
- [x] **Step 2: See them fail, implement.** Then run the tests.
- [x] **Step 3: Commit.** `git commit -m "feat(app): search for duplicates"`

**Built (2026-12-27),** with departures: `Copies` is a struct instead of the enum `Searching`, because the earlier result stays while another search runs. Other rules or Protected Paths in the settings file drop the result.

### Task 7: The page "Duplicates"
**Files:**
- Create: `crates/space-hunter-app/src/ui/duplicates.rs`
- Modify: `src/ui/{mod,cleanup,review}.rs`, `src/strings.rs`, and the place in the frame (see the top)

```
Search in [ Whole drive v ]   Files from [ 1 MiB v ]      [ Search again ]
214 groups · at least 38.2 GiB in extra copies · 12 files could not be read (?)
Ticked: 31 copies, 9.1 GiB · the Recycle Bin can take 46 GiB
[ Tick all but the suggested ]   [ Untick all ]            Filter [         ]
┌───┬──────────────────────────────┬────────────┬──────────────┬────────────────────────────┐
│   │ Name                         │ Can go   v │ Last changed │ Folder                     │
│   │ v holiday.mp4 · 3 copies     │   8.4 GiB  │              │                            │
│ ☐ │     holiday.mp4              │   4.2 GiB  │ 3 Dec 2026   │ D:\Videos\2026             │
│   │       Suggested to keep: not in Downloads                                              │
│ ☑ │     holiday (1).mp4          │   4.2 GiB  │ 3 Dec 2026   │ D:\Downloads               │
│ ☐ │     holiday.mp4              │   4.2 GiB  │ 3 Dec 2026   │ D:\Old\Videos              │
└───┴──────────────────────────────┴────────────┴──────────────┴────────────────────────────┘
```

- **Notes:**
  - Before the first search, the page says what it will do: "Reads the files that have the same size as another. Nothing is changed or downloaded." It shows how many files and how much there is to read at most, and which places are left out, each with its reason (R131). Cloud folders are named there, with their size.
  - Without a Recycle Bin (`RecycleCapacity::Disabled`) it says before the search: "This drive has no Recycle Bin, so copies can be looked at here but not removed." Then there are no tick boxes and no commands to tick. If the bin is only turned off, it says that instead.
  - While it runs: phase, bytes, files and "Stop". No time left is promised; the later stages usually read much less than the total.
  - The table is virtual and builds on `DataTable` and `ui/columns.rs`, as `ui/growth.rs` does. The result list of the [Find plan](2026-12-24-find.md) has no groups and no tick boxes, so it is not used here. Up to 200 copies, all groups start open.
  - The filter matches name and folder. "Tick all but the suggested" acts on the groups in the list and says how many: "Tick 183 copies in 120 groups".
  - The last unticked copy of a group has its box off, with "One copy always stays". A copy that has to stay says why ("Has another path (hard link)", "Its path is too long for the Recycle Bin").
  - Menu of a copy: "Show in Files", "Copy path", "Tick the copies in this folder…", which offers the folder and those above it. Nothing is opened or previewed (R38).
  - If the ticked copies don't fit in the bin, that is said here, before the review does. On ReFS: "Copies on this drive may share their space, so less may be freed."
  - In "Clean up" and in the review it is one row, "Extra copies", with count and size. The review lists each copy with the one that stays. What is held back is said there: "3 copies stay, because the other copies are in the plan as well."
  - Screen readers hear: "holiday (1).mp4, copy 2 of 3, in D:\Downloads, ticked".
- [x] **Step 1: Write the failing tests.** `page_says_what_it_reads_before_it_does`, `nothing_is_ticked_after_a_search`, `last_copy_has_no_box_to_tick`, `tick_all_acts_on_the_filtered_groups`, `suggestion_shows_its_reason`, `show_in_files_selects_it`, `copies_are_one_row_in_clean_up`, `review_names_the_copy_that_stays`, `held_back_copies_are_explained`, `too_much_for_the_bin_is_said_early`, `each_empty_state_says_why` (not searched, nothing found, network Volume, out of date), `cloud_folders_are_named_before_the_search`, `no_bin_means_no_boxes`, `reachable_by_keyboard`, `ten_thousand_groups_scroll`.
- [x] **Step 2: See them fail, implement.** Then run the tests, then the real window with made-up data, light and dark, narrow and wide.
- [x] **Step 3: Commit.** `git commit -m "feat(app): the page Duplicates"`

**Built (2026-12-27),** with departures: the tick box is in the column Name, then come Folder, Can go and Last modified. The line about what is ticked is below the table. The button says the number, its tooltip "Tick 183 copies in 120 groups". Cloud folders are named as a kind, with number and size, not by their paths. The review shows the first 20 copies, and more on request. A group says how many of its copies are ticked, as it may be closed. Looked at in the real window with made-up data: light, dark, 1360 x 860 and 720 x 480.

### Task 8: Documents
**Files:**
- Modify: `README.md`, `CHANGELOG.md`, `GLOSSARY.md`, the spec, `docs/roadmap.md`, `docs/releasing.md`
- Create: the next free number in `docs/adr/`: `…-duplicates-are-compared-before-they-go.md`

- **Notes:**
  - Glossary, new: **Duplicates**: files on one Volume with the same contents, stored more than once. Several paths of one hard-linked file are not Duplicates. _Avoid_: clones, twins, similar files. **Copy**: one of the files of such a group. _Avoid_: original.
  - Spec: "Scans never open file contents" stays true; add that a search for Duplicates does, and when.
  - README: what is read, that nothing is kept, what is left out, and that one copy always stays.
  - ADR: why the bytes are compared again in the run, why the hash needn't be a cryptographic one, why there is no permanent delete.
  - `releasing.md`: a search on a hard disk and on a USB drive; a OneDrive folder with files that are only online, whose status icons are the same afterwards.
- [x] **Step 1: Write them, then commit.** `git commit -m "docs: Duplicates"`

### Task 9: The whole thing once
**Measured (2026-12-27):** picking files out of 2 million entries takes 432 ms (target 500). Scrolling 10,856 groups with the wheel takes at most 12 ms a frame (target 16), and ticking 21,356 copies at once at most 90 ms, once. On 1.4 GB of made-up files the search found all 20 groups and none of the 20 pairs that differ in one byte, in 0.15 s from Windows' cache. So that says nothing about a disk. Not measured: the memory a search takes, how fast "Stop" works, a hard disk, and real Volumes.

- [x] **Step 1: Independent review** of Tasks 4 and 5 by someone who didn't write them, with one question: how can the last copy be lost? 0.8.0 is not released without it (R141). *(Done on 2026-12-28 by a separate AI session; the owner decided that it counts. See Task 5.)*
- [x] **Step 1b: Independent review** of the update code, Tasks 2 to 4 of the [Updates plan](2026-12-26-updates.md), if it hasn't been done by then. *(Done on 2026-12-28 in the same review.)*
- [ ] **Step 2: Measure** the `.exe` and the start (R166), and with the example on a folder of made-up files, and on real Volumes if the owner starts it (it reads their files).
- [ ] **Step 3: By hand,** on made-up files: a real run from the window, one copy restored from the Recycle Bin, a file open in a program, a USB drive pulled out during a search and during a run, a hard disk while something else copies.
- [ ] **Step 4: Are the suggestions right?** The owner looks at 20 groups on a drive with photos. If more than two are wrong, change the order of the reasons before the release.
- [ ] **Step 5: Update the roadmap** with what was found. Release when the owner says so (R141).

**Targets:** candidates out of 2 million entries under 0.5 s; under 100 MB of memory on top of the Tree; "Stop" works within 0.5 s, on a hard disk within 1 s; scrolling 10,000 groups stays under 16 ms per frame; on an SSD, reading is slowed by the disk, not by the hash.

## Order
0, 1, 2, 3, 4, 5, 6, 7, 8, 9. Task 4 can be done before 3. Tasks 4 and 5 are finished before the app can tick anything.

## Done when
- CI passes for x64, ARM64 and the `fixtures` job, and the core builds and tests on macOS or Linux.
- The placeholder test ran in CI, or the OneDrive check by hand was done, and nothing was downloaded.
- The review of Step 1 found no way to lose the last copy, or it is fixed and tested.
- The targets are met, or the figures are recorded with the reason.

## Not in this plan
What R140 names. **Swapping copies for hard links** is the obvious next wish, and the riskiest one:
- A change to one path then changes all of them, which people with two copies don't expect. Programs that save by replacing the file break the link instead, silently.
- All paths share the permissions, dates and streams of one file. The other one is deleted for good; the Recycle Bin can't undo it.
- It works on one Volume only, and not on FAT or exFAT. The Scan would show the result as `EXTRA_LINK`, so sizes of folders would jump.

It would need its own rulings, and an ADR. Also not here: a warning when a new copy appears, and offering only-online cloud files.

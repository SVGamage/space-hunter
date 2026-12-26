# Explain Unaccounted Space Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Instead of one number and a general explanation, the user sees what Unaccounted Space consists of: each part with its size and how sure that size is, what can be done about it, and an honest line for what nobody could explain.

**Architecture:** Both ways to scan collect a few sums that they throw away today. A small Windows module asks for what the file system says about itself; that needs no administrator rights. A pure module in `space-hunter-core` turns both into a `Breakdown`, whose parts and remainder always equal the total. The app shows it in one view, opened from the figure "… unaccounted".

**Tech Stack:** Rust as before. No new crate and no new feature of `windows-sys`: the functions are in `Win32_Storage_FileSystem` and `Win32_System_Ioctl`, which the core already uses.

**Spec:** [docs/superpowers/specs/2026-12-18-space-hunter-design.md](../specs/2026-12-18-space-hunter-design.md), "Scan details". Terms: [GLOSSARY.md](../../../GLOSSARY.md), "Unaccounted Space". It is a known follow-up of Plan 1 in [roadmap.md](../../roadmap.md).

## Rulings (confirmed by the owner on 2026-12-26)

The owner accepted R110 to R119 as they stand. They are recorded in the spec.

- **R110 Every part says how sure it is, and the remainder is always shown.** Three words: exact (no word), "at least", "about". The last line is "Not explained", with its possible reasons. Parts and remainder together are always the total. *Reason:* a list that silently leaves something out is worse than today's single number.
- **R111 Nothing is scaled or cut to fit.** If the parts add up to more than the total, they keep their measured sizes, and the last line becomes "Counted too much" with a minus sign. If the files alone are more than Windows counts as used, the view says so, and Unaccounted Space stays 0 everywhere else. *Reason:* a corrected number would look exact and be invented.
- **R112 Without administrator rights the parts that Windows tells anyone are shown, and the rest is named.** On the author's PC that was 36% of it (see below). The app does not ask for rights by itself (R35); "Restart as administrator" stands beside "Not explained". *Reason:* the most common start is without rights, and a third is much better than nothing.
- **R113 Alternate data streams are one line with a sum**, only after an MFT Scan. No file gets a different Allocated Size, and no list says which files have them. *Reason:* the spec counts the default stream only, as Explorer does. A Walk Scan would have to open every file to find them.
- **R114 The file table is shown without the small files stored inside it.** The Files tab already counts those (R7: their length rounded up to 8 bytes). *Reason:* otherwise about 100 MB on the author's PC would be counted twice.
- **R115 Restore points are a part only where the Scan did not see their files.** An MFT Scan lists them as files in `System Volume Information`, so there they are not Unaccounted Space, and a note says where they are. After a Walk Scan with administrator rights the size that Windows reports is a part. Without rights they are named as a reason under "Not explained". *Reason:* the same bytes must not be in two places.
- **R116 Reserved Storage counts only as far as it is still empty.** Its line is "Kept free for Windows updates". What updates have put into it are ordinary files, which the Scan finds.
- **R117 The only next steps are ones the app already has:** the Tunables System Restore and Reserved Storage in Clean up, "Restart as administrator", and "Show in Files". No advice about shrinking the file table or the change journal. *Reason:* neither gives back much, and deleting the journal hurts Windows Search and backup programs. Nothing gets ticked by following a link.
- **R118 A Snapshot also keeps the parts**, about 100 bytes, so that "What grew" can say which part of Unaccounted Space changed. This makes format version 2. Version 1 stays readable. An older Space Hunter does not list or thin version 2 files. *Reason:* "Unaccounted Space +6 GiB" is exactly the case where the user asks why, and it can't be worked out later.
- **R119 The explanation can be opened at any size**, not only above 1% of the used space, and it is proposed for 0.6.0. *Reason:* the 1% limit exists because today's text has nothing to say about a small amount.

## Global Constraints

- The core stays at Rust 1.85 (no let-chains) and builds on macOS and Linux. Adding up, sorting out and the format have no Windows code.
- `ScanResult::unaccounted` keeps its meaning and value. Snapshots, tests and examples rely on it.
- `Node` stays at or under 64 bytes: nothing is added per entry of the `Tree`.
- No file is opened, and no metafile is read except the MFT itself. Folders are opened as before.
- A question that Windows refuses gives a missing part, never a failed Scan, and never a 0.
- MFT data is untrusted: a damaged record must not panic, overflow, or claim more clusters than the Volume has.
- Network Volumes get no questions beyond today's: total and "Not explained" only.
- All texts in `strings.rs`, in the words of the glossary. No colours or font sizes outside `ui/theme.rs`.
- Tests change nothing on the PC. What needs rights or real disks runs in the `fixtures` job.

## Review Focus

1. **Counting twice.** Small files inside the MFT, WOF streams, restore points, several records of one file. → Task 1 `small_files_are_not_counted_twice`; Task 2 `wof_stream_is_no_extra_stream`, `an_extension_record_counts_once`; Task 4 `restore_points_are_files_after_an_mft_scan`.
2. **Sums that don't add up.** → Task 1 `parts_and_rest_are_the_total` on random numbers, `too_much_is_a_minus_not_a_cut`.
3. **A number that looks surer than it is.** → Task 1 `unknown_is_missing_not_zero`; Task 5 `estimates_say_so`.
4. **Special metafiles.** `$BadClus` claims the size of the whole Volume, and `$UsnJrnl` is mostly holes. → Task 2 `holes_take_no_space`, `bad_clusters_count_only_when_there_are_some`.
5. **A slower Scan.** → Task 3 targets, measured before and after.
6. **Damaged or hostile records.** → Task 2 `a_run_past_the_end_is_not_counted`, `random_records_do_not_panic`.

---

## How it works today

- `scan()` works out `unaccounted(volume.used_bytes(), tree root's Allocated Size)`, which stops at 0. The app reads the free space afresh just before the Scan (`Session::begin_scan`).
- **MFT Scan** reads every record and throws away: all records below 16 (`FIRST_USER_RECORD`) except that 5 is the root; everything below `$Extend` (`push_excluded_dir`); named `$DATA` streams other than `WofCompressedData`; and every non-resident attribute that isn't `$DATA`, which `parse_attribute` returns as `Attribute::Other`, folder indexes included. Records without a name are only counted in `Stats::nameless`.
- **Walk Scan** opens every folder and lists it, so it could ask for the size of the folder itself. It marks what it can't open with `ACCESS_DENIED`.
- **The app** (as of 0.5.0) shows the figure in two places: in `facts()` of `ui/volume.rs`, above every page but the Overview, and on the Overview in the legend of its bar (`ui/overview.rs`), whose hatched part opens the same text. Above 1% of the used space (`much` and `is_much_unaccounted`) it is a button with fixed sentences from `strings::about_unaccounted`, the number of denied folders, and the hint to restart as administrator.
- `pagefile.sys`, `swapfile.sys` and `hiberfil.sys` are files in the root. Both ways to scan count them, so they are never part of this.

## What was checked before planning (2026-12-24)

With throwaway programs outside the repository, using `space-hunter-core` as a library, on the author's PC, `C:`, Windows 11, **not** as administrator, debug build with optimisation 1. Walk Scan of 1.67 million entries and 241,491 folders, 123 of which could not be opened.

| Question | Answer |
|---|---|
| Does [`FSCTL_GET_NTFS_VOLUME_DATA`](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_get_ntfs_volume_data) work without rights? | Yes, on a handle to the root folder opened with access 0. On `\\.\C:` it failed with error 1 for access 0 and for `FILE_READ_ATTRIBUTES`, and worked with `FILE_TRAVERSE \| SYNCHRONIZE`. |
| And [`FSCTL_QUERY_USN_JOURNAL`](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_query_usn_journal)? | The same. The documentation asks for a volume handle, so the root folder is something that works, not something promised. |
| And [`GetDiskSpaceInformationW`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdiskspaceinformationw)? | Yes. Documented since build 17763, which is 1809, the oldest Windows we support. |
| What does "used" contain? | `UsedAllocationUnits` + `TotalReservedAllocationUnits` was exactly total minus available, to the cluster, and so what `VolumeInfo::used_bytes` says. NTFS' own `FreeClusters` was exactly available plus reserved. So space set aside counts as used although no file has it. |
| Can metafiles be asked for their size (`$MFT`, `$LogFile`, `$Bitmap`, `$Extend\$UsnJrnl:$J`)? | No: access denied. |
| Does a folder tell the size of its index? | Yes: `AllocationSize` in [`FILE_STANDARD_INFO`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_standard_info), always whole clusters, for all 241,375 folders that could be opened again. The page does not mention folders. |
| What does asking cost? | 16 µs per folder (50,341 folders), against 70 µs for opening it. Four single-threaded passes over all folders took 27 to 47 s, with and without asking; the difference was lost in the noise, because the PC was busy. |
| Can small files inside the MFT be told from the `Tree`? | Yes: Allocated Size is the Logical Size rounded up to 8, is no multiple of the cluster size, and fits into a record. 359,061 files, 99 MiB. "No multiple of the cluster size" alone is wrong: about 1,700 compressed and sparse files have such sizes too, 284 MiB in all. |
| How much changes during a Scan? | The used space grew by 776 MiB in the few minutes that the program ran, with other builds running. |

What the parts come to there:

| Part | Size | Sure? |
|---|---|---|
| Kept free for Windows updates (`VolumeStorageReserveAllocationUnits`) | 4.93 GiB | exact |
| Set aside by the file system (the rest of the reserved units) | 0.04 GiB | exact |
| File table (`MftValidDataLength` 3.46 GiB, less small files) | 3.37 GiB | at least |
| Folder indexes | 0.71 GiB | exact for opened folders |
| Change journal | 0.03 GiB | about |
| Cluster bitmap | 0.01 GiB | at least |
| **Not explained** | **16.39 GiB** | |
| **Unaccounted Space** | **25.49 GiB** | |

**Only read, not checked:**
- Deleted files that a program still has open are moved to `$Extend\$Deleted` since Windows 10 ([NTFS notes of the keramics project](https://keramics.github.io/ntfs.html)). The same page says that the run of `$BadClus:$Bad` is a hole without the sparse flag, and that the journal's `$J` is sparse. That is why Task 2 counts clusters in runs and never trusts a size in the header.
- The change journal can grow past `MaximumSize` and is cut later ([USN_JOURNAL_DATA_V0](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-usn_journal_data_v0)). On the author's PC it was 36 MiB with a maximum of 32.
- On exFAT the FAT lies outside the cluster heap, and only the heap is counted as the Volume's clusters. The allocation bitmap, the up-case table and all folders are inside ([exFAT specification](https://learn.microsoft.com/en-us/windows/win32/fileio/exfat-specification)). So the FAT itself is never part of Unaccounted Space.

**Unknown:** everything that needs administrator rights, above all how small the remainder is after an MFT Scan; what exFAT and FAT32 answer for folder sizes; Windows 10 1809; Volumes with quotas or in storage pools.

## Each candidate

| What | Source: MFT Scan | Source: Walk Scan on NTFS | Note |
|---|---|---|---|
| File table (`$MFT`, `$MFTMirr`) | runs, exact | `MftValidDataLength`, at least | less small files (R114) |
| Folder indexes (`$I30`) | runs, exact | `FILE_STANDARD_INFO`, exact for opened folders | very small ones are inside the MFT |
| Journals (`$LogFile`, `$UsnJrnl`) | runs, exact | `NextUsn − FirstUsn`, about; `$LogFile` unknown | |
| Other records (`$Bitmap`, `$Secure`, `$Extend`, bad clusters, large attribute lists) | runs, exact | bitmap worked out from the number of clusters, at least | |
| Alternate data streams | runs, exact | only known to be possible | R113 |
| Deleted, still open | files in `$Extend\$Deleted` and nameless records, exact | only known to be possible | goes away when the program closes them |
| Reserved Storage, still empty | `GetDiskSpaceInformationW`, exact | the same | R116 |
| Set aside by the file system | the same | the same | |
| Restore points, shadow copies | files in the `Tree` | with rights `Win32_ShadowStorage`, else only possible | R115 |
| Folders that can't be opened | none | number only | files, not a size |
| Changed during the Scan | free space before and after | the same | a note, not a part |
| Quota | `Actual…` against `Caller…` totals | the same | a note, not a part |
| exFAT, FAT32 | – | folders if they answer; exFAT bitmap worked out | |
| WOF, sparse, compressed files | in the `Tree` | in the `Tree` | |
| Pagefile, hibernation file | in the `Tree` | in the `Tree` | |

---

### Task 1: Parts that add up

**Files:**
- Create: `crates/space-hunter-core/src/scan/breakdown.rs`
- Modify: `crates/space-hunter-core/src/scan/mod.rs` (module and re-exports)

**Interfaces:**
- Produces (all new, pure):
  ```rust
  pub enum PartKind {
      FileTable, FolderIndexes, Journals, OtherRecords, ExtraStreams,
      DeletedOpen, UpdateReserve, SetAside, ShadowCopies,
  }
  pub enum Sureness { Exact, AtLeast, About }
  pub struct Part { pub kind: PartKind, pub bytes: u64, pub sureness: Sureness }

  pub struct Breakdown {
      pub parts: Vec<Part>,      // largest first
      pub total: i64,            // used space minus files; below 0 if the files are more
      pub rest: i64,             // total minus the parts; below 0 if they are more
      pub notes: Notes,
  }
  pub struct Notes {
      pub denied_folders: u64,
      pub damaged_records: u64,
      pub changed: Option<i64>,  // used space after the Scan minus before
      pub quota: bool,
  }
  impl Breakdown {
      pub fn part(&self, kind: PartKind) -> Option<Part>;
      pub fn with_shadow_copies(&self, allocated: u64) -> Breakdown;
  }

  pub(crate) struct Found { /* sums of either Scan, each Option<(u64, Sureness)> */ }
  pub(crate) struct SpaceFacts { /* what Windows says, in bytes, each an Option */ }
  pub(crate) fn explain(used: u64, tree: &Tree, found: &Found, facts: &SpaceFacts) -> Breakdown;
  pub(crate) fn small_files_in_table(tree: &Tree, cluster: u64, record: u64) -> u64;
  ```
- **Rules:**
  - `rest` is always `total` minus the sum of the parts, worked out with 128 bits.
  - `total.max(0)` equals `ScanResult::unaccounted`.
  - A part of 0 bytes is left out. A part that isn't known is not there either; the view names it as a possible reason.
  - The file table less small files stops at 0. After an MFT Scan the sum of small files comes from the records; after a Walk Scan from `small_files_in_table`. That skips `EXTRA_LINK`, `COMPRESSED` and `SPARSE` entries.
  - `with_shadow_copies` changes nothing if the part is already there.

- [x] **Step 1: Write the failing tests.** `parts_and_rest_are_the_total` (random numbers, `u64::MAX` too), `too_much_is_a_minus_not_a_cut`, `more_files_than_used_space` (total below 0, `unaccounted` 0), `small_files_are_not_counted_twice`, `compressed_and_sparse_files_are_not_small_files`, `a_further_link_is_not_counted_again`, `unknown_is_missing_not_zero`, `largest_first`, `shadow_copies_come_out_of_the_rest`, `shadow_copies_are_added_once`.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests** on every OS, clippy for x64 and ARM64.
- [x] **Step 5: Commit.** `git commit -m "feat(core): parts of Unaccounted Space that add up"`

---

### Task 2: What the MFT Scan throws away

**Files:**
- Modify: `crates/space-hunter-core/src/ntfs/{boot,attrs,runlist,mod}.rs`, `src/scan/mft/{records,pipeline}.rs`, `src/tree/builder.rs`

**Interfaces:**
- `BootSector` gets `total_sectors: u64` (offset 0x28). `Attribute` gets `Space { attr_type: u32, runs: Vec<Run> }` for every non-resident attribute that is `Other` today.
- New, pure: `pub(crate) fn clusters_in_use(runs: &[Run], total_clusters: u64) -> u64`: holes count nothing, and neither does a run that ends past the Volume.
- `Rec` gets `streams`, `index` and `other`, all in clusters, and `inside: u64`, the bytes of small files that the `Tree` counts. `merge` adds them up.
- `TreeBuilder::build_with_dropped(self) -> (Tree, Dropped)`; `build` calls it. `Dropped` has the folders below an excluded one, each with the topmost folder it is in, and the Allocated Size of the files below each of those.
- `mft_scan_with_stats` returns `(Tree, Stats, Found)`. The public `mft_scan` keeps its signature.
- **Notes:**
  - Every extent of an attribute counts, not only the one that starts at VCN 0, because each record holds only its own runs. Sizes of files in the `Tree` stay as they are.
  - Records 0 to 23 without the root (5) are sorted out by number: 0 and 1 file table, 2 `Journals`, the others `OtherRecords`. They have to go through `pending` like others: a fragmented `$MFT` has its runs in further records. The root's index belongs to `FolderIndexes`.
  - `$Extend` is record 11. `$UsnJrnl` is recognised by its name below it, `$Deleted` too, never by number: the page above gives different numbers for the same file. Everything else there is `OtherRecords`.
  - Records can arrive in any order, so it isn't known yet whether a stream belongs to something below `$Extend`. The `Assembler` keeps parent and clusters for the few records that have `streams` or `other`, and decides after the build with `Dropped`.
  - `WofCompressedData` of a file with the WOF tag is in the `Tree`; without the tag it is an ordinary extra stream (as the test `wof_stream_counts_only_for_the_wof_tag` has it).
  - Nameless records count as `DeletedOpen` with everything they hold. Whether that is right shows in Task 4; if not, they go to `OtherRecords`.
  - `Stats::bad + damaged` becomes `Notes::damaged_records`.

- [x] **Step 1: Write the failing tests** with `ntfs::test_support`. `boot_sector_knows_its_size`, `folder_index_is_counted`, `named_streams_are_counted` (on files and folders), `wof_stream_is_no_extra_stream`, `an_extension_record_counts_once`, `every_extent_counts`, `holes_take_no_space`, `bad_clusters_count_only_when_there_are_some`, `a_run_past_the_end_is_not_counted`, `journal_is_found_by_name`, `file_table_in_further_records`, `deleted_but_open_files_are_found`, `streams_below_extend_are_records_in_any_order`, `the_tree_stays_the_same` (same records, with and without the new sums), `random_records_do_not_panic`; in the builder `dropped_files_are_added_up_by_top_folder`, `a_dropped_hard_link_counts_once`.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests** on every OS.
- [x] **Step 5: Commit.** `git commit -m "feat(core): the MFT Scan adds up metafiles, indexes and streams"`

---

### Task 3: What anyone may ask, and the Walk Scan

**Files:**
- Create: `crates/space-hunter-core/src/scan/space_facts.rs` (Windows)
- Modify: `src/scan/{mod,walk}.rs`, `crates/space-hunter-core/examples/scan.rs`, `crates/space-hunter-app/src/session/testing.rs`

**Interfaces:**
- `ScanResult` gets `pub breakdown: Breakdown`.
- `pub(crate) fn space_facts(volume: &VolumeInfo) -> SpaceFacts`: opens the root with `fs::open_dir(.., 0)` and makes the three calls from the table above. Each may fail on its own.
- `pub(crate) fn walk_scan_with_stats(root, folder_sizes: bool, progress, cancel) -> Result<(Tree, WalkStats), ScanError>`; the public `walk_scan` keeps its signature and asks for no folder sizes.
- **Notes:**
  - `scan` reads the facts right before the Scan, together with the free space being used, and the free space once more after it, for `Notes::changed`. The total stays the one from before.
  - `folder_sizes` is on for fixed and removable Volumes with NTFS, exFAT or FAT32, and off for network Volumes, where each question is a round trip.
  - A folder's index is asked with the handle that is already open, once, after listing. Folders that fail keep their `ACCESS_DENIED` and count no index.
  - `Notes::quota` is set when `CallerTotalAllocationUnits` differs from `ActualTotalAllocationUnits`. The parts are then still right, but the total may not be.
  - `NextUsn − FirstUsn` is rounded up to `AllocationDelta` and is "about". An error means that there is no journal, or that it isn't known; both give no part.
  - The example prints the parts, the remainder and the notes. It prints no names.

- [x] **Step 1: Write the failing tests.** Pure: `reserve_and_set_aside_are_apart`, `no_journal_is_no_part`, `quota_is_noticed`. On Windows, without rights: `facts_are_read_without_rights` (system Volume; what is there is plausible), `used_is_files_and_reserved` (`Used + TotalReserved` is total minus available, from one call), `folder_sizes_are_whole_clusters` (in a temporary folder with 2,000 files), `a_refused_question_does_not_fail_the_scan`, `network_volumes_are_not_asked`, `unaccounted_is_the_same_as_before`.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Measure the present Walk Scan** five times with the release example, before changing it.
- [x] **Step 4: Implement, and measure again.**
- [x] **Step 5: Run tests.**
- [x] **Step 6: Commit.** `git commit -m "feat(core): explain Unaccounted Space without administrator rights"`

**Targets:** the median of five Walk Scans grows by at most 5%, and the MFT Scan in the `fixtures` job by at most 5%; peak memory while scanning by at most 10 MB for 2 million entries. If asking every folder costs more, it is left out, and folder indexes become a possible reason.

---

### Task 4: On real disks

**Files:**
- Create: `crates/space-hunter-core/tests/unaccounted.rs`
- Modify: `.github/workflows/ci.yml` (the `fixtures` job, after `equivalence` and before `snapshot`)

- **Notes:**
  - The tests are `#[ignore]`d and use the disks of `cargo xtask fixtures create`. They make their own folder, remove it again, and flush the Volume as `equivalence.rs` does.
  - They make: a file with a 1 MiB extra stream, a folder with one, a folder with 5,000 long names, and a file that is deleted with `FILE_DISPOSITION_POSIX_SEMANTICS` while it stays open.
  - Restore points: the fixture disk is smaller than the 320 MB that Windows needs for them. The check uses the runner's system Volume, with whatever shadow storage it has, and only reads. If there is none, the test says so and passes; the log has to be looked at.
  - The first run prints every part. The limit for the remainder is set from that, not guessed here.

- [x] **Step 1: Write the tests.** `an_mft_scan_leaves_almost_nothing` (NTFS disk), `extra_streams_are_measured`, `an_open_deleted_file_is_named`, `both_ways_agree` (indexes and reserve the same; the Walk Scan's file table at most the MFT Scan's), `exfat_folders_answer_or_are_missing`, `restore_points_are_files_after_an_mft_scan` (the files in `System Volume Information` are at least `AllocatedSpace`).
- [x] **Step 2: Run them in CI**, and write the figures into this plan, those of the runner's system Volume included (the scan example prints them).
- [x] **Step 3: Correct the plan** where a figure disagrees: `$Deleted`, nameless records, exFAT.
- [x] **Step 4: Commit.** `git commit -m "test(core): Unaccounted Space on real disks"`

**Target:** after an MFT Scan the remainder is under 1% of the used space on the runner's system Volume. If not, the reason is looked for before any drawing starts.

---

### Task 5: The view

**Files:**
- Create: `crates/space-hunter-app/src/ui/unaccounted.rs`
- Modify: `src/ui/{mod,volume,overview,types}.rs`, `src/session/testing.rs`, `src/strings.rs`

```
Unaccounted Space                                                25.5 GiB
Windows counts this as used, but it is in no file that the Scan found.

Kept free for Windows updates               4.9 GiB   [Show in Clean up]
File table                         at least 3.4 GiB
Folder indexes                              0.7 GiB
Set aside by the file system               44.0 MiB
Change journal                        about 40.0 MiB
Other file system records          at least 11.0 MiB
----------------------------------------------------
Not explained                              16.4 GiB   [Restart as administrator]
  It can be: restore points, files in 123 folders that could not be opened,
  extra data streams, deleted files that are still open.
The used space grew by 0.8 GiB during the Scan, so the figures can be off by that.
```
*(Made up from the figures above.)*

- **Where it is:** a page of the scanned Volume with a way back in its heading, not in the sidebar (UI revamp plan). It opens from the figure in `facts()`, and from the legend and the hatched part of the Overview's bar. The 1% limit goes in both files (R119).
- **Notes:**
  - Each part has one sentence on what it is, as a tooltip and for screen readers. A row is read as "File table, at least 3.4 GiB".
  - "Not explained" lists only reasons that are possible: no denied folders if there are none, no extra streams after an MFT Scan, damaged records only if there were some.
  - Reasons are worded as possibilities. After an MFT Scan with restore points a note says how large `System Volume Information` is, with "Show in Files" (`VolumeView::show_in_files`).
  - "Show in Clean up" uses `set_place(Place::Cleanup, ..)` and selects the Tunable's row. Its Risk Level is opened first, and since 0.5.0 the heading it may stand under (`Row::Part`), because `select` finds only rows that are listed. It ticks nothing. It isn't there when the Tunable isn't listed for this Volume.
  - After a Walk Scan as administrator, opening the view reads the settings (`Session::read_settings`), unless Clean up already did, and adds `ShadowFacts::allocated` with `with_shadow_copies` if `on_same_volume`. WMI can be slow, so the view is there at once and the part follows. A failure leaves it as a possible reason.
  - `strings::about_unaccounted` goes; nothing it says may be lost.
  - A Scan that is out of date shows its parts under the notice that is there today.

- [x] **Step 1: Write the failing tests.** `rows_add_up_to_the_figure`, `estimates_say_so`, `too_much_has_a_minus_and_a_reason`, `only_possible_reasons_are_named`, `denied_folders_are_counted` and `administrators_are_not_told_to_restart` (both exist in `ui/types.rs` and move here), `opens_at_any_size`, `reserve_leads_to_its_setting_and_ticks_nothing`, `the_setting_is_found_under_a_closed_heading`, `restore_points_follow_later`, `restore_points_lead_to_files_after_an_mft_scan`, `a_change_during_the_scan_is_named`, `network_volume_has_one_line`, `reachable_by_keyboard`.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests, then the real window** with made-up data: light and dark, narrow and wide.
- [x] **Step 5: Measure** the `.exe` and the start. Before this plan they are 19.1 MB of at most 20 and 384 ms of at most 400, and Export still follows.
- [x] **Step 6: Commit.** `git commit -m "feat(app): what Unaccounted Space consists of"`

---

### Task 6: Snapshots and "What grew"

**Files:**
- Modify: `crates/space-hunter-core/src/snapshot/{mod,format}.rs`, `crates/space-hunter-app/src/ui/growth.rs`, `src/strings.rs`

- **Notes:**
  - `SnapshotInfo` gets `parts: Vec<Part>`, empty for version 1. `VERSION` becomes 2; `read_header` takes 1 and 2, and `parse_header` is told which. Kinds and sureness are written as numbers. An unknown kind is `Damaged`, at most 32 parts are read.
  - The parts are those of the Scan. Restore points that WMI adds later aren't in them, because the Snapshot is saved right after the Scan.
  - "What grew" keeps its line "Unaccounted Space +1.3 GiB". It becomes a button that lists the change of each part, and that of "Not explained", if both Scans were made the same way and both have parts. A part that only one side has is "not compared", not growth (R60).
  - Any other plan that changes the Snapshot format before this one has to share version 2.

- [x] **Step 1: Write the failing tests.** `version_1_is_still_read` (bytes kept in the test), `parts_round_trip`, `an_unknown_part_is_damaged`, `many_parts_are_refused`; in the app `changes_of_parts_add_up`, `a_part_on_one_side_is_not_growth`, `an_old_snapshot_shows_the_sum_only`. The present tests `every_cut_is_refused` and `every_flipped_byte_is_refused_or_harmless` run for both versions.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests.**
- [x] **Step 5: Commit.** `git commit -m "feat: which part of Unaccounted Space grew"`

---

### Task 7: Once for real, and the documents

**Files:**
- Modify: `GLOSSARY.md`, the spec, `README.md`, `CHANGELOG.md`, `docs/roadmap.md`

- [ ] **Step 1: Scan the author's PC** with and without administrator rights; the owner starts the first. Compare the MFT Scan with `fsutil volume allocationreport C:`, which [reports how storage is used](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/fsutil-volume) and needs rights. Write down the remainder.
- [ ] **Step 2: Try** an exFAT stick, a network drive, Windows 10 1809 if there is one, and a Volume on which Reserved Storage is off.
- [x] **Step 3: Update the documents.** Glossary: Unaccounted Space is "the part of a Volume's used space that no file in the Scan explains", with its parts, and restore points only where the Scan did not see them. Spec: R110 to R119. Roadmap: strike the follow-up of Plan 1.
- [x] **Step 4: Commit.** `git commit -m "docs: what Unaccounted Space consists of"`

**As built, 2026-12-26:**

| | Target | Measured |
|---|---|---|
| Not explained after an MFT Scan, NTFS test disk | < 1% of the used space | 0 bytes |
| Not explained after an MFT Scan, `C:` of the CI runner (131.6 GB used, 2.1 GB unaccounted) | < 1% of the used space | 0 bytes |
| Walk Scan, 1.6 million entries, median of 5 | at most 5% slower | 4.67 s instead of 4.56 s (+2.4%) |
| Start, made-up drives, median of 7 | < 400 ms | 351 ms (an older build in the same run: 355 ms) |
| `.exe`, x64 | < 20 MB | 19.2 MB |

On the author's PC, without administrator rights, 23.3 of 32.3 GiB stay "Not explained".

What differs from the plan:

- What the folder `$Extend\$Deleted` takes for itself is in "Other file system records". Only the files in it are deleted files. On the test disk "Deleted, still open" is exactly the file that the test deletes.
- After an MFT Scan, "Not explained" names files that changed while the Scan ran as its reason, if no other is left.
- The sidebar marks the page that the view was opened from, and Alt+Left and "Back" lead there.
- The buttons stand before the figures, so that the figures are in one column.
- A screen reader takes the text of a label from its value. That was missing for free space in the bar of the Overview, too.

Not tested: restore points on a real disk, because the runner has no shadow storage; the time an MFT Scan takes compared with before; a Volume with Reserved Storage off.

## Order

1, then 2 and 3 in either order, then 4, 5, 6, 7. Task 4 comes before the view on purpose: nobody has yet seen how much an MFT Scan leaves unexplained. Task 6 can be dropped without touching the others, if R118 is refused.

## Done when

- CI passes for x64 and ARM64 and the `fixtures` job, and the core builds and tests on macOS or Linux.
- Parts and remainder equal the total in every test, and on the author's PC.
- The targets of Tasks 3 and 4 are met, or the figures are recorded with the reason.
- The owner has seen what is in the Unaccounted Space of their own PC, with and without administrator rights.

## Not in this plan

Which files have extra streams; Unaccounted Space in the treemap; changing the size of the change journal or the file table; asking for administrator rights to fill a gap; dividing "Not explained" by guesses; quota-aware totals in `VolumeInfo` (a separate follow-up in the roadmap); shadow copies of another Volume that are stored on this one.

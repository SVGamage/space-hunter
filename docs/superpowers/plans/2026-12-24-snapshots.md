# Snapshots Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** After a Scan, the user sees what grew on the Volume since an earlier one: which folders and large files, by how much, and what is gone. They don't have to prepare anything for that.

**Architecture:** A new module `snapshot` in `space-hunter-core` writes a small file after each Scan (folders and large files only), keeps a handful of them per Volume, and compares one with the current `Tree`. Format, thinning and comparison are pure and run on every OS; only the file access is Windows code. The app gets a job that saves, a job that compares, and a fourth tab, "What grew".

**Tech Stack:** Rust as before. `miniz_oxide` 0.8 (pure Rust) becomes a direct dependency of the core; the app already contains it through GPUI, so nothing new gets into the `.exe`.

**Spec:** [docs/superpowers/specs/2026-12-18-space-hunter-design.md](../specs/2026-12-18-space-hunter-design.md), section "Scanning". Terms: [GLOSSARY.md](../../../GLOSSARY.md), "Over time".

> **Built after the [UI redesign](2026-12-24-ui-redesign.md)** (decided 2026-12-24). Tasks 5 to 7 then build on its frame: the tab goes into the new tab bar, "What grew" uses the shared parts (`ui/parts.rs`) and the treemap is beside the table, not below it. Read that plan's Tasks 2, 4, 6 and 8 first, and check the file lists here against the code.

## Rulings (confirmed 2026-12-24)

Product calls the spec left open. All were accepted as written on 2026-12-24 and are recorded in the spec.

- **R54 Snapshots are saved by themselves**, after every finished Scan of a fixed or removable Volume. Nobody knows today that they will want to compare in a month. Network Volumes are left out. Nothing is saved when the Volume that would hold the file has less than 1 GiB free. `[snapshots] save = false` in `space-hunter.toml` turns saving off.
- **R55 A Snapshot holds every folder, and files from 1 MiB.** That is 3.5 MB instead of about 20 MB on a drive with 1.6 million entries, and those files hold 87% of the space. Folder totals are exact, so growth from many small files still shows up at their folder. The price: a file that was under 1 MiB before can't be told from one that didn't exist, and the app says "New, or was under 1 MiB".
- **R56 At most six are kept per Volume:** the newest, and the oldest one in each of these ages: under a day, a week, a month, three months, a year. Anything older than a year goes. So there is always something recent and something old to compare with, for about 20 MB per Volume.
- **R57 They are kept in `%LOCALAPPDATA%\SpaceHunter\Snapshots`**, also for a portable install, so that runs with and without administrator rights find the same ones. Not in `%APPDATA%`, which some companies copy between PCs. The folder is a Protected Path.
- **R58 A Snapshot lists names of folders and files**, and one made as administrator also lists those of other users of the PC. It stays in the user's own profile and never leaves the PC (ADR 0003). The README and the settings page say what is kept and where, and the page has "Delete all Snapshots…". That deletes only the app's own files, after a question, and is no Cleanup Action.
- **R59 A Volume is recognised by its serial number and file system**, not by its letter. A formatted Volume starts anew. A Volume without a serial number gets no Snapshots.
- **R60 What can't be compared is not called growth.** A folder that either Scan couldn't open is left out of the change, all the way up, and the amount is shown on its own. Otherwise the first Scan as administrator would "find" gigabytes of growth that were there all along.
- **R61 The fourth tab is "What grew".** It compares with the newest Snapshot that is at least 20 hours old, else with the oldest there is; a menu offers the others. Growth comes first, then what shrank or is gone. "Show in Files" leads to an entry; nothing can be put into the Cleanup Plan from here, so there stays one way to do that.
- **R62 Not in this version:** recognising moved or renamed folders (they appear once as gone and once as new), comparing two Snapshots with each other, charts over time, keeping a Snapshot forever, exporting.
- **R63 It is released as 0.3.0.** *(Was 0.2.0, as a pre-release; changed by the owner on 2026-12-24, when the redesign got 0.2.0.)* "v1.1" is only this plan's old name. The checks by hand that 0.1.0 went out without (R53) come before that release, because they concern deleting files.

## Global Constraints

- Core stays at Rust 1.85 (no let-chains) and builds on macOS and Linux. Comparison, thinning and the format have no Windows code.
- No new crate in the finished app: `cargo xtask licenses` changes nothing, and `cargo xtask audit` keeps passing.
- A Snapshot file is untrusted input: any program of the user can change it, and the app may read it as administrator. Reading one never panics, never allocates more than the limits below, and never recurses.
- Failing to save, read or delete a Snapshot never spoils a Scan. The user sees one line about it.
- All texts in `strings.rs`, in the words of the glossary. No drawing code reads files.
- Tests write to a temporary folder, never to the real Snapshot folder.

## Review Focus

1. **False growth.** Folders one Scan couldn't open, further hard links, a Walk Scan against an MFT Scan. → Task 3 `denied_folder_is_not_growth`, `extra_links_count_nothing`; Task 4 `walk_against_mft_shows_no_change`.
2. **Sums that don't add up.** → Task 3 `changes_add_up`, on random trees.
3. **A damaged or hostile file.** → Task 1 `every_cut_is_refused`, `every_flipped_byte_is_refused_or_harmless`, `a_small_file_cannot_ask_for_much_memory`.
4. **Deleting the wrong file** while thinning, with administrator rights, in a folder the user controls. → Task 2 `only_own_files_are_deleted`, `a_folder_that_is_a_link_is_refused`.
5. **Losing the old one.** Repeated Scans in one afternoon must not push out the Snapshot from last month. → Task 2 `many_scans_in_a_day_keep_the_old_ones`.
6. **Holding a big Tree too long**, so that "Scan again" needs twice the memory. → Task 5 `scan_again_does_not_wait_for_a_snapshot`.

---

## What was checked before planning (2026-12-24)

With a throwaway program outside the repository, on the author's PC, `C:`, not as administrator: 1,636,233 entries, 18.6 s for the Walk Scan, 157 MB in memory.

| What is saved | Entries | Packed | Packing |
|---|---|---|---|
| Folders only | 236,511 | 3.3 MB | 0.06 s |
| **Folders, and files from 1 MiB** | **260,498** | **3.7 MB; 3.5 MB without Logical Size and dates** | **0.07 s** |
| Folders, and files from 64 KiB | 383,140 | 5.7 MB | 0.1 s |
| Everything | 1,636,232 | 20.4 MB | 0.3 s |

| Question | Answer |
|---|---|
| How much space do large files hold? | From 64 KiB 96.7%, from 1 MiB 87.4%, from 10 MiB 68.3%, from 100 MiB 47.1%. |
| How long does comparing take? | 0.3 s for all 1.6 million entries on both sides, with a hash map per folder. |
| How much changes by itself? | Two Scans right after each other: 62 entries differed, 3 were new, 1 was gone. |
| Folders that couldn't be opened | 122 without administrator rights. This is why R60 is needed. |
| Does `miniz_oxide` do what we need? | Yes: `decompress_to_vec_zlib_with_limit` refused output over the limit, and a flipped bit through its checksum. Version 0.8.9 is already in the app's tree. |
| **A trap** | `Tree::sizes` gives a further hard link (`EXTRA_LINK`) its full size, although no total counts it. Adding up files without skipping them gave 102.5% of the drive. |

Not checked: an MFT Scan against a Walk Scan on a real drive, a Volume with 10 million entries, and hard links that change which path is counted (see Task 3).

---

### Task 1: The Snapshot and its file

**Files:**
- Create: `crates/space-hunter-core/src/snapshot/mod.rs`, `crates/space-hunter-core/src/snapshot/format.rs`
- Modify: `crates/space-hunter-core/Cargo.toml`, `src/lib.rs`, `src/volume.rs`

**Interfaces:**
- Produces:
  ```rust
  pub const LARGE_FILE: u64 = 1 << 20;

  pub struct SnapshotInfo {
      pub volume: VolumeId,
      pub root: String, pub label: String,       // as they were then
      pub taken: i64,                            // FILETIME, end of the Scan
      pub method: ScanMethod,
      pub used_bytes: u64, pub total_bytes: u64,
      pub allocated: u64, pub unaccounted: u64,
  }
  pub struct VolumeId { pub serial: u32, pub file_system: String }

  pub struct Snapshot { pub info: SnapshotInfo, /* entries and names, packed */ }
  impl Snapshot {
      pub fn of(tree: &Tree, info: SnapshotInfo) -> Self;
      pub fn write(&self, to: &mut impl Write) -> io::Result<()>;
      pub fn read(bytes: &[u8]) -> Result<Self, SnapshotError>;
  }
  pub fn read_info(from: &mut impl Read) -> Result<SnapshotInfo, SnapshotError>; // for lists
  pub enum SnapshotError { NotASnapshot, NewerVersion(u16), Damaged, TooBig, Io(io::Error) }
  ```
- **Notes:**
  - `VolumeInfo` gets `serial: Option<u32>`. `GetVolumeInformationW` is already called and gives it; the argument is null today. 0 becomes `None`.
  - A `Snapshot` can't be a `Tree`: `TreeBuilder` adds up folders from their files, and the small files are missing here. It has its own flat arrays: per entry name, Allocated Size, folder or file, `ACCESS_DENIED`, `EXTRA_LINK`, first child and number of children.
  - Further hard links (`EXTRA_LINK`) from 1 MiB are kept with their flag and a size of 0. Task 3 needs them to tell a moved link from a new file.
  - File: magic, version, length of the header, header, then one zlib stream. The stream starts with a copy of the header, so its checksum covers that too. Entries follow breadth-first, as in `Tree`: per folder the number of children, per child the name in UTF-16, size and flags. Numbers are LEB128.
  - Names are kept as UTF-16, not as text, because NTFS allows names that aren't valid Unicode.
  - Limits when reading: the file 256 MB, unpacked 1 GiB and never more than the header says, a name 32,767 units. Memory grows with what was really read, not with a number in the file.

- [ ] **Step 1: Write the failing tests.** `round_trip_keeps_folders_and_large_files`, `folder_totals_include_small_files`, `extra_links_are_kept_without_a_size`, `odd_names_survive` (unpaired surrogates, 255 units), `empty_volume_round_trips`, `random_trees_round_trip`, `every_cut_is_refused`, `every_flipped_byte_is_refused_or_harmless`, `a_small_file_cannot_ask_for_much_memory`, `newer_version_says_so`, `info_is_read_without_the_body`; on Windows `volumes_have_a_serial_number`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.** `miniz_oxide = "0.8"`, level 1.
- [ ] **Step 4: Run tests**, clippy for x64 and ARM64, `cargo xtask licenses` (no change).
- [ ] **Step 5: Commit.** `git commit -m "feat(core): Snapshot and its file format"`

---

### Task 2: Keeping Snapshots

**Files:**
- Create: `crates/space-hunter-core/src/snapshot/store.rs`, `crates/space-hunter-core/src/snapshot/thin.rs`
- Modify: `crates/space-hunter-core/src/config.rs`, `src/cleanup/env.rs`

**Interfaces:**
- Produces:
  ```rust
  pub fn snapshot_dir() -> io::Result<PathBuf>;            // config.rs, beside revert_path
  pub struct Saved { pub file: PathBuf, pub bytes: u64, pub info: SnapshotInfo }
  pub struct Store { /* folder */ }
  impl Store {
      pub fn open(dir: &Path) -> io::Result<Self>;
      pub fn list(&self) -> io::Result<Vec<Saved>>;         // newest first; unreadable ones left out
      pub fn load(&self, saved: &Saved) -> Result<Snapshot, SnapshotError>;
      pub fn save(&self, snapshot: &Snapshot) -> Result<(), SaveError>; // then thins that Volume
      pub fn delete_all(&self) -> io::Result<Deleted>;
  }
  pub enum SaveError { LittleSpace, Io(io::Error) }
  pub fn to_drop(taken: &[i64], now: i64) -> Vec<usize>;    // thin.rs, pure
  ```
- **Notes:**
  - File name: serial number in hex, a dash, the time in UTC to the millisecond, `.snapshot`. The name only makes a file a candidate; what counts is the header.
  - Write as `save_reverts` does: a new `.tmp` file with the process id, `sync_all`, rename. Leftover `.tmp` files older than a day are removed on the next save.
  - R56 as code: sort by age, always keep the newest, then the oldest in each of the ranges 0–1, 1–7, 7–30, 30–90 and 90–365 days. Keeping the *oldest* of each range is what lets one grow old: it moves on into the next range, and is dropped there only if an older one already holds the place.
  - A time in the future (the clock was changed) counts as age 0. It must not push others out.
  - Thinning deletes only regular files directly in the folder whose name fits and whose header names this Volume. `delete_all` takes every file whose name fits, readable or not. Neither follows a link; the folder is held with `fs::pin_dir` while files are written or deleted, and refused if it is a junction or symbolic link.
  - `add_app_files` also gets this folder. It has to work before the folder exists, or the first Cleanup Plan would be built without the protection.
  - Files of a newer version are listed nowhere and never thinned, so going back to an older app loses nothing.
  - `[snapshots] save` in `parse_config`, and in `CONFIG_TEMPLATE` as a comment.
  - For agents: programs started from the Claude desktop app see a private copy of new folders under `%LOCALAPPDATA%`. Look at the real folder from a normal terminal.

- [ ] **Step 1: Write the failing tests.** Thinning: `newest_is_always_kept`, `at_most_six_are_kept`, `many_scans_in_a_day_keep_the_old_ones`, `daily_scans_for_a_year_always_leave_an_old_one` (simulated, checked after every day), `older_than_a_year_goes`, `future_times_push_nothing_out`. Store: `save_then_list_then_load`, `volumes_are_kept_apart`, `little_space_saves_nothing`, `a_damaged_file_is_not_listed`, `only_own_files_are_deleted`, `a_folder_that_is_a_link_is_refused`, `a_failed_save_leaves_the_old_ones`. Others: `snapshot_folder_is_protected_before_it_exists`, `config_can_turn_saving_off`, `wrong_snapshot_key_is_a_problem_with_a_line`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run tests.** Thinning on every OS, the store on Windows.
- [ ] **Step 5: Commit.** `git commit -m "feat(core): save and thin Snapshots"`

---

### Task 3: What grew

**Files:**
- Create: `crates/space-hunter-core/src/snapshot/compare.rs`

**Interfaces:**
- Produces:
  ```rust
  pub fn compare(before: &Snapshot, now: &Tree, cancel: &CancelToken) -> Option<Comparison>;

  pub struct Comparison { /* flat, children together, biggest growth first */ }
  pub struct ChangeId(u32);
  pub struct Change {
      pub node: Option<NodeId>,       // None: gone
      pub kind: NodeKind,
      pub state: ChangeState,
      pub before: u64, pub now: u64,
      pub change: i64,                // without what can't be compared
      pub not_compared: u64,          // in or below it, the larger of before and now
  }
  pub enum ChangeState { Changed, New, NewOrWasSmall, Gone, LinkMoved, NotCompared }
  impl Comparison {
      pub fn root(&self) -> ChangeId;
      pub fn get(&self, id: ChangeId) -> Change;
      pub fn children(&self, id: ChangeId) -> impl ExactSizeIterator<Item = ChangeId>;
      pub fn rest(&self, id: ChangeId) -> i64;       // changes too small to be listed
      pub fn name(&self, id: ChangeId) -> &[u16];
      pub fn main_growth(&self) -> Vec<ChangeId>;    // folders to open at first
  }
  ```
- **Rules:**
  - Folders are matched by name inside their folder: first exactly, then without regard to case. A file that became a folder is one gone and one new.
  - An entry is listed when its change is at least 1 MiB either way, or when something below it is listed. So something moved within a folder is visible although the folder's total stayed the same. Everything else is in `rest`.
  - For every folder, `change` is the sum of its children's changes plus `rest`.
  - R60: a folder with `ACCESS_DENIED` before or now is `NotCompared` with a change of 0, and what it holds is taken out of the change of every folder above it. If nothing is in it on both sides, it isn't listed.
  - A file from 1 MiB that the Snapshot doesn't have is `New` if its folder is new, and `NewOrWasSmall` otherwise, with its whole size as the change; `rest` evens that out, so it can be off by the same few hundred KiB. The other way round there is no doubt: the current `Tree` has every file, so a file that shrank below 1 MiB is `Changed` with its exact size.
  - Further hard links (`EXTRA_LINK`) count as 0, and aren't listed as long as they stay that. When the counted path of a file is deleted, another path is counted from then on. That one is `LinkMoved` ("Another path of this file was counted before"), and its size does count as a change of its folder: only then do the two cancel out further up, which is right, because nothing was freed.
  - Known gap: when the counted path is in a folder that only one of the Scans could open, the two don't cancel out. Task 4 measures how much that is.
  - `main_growth`: from the root, follow the child with the largest growth as long as it holds at least half of its folder's growth.
  - No recursion: paths can be thousands of folders deep.

- [ ] **Step 1: Write the failing tests.** `same_tree_has_no_changes`, `growth_reaches_every_folder_above`, `new_and_gone_folders`, `small_files_show_at_their_folder`, `a_file_that_shrank_below_the_limit_is_exact`, `new_or_was_small_only_where_it_is_unknown`, `moved_inside_a_folder_is_visible`, `case_changes_are_no_change`, `two_names_that_differ_in_case_only`, `file_became_folder`, `denied_folder_is_not_growth` (before, now, both, nested), `extra_links_count_nothing`, `deleting_the_counted_link_frees_nothing`, `changes_add_up` and `backwards_is_the_negative` on random trees, `main_growth_stops_where_it_splits`, `deep_tree_does_not_overflow`, `cancel_stops_it`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run tests** on every OS.
- [ ] **Step 5: Commit.** `git commit -m "feat(core): compare a Scan with a Snapshot"`

---

### Task 4: On real Volumes

**Files:**
- Create: `crates/space-hunter-core/examples/snapshot.rs`, `crates/space-hunter-core/tests/snapshot.rs`, `crates/space-hunter-core/benches/snapshot.rs`
- Modify: `.github/workflows/ci.yml` (the `fixtures` job), `crates/space-hunter-core/Cargo.toml`

**Interfaces:**
- `cargo run --release --example snapshot -- C: --dir <folder>`: scans, compares with what is in the folder, prints totals and the largest changes, and saves. Without `--dir` it saves nothing.
- **Notes:**
  - The fixture test uses the small NTFS and exFAT disks that `equivalence.rs` uses: scan, save, change known files, scan, compare. It is `#[ignore]`d and runs in CI only, after `equivalence` and before `cleanup`, and works in a folder of its own that it removes again, so the other tests find what they expect.
  - `walk_against_mft_shows_no_change` is the most important one here: a Snapshot from one method against a Scan with the other.
  - Benchmarks on a synthetic Volume with 2 million entries: making and packing a Snapshot, unpacking, comparing.

- [ ] **Step 1: Write the failing tests.** `known_changes_are_found`, `walk_against_mft_shows_no_change`, `exfat_is_recognised_again`, `formatted_volume_starts_anew`.
- [ ] **Step 2: Implement the example and the benchmarks.**
- [ ] **Step 3: Run the example** on the author's PC twice, not as administrator, and write down times and sizes. Then as administrator, if the owner starts it, against the first one: how much is "not compared", how much is due to hard links (Task 3, "Known gap"), and does the rest look believable?
- [ ] **Step 4: Commit.** `git commit -m "test(core): Snapshots on real Volumes"`

**Targets:** making and saving under 1 s in the background, comparing under 0.5 s, both for 2 million entries; a loaded Snapshot under 40 MB in memory.

---

### Task 5: Saving and comparing in the app

**Files:**
- Create: `crates/space-hunter-app/src/session/snapshots.rs`
- Modify: `src/session/{mod,jobs,testing}.rs`, `src/strings.rs`

**Interfaces:**
- `System` gets `snapshots: Arc<dyn Snapshots + Send + Sync>` with `list`, `load`, `save` and `delete_all`; `Fake` keeps them in memory.
- `Scanned` gets `taken: i64`. `Slot` gets `Snapshots`, `SaveSnapshot(root)` and `Compare(root)`.
- **Notes:**
  - A finished Scan starts `SaveSnapshot`, if the config allows it and the Volume qualifies (R54, R59). The settings file has to be read before the first save, or `save = false` would be ignored once. If it can't be read, or has a problem in `[snapshots]`, nothing is saved.
  - The Snapshot of the Scan on screen is never offered for comparing with itself: only those with an earlier `taken` are.
  - Making the Snapshot needs the Tree, writing it doesn't. The job lets go of the Tree in between. "Scan again" and closing the window don't wait for it.
  - The comparison starts when the tab is opened, not before. It belongs to a `Scanned`, and is dropped with it.
  - After a cleanup, "Scan again" is offered as before (R41), and the tab then shows what the cleanup freed.

- [ ] **Step 1: Write the failing tests.** `a_scan_is_saved_once`, `cancelled_and_failed_scans_are_not`, `network_volumes_are_not`, `saving_waits_for_the_settings_file`, `save_false_saves_nothing`, `a_failed_save_leaves_the_scan_ready`, `scan_again_does_not_wait_for_a_snapshot`, `compares_with_the_right_one` (20 hours, else the oldest), `never_with_itself`, `choosing_another_replaces_the_comparison`, `late_comparisons_are_dropped`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run tests.**
- [ ] **Step 5: Commit.** `git commit -m "feat(app): save a Snapshot after each Scan"`

---

### Task 6: The tab "What grew"

**Files:**
- Create: `crates/space-hunter-app/src/ui/growth.rs`
- Modify: `crates/space-hunter-core/src/view/{rows,format}.rs`, `src/ui/{mod,volume}.rs`, `src/strings.rs`

```
[Files] [Types] [What grew] [Clean up]
Compared with  [ 3 Dec 2026, 21:14  v ]        +18.2 GiB in 21 days
Files +16.9 GiB · Unaccounted Space +1.3 GiB · 4.1 GiB not compared (?)
┌──────────────────────────┬────────────┬───────────┬───────────┬──────────────────┐
│ Name                     │ Change   v │ Now       │ Before    │ Note             │
│ v Users                  │ +14.0 GiB  │ 165.0 GiB │ 151.0 GiB │                  │
│   v Sam                  │ +14.0 GiB  │ 165.0 GiB │ 151.0 GiB │                  │
│     > Videos             │ +12.5 GiB  │  75.0 GiB │  62.5 GiB │                  │
│       Smaller changes    │  +0.3 GiB  │           │           │                  │
│ > Windows.old            │  -9.8 GiB  │           │   9.8 GiB │ Gone             │
└──────────────────────────┴────────────┴───────────┴───────────┴──────────────────┘
```

**Interfaces:**
- `view::rows::Rows` works on a small trait instead of on `Tree`, so both tables share it. Its present tests stay as they are and pass.
- `format::change(i64) -> String`: "+1.2 GiB", "−340 MiB", "0 B", with a real minus sign.
- **Notes:**
  - It opens with `main_growth` unfolded and the last of them selected, so the answer is on screen without a click.
  - Growth and shrinking differ by sign and word, never by colour alone.
  - Texts for: no Snapshot yet ("This was the first Scan. After the next one, you'll see here what grew."), saving is off, network Volume, only small changes, comparing failed, the Snapshot was made with the other scan method.
  - "Show in Files" (menu and Enter) selects the entry in the Files tab. It is off for what is gone. The treemap stays below the Files and Types tabs only.
  - Screen readers hear a cell as "Change: plus 12.5 GiB".
  - Unaccounted Space is compared as a whole. Between two scan methods it isn't shown, because it differs by itself.

- [ ] **Step 1: Write the failing tests.** `growth_is_unfolded_at_first`, `gone_entries_have_no_way_to_files`, `show_in_files_selects_it`, `menu_offers_earlier_ones_only`, `each_empty_state_says_why`, `not_compared_is_explained`, `reachable_by_keyboard` (with Tab, not a click), `sorting_keeps_folders_open`; in the core `change_has_a_sign`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run tests, then the real window** with made-up data, light and dark, narrow and wide.
- [ ] **Step 5: Commit.** `git commit -m "feat(app): what grew since an earlier Scan"`

---

### Task 7: Settings page and documents

**Files:**
- Modify: `src/ui/settings.rs`, `src/strings.rs`, `README.md`, `CHANGELOG.md`, `GLOSSARY.md`, the spec, `docs/roadmap.md`
- Create: `docs/adr/0006-snapshots-are-small-and-automatic.md`

- **Notes:**
  - Settings page: how many Snapshots there are, their size, the folder with a "Copy" button, whether saving is on, and "Delete all Snapshots…" with a question that says it can't be undone.
  - README: what is kept, where, that it lists names, how to turn it off; the folder is added to "Remove".
  - Glossary: a Snapshot is no longer a whole Scan, but "the folders and large files of a Scan with their sizes". New term "Comparison".
  - ADR 0006: why automatic, why not everything, why in `%LOCALAPPDATA%`.

- [ ] **Step 1: Write the failing tests.** `deleting_asks_first`, `page_shows_count_and_size`, `delete_is_off_while_comparing`.
- [ ] **Step 2: Implement, run tests.**
- [ ] **Step 3: Commit.** `git commit -m "feat(app): Snapshots on the settings page"`

---

### Task 8: The whole thing once

- [ ] **Step 1: Use it** on the author's PC over at least two days: scan, use the PC, scan again. Does the tab name what really grew? Compare two folders by hand with Explorer.
- [ ] **Step 2: Measure** against the targets of Task 4, the `.exe` against 20 MB, and the start against 400 ms.
- [ ] **Step 3: Try the edges:** a USB stick that gets another letter, a full drive, a damaged file in the folder, two windows at once, as administrator against a Snapshot made without.
- [ ] **Step 4: Update the roadmap** with what was found.
- [ ] **Step 5: Release 0.3.0** with `docs/releasing.md`, when the owner says so (R63).

## Order

1, then 2 and 3 in either order, then 4, 5, 6, 7, 8. Task 4 comes before the app on purpose: if comparing two scan methods shows false growth, R60 has to be thought through again before anything is drawn.

## Done when

- CI passes for x64 and ARM64 and the `fixtures` job, and the core builds and tests on macOS or Linux.
- A Walk Scan against an MFT Scan of the same Volume shows no growth.
- The targets of Task 4 are met on a real drive, or the figures are recorded with the reason.
- The owner has seen a true answer to "what grew?" on their own PC.

## Not in this plan

What R62 names; showing growth in the treemap; a warning when a Volume fills up (the app only runs when it is opened); Snapshots of network Volumes; a breakdown of Unaccounted Space.

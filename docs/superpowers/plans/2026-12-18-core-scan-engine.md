# Core Scan Engine Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `space-hunter-core` can scan any Volume, by reading the MFT or by walking folders, into a compact in-memory tree, proven identical on real NTFS test disks and usable from a `scan` example CLI.

**Architecture:** Two scanners (MFT and Walk) feed one `TreeBuilder`, which accepts entries in any order and produces an immutable, compact `Tree`: nodes stored flat, with each folder's children stored together and sorted by Allocated Size, and every name in a single shared UTF-16 pool. NTFS byte parsing is pure and cross-platform (unit-tested on any OS); everything that touches Windows APIs is `#[cfg(windows)]` and tested in Windows CI. A `scan()` facade picks the scanner per ADR 0001.

**Tech Stack:** Rust 2024, `windows-sys` (latest release when Task 2 starts; record it in `Cargo.toml` as an exact `=` version), `rayon`, `bitflags`. No other runtime dependencies.

**Spec:** [docs/superpowers/specs/2026-12-18-space-hunter-design.md](../specs/2026-12-18-space-hunter-design.md). Read [GLOSSARY.md](../../../GLOSSARY.md) and [docs/adr/](../../adr/) first, and use glossary terms in names (`Volume`, `Scan`, `allocated`, `logical`).

## Global Constraints

- `space-hunter-core` never depends on a UI crate (ADR 0002).
- No network access of any kind (ADR 0003).
- `std::mem::size_of::<Node>() <= 64`; names live in one shared pool, never a `String` per node.
- MFT Scan of ~2M entries < 5 s on NVMe; Walk Scan uses all cores.
- Allocated Size counts the default data stream only; hard links are counted once.
- Never follow junctions or symlinks; never open file contents (folders only), so cloud placeholders are never downloaded.
- NTFS metadata files (records 0–15 and everything under `$Extend`) are excluded from the tree.
- All Windows paths go through `\\?\` long-path form.
- Windows 10 1809+, x64 and ARM64. Code compiles on macOS and Linux too (the Windows modules are `cfg`'d out) so pure tests run anywhere.
- Test-first: every step that adds behaviour starts with a failing test.

## Review Focus

1. **Junctions and symlinks** (`C:\Documents and Settings`, `C:\Users\All Users`): Walk Scan must not loop or double-count. → Task 3 `walk_does_not_follow_junctions`.
2. **Folders that can't be opened** (`System Volume Information` when not elevated): the Scan continues and the folder is flagged, not dropped silently. → Task 3 `walk_flags_access_denied_and_continues`.
3. **Files whose attributes overflow one MFT record** (heavily fragmented or very many hard links, so the record has an `$ATTRIBUTE_LIST`): sizes must come from the extension records. → Task 6 fixture `fragmented.bin` + equivalence test.
4. **Long and unusual names** (paths > 260 chars, emoji, unpaired UTF-16 surrogates): stored losslessly and rebuilt to the exact path. → Task 1 `name_roundtrips_unpaired_surrogate`, Task 3 `walk_handles_long_paths`, Task 6 fixture.
5. **Records whose parent is missing or not a directory** (deleted parent, corrupt MFT): the file must not vanish from totals. → Task 1 `orphans_go_under_orphaned_node`.

---

## File structure

```
crates/space-hunter-core/
  Cargo.toml
  src/lib.rs               re-exports; module docs
  src/tree/mod.rs          Tree, Node, NodeId, NodeKind, NodeFlags, Sizes
  src/tree/builder.rs      TreeBuilder (any-order input → Tree)
  src/scan/mod.rs          ScanProgress, CancelToken, ScanError, ScanMethod, ScanResult, scan()
  src/scan/walk.rs         Walk Scan            (#[cfg(windows)])
  src/scan/mft.rs          MFT Scan I/O + glue  (#[cfg(windows)])
  src/volume.rs            VolumeInfo, list_volumes()  (#[cfg(windows)])
  src/ntfs/mod.rs          pure NTFS parsing, re-exports
  src/ntfs/boot.rs         BootSector
  src/ntfs/record.rs       apply_fixups, FileRecord header, attribute iterator
  src/ntfs/attrs.rs        StandardInfo, FileName, DataAttr, AttributeList
  src/ntfs/runlist.rs      decode_runlist
  examples/scan.rs         CLI: scan a Volume, print top 20 + timings
  benches/tree.rs          synthetic 2M-node build benchmark (harness = false)
  tests/equivalence.rs     MFT vs Walk on the fixture disk (Windows, #[ignore])
xtask/src/main.rs          `fixtures` and `bench` tasks
xtask/src/fixtures.rs      build + populate the NTFS VHDX
.github/workflows/ci.yml   + fixture job
```

---

### Task 1: Tree and TreeBuilder

**Files:**
- Create: `crates/space-hunter-core/src/tree/mod.rs`, `crates/space-hunter-core/src/tree/builder.rs`
- Modify: `crates/space-hunter-core/src/lib.rs` (add `pub mod tree;`), `crates/space-hunter-core/Cargo.toml` (add `bitflags`)
- Test: inline `#[cfg(test)] mod tests` in both files

**Interfaces:**
- Produces:
  ```rust
  #[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)] pub struct NodeId(u32);
  #[derive(Copy, Clone, Default, Eq, PartialEq, Debug)] pub struct Sizes { pub allocated: u64, pub logical: u64 }
  #[derive(Copy, Clone, Eq, PartialEq, Debug)] pub enum NodeKind { Dir, File }
  bitflags! { pub struct NodeFlags: u16 {
      const EXTRA_LINK    = 1 << 0; // a further path to an already-counted hard-linked file
      const REPARSE       = 1 << 1; // junction/symlink, not followed
      const ACCESS_DENIED = 1 << 2; // folder could not be opened
      const CLOUD         = 1 << 3; // cloud placeholder (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS / OFFLINE)
      const COMPRESSED    = 1 << 4;
      const SPARSE        = 1 << 5;
      const SYNTHETIC     = 1 << 6; // made by the builder, e.g. the orphan node
  } }
  pub struct Node { /* private; ≤ 64 bytes */ }
  pub struct Tree { /* private */ }
  impl Tree {
      pub fn root(&self) -> NodeId;
      pub fn len(&self) -> usize;
      pub fn kind(&self, id: NodeId) -> NodeKind;
      pub fn flags(&self, id: NodeId) -> NodeFlags;
      pub fn sizes(&self, id: NodeId) -> Sizes;          // folders: subtree totals
      pub fn file_count(&self, id: NodeId) -> u64;       // folders: files in subtree, excluding EXTRA_LINK
      pub fn modified(&self, id: NodeId) -> i64;         // FILETIME, 100 ns since 1601; folders: max of subtree
      pub fn parent(&self, id: NodeId) -> Option<NodeId>;
      pub fn children(&self, id: NodeId) -> impl ExactSizeIterator<Item = NodeId> + '_; // Allocated desc, then name
      pub fn name_utf16(&self, id: NodeId) -> &[u16];
      pub fn name_lossy(&self, id: NodeId) -> String;
      pub fn path_utf16(&self, id: NodeId) -> Vec<u16>;  // root name + '\' joined, e.g. "C:\Users\a"
  }
  pub struct TreeBuilder { /* private */ }
  impl TreeBuilder {
      pub fn new(root_key: u64, root_name: &[u16]) -> Self;
      pub fn with_capacity(root_key: u64, root_name: &[u16], entries: usize, name_units: usize) -> Self;
      pub fn push_dir(&mut self, key: u64, parent_key: u64, name: &[u16], modified: i64, flags: NodeFlags);
      pub fn push_file(&mut self, parent_key: u64, name: &[u16], sizes: Sizes, modified: i64, flags: NodeFlags);
      pub fn push_excluded_dir(&mut self, key: u64); // entries whose parent chain reaches `key` are dropped, not orphaned
      pub fn build(self) -> Tree;
  }
  pub const ORPHANED_NAME: &str = "<Orphaned files>";
  ```
  The sizes of a folder entry itself (its index allocation) are ignored in v1: a folder's Sizes is the sum of its children.

- [ ] **Step 1: Write the failing tests** in `tree/builder.rs`:
  - `node_is_at_most_64_bytes`: `assert!(size_of::<Node>() <= 64)`.
  - `children_sorted_by_allocated_desc`: root with files `a`(10), `b`(30), `c`(20) → names `["b","c","a"]`.
  - `parents_may_arrive_after_children`: `push_file(parent_key=7, "f", alloc 5)` before `push_dir(7, root, "d")` → `d` has child `f`; root allocated 5.
  - `folder_sizes_are_subtree_sums`: `root/d1/d2/f(alloc 4096, logical 100)` + `root/g(alloc 8192, logical 9000)` → root `Sizes{12288, 9100}`, `file_count(root) == 2`, `d1` `Sizes{4096,100}`.
  - `extra_links_shown_but_not_counted`: file `x` (alloc 100) and `x2` with `EXTRA_LINK` (alloc 100) → root allocated 100, `file_count == 1`, both visible as children.
  - `orphans_go_under_orphaned_node`: file with unknown `parent_key` 999 → appears under a root child named `ORPHANED_NAME` with `SYNTHETIC` flag; root total includes it. No orphans → no orphan node.
  - `excluded_subtrees_are_dropped`: `push_excluded_dir(11)`, `push_dir(20, 11, ..)`, `push_file(20, "x", alloc 50, ..)`, `push_file(11, "y", alloc 7, ..)` → no orphan node, root allocated 0, `len() == 1`.
  - `dir_cycle_does_not_hang`: `push_dir(1, 2, ..)`, `push_dir(2, 1, ..)` (unreachable from root) → `build()` returns; both under the orphan node.
  - `name_roundtrips_unpaired_surrogate`: name `[0xD800, 0x61]` → `name_utf16` equals it exactly.
  - `path_is_rebuilt`: root `C:` → `path_utf16(f) == "C:\\d\\f"` encoded as UTF-16.
  - `modified_of_folder_is_max_of_subtree`.

- [ ] **Step 2: Run to verify they fail.** Run: `cargo test -p space-hunter-core tree` → compile errors (types missing).

- [ ] **Step 3: Implement** `Tree`, `Node` and `TreeBuilder`.
  Layout of `Node`: `parent: u32, first_child: u32, child_count: u32, name_start: u32, name_len: u16, flags: u16, kind: u8, allocated: u64, logical: u64, modified: i64, file_count: u32` (≈ 56 bytes with padding). Children of a folder are stored next to each other (`first_child..first_child+child_count`). Names go in a single `Vec<u16>`.
  `build()` algorithm:
  1. Map each folder key to a builder index (`HashMap<u64, u32>` sized by capacity).
  2. Resolve each entry's parent; a missing parent, or a folder not reachable from the root, goes under the orphan node.
  3. Compute subtree sums with a post-order pass that uses a stack, not recursion (the tree may be 2M deep in a pathological case).
  4. Lay out nodes breadth-first so each folder's children are contiguous, sorting each child list by `(allocated desc, name)`.
  Keep peak memory ≈ 2× final size: drop builder vectors as you go.

- [ ] **Step 4: Run tests.** Run: `cargo test -p space-hunter-core tree` → all PASS. Run `cargo clippy -p space-hunter-core -- -D warnings` → clean.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): compact Tree and any-order TreeBuilder"`

---

### Task 2: Volumes and scan plumbing

**Files:**
- Create: `crates/space-hunter-core/src/volume.rs`, `crates/space-hunter-core/src/scan/mod.rs`
- Modify: `lib.rs`, `crates/space-hunter-core/Cargo.toml` (add `windows-sys` under `[target.'cfg(windows)'.dependencies]` with features `Win32_Foundation`, `Win32_Storage_FileSystem`, `Win32_System_IO`, `Win32_System_Ioctl`, `Win32_Security`, `Win32_System_Threading`; add `rayon`)

**Interfaces:**
- Produces:
  ```rust
  // volume.rs  (#[cfg(windows)])
  pub struct VolumeInfo {
      pub root: String,          // "C:\"
      pub label: String,
      pub file_system: String,   // "NTFS", "exFAT", ...
      pub total_bytes: u64,
      pub free_bytes: u64,
      pub bytes_per_cluster: u32,
      pub is_fixed: bool,        // DRIVE_FIXED
  }
  impl VolumeInfo { pub fn used_bytes(&self) -> u64; pub fn is_ntfs(&self) -> bool; }
  pub fn list_volumes() -> Vec<VolumeInfo>;            // skips empty removable drives silently
  pub fn is_elevated() -> bool;

  // scan/mod.rs  (cross-platform)
  #[derive(Default)] pub struct ScanProgress { /* AtomicU64s */ }
  impl ScanProgress { pub fn entries(&self) -> u64; pub fn bytes(&self) -> u64; pub(crate) fn add(&self, entries: u64, bytes: u64); }
  #[derive(Clone, Default)] pub struct CancelToken(Arc<AtomicBool>);
  impl CancelToken { pub fn cancel(&self); pub fn is_cancelled(&self) -> bool; }
  #[derive(Copy, Clone, Eq, PartialEq, Debug)] pub enum ScanMethod { Mft, Walk }
  #[derive(Debug)] pub enum ScanError { Cancelled, NeedsElevation, NotNtfs, Io(std::io::Error) }  // + Display, Error, From<io::Error>
  pub struct ScanResult { pub tree: Tree, pub method: ScanMethod, pub unaccounted: u64, pub elapsed: Duration }
  pub fn unaccounted(volume_used: u64, tree_allocated: u64) -> u64;   // saturating_sub
  ```

- [ ] **Step 1: Write the failing tests.**
  - `scan/mod.rs`: `unaccounted_saturates` (`unaccounted(100, 150) == 0`, `unaccounted(150, 100) == 50`); `cancel_token_is_shared` (clone, cancel one, other sees it).
  - `volume.rs` (`#[cfg(all(test, windows))]`): `system_volume_is_listed` — `list_volumes()` contains a volume whose `root` equals `%SystemDrive%\`, which `is_ntfs()` and `is_fixed`, with `total_bytes > free_bytes > 0`.

- [ ] **Step 2: Run to verify they fail.** `cargo test -p space-hunter-core scan:: volume::` → compile errors.

- [ ] **Step 3: Implement.** `list_volumes` uses `GetLogicalDrives`, `GetDriveTypeW`, `GetVolumeInformationW`, `GetDiskFreeSpaceExW`, `GetDiskFreeSpaceW` (for cluster size). `is_elevated` uses `OpenProcessToken` + `GetTokenInformation(TokenElevation)`.

- [ ] **Step 4: Run tests** (pure tests locally; Windows tests in CI). Expected: PASS.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): volumes, progress, cancellation, scan types"`

---

### Task 3: Walk Scan

**Files:**
- Create: `crates/space-hunter-core/src/scan/walk.rs` (`#[cfg(windows)]`)
- Test: inline `#[cfg(all(test, windows))] mod tests`, using temp folders under `std::env::temp_dir()`

**Interfaces:**
- Consumes: `TreeBuilder`, `NodeFlags`, `Sizes`, `ScanProgress`, `CancelToken`, `ScanError` (Tasks 1–2).
- Produces: `pub fn walk_scan(root: &Path, progress: &ScanProgress, cancel: &CancelToken) -> Result<Tree, ScanError>;` The tree's root name is the path given, without a trailing `\` (e.g. `C:` for `C:\`).

- [ ] **Step 1: Write the failing tests.**
  - `walk_counts_files_and_sizes`: make `a.bin` (10 000 bytes) and `d/b.bin` (1 byte) → `file_count(root) == 2`, root `logical == 10 001`, `allocated >= logical`, and `a.bin` sorts before `d`.
  - `walk_counts_hard_links_once`: `std::fs::hard_link(a, d/a2)` → root `allocated` unchanged versus without the link; exactly one of the two nodes has `EXTRA_LINK`.
  - `walk_does_not_follow_junctions`: `mklink /J j <dir containing 1 MB file>` (via `Command::new("cmd")`) → node `j` has `REPARSE`, zero children, size 0; the 1 MB is counted once.
  - `walk_flags_access_denied_and_continues`: folder `locked` with `icacls locked /deny *S-1-1-0:(RX)` plus a sibling file → `locked` has `ACCESS_DENIED`, the sibling is counted, and the result is `Ok`. Clean up with `icacls /reset` in a drop guard.
  - `walk_handles_long_paths`: nesting so that the full path is > 300 chars, then a file → found, and `path_utf16` round-trips to the real path.
  - `walk_stops_when_cancelled`: a token cancelled before the call → `Err(ScanError::Cancelled)`.
  - `walk_reports_progress`: after scanning, `progress.entries() >= 3`.

- [ ] **Step 2: Run to verify they fail** (Windows CI, or a Windows machine). `cargo test -p space-hunter-core walk` → compile error.

- [ ] **Step 3: Implement `walk_scan`.**
  - Open each folder with `CreateFileW(\\?\path, FILE_LIST_DIRECTORY, share all, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS)`.
  - Enumerate with `GetFileInformationByHandleEx(FileIdExtdDirectoryInfo)` into a 64 KB buffer reused per thread. This gives the name, `FileId`, `AllocationSize`, `EndOfFile`, attributes and `LastWriteTime` without opening any file.
  - Run folders in parallel with `rayon::scope`, recursing into subfolders. Each worker sends entries in batches of about 4 K over a channel to one builder thread that owns the `TreeBuilder`. Keys are an `AtomicU64` counter per folder.
  - Hard links: keep a `HashSet<u128>` of `FileId`s on the builder thread; a second sighting gets `EXTRA_LINK`. On non-NTFS file systems that return zero IDs, skip deduplication.
  - Don't recurse into name-surrogate reparse points (`IsReparseTagNameSurrogate(ReparsePointTag)`: junctions, symlinks, mount points); they get `REPARSE`. Other reparse folders (cloud sync roots, dedup, etc.) are descended normally (ruling R4). Map `RECALL_ON_DATA_ACCESS`, `RECALL_ON_OPEN` and `OFFLINE` to `CLOUD`, and `COMPRESSED` and `SPARSE_FILE` to their flags.
  - If `ERROR_ACCESS_DENIED` (or any open error) occurs on a folder, push it with `ACCESS_DENIED` and continue.
  - Check `cancel` once per folder.

- [ ] **Step 4: Run tests.** Expected: PASS on `windows-latest` and `windows-11-arm`.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): parallel Walk Scan"`

---

### Task 4: Pure NTFS parsing

**Files:**
- Create: `crates/space-hunter-core/src/ntfs/{mod,boot,record,attrs,runlist}.rs` (cross-platform, no `unsafe`; use `u16::from_le_bytes` etc.)
- Test: inline tests with hand-built byte arrays. Put a small `test_support` module (behind `#[cfg(test)]`) in `ntfs/mod.rs` with helpers that write a record header, attributes and the update sequence.

**Interfaces:**
- Produces:
  ```rust
  pub struct BootSector { pub bytes_per_sector: u16, pub bytes_per_cluster: u32, pub mft_lcn: u64, pub file_record_size: u32 }
  impl BootSector { pub fn parse(sector0: &[u8]) -> Result<Self, NtfsError>; }   // checks "NTFS    " OEM id
  pub fn apply_fixups(record: &mut [u8]) -> Result<(), NtfsError>; // stride is always 512 bytes (R5); checks (usa_count-1)*512 == len
  pub struct FileRecord<'a> { pub record_number: u64, pub in_use: bool, pub is_dir: bool, pub base_record: u64, /* attrs slice */ }
  impl<'a> FileRecord<'a> {
      pub fn parse(buf: &'a [u8], record_number: u64) -> Result<Option<Self>, NtfsError>; // None for "BAAD"/zeroed/not in use
      pub fn attributes(&self) -> impl Iterator<Item = Result<Attribute<'a>, NtfsError>>;
  }
  pub enum Attribute<'a> { StandardInfo(StandardInfo), FileName(FileName<'a>), Data(DataAttr), AttributeList(AttrListSource<'a>), Other }
  pub struct StandardInfo { pub modified: i64, pub file_attributes: u32 }
  pub struct FileName<'a> { pub parent_record: u64, pub namespace: u8, pub name: &'a [u8] /* UTF-16LE */ }
  impl FileName<'_> { pub fn name_utf16(&self) -> Vec<u16>; pub fn is_dos_only(&self) -> bool /* namespace == 2 */; }
  pub struct DataAttr { pub named: bool, pub logical: u64, pub allocated: u64, pub non_resident: bool, pub starting_vcn: u64, pub runlist: Option<Vec<Run>> }
      // allocated = compressed_size when the compressed or sparse flag is set, else allocated_size; resident → 0
  pub enum AttrListSource<'a> { Resident(&'a [u8]), NonResident { runs: Vec<Run>, real_size: u64 } } // R6
  pub struct AttrListEntry { pub attr_type: u32, pub record: u64, pub starting_vcn: u64 }
  pub fn parse_attribute_list(bytes: &[u8]) -> Result<Vec<AttrListEntry>, NtfsError>; // a short or zero-type tail ends the list (R6)
  pub struct Run { pub lcn: Option<u64> /* None = sparse */, pub clusters: u64 }
  pub fn decode_runlist(bytes: &[u8]) -> Result<Vec<Run>, NtfsError>;
  pub const fn record_number(file_ref: u64) -> u64 { file_ref & 0x0000_FFFF_FFFF_FFFF }
  #[derive(Debug)] pub enum NtfsError { BadSignature, BadFixup, Truncated, BadRunlist }
  ```

- [ ] **Step 1: Write the failing tests.**
  - `boot_sector_parses`: a 512-byte buffer with OEM `NTFS    `, 512 bytes/sector, 8 sectors/cluster, MFT LCN 786432, clusters-per-record byte `0xF6` (−10 → 1024) → fields match exactly. `boot_rejects_non_ntfs` → `BadSignature`.
  - `fixups_restore_sector_ends`: a 1024-byte record with USA `[0x0102, 0xAAAA, 0xBBBB]` and both sector tails `0x0102` → after `apply_fixups`, bytes 510..512 = `AA AA` and 1022..1024 = `BB BB`. `fixups_detect_torn_write` (tail ≠ USN) → `BadFixup`.
  - `runlist_decodes_relative_and_sparse`: bytes `[0x21, 0x10, 0x00, 0x01, 0x11, 0x08, 0xF0, 0x01, 0x05, 0x00]` → `[Run{lcn:Some(256),clusters:16}, Run{lcn:Some(240),clusters:8}, Run{lcn:None,clusters:5}]`.
  - `record_reads_name_sizes_and_time`: a record with `$STANDARD_INFORMATION` (modified = 133_000_000_000_000_000), a Win32 `$FILE_NAME` "report.pdf" with parent 5, and a non-resident unnamed `$DATA` (allocated 8192, real 5000) → the parsed attributes match.
  - `compressed_data_uses_compressed_size`: flags `0x0001` with compressed_size 4096 and allocated_size 65536 → `allocated == 4096`.
  - `resident_data_allocates_zero`: resident `$DATA` with 300 bytes → `logical == 300`, `allocated == 0`.
  - `dos_only_names_are_detectable`: namespace 2 → `is_dos_only()`.
  - `attribute_list_parses_entries`: two entries → the types, records and VCNs match.
  - `unused_record_is_none` (flags without `IN_USE`) and `baad_record_is_none`.

- [ ] **Step 2: Run to verify they fail.** `cargo test -p space-hunter-core ntfs` (works on macOS) → compile errors.

- [ ] **Step 3: Implement** the parsers to the interfaces above. Every slice index is bounds-checked and returns `Truncated` instead of panicking, because a corrupt MFT must not crash the app.

- [ ] **Step 4: Run tests.** Expected: PASS locally and in CI.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): pure NTFS record parsing"`

---

### Task 5: MFT Scan

**Files:**
- Create: `crates/space-hunter-core/src/scan/mft.rs` (`#[cfg(windows)]`)
- Modify: `scan/mod.rs` (add the `scan()` facade)

**Interfaces:**
- Consumes: Task 4 parsers, `TreeBuilder` (Task 1), `VolumeInfo`/`is_elevated` (Task 2).
- Produces:
  ```rust
  pub fn mft_scan(volume: &VolumeInfo, progress: &ScanProgress, cancel: &CancelToken) -> Result<Tree, ScanError>;
  pub struct ScanOptions { pub force_method: Option<ScanMethod> }   // Default: None
  pub fn scan(volume: &VolumeInfo, options: &ScanOptions, progress: &ScanProgress, cancel: &CancelToken) -> Result<ScanResult, ScanError>;
  ```
  `scan` with `force_method: None` uses MFT when `is_elevated() && volume.is_ntfs()`, otherwise Walk. Forcing MFT without those conditions returns `NeedsElevation` or `NotNtfs`.

- [ ] **Step 1: Write the failing tests** (`#[cfg(all(test, windows))]`):
  - `mft_scan_requires_ntfs`: a `VolumeInfo` with `file_system: "FAT32"` → `Err(NotNtfs)`.
  - `scan_picks_walk_when_not_elevated`: if `!is_elevated()`, `scan(system volume, default)` gives `method == Walk`. If elevated (GitHub runners are), assert `Mft` instead. The test branches on `is_elevated()`.
  - `mft_scan_of_system_volume_is_plausible` (elevated only, otherwise return early): `file_count(root) > 10_000`, `unaccounted` < 50% of `used_bytes`, and `C:\Windows` exists as a child of the root.

- [ ] **Step 2: Run to verify they fail** in CI → compile error.

- [ ] **Step 3: Implement `mft_scan`.**
  1. Open `\\.\C:` (from `volume.root`) with `GENERIC_READ`, share read and write. `ERROR_ACCESS_DENIED` → `NeedsElevation`.
  2. Read sector 0 → `BootSector`. Read record 0 (`$MFT`), apply fixups, and take its unnamed `$DATA` runlist. If record 0 has an `$ATTRIBUTE_LIST`, gather runs from its extension records in VCN order.
  3. Read the MFT runs in 4 MiB aligned chunks on one reader thread, handing buffers to a rayon pool through a bounded channel (capacity 8, about 32 MiB in flight).
  4. Each worker applies fixups and parses records. Skip records 0–15 except 5 (the root, which the builder already has). For each in-use record emit `(record_number, base_record, is_dir, names, data, std_info)`. Keep win32/posix names; when a record has only a DOS name, keep that. Skip pure DOS duplicates.
  5. On the builder thread:
     - Folders use `push_dir(record, parent, …)`.
     - Files use `push_file(parent, …)`. The first non-DOS name carries the sizes; every further name of the same record gets `EXTRA_LINK`.
     - Extension records (`base_record != 0`) hold attributes for their base record. Buffer them in a `HashMap<u64, Partial>` and merge before pushing. This is the `$ATTRIBUTE_LIST` case. A file's `$DATA` may be split across extension records by `starting_vcn`; the sizes are in the segment with `starting_vcn == 0`.
     - Call `push_excluded_dir(11)` so everything under `$Extend` is dropped rather than orphaned.
  6. Root key = 5, root name = `volume.root` without its trailing `\`. Update progress per chunk, and check `cancel` per chunk.

- [ ] **Step 4: Run tests** in CI. Expected: PASS. Note `mft_scan_of_system_volume_is_plausible`'s elapsed time in the CI log.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): MFT Scan and scan() facade"`

---

### Task 6: NTFS fixture disk and the MFT-vs-Walk equivalence test

**Files:**
- Create: `xtask/src/fixtures.rs`, `crates/space-hunter-core/tests/equivalence.rs`
- Modify: `xtask/src/main.rs` (add `fixtures create|destroy`), `xtask/Cargo.toml` (add `windows-sys` for compression/sparse ioctls), `.github/workflows/ci.yml` (add job `fixtures` on `windows-latest`)

**Interfaces:**
- Consumes: `mft_scan`, `walk_scan`, `list_volumes`, `Tree` accessors.
- Produces: `cargo xtask fixtures create` mounts a 256 MB dynamic VHDX formatted NTFS at a free drive letter and prints `SPACE_HUNTER_FIXTURE=<letter>:`. `cargo xtask fixtures destroy` detaches and deletes it. The VHDX lives at `fixtures/out/fixture.vhdx` (git-ignored).

- [ ] **Step 1: Write the failing test** `tests/equivalence.rs` (`#![cfg(windows)]`, `#[ignore]`, reads `SPACE_HUNTER_FIXTURE`):
  - `mft_and_walk_agree`: scan the fixture both ways. Walk both trees in parallel, matching children by name. Assert the same set of paths (ignoring `System Volume Information`, which Walk may not be able to open, and `$`-prefixed entries), equal `kind`, equal `logical` for every file, equal `allocated` for every file, and equal root totals. Ignore which hard link carries `EXTRA_LINK` (MFT takes the record's first name, Walk the first one found), and so ignore per-folder totals of folders that contain links. On failure, print the first 20 differences with full paths.
  - `fixture_expectations`: specific checks on the MFT tree:
    - `compressed.bin` has `COMPRESSED` and `allocated < logical`.
    - `sparse.bin` has `SPARSE` and `allocated <= 64 KiB` (R9), with `logical == 1 GiB`.
    - `fragmented.bin` sizes match the bytes written.
    - `links/` contains `h1` and `h2` with exactly one `EXTRA_LINK`.
    - `junction` has `REPARSE` and 0 bytes.
    - The deep path (> 300 chars) and the emoji name `📦.txt` are present.
    - `tiny.txt` (40 bytes, resident) has `allocated == 40` (R7: resident data = logical rounded up to 8).

- [ ] **Step 2: Run to verify it fails.** In CI, the test fails until `fixtures create` exists. Locally, `cargo test --test equivalence -- --ignored` fails with a "SPACE_HUNTER_FIXTURE not set" message.

- [ ] **Step 3: Implement `xtask fixtures`.**
  - Create the disk with a `diskpart` script: `create vdisk file=... maximum=256 type=expandable`, `attach vdisk`, `create partition primary`, `format fs=ntfs quick label=SHFIX`, `assign letter=<first free from Z down>`.
  - Populate it:
    - `tiny.txt` (40 B, resident).
    - `big.bin` (8 MiB).
    - `compressed.bin`: 4 MiB of zeros with `FSCTL_SET_COMPRESSION`.
    - `sparse.bin`: `FSCTL_SET_SPARSE`, set length to 1 GiB, write 4 KiB at offset 0.
    - `fragmented.bin`: interleave 2 000 appends of 4 KiB with 2 000 small filler files so its extents pile up, aiming for an `$ATTRIBUTE_LIST`. Verify with `fsutil file queryextents`; if it isn't fragmented enough, raise the counts.
    - `links/h1` + `std::fs::hard_link` → `links/h2`.
    - `mklink /J junction links`.
    - A nested folder chain whose full path is > 300 chars.
    - `📦.txt`.
    - 5 000 small files in `many/`.
  - `destroy`: `select vdisk`, `detach vdisk`, then delete the file.

- [ ] **Step 4: Add the CI job** and run it.
  - The job runs `cargo xtask fixtures create`, exports the variable to `$GITHUB_ENV`, runs `cargo test -p space-hunter-core --test equivalence -- --ignored`, then `fixtures destroy` with `if: always()`.
  - Push and confirm that job `fixtures` is green.
  - If `allocated` disagrees for a category (e.g. the directory index reports stale sizes to the Walk Scan), do not loosen the assertion. Stop and report the differences, because it changes what Allocated Size means for Walk Scans.

- [ ] **Step 5: Commit.** `git commit -m "test(core): NTFS fixture disk and MFT-vs-Walk equivalence"`

---

### Task 7: `scan` example and performance benchmarks

**Files:**
- Create: `crates/space-hunter-core/examples/scan.rs`, `crates/space-hunter-core/benches/tree.rs`
- Modify: `crates/space-hunter-core/Cargo.toml` (`[[bench]] name = "tree" harness = false`), `xtask/src/main.rs` (`bench` task)

**Interfaces:**
- Consumes: `list_volumes`, `scan`, `ScanOptions`, `ScanProgress`, `Tree` accessors.
- Produces: `cargo run --release -p space-hunter-core --example scan -- C: [--walk|--mft]` prints:
  - the method, elapsed time, entries, entries per second, the root Allocated/Logical Size, Unaccounted Space, and `bytes/entry = (size_of::<Node>() * len + name_pool_bytes) / len`;
  - the 20 largest folders as full paths with Allocated Size.

  `cargo xtask bench` runs the bench and the example on the system volume.

- [ ] **Step 1: Write the bench** `benches/tree.rs`: generate a synthetic tree deterministically (seeded, no `rand` dependency; a xorshift is enough):
  - 2 000 000 entries;
  - 10% folders, 6 levels deep;
  - names of 4–40 UTF-16 units;
  - files pushed in shuffled order.

  Time `TreeBuilder::build()`, and print the time and bytes/entry. Assert bytes/entry ≤ 64 + average name bytes, and fail the bench otherwise.

- [ ] **Step 2: Run it.** `cargo bench -p space-hunter-core --bench tree` → it prints the timing and passes the assert. Record the numbers in the commit message.

- [ ] **Step 3: Implement the example** to the output above, using `Instant` for timing and a progress line on stderr every 250 ms.

- [ ] **Step 4: Verify on Windows** (CI step `cargo run --release -p space-hunter-core --example scan -- %SystemDrive% --mft` in the `fixtures` job, elevated).
  - The output shows `method: Mft`.
  - Elapsed time is under 5 s per 2M entries, scaled to the runner's entry count. Runner disks are slower than NVMe, so this is reported, not enforced, in CI.
  - bytes/entry ≤ 64 plus names.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): scan example and tree benchmark"`

---

## Done when

- `cargo test --workspace` passes on macOS (pure modules) and on both Windows CI targets.
- The `fixtures` CI job is green: MFT Scan and Walk Scan agree on the fixture disk.
- `scan` example output on a real Windows machine (run by hand) shows an MFT Scan of C: within the 5 s target and ≤ 64 bytes/entry plus names.

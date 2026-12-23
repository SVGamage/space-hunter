# Cleanup Engine Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `space-hunter-core` can find every Removable Category and Custom Rule match in a Scan, put the user's choices in a Cleanup Plan with honest "freed now" and "freed after emptying Recycle Bin" estimates, and run that plan. Running it deletes or recycles exactly what the plan names, never touches a Protected Path, skips locked files and reports them, and writes a log. It can be driven from a `cleanup` example CLI.

**Architecture:** Everything that decides is pure and runs on any OS:
- path folding and glob patterns over path segments;
- a Protected Path index (a trie);
- placeholder expansion against an `Environment` value;
- the built-in Categories (TOML embedded in the crate) and Custom Rules (the same rule shape, read from `space-hunter.toml`);
- one depth-first pass over the `Tree` that turns rules into findings;
- the `CleanupPlan` model with its estimates and warnings.

Everything that acts is `#[cfg(windows)]`:
- detecting the `Environment`;
- deleting by handle (POSIX delete, no reparse following, a final-path re-check of protection);
- recycling through the shell;
- emptying the Recycle Bin;
- running DISM;
- the run loop and its log.

A run never trusts the Scan. Before touching a target, it re-lists the real folders and re-checks protection, cloud state, age and kind.

**Tech Stack:** Rust 2024, `windows-sys` (`=0.101.0`, already pinned, plus the features listed in Task 2 and Task 8), `serde` (derive) and `toml` (`default-features = false, features = ["parse", "serde"]`). Use the current releases when Task 2 starts and record them with `=`. No other runtime dependencies.

**Spec:** [docs/superpowers/specs/2026-12-18-space-hunter-design.md](../specs/2026-12-18-space-hunter-design.md), section "Getting space back". Read [GLOSSARY.md](../../../GLOSSARY.md) and [ADR 0005](../../adr/0005-safe-categories-delete-permanently.md) first. Use glossary terms in names: `Category`, `CustomRule`, `RiskLevel`, `ProtectedPaths`, `CleanupPlan`, `Removable`. Tunables are Plan 3; the Cleanup view and elevation relaunch are Plan 4.

## Rulings (confirmed 2026-12-19)

These are product calls the spec left open. All were accepted as written on 2026-12-19 and are recorded in the spec; R18 also amends ADR 0005.

- **R16 Temp age.** User and system Temp delete only entries whose last write is older than 24 hours. Locked files are skipped anyway. The Disk Cleanup default of 7 days is the alternative.
- **R17 Developer build outputs.** `node_modules` (only next to a `package.json`) and Cargo `target` (only next to a `Cargo.toml`) are **Safe**, so they are deleted permanently. They regenerate by definition, and recycling hundreds of thousands of files is exactly what ADR 0005 rules out. The pnpm store is Safe too. Its files are often hard-linked into `node_modules`, so the actual space freed can be far below the estimate, and the Category description says so.
- **R18 `Windows.old`.** It is Review, but it is deleted permanently, with `SeBackupPrivilege` and `SeRestorePrivilege` enabled only while that one item runs. It cannot be recycled: TrustedInstaller owns it and it is larger than any Recycle Bin quota. The plan marks it "deleted permanently" and needs the user's explicit confirmation (`PlanItem::confirm_permanent`). **This amends ADR 0005** (done).
- **R19 Recycle Bin capacity.** The capacity comes from `HKCU\…\Explorer\BitBucket\Volume\{guid}` (`MaxCapacity` in MB, `NukeOnDelete`). If the key is absent, assume 5% of the Volume's total size. A recycle that would not fit is refused, never silently turned into a permanent delete; the user can switch that item to permanent delete.
- **R20 Delivery Optimization.** Its cache is cleaned by deleting files in its folders. Files the service holds open are skipped. The alternative was the `Delete-DeliveryOptimizationCache` cmdlet, which needs PowerShell.
- **R21 DISM.** Component store cleanup has no estimate (shown as "unknown"), because parsing `/AnalyzeComponentStore` would mean parsing localized text. What it freed is measured as the change in the Volume's free space. It cannot be cancelled once started, and the plan says so.
- **R22 Cloud folders.** Every registered sync root (OneDrive and other cloud-filter providers) is a Protected Path, the whole subtree, even for `node_modules`. Deleting there deletes the file on every device.
- **R23 Log granularity.** The log gets one line per plan target, one line per skipped entry (at most 1 000 per item, then a count), and totals. It does not get one line per deleted file.

## Global Constraints

- `space-hunter-core` never depends on a UI crate (ADR 0002). No network access (ADR 0003).
- Nothing is deleted, recycled or changed outside `run_plan` (spec: "nothing destructive happens outside a Cleanup Plan").
- Disposal follows ADR 0005:
  - Safe Category items are deleted permanently.
  - Review and Expert items and hand-picked items are recycled.
  - Command items (empty Recycle Bin, DISM) are neither.
  - The user may switch an item from recycling to permanent delete. Nothing switches the other way on its own.
- A Protected Path is never deleted, recycled or emptied into. This holds for Custom Rules and hand-picked items too. Protection is checked when matching, when adding to the plan, and again at run time against the final path the OS reports.
- Never follow junctions or symbolic links when deleting: delete the link itself. Never open a cloud placeholder. Never kill or stop a process or service. No delete-on-reboot.
- Locked and access-denied entries are skipped, reported and logged, and the run continues.
- All Windows paths go through `\\?\` long-path form, except the shell recycle call, which takes plain paths of at most `MAX_PATH`. Longer paths are skipped as `TooLong`.
- Tests never touch real user or system data. They use temp folders, the NTFS fixture disk, and an `Environment` pointed at fake locations. Tests that use the real Recycle Bin are gated behind `SPACE_HUNTER_SYSTEM_TESTS` like Plan 1's system test.
- Windows 10 1809+, x64 and ARM64. Pure modules build and test on macOS and Linux.
- Test-first: every step that adds behaviour starts with a failing test.

## Review Focus

1. **Links inside targets.** pnpm `node_modules` is full of junctions and symlinks into the store, and `C:\Users\All Users` points at `ProgramData`. Deleting a target must remove the link and leave what it points to. → Task 7 `delete_removes_junction_not_target`, `delete_removes_symlink_not_target`.
2. **Protected Paths reached indirectly.** Short names (`C:\PROGRA~1`), a junction in the target's parent chain, `/` and `..` and case tricks, and a Custom Rule of `{volume}\**`. → Task 1 `normalize_*` and `index_*` tests, Task 4 `catch_all_rule_never_claims_protected`, Task 7 `delete_checks_final_path`.
3. **Cloud folders.** Deleting a OneDrive file deletes it everywhere. Sync roots are protected (R22), and `CLOUD`/offline entries are skipped at match and run time. → Task 4 `cloud_nodes_are_not_claimed`, Task 7 `delete_skips_offline_files`.
4. **The Recycle Bin quietly deleting permanently.** Above quota, or with `NukeOnDelete`, "recycle" means "delete forever". → Task 5 `recycle_overflow_warns`, Task 9 `run_refuses_recycle_overflow`.
5. **Hard links.** Deleting one path of a linked file frees nothing. The actual figure counts only a file's last link. → Task 7 `delete_counts_freed_only_for_last_link`.
6. **Stale Scans.** The plan comes from a Scan that may be minutes old. At run time, entries that became young, targets that changed kind and missing siblings are handled. → Task 7 `delete_rechecks_target`.
7. **Emptying the Recycle Bin in the same plan as recycling.** Empty first, so the items this plan recycled are still recoverable afterwards. → Task 9 `run_empties_bin_before_recycling`.

---

## File structure

```
crates/space-hunter-core/
  Cargo.toml                    + serde, toml; + windows-sys features
  src/lib.rs                    + pub mod cleanup, config; mod fs; pub mod system (windows)
  src/fs/mod.rs                 shared Windows file helpers
  src/fs/dirlist.rs             folder listing used by Walk Scan and deletion   (#[cfg(windows)])
  src/system.rs                 now_filetime, running_processes, free_bytes, is_elevated re-export (#[cfg(windows)])
  src/config.rs                 parse space-hunter.toml (pure); locate/load (#[cfg(windows)])
  src/cleanup/mod.rs            RiskLevel, Disposal, Scope, re-exports
  src/cleanup/path.rs           case folding, segments, normalize (pure)
  src/cleanup/pattern.rs        Pattern: glob over path segments (pure)
  src/cleanup/protect.rs        ProtectedPaths, ProtectionIndex (pure)
  src/cleanup/env.rs            Environment, expand(); detect() (#[cfg(windows)])
  src/cleanup/category.rs       Category, Rule, CustomRule, builtin_categories() (pure)
  src/cleanup/categories.toml   built-in Category data, embedded with include_str!
  src/cleanup/find.rs           find(): Tree → Findings (pure)
  src/cleanup/plan.rs           CleanupPlan, PlanItem, PlanSummary, warnings (pure)
  src/cleanup/delete.rs         permanent delete of one target (#[cfg(windows)])
  src/cleanup/shell.rs          recycle, Recycle Bin query/capacity/empty, DISM (#[cfg(windows)])
  src/cleanup/log.rs            log lines and timestamps (pure); CleanupLog file (#[cfg(windows)])
  src/cleanup/run.rs            report types (pure); run_plan (#[cfg(windows)])
  examples/cleanup.rs           CLI: list findings, dry-run a plan, run it
  tests/cleanup.rs              end-to-end on temp folders and the fixture disk (Windows)
xtask/src/fixtures.rs           + a fake profile/Windows layout for the cleanup e2e test
.github/workflows/ci.yml        + cleanup e2e and example dry-run in the fixtures job
```

---

### Task 1: Paths, patterns and the Protected Path index

**Files:**
- Create: `src/cleanup/mod.rs`, `src/cleanup/path.rs`, `src/cleanup/pattern.rs`, `src/cleanup/protect.rs`
- Modify: `src/lib.rs` (`pub mod cleanup;`)
- Test: inline `#[cfg(test)] mod tests` in each file

**Interfaces:**
- Produces:
  ```rust
  // cleanup/mod.rs
  #[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, serde::Deserialize)]
  #[serde(rename_all = "lowercase")]
  pub enum RiskLevel { Safe, Review, Expert }
  #[derive(Copy, Clone, Eq, PartialEq, Debug)] pub enum Disposal { Delete, Recycle, Command }
  impl RiskLevel { pub fn default_disposal(self) -> Disposal } // Safe → Delete, else Recycle (ADR 0005)
  #[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Deserialize)] #[serde(rename_all = "lowercase")]
  pub enum Scope { Whole, Contents }  // Contents: delete what is inside, keep the folder

  // path.rs: all paths are UTF-16, absolute, `C:\a\b` form (the Tree's form)
  pub fn fold(unit: u16) -> u16;                       // case fold: one-unit uppercase mapping, else unchanged
  pub fn eq_ignore_case(a: &[u16], b: &[u16]) -> bool;
  pub fn segments(path: &[u16]) -> impl Iterator<Item = &[u16]> + '_; // splits on `\` and `/`, skips empties
  pub fn normalize(path: &[u16]) -> Result<Vec<u16>, PathError>;
      // strips `\\?\`; `/` → `\`; drops `.`; resolves `..` (never above the drive); upper-cases the drive letter;
      // no trailing `\` (except none: `C:` stays `C:`); rejects relative, UNC and device paths
  pub fn is_within(path: &[u16], ancestor: &[u16]) -> bool; // segment-wise, case-insensitive; equal counts
  #[derive(Debug, Eq, PartialEq)] pub enum PathError { Relative, Unsupported, AboveRoot }

  // pattern.rs: glob over segments: `*` and `?` within a segment, `{a,b}` alternation, `**` = zero or more segments
  pub struct Pattern { /* compiled segments, folded */ }
  impl Pattern {
      pub fn parse(s: &str) -> Result<Self, PatternError>;  // must be absolute after placeholder expansion
      pub fn matches(&self, path: &[u16]) -> bool;
  }
  // Used by find(): a small NFA over segments so one tree walk can drive many patterns.
  pub(crate) struct States(/* bitset of positions */);
  impl Pattern {
      pub(crate) fn start(&self) -> States;
      pub(crate) fn step(&self, s: &States, segment: &[u16]) -> States;
      pub(crate) fn accepts(&self, s: &States) -> bool;
      pub(crate) fn is_dead(&self, s: &States) -> bool;      // no state can ever accept: prune the subtree
  }
  #[derive(Debug)] pub enum PatternError { Empty, Relative, Unbalanced, BadPath(PathError) }

  // protect.rs
  #[derive(Copy, Clone, Eq, PartialEq, Debug)]
  pub enum Protect { Subtree, SelfOnly, Allow } // Allow carves a deletable subtree out of a Subtree
  #[derive(Default, Clone)] pub struct ProtectedPaths { entries: Vec<(Vec<u16>, Protect)> }
  impl ProtectedPaths {
      pub fn add(&mut self, path: &[u16], how: Protect); // normalized by the caller
      pub fn entries(&self) -> &[(Vec<u16>, Protect)];
  }
  pub struct ProtectionIndex { /* trie of folded segments */ }
  impl ProtectionIndex {
      pub fn new(paths: &ProtectedPaths) -> Self;
      pub fn may_delete(&self, path: &[u16]) -> bool;         // removing this entry itself
      pub fn may_delete_subtree(&self, path: &[u16]) -> bool; // removing it and everything below
      pub(crate) fn cursor(&self) -> Cursor<'_>;              // descend segment by segment during a walk
  }
  ```
  Semantics: an entry is protected if the nearest marked ancestor-or-self that is `Subtree` or `Allow` is `Subtree`, or if it is exactly a `SelfOnly` path. `may_delete_subtree` also needs no `Subtree` or `SelfOnly` mark strictly below. A Volume root is always `SelfOnly`.

- [ ] **Step 1: Write the failing tests.**
  - `path.rs`:
    - `normalize_strips_prefix_and_slashes`: `\\?\c:/Users//a/./b\` → `C:\Users\a\b`.
    - `normalize_resolves_dotdot`: `C:\a\..\Windows` → `C:\Windows`; `C:\..` → `AboveRoot`.
    - `normalize_rejects_relative_and_unc`: `a\b` → `Relative`; `\\server\s`, `\\.\C:` → `Unsupported`.
    - `fold_handles_non_ascii`: `é` ≡ `É`; an unpaired surrogate folds to itself.
    - `is_within_is_segment_wise`: `C:\Windows2` is not within `C:\Windows`; `C:\windows\x` is.
  - `pattern.rs`:
    - `literal_pattern_is_case_insensitive`.
    - `star_stays_in_one_segment`: `C:\Users\*\Temp` matches `C:\Users\a\Temp`, not `C:\Users\a\b\Temp`.
    - `double_star_spans_segments`: `C:\**\node_modules` matches `C:\node_modules` and `C:\a\b\node_modules`.
    - `alternation_and_question_mark`: `C:\D\*.{exe,msi}` matches `x.MSI`, not `x.zip`; `thumbcache_*.db`, `a?c`.
    - `dead_states_prune`: after stepping `C:\Program Files` on `C:\Users\*\Temp`, `is_dead` is true.
    - `step_matches_matches`: for 50 generated paths, `matches` equals stepping through the segments.
  - `protect.rs`:
    - `index_subtree_protects_descendants`: `C:\Windows` Subtree → `C:\Windows\System32\x` not deletable.
    - `index_allow_carves_out`: `C:\Windows` Subtree + `C:\Windows\Temp` Allow → `C:\Windows\Temp\x` deletable; `C:\Windows\Temp` itself deletable; `C:\Windows` not subtree-deletable.
    - `index_self_only_keeps_folder_not_contents`: `C:\Users\a\Downloads` SelfOnly → the folder isn't deletable, `…\Downloads\x.exe` is.
    - `index_subtree_check_sees_marks_below`: with `C:\Users\a` SelfOnly, `C:\Users` is not subtree-deletable.
    - `index_volume_root_is_never_deletable`.
    - `index_is_case_and_slash_insensitive`: `c:/windows/system32` is protected.

- [ ] **Step 2: Run to verify they fail.** `cargo test -p space-hunter-core cleanup::` → compile errors.

- [ ] **Step 3: Implement.**
  - Fold with `char::from_u32(unit).map(|c| c.to_uppercase())`, keeping the result only when it is one BMP unit. That is close to NTFS's upcase table for everything a path rule will contain.
  - `Pattern` compiles to `Vec<Seg>` (`Literal`, `Glob(tokens)`, `AnyDepth`). Match a segment glob by backtracking over folded units.
  - The trie keys are folded segments, and each node holds an `Option<Protect>` and a "has marks below" bit.

- [ ] **Step 4: Run tests.** `cargo test -p space-hunter-core cleanup::` → PASS. `cargo clippy --workspace --all-targets -- -D warnings` → clean.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): cleanup paths, glob patterns and Protected Path index"`

---

### Task 2: Environment, built-in Categories and built-in Protected Paths

**Files:**
- Create: `src/cleanup/env.rs`, `src/cleanup/category.rs`, `src/cleanup/categories.toml`
- Modify: `Cargo.toml` (add `serde` with `derive`, and `toml`; add `windows-sys` features `Win32_System_Registry`, `Win32_UI_Shell`, `Win32_System_Com`, `Win32_System_SystemInformation`), `src/cleanup/protect.rs` (add `ProtectedPaths::builtin`)

**Interfaces:**
- Produces:
  ```rust
  // env.rs
  #[derive(Clone, Debug)] pub struct UserProfile { pub sid: String, pub path: Vec<u16> }
  #[derive(Clone, Debug, Default)] pub struct Environment {
      pub volume_root: Vec<u16>,          // "C:" (the Tree's root name)
      pub windir: Option<Vec<u16>>,
      pub program_data: Option<Vec<u16>>,
      pub program_files: Vec<Vec<u16>>,   // Program Files, (x86), (Arm) where present
      pub users: Vec<UserProfile>,        // profiles on this Volume; not S-1-5-18/19/20
      pub current_user: Option<usize>,    // index into `users`
      pub sync_roots: Vec<Vec<u16>>,      // cloud sync roots on this Volume
      pub app_files: Vec<Vec<u16>>,       // the running .exe, space-hunter.toml, the log
      pub now: i64,                       // FILETIME
  }
  impl Environment {
      /// `{volume}`, `{windir}`, `{programdata}`, `{users}` (each profile), `{user}` (current profile).
      /// Unknown placeholder → Err. A known but unset placeholder, or a result not on this Volume, → no paths.
      pub fn expand(&self, template: &str) -> Result<Vec<String>, ExpandError>;
      #[cfg(windows)] pub fn detect(volume_root: &str) -> Self;
  }

  // category.rs
  #[derive(Clone, Debug, serde::Deserialize)] #[serde(deny_unknown_fields)]
  pub struct Rule {
      pub paths: Vec<String>,                 // templates
      #[serde(default = "Scope::whole")] pub scope: Scope,
      #[serde(default)] pub kind: KindFilter, // any | file | dir
      pub min_age_days: Option<u32>,          // by last write; folders: newest file in the subtree
      pub requires_sibling: Option<String>,   // e.g. "package.json"
  }
  #[derive(Clone, Debug)] pub enum CategoryAction { Paths(Rule), EmptyRecycleBin, ComponentStoreCleanup }
  #[derive(Clone, Debug)] pub struct Category {
      pub id: String, pub name: String, pub group: String, pub description: String,
      pub risk: RiskLevel,
      pub elevated: bool,                     // needs admin to run (UI hint; run re-checks)
      pub system_owned: bool,                 // R18: backup/restore privileges while it runs
      pub always_delete: bool,                // R18: Review but deleted permanently, needs confirmation
      pub warn_if_running: Vec<String>,       // lowercase exe names
      pub action: CategoryAction,
  }
  #[derive(Clone, Debug)] pub struct CustomRule { pub name: String, pub risk: RiskLevel, pub rule: Rule }
  pub fn builtin_categories() -> &'static [Category];  // parsed once (OnceLock) from categories.toml; panics only in tests if malformed

  // protect.rs
  impl ProtectedPaths { pub fn builtin(env: &Environment) -> Self; }
  ```

- **`categories.toml` content** (one `[[category]]` per row; the `action` key defaults to `"paths"`):

  | id | group | risk | paths | scope | other |
  |---|---|---|---|---|---|
  | `windows.temp.user` | Windows | safe | `{users}\AppData\Local\Temp` | contents | `min_age_days = 1` (R16) |
  | `windows.temp.system` | Windows | safe | `{windir}\Temp` | contents | `min_age_days = 1`, elevated |
  | `windows.recycle_bin` | Windows | safe | (none) | | `action = "empty_recycle_bin"` |
  | `windows.update_cache` | Windows | safe | `{windir}\SoftwareDistribution\Download` | contents | elevated |
  | `windows.delivery_optimization` | Windows | safe | `{windir}\SoftwareDistribution\DeliveryOptimization`, `{windir}\ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache` | contents | elevated (R20) |
  | `windows.crash_dumps` | Windows | safe | `{windir}\Minidump`, `{windir}\LiveKernelReports`, `{users}\AppData\Local\CrashDumps` | contents | elevated |
  | `windows.memory_dump` | Windows | safe | `{windir}\MEMORY.DMP` | whole | `kind = "file"`, elevated |
  | `windows.error_reports` | Windows | safe | `{programdata}\Microsoft\Windows\WER\ReportArchive`, `…\ReportQueue`, `{users}\AppData\Local\Microsoft\Windows\WER\ReportArchive`, `…\ReportQueue` | contents | elevated |
  | `windows.thumbnail_cache` | Windows | safe | `{users}\AppData\Local\Microsoft\Windows\Explorer\thumbcache_*.db` | whole | `kind = "file"` |
  | `windows.old` | Windows | review | `{volume}\Windows.old` | whole | elevated, `system_owned`, `always_delete` (R18) |
  | `windows.old_installers` | Windows | review | `{users}\Downloads\*.{exe,msi,msix,msixbundle,appx,appxbundle}` | whole | `kind = "file"`, `min_age_days = 30` |
  | `windows.component_store` | Windows | expert | (none) | | `action = "component_store_cleanup"`, elevated |
  | `browser.chrome` | Browsers | safe | `{users}\AppData\Local\Google\Chrome\User Data\*\{Cache,Code Cache,GPUCache}` | contents | `warn_if_running = ["chrome.exe"]` |
  | `browser.edge` | Browsers | safe | same under `Microsoft\Edge\User Data` | contents | `["msedge.exe"]` |
  | `browser.brave` | Browsers | safe | same under `BraveSoftware\Brave-Browser\User Data` | contents | `["brave.exe"]` |
  | `browser.firefox` | Browsers | safe | `{users}\AppData\Local\Mozilla\Firefox\Profiles\*\{cache2,startupCache}` | contents | `["firefox.exe"]` |
  | `dev.node_modules` | Developer | safe | `{volume}\**\node_modules` | whole | `kind = "dir"`, `requires_sibling = "package.json"` (R17) |
  | `dev.cargo_target` | Developer | safe | `{volume}\**\target` | whole | `kind = "dir"`, `requires_sibling = "Cargo.toml"` (R17) |
  | `dev.npm_cache` | Developer | safe | `{users}\AppData\Local\npm-cache` | contents | |
  | `dev.pnpm_store` | Developer | safe | `{users}\AppData\Local\pnpm\store` | contents | description notes hard links (R17) |
  | `dev.yarn_cache` | Developer | safe | `{users}\AppData\Local\Yarn\Cache` | contents | |
  | `dev.pip_cache` | Developer | safe | `{users}\AppData\Local\pip\Cache` | contents | |
  | `dev.nuget_cache` | Developer | safe | `{users}\.nuget\packages`, `{users}\AppData\Local\NuGet\v3-cache` | contents | |
  | `dev.gradle_cache` | Developer | safe | `{users}\.gradle\caches` | contents | |

  Each Category gets a one-sentence `description` that says what regenerates it. Strings live in this file, so the UI has one place to read them from (spec: "strings in one place").

- **`ProtectedPaths::builtin` content:**
  - `Subtree`:
    - `{windir}`, with `Allow` for the Windows Category folders above (`Temp`, `SoftwareDistribution\Download`, `SoftwareDistribution\DeliveryOptimization`, the NetworkService DO cache, `Minidump`, `LiveKernelReports`, `MEMORY.DMP`);
    - every `program_files` entry;
    - `{programdata}`, with `Allow` for `Microsoft\Windows\WER\ReportArchive` and `ReportQueue`;
    - under `{volume}`: `System Volume Information`, `$Recycle.Bin` (emptied only through the shell), `$Extend`, `Boot`, `EFI`, `Recovery`, `$WinREAgent`, `$SysReset`, `pagefile.sys`, `hiberfil.sys`, `swapfile.sys`, `bootmgr`, `BOOTNXT`;
    - every sync root (R22);
    - every `app_files` entry.
  - `SelfOnly`:
    - `{volume}` and `{volume}\Users`;
    - each profile, its `AppData`, `AppData\Local`, `AppData\LocalLow` and `AppData\Roaming`, and `Desktop`, `Documents`, `Downloads`, `Pictures`, `Music`, `Videos` and `Favorites`;
    - every folder a built-in Category cleans with `scope = "contents"` (so the folder survives even if a Custom Rule targets it whole).

- [ ] **Step 1: Write the failing tests.**
  - `env.rs`:
    - `expand_users_yields_one_path_per_profile`: two profiles → two paths.
    - `expand_skips_unset_and_other_volumes`: `windir = None` → `[]`; a profile on `D:` while the Volume is `C:` → excluded.
    - `expand_rejects_unknown_placeholder`: `{home}` → `Err`.
  - `category.rs`:
    - `builtin_categories_parse`: non-empty; ids unique; every `Paths` template expands without error against a full test `Environment`; every expanded path parses as a `Pattern`.
    - `builtin_risks_and_disposals`: every `browser.*` and `dev.*` is Safe; `windows.old` is Review with `always_delete`; `windows.component_store` is Expert with a Command action.
    - `rule_rejects_unknown_fields`: TOML with `scop = "whole"` → error.
  - `protect.rs`:
    - `builtin_protects_system32_but_allows_windows_temp`.
    - `builtin_protects_sync_roots_and_app_files`.
    - `builtin_keeps_profile_folders_but_not_contents`: `…\Downloads` not deletable, `…\Downloads\setup.exe` deletable.
    - `builtin_contents_folders_survive`: `{users}\AppData\Local\Temp` itself is not deletable; its children are.
  - `env.rs` (`#[cfg(all(test, windows))]`): `detect_finds_current_profile_and_windir`. `Environment::detect` of `%SystemDrive%` has `windir` equal to `%WINDIR%`, has `current_user` set, and every listed profile path exists.

- [ ] **Step 2: Run to verify they fail.** `cargo test -p space-hunter-core cleanup::` → compile errors.

- [ ] **Step 3: Implement.**
  - `detect` gets its values as follows:
    - `windir` from `GetWindowsDirectoryW`;
    - `program_data`, `program_files` and the current profile from `SHGetKnownFolderPath` (`FOLDERID_ProgramData`, `FOLDERID_ProgramFiles`, `FOLDERID_ProgramFilesX86`, `FOLDERID_Profile`), freeing each result with `CoTaskMemFree`, plus `%ProgramFiles(Arm)%` if it exists;
    - profiles from `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\<SID>\ProfileImagePath` (expand `REG_EXPAND_SZ` with `ExpandEnvironmentStringsW`);
    - sync roots from `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager\*\UserSyncRoots` (every value) and `HKCU\Software\Microsoft\OneDrive\Accounts\*\UserFolder`;
    - `app_files` from `std::env::current_exe` plus the config and log paths (Task 3).
  - Normalize every path, run it through `GetLongPathNameW` so short names become long, and keep only paths on this Volume.

- [ ] **Step 4: Run tests.** Expected: PASS locally (pure) and in CI.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): Environment, built-in Categories and Protected Paths"`

---

### Task 3: `space-hunter.toml`: Custom Rules and user Protected Paths

**Files:**
- Create: `src/config.rs`
- Modify: `src/lib.rs` (`pub mod config;`)

**Interfaces:**
- Produces:
  ```rust
  pub struct Config {
      pub rules: Vec<CustomRule>,
      pub protect: Vec<Vec<u16>>,      // normalized; added to ProtectedPaths as Subtree
      pub problems: Vec<ConfigProblem>,
  }
  pub struct ConfigProblem { pub message: String, pub line: Option<usize> }
  pub fn parse_config(text: &str, env: &Environment) -> Config; // never fails: a bad rule is a problem, the rest load
  pub const CONFIG_FILE: &str = "space-hunter.toml";
  pub const LOG_FILE: &str = "space-hunter.log";
  #[cfg(windows)] pub fn config_dir() -> std::io::Result<PathBuf>; // .exe folder if writable, else %APPDATA%\SpaceHunter (created)
  #[cfg(windows)] pub fn load_config(dir: &Path, env: &Environment) -> Config; // missing file → empty Config
  ```
  File shape (other tables, such as Plan 4's `[settings]`, are ignored here):
  ```toml
  [protect]
  paths = ['D:\Photos', '{user}\Projects\keep-me']

  [[rule]]
  name = "Unity Library folders"
  risk = "review"                 # safe | review | expert
  paths = ['{volume}\**\Library']
  kind = "dir"
  requires_sibling = "ProjectSettings"
  min_age_days = 14
  ```

- [ ] **Step 1: Write the failing tests.**
  - `parses_rules_and_protect`: the sample above → one rule (Review, one path, sibling set) and one protected path per expansion.
  - `bad_rule_is_reported_others_load`: three rules where the second has `risk = "spicy"` → two rules, one problem with a line number.
  - `pattern_errors_are_problems`: `paths = ['relative\x']` → a problem, not a rule.
  - `duplicate_rule_names_are_problems`.
  - `unknown_tables_are_ignored`: `[settings] theme = "dark"` → no problem.
  - `empty_text_is_empty_config`.
  - Windows: `config_dir_prefers_writable_exe_dir`, which tests the writability probe on a temp folder (the probe is a separate `fn first_writable(candidates) -> PathBuf`).

- [ ] **Step 2: Run to verify they fail.**

- [ ] **Step 3: Implement.** Parse into `toml::Table` first, then deserialize each `[[rule]]` on its own so that one bad rule doesn't sink the file. Take line numbers from `toml::de::Error::span` by counting newlines. Check that every template expands and parses as a `Pattern`. Probe writability by creating and deleting `space-hunter.probe` with `CREATE_NEW`.

- [ ] **Step 4: Run tests.** PASS.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): space-hunter.toml with Custom Rules and Protected Paths"`

---

### Task 4: Finding Removable space in a Scan

**Files:**
- Create: `src/cleanup/find.rs`
- Test: inline tests that build trees with `TreeBuilder`

**Interfaces:**
- Consumes: `Tree`, `NodeFlags` (Plan 1), and Tasks 1–3.
- Produces:
  ```rust
  #[derive(Clone, Debug, Eq, PartialEq)] pub enum Source { Category(String), CustomRule(String), HandPicked }
  pub struct FoundTarget { pub node: NodeId, pub path: Vec<u16>, pub scope: Scope, pub sizes: Sizes } // sizes after filters
  pub struct Finding {
      pub source: Source, pub name: String, pub risk: RiskLevel,
      pub targets: Vec<FoundTarget>,     // sorted by allocated desc
      pub estimate: Option<Sizes>,       // sum of targets; Recycle Bin: the current user's $Recycle.Bin\<SID> subtree; DISM: None
      pub blocked: u64,                  // matched entries skipped because they are protected (UI explains this)
  }
  pub struct Rules<'a> { pub categories: &'a [Category], pub custom: &'a [CustomRule] }
  pub fn find(tree: &Tree, rules: &Rules, protection: &ProtectionIndex, env: &Environment) -> Vec<Finding>;
      // one Finding per Category or Custom Rule with at least one target or a Some(estimate) > 0; DISM always listed
  ```
  Algorithm: an explicit-stack depth-first walk from the root. Each frame carries the `States` of every live pattern and a protection `Cursor`. Prune a subtree when every pattern is dead. At a node where a pattern accepts, the first rule in order claims it: built-in Categories in file order, then Custom Rules in config order. A claimed node's subtree is not visited by other rules, so nested `node_modules` count once. A claim needs all of the following:
  - the `kind` filter passes;
  - `requires_sibling` is a sibling name (case-insensitive);
  - the node is not the root and not `CLOUD` or `ACCESS_DENIED`;
  - protection allows it. With `Whole` scope the node must be `may_delete_subtree`. If it is deletable but has protected entries below, claim each deletable child instead, recursively. With `Contents` scope the same check runs per child.

  Sizes with `min_age_days` sum only files older than `now - days`, skipping `EXTRA_LINK` files. Without it, take the node's own `Sizes`.

- [ ] **Step 1: Write the failing tests** (a helper builds a tree from `&[(path, alloc, modified, flags)]`):
  - `temp_contents_are_claimed_not_folder`: `C:\Users\a\AppData\Local\Temp\{x,y}` → one target, scope Contents, estimate = x + y.
  - `age_filter_skips_young_files`: one file older than 1 day, one newer → estimate counts the old one only.
  - `node_modules_needs_package_json`: `proj\node_modules` with `proj\package.json` → claimed; `other\node_modules` without it → not.
  - `nested_node_modules_count_once`: `p\node_modules\dep\node_modules` → one target.
  - `first_rule_wins`: a Custom Rule matching the same Temp folder → the Category gets it; the rule doesn't.
  - `catch_all_rule_never_claims_protected`: Custom Rule `{volume}\**`, Safe, against a tree with `Windows\System32\x`, `Users\a\Documents\d.txt` and `Users\a\Documents\proj\node_modules\...` →
    - no target is the root, `Users`, `Users\a`, `Documents` or anything under `Windows`;
    - `d.txt` is a target;
    - `blocked > 0`.
  - `protected_below_splits_claim`: a rule on `C:\data` with `C:\data\keep` protected by the user → targets are `data`'s other children.
  - `cloud_nodes_are_not_claimed`: a `CLOUD` folder under a matching path → not a target.
  - `extra_links_add_nothing`: an `EXTRA_LINK` file under a target → estimate unchanged.
  - `recycle_bin_estimate_from_tree`: `C:\$Recycle.Bin\S-1-5-21-x\$R1.bin` with the current user's SID `S-1-5-21-x` → the Recycle Bin finding's estimate equals that subtree.
  - `component_store_always_listed_without_estimate`.
  - `find_is_linear`: a 200 000-node synthetic tree with `{volume}\**\node_modules` finishes in under 1 s in debug (a guard against accidental quadratic behaviour).

- [ ] **Step 2: Run to verify they fail.** `cargo test -p space-hunter-core cleanup::find` → compile error.

- [ ] **Step 3: Implement** `find` to the algorithm above. Expand templates once per call. Keep each `Pattern` with its owning rule index.

- [ ] **Step 4: Run tests.** PASS.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): find Removable space in a Scan"`

---

### Task 5: The Cleanup Plan

**Files:**
- Create: `src/cleanup/plan.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug)] pub struct Filter { pub kind: KindFilter, pub min_age_days: Option<u32>, pub requires_sibling: Option<String> }
  #[derive(Clone, Debug)] pub struct PlanTarget { pub path: Vec<u16>, pub scope: Scope, pub filter: Filter, pub estimate: Sizes }
  #[derive(Clone, Debug)] pub enum PlanAction { Paths(Vec<PlanTarget>), EmptyRecycleBin, ComponentStoreCleanup }
  #[derive(Clone, Debug)] pub struct PlanItem {
      pub source: Source, pub name: String, pub risk: RiskLevel,
      pub disposal: Disposal, pub action: PlanAction,
      pub estimate: Option<u64>,          // allocated bytes; None = unknown
      pub elevated: bool, pub system_owned: bool,
      pub warn_if_running: Vec<String>,
      pub acknowledged_running: bool,     // the UI warned and the user went ahead
      pub needs_confirmation: bool,       // permanent delete of non-Safe content (R18, or switched by the user)
      pub confirmed: bool,
  }
  pub struct CleanupPlan { pub volume_root: Vec<u16>, items: Vec<PlanItem> }
  impl CleanupPlan {
      pub fn new(volume_root: &[u16]) -> Self;
      pub fn items(&self) -> &[PlanItem];
      pub fn add_finding(&mut self, finding: &Finding, targets: Option<&[usize]>) -> Result<usize, PlanError>; // None = all
      pub fn add_hand_picked(&mut self, tree: &Tree, node: NodeId, protection: &ProtectionIndex) -> Result<usize, PlanError>;
      pub fn remove(&mut self, item: usize);
      pub fn set_disposal(&mut self, item: usize, d: Disposal) -> Result<(), PlanError>;
      pub fn acknowledge_running(&mut self, item: usize);
      pub fn confirm_permanent(&mut self, item: usize);
      pub fn summary(&self, ctx: &PlanContext) -> PlanSummary;
  }
  pub struct PlanContext {
      pub elevated: bool,
      pub running: Vec<String>,           // lowercase exe names
      pub recycle: RecycleCapacity,
  }
  #[derive(Copy, Clone, Debug)] pub enum RecycleCapacity { Disabled, Free(u64) /* bytes until the bin overflows */ }
  pub struct PlanSummary { pub freed_now: u64, pub freed_after_empty: u64, pub unknown: usize, pub warnings: Vec<PlanWarning> }
  #[derive(Clone, Debug, Eq, PartialEq)] pub enum PlanWarning {
      AppRunning { item: usize, exe: String },
      NeedsElevation { item: usize },
      RecycleOverflow { item: usize, bytes: u64 },
      RecycleDisabled { item: usize },
      NeedsConfirmation { item: usize },
      NotCancellable { item: usize },     // DISM (R21)
  }
  #[derive(Debug, Eq, PartialEq)] pub enum PlanError { Protected, IsRoot, AlreadyIncluded, NotADirectory, DisposalFixed, NoSuchItem }
  ```
  Rules:
  - Disposal comes from `RiskLevel::default_disposal`. Items with `always_delete` get `Delete` and `needs_confirmation`. Command actions get `Command` and can't be changed (`DisposalFixed`).
  - `Recycle → Delete` sets `needs_confirmation`. `Delete → Recycle` is allowed for Safe items.
  - Hand-picked items are Review and Recycle. They must pass `may_delete_subtree` (otherwise `Protected`) and can't be the root.
  - A target inside a target already in the plan → `AlreadyIncluded`. A target containing ones already there replaces them, so estimates are never counted twice.
  - `freed_now` sums the estimates of Delete and Command items. `freed_after_empty` sums the estimates of Recycle items. Overflow is checked against the running total of Recycle items, in plan order.

- [ ] **Step 1: Write the failing tests.**
  - `safe_items_delete_review_items_recycle`.
  - `summary_splits_now_and_after_empty`: Safe 100 + Review 50 + DISM (unknown) → `freed_now 100`, `freed_after_empty 50`, `unknown 1`, plus `NotCancellable`.
  - `hand_picked_is_review_recycle`, `hand_picked_protected_is_rejected`, `hand_picked_root_is_rejected`.
  - `nested_targets_are_not_counted_twice`: add `C:\p\node_modules\x` by hand after `C:\p\node_modules` → `AlreadyIncluded`. Add `C:\p` after it → it replaces the nested one, and the estimate equals `C:\p`.
  - `recycle_overflow_warns`: `Free(60)` with two Recycle items of 50 → `RecycleOverflow` on the second only. `Disabled` → `RecycleDisabled` on both.
  - `switching_to_delete_needs_confirmation`.
  - `windows_old_needs_confirmation` (`always_delete`).
  - `running_browser_warns_until_acknowledged`.
  - `elevated_items_warn_when_not_elevated`.

- [ ] **Step 2: Run to verify they fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run tests.** PASS.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): Cleanup Plan with estimates and warnings"`

---

### Task 6: Shared folder listing

**Files:**
- Create: `src/fs/mod.rs`, `src/fs/dirlist.rs` (`#[cfg(windows)]`)
- Modify: `src/scan/walk.rs` (use `fs::dirlist`; no behaviour change), `src/lib.rs` (`mod fs;`)

**Interfaces:**
- Produces:
  ```rust
  pub(crate) struct Handle(HANDLE);                                     // moved from walk.rs; closes on drop
  pub(crate) fn open_dir(path: &[u16], access: u32) -> io::Result<Handle>; // \\?\, BACKUP_SEMANTICS | OPEN_REPARSE_POINT, share all
  pub(crate) struct DirEntry<'b> { pub name: &'b [u16], pub attributes: u32, pub reparse_tag: u32,
                                   pub allocated: u64, pub logical: u64, pub modified: i64, pub file_id: Option<u128> }
  pub(crate) struct Lister { buf: Vec<u64>, both_class: bool }          // 64 KiB buffer, reused
  impl Lister { pub(crate) fn list(&mut self, dir: &Handle, f: impl FnMut(DirEntry<'_>)) -> io::Result<()>; }
  pub(crate) fn final_path(h: &Handle) -> io::Result<Vec<u16>>;         // GetFinalPathNameByHandleW, normalized DOS form
  ```

- [ ] **Step 1: Write the failing test.** `dirlist_lists_names_and_attributes` (Windows): a temp folder with a file, a subfolder and a junction → three entries, the junction has a name-surrogate tag. `final_path_resolves_junction_parent`: opening `tmp\j\inner` through junction `j → tmp\real` gives a final path under `tmp\real`.

- [ ] **Step 2: Run to verify it fails.**

- [ ] **Step 3: Implement** by moving the listing code (`read_raw`, the class fallback, `Handle`, `open_dir`) out of `walk.rs`. Walk keeps its batching and policy. Leave Plan 1's deferred follow-up ("re-read the listing class flag once per folder") alone here; just keep the current behaviour.

- [ ] **Step 4: Run tests.** All Plan 1 tests still pass, and the `fixtures` CI job stays green (MFT and Walk still agree).

- [ ] **Step 5: Commit.** `git commit -m "refactor(core): share folder listing between Walk Scan and cleanup"`

---

### Task 7: Permanent delete of one target

**Files:**
- Create: `src/cleanup/delete.rs` (`#[cfg(windows)]`), `src/system.rs`
- Modify: `src/lib.rs`

**Interfaces:**
- Consumes: `fs::dirlist`, `PlanTarget`, `ProtectionIndex`, `CancelToken` (Plan 1).
- Produces:
  ```rust
  // cleanup/run.rs report types live with run (pure), used here:
  #[derive(Clone, Debug, Eq, PartialEq)] pub enum SkipReason { Locked, AccessDenied, Protected, Cloud, Changed, TooLong, Other(u32) }
  #[derive(Clone, Debug)] pub struct Skipped { pub path: Vec<u16>, pub reason: SkipReason }
  #[derive(Default, Debug)] pub struct TargetOutcome { pub freed: u64, pub files: u64, pub dirs: u64,
                                                       pub skipped: Vec<Skipped> /* ≤ 1000 */, pub skipped_count: u64 }
  #[derive(Default)] pub struct CleanupProgress { /* AtomicU64: files, bytes; AtomicUsize: item */ }

  pub(crate) fn delete_target(t: &PlanTarget, protection: &ProtectionIndex, now: i64,
                              cancel: &CancelToken, progress: &CleanupProgress, out: &mut TargetOutcome) -> Result<(), CleanupError>;

  // system.rs
  pub fn now_filetime() -> i64;
  pub fn running_processes() -> Vec<String>;      // lowercase exe names, Toolhelp32 snapshot
  pub fn free_bytes(volume_root: &str) -> io::Result<u64>;
  pub(crate) struct PrivilegeGuard;               // enables SeBackup/SeRestore; restores the previous state on drop (R18)
  impl PrivilegeGuard { pub(crate) fn backup_restore() -> io::Result<Self>; }
  ```
  Algorithm:
  1. Open the target root with `open_dir`, or open it as a file. Not found → success with nothing done.
  2. Take `final_path` and normalize it.
     - A final path other than the planned one (case and short names aside) → `Changed`: a link was put in the way since the Scan.
     - A final path that fails protection (`may_delete_subtree` for Whole, `may_delete` for each child for Contents) → `Protected`.
     - A kind that no longer matches `filter.kind`, or a `requires_sibling` that is gone → `Changed`.
  3. Walk with an explicit stack, never recursing, and use the folder's final path plus the child's name for every protection check.
     - Name-surrogate reparse entries are deleted as links and never entered.
     - `OFFLINE`, `RECALL_ON_OPEN` and `RECALL_ON_DATA_ACCESS` entries → `Cloud`.
     - Files younger than `min_age_days` are left alone and not reported.
  4. To delete a file:
     - Open it with `DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE`, `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS`, sharing read, write and delete.
     - Read `FileStandardInfo` (`AllocationSize`, `NumberOfLinks`).
     - Set `FileDispositionInfoEx` with `DELETE | POSIX_SEMANTICS | IGNORE_READONLY_ATTRIBUTE`. On `ERROR_INVALID_PARAMETER` or `ERROR_NOT_SUPPORTED` (FAT/exFAT), clear `READONLY` through `FileBasicInfo` and use `FileDispositionInfo`.
     - `freed += AllocationSize` only when `NumberOfLinks == 1`.
  5. Errors:
     - `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION` → `Locked`.
     - `ERROR_ACCESS_DENIED` → `AccessDenied`.
     - Not found → ignored.
     - Anything else → `Other(code)`.
  6. Folders are deleted after their children by the same disposition call. `ERROR_DIR_NOT_EMPTY` is expected when something was skipped and is not reported. With Contents scope the root folder is kept.
  7. Check `cancel` between entries. Update `progress` every 256 entries.

- [ ] **Step 1: Write the failing tests** (`#[cfg(all(test, windows))]`, temp folders, `protection` built from `ProtectedPaths` naming paths inside the temp folder):
  - `delete_whole_removes_tree_and_reports_freed`: three files in nested folders → all gone; `freed` > 0; `files == 3`.
  - `delete_contents_keeps_folder`.
  - `delete_removes_junction_not_target`: `t\j → outside\keep.txt` (`mklink /J`) → `j` is gone, `outside\keep.txt` remains.
  - `delete_removes_symlink_not_target`: the same with `mklink /D` (skip with a message if creating the symlink fails without Developer Mode; CI is elevated so it works there).
  - `delete_checks_final_path`: target `t\j\sub` where `j → protected\` → `Changed`; `prot\sub` by its own path → `Protected`; nothing deleted.
  - `delete_skips_protected_descendant`: `t\keep` protected → everything else in `t` is gone, `t\keep` and `t` remain, and `t\keep` is reported as `Protected`.
  - `delete_skips_locked_and_continues`: one file held open with share mode 0 → `Locked`, the others are deleted, the result is `Ok`.
  - `delete_skips_offline_files`: `SetFileAttributesW(FILE_ATTRIBUTE_OFFLINE)` on one file → `Cloud`, the file remains.
  - `delete_counts_freed_only_for_last_link`: `t\a` hard-linked from `outside\a2` → `a` is deleted and contributes 0 to `freed`; `outside\a2` still has its contents.
  - `delete_handles_readonly_and_long_paths`: a read-only file and a file at a path over 300 characters → both gone.
  - `delete_respects_min_age`: set one file's last write to 3 days ago (`SetFileTime`) and keep one fresh, with `min_age_days = 1` → the old one is gone, the fresh one remains, and the folder remains.
  - `delete_rechecks_target`: plan says `Dir` but the path is now a file → `Changed`. `requires_sibling = "package.json"` removed after planning → `Changed`.
  - `delete_stops_when_cancelled`: pre-cancelled token → `Err(Cancelled)`, nothing deleted.
  - `privilege_guard_restores_state` (elevated only, otherwise return early): after drop, `SeRestorePrivilege` is back to its previous enabled state.

- [ ] **Step 2: Run to verify they fail** (Windows CI). `cargo test -p space-hunter-core cleanup::delete` → compile error.

- [ ] **Step 3: Implement** to the algorithm above. Add `windows-sys` features `Win32_System_Diagnostics_ToolHelp` and `Win32_Security_Authorization` if `AdjustTokenPrivileges` needs it (it is in `Win32_Security`).

- [ ] **Step 4: Run tests.** PASS on `windows-latest` and `windows-11-arm`.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): handle-based permanent delete that never follows links"`

---

### Task 8: Recycling, the Recycle Bin and DISM

**Files:**
- Create: `src/cleanup/shell.rs` (`#[cfg(windows)]`)

**Interfaces:**
- Produces:
  ```rust
  pub struct RecycleBinInfo { pub bytes: u64, pub items: u64 }
  pub fn query_recycle_bin(volume_root: &str) -> io::Result<RecycleBinInfo>;  // SHQueryRecycleBinW (current user)
  pub fn recycle_capacity(volume: &VolumeInfo) -> RecycleCapacity;          // R19: BitBucket MaxCapacity/NukeOnDelete, default 5%; minus current bin bytes
  pub(crate) fn empty_recycle_bin(volume_root: &str) -> io::Result<()>;      // SHEmptyRecycleBinW, NOCONFIRMATION|NOPROGRESSUI|NOSOUND
  pub(crate) fn recycle(paths: &[Vec<u16>]) -> io::Result<()>;               // SHFileOperationW FO_DELETE, ALLOWUNDO|NOCONFIRMATION|NOERRORUI|SILENT
  pub(crate) fn recycle_target(t: &PlanTarget, protection: &ProtectionIndex, now: i64,
                               cancel: &CancelToken, out: &mut TargetOutcome) -> Result<(), CleanupError>;
      // same re-checks as delete_target steps 1–3; Whole → the root itself; Contents or filters → matching
      // children in batches of 64; paths ≥ MAX_PATH → TooLong; cloud → Cloud
  pub(crate) fn component_store_cleanup() -> Result<(), CleanupError>;      // %WINDIR%\System32\dism.exe /Online /Cleanup-Image /StartComponentCleanup /Quiet; non-zero exit → error with code
  pub(crate) fn dism_command() -> Vec<String>;                              // pure, for tests
  ```

- [ ] **Step 1: Write the failing tests.**
  - `dism_command_is_exact`: pure.
  - `capacity_from_registry_values`: a pure helper `capacity(max_mb: Option<u32>, nuke: Option<u32>, total_bytes, bin_bytes) -> RecycleCapacity`:
    - `None, None, 100 GB, 1 GB` → `Free(4 GB)`;
    - `nuke = 1` → `Disabled`;
    - a bin already over capacity → `Free(0)`.
  - `recycle_moves_file_to_bin` (gated by `SPACE_HUNTER_SYSTEM_TESTS`): recycle a temp file with unique contents → the file is gone and `query_recycle_bin` `items` went up by ≥ 1.
  - `recycle_skips_too_long_paths`: a target with a path over `MAX_PATH` → `TooLong`, the file remains (not gated; the shell is never called).
  - `recycle_target_checks_protection`: the same as `delete_checks_final_path` → `Changed` through the junction, `Protected` by its own path.

- [ ] **Step 2: Run to verify they fail.**

- [ ] **Step 3: Implement.** Map the Volume to `{guid}` with `GetVolumeNameForVolumeMountPointW`. Build `SHFileOperationW`'s `pFrom` as a double-NUL-terminated list of plain (non-`\\?\`) paths. After a recycle, a path that still exists has failed: re-check each path and report `Locked` or `AccessDenied` from a follow-up open attempt.

- [ ] **Step 4: Run tests.** PASS (gated ones in CI).

- [ ] **Step 5: Commit.** `git commit -m "feat(core): recycle, Recycle Bin and component store cleanup"`

---

### Task 9: Running a plan, and the log

**Files:**
- Create: `src/cleanup/run.rs`, `src/cleanup/log.rs`

**Interfaces:**
- Produces:
  ```rust
  // run.rs (types pure, run_plan Windows)
  #[derive(Clone, Debug, Eq, PartialEq)] pub enum ItemStatus { Done, Partial, NotRun(PlanWarning), Failed(String), Cancelled }
  pub struct ItemReport { pub item: usize, pub status: ItemStatus, pub freed_now: u64, pub sent_to_bin: u64,
                          pub files: u64, pub skipped: Vec<Skipped>, pub skipped_count: u64 }
  pub struct CleanupReport { pub items: Vec<ItemReport>, pub freed_now: u64, pub sent_to_bin: u64,
                             pub free_space_delta: i64, pub cancelled: bool, pub elapsed: Duration, pub log_path: PathBuf }
  #[derive(Debug)] pub enum CleanupError { Cancelled, Log(io::Error), Io(io::Error) }
  pub struct RunContext<'a> { pub volume: &'a VolumeInfo, pub env: &'a Environment, pub protection: &'a ProtectionIndex, pub log_path: PathBuf }
  #[cfg(windows)]
  pub fn run_plan(plan: &CleanupPlan, ctx: &RunContext, progress: &CleanupProgress, cancel: &CancelToken) -> Result<CleanupReport, CleanupError>;

  // log.rs
  pub fn format_timestamp(filetime: i64) -> String;  // "2026-12-19T10:22:31Z", pure civil-from-days
  pub fn escape_path(path: &[u16]) -> String;        // UTF-8; unpaired surrogates as \u{d800}; control chars escaped
  pub(crate) struct CleanupLog { /* BufWriter<File>, appends */ }
  impl CleanupLog { pub(crate) fn open(path: &Path) -> io::Result<Self>; /* rotates to .1 above 10 MiB */ }
  ```
  Run order and gates:
  1. Open the log first. If that fails → `Err(Log)` and nothing runs (spec: "running one writes a log").
  2. Write a `RUN start` line, then record `free_bytes` and `running_processes`.
  3. Recompute `summary` with a fresh `PlanContext`. An item whose warning still applies does not run (`NotRun`):
     - `AppRunning` not acknowledged;
     - `NeedsElevation`;
     - `RecycleOverflow` or `RecycleDisabled` on a Recycle item;
     - `NeedsConfirmation` not confirmed.
  4. Run the items in this order:
     - `EmptyRecycleBin` first (Review Focus 7; freed = bin bytes before − after);
     - then the Delete items, in plan order (`system_owned` items wrapped in `PrivilegeGuard`);
     - then the Recycle items (`sent_to_bin` = bin bytes after − before for that item);
     - then `ComponentStoreCleanup` last (freed = the Volume's free-space delta across the call).
  5. Status: `Partial` when anything was skipped. When cancelled, the current item is `Cancelled`, later ones are `NotRun`, and `cancelled = true`.
  6. Log lines (R23):
     - `ITEM`: name, risk, disposal, estimate;
     - `TARGET <path>` with its outcome;
     - `SKIP <reason> <path>`, capped;
     - `ITEM end`;
     - `RUN end`: totals, `free_space_delta`, `cancelled`.

- [ ] **Step 1: Write the failing tests.**
  - `log.rs` (pure):
    - `timestamp_formats_known_filetime`: `133_000_000_000_000_000` gives the matching UTC string; also check 1601-01-01 and a leap day.
    - `escape_path_keeps_lone_surrogate_visible`.
  - `run.rs` (Windows, temp folders, an `Environment` pointed at them):
    - `run_deletes_safe_and_writes_log`: two Safe targets → gone. The log has `RUN start`, two `TARGET` lines and `RUN end`. `freed_now` > 0.
    - `run_refuses_unconfirmed_permanent`: a Review item switched to Delete without `confirm_permanent` → `NotRun(NeedsConfirmation)`, files remain.
    - `run_refuses_recycle_overflow`: a `RunContext` whose capacity source reports `Free(0)` (inject through a `#[cfg(test)]` override) → `NotRun(RecycleOverflow)`, files remain, the shell is never called.
    - `run_empties_bin_before_recycling`: with a test seam recording the call order, the plan [Recycle item, EmptyRecycleBin] executes EmptyRecycleBin first.
    - `run_skips_app_running_unless_acknowledged`: `warn_if_running = [<current test exe name>]` → `NotRun(AppRunning)`; with acknowledgement it runs.
    - `run_without_log_does_nothing`: a log path inside a missing read-only folder → `Err(Log)`, files remain.
    - `run_cancel_marks_items`: cancel from `progress` after the first file (a test hook) → the first item is `Cancelled`, the second is `NotRun`, `cancelled == true`, and the log has `RUN end … cancelled=true`.

- [ ] **Step 2: Run to verify they fail.**

- [ ] **Step 3: Implement.** Test seams are `#[cfg(test)]` function pointers in a `RunHooks` struct (shell calls, capacity, a cancel trigger), with no traits in the public API.

- [ ] **Step 4: Run tests.** PASS on both Windows targets.

- [ ] **Step 5: Commit.** `git commit -m "feat(core): run a Cleanup Plan with gates, report and log"`

---

### Task 10: End-to-end on the fixture disk, and the `cleanup` example

**Files:**
- Create: `crates/space-hunter-core/examples/cleanup.rs`, `crates/space-hunter-core/tests/cleanup.rs`
- Modify: `xtask/src/fixtures.rs` (add a cleanup layout), `.github/workflows/ci.yml` (fixtures job: run `tests/cleanup.rs` ignored tests after the equivalence test, then the example in dry-run)

**Interfaces:**
- Consumes: everything above plus Plan 1's `scan`.
- Produces: `cargo run --release -p space-hunter-core --example cleanup -- C: [--list] [--plan safe|safe,review|<id>,…] [--run]`.
  - `--list` (the default) scans and prints each Finding: group, name, Risk Level, estimate, target count and `blocked`.
  - `--plan` builds a plan and prints the summary and warnings (a dry run).
  - `--run` also asks for `yes` on stdin, runs the plan, and prints the report and the log path. `--run` refuses non-Safe items unless they are listed by id.

- **Fixture layout.** `xtask fixtures create` adds the following under `cleanup\` on the fixture Volume:
  - a fake profile `Users\t\AppData\Local\Temp\{old.tmp (last write 3 days ago), new.tmp}`;
  - `Users\t\AppData\Local\Google\Chrome\User Data\Default\Cache\Cache_Data\f_000001`;
  - `Users\t\code\app\{package.json, node_modules\dep\index.js}`;
  - `Users\t\code\lib\node_modules\x` without `package.json`;
  - `Windows\System32\keep.dll`;
  - `Windows\Temp\old.log` (3 days old);
  - a junction `Users\t\code\app\node_modules\linked → ..\..\..\outside`, with `outside\precious.txt`.

- [ ] **Step 1: Write the failing test** `tests/cleanup.rs` (`#![cfg(windows)]`, `#[ignore]`, reads `SPACE_HUNTER_FIXTURE`), `fixture_safe_cleanup`:
  - MFT-scan the fixture.
  - Build an `Environment` by hand: `windir = <fx>:\cleanup\Windows`, one profile `<fx>:\cleanup\Users\t`, no sync roots.
  - Run `find`, then plan every Safe finding and run it.
  - Assert these are **gone**:
    - `old.tmp`;
    - the Chrome cache file;
    - `app\node_modules` (including the junction itself);
    - `Windows\Temp\old.log`.
  - Assert these **remain**:
    - `new.tmp`;
    - the `Temp` folder;
    - the `Cache_Data` folder;
    - `lib\node_modules`;
    - `keep.dll`;
    - `outside\precious.txt`.
  - Assert the log exists with `RUN end`, and that `free_space_delta >= 0`.
  - Second test, `fixture_recycle_overflow_is_refused`, gated by `SPACE_HUNTER_SYSTEM_TESTS`: set the fixture Volume's `BitBucket\Volume\{guid}\MaxCapacity = 1` (MB) and restore it in a drop guard. A hand-picked 8 MiB file → `NotRun(RecycleOverflow)` and the file remains.

- [ ] **Step 2: Run to verify it fails.** Locally, `cargo test -p space-hunter-core --test cleanup -- --ignored` fails with "SPACE_HUNTER_FIXTURE not set". In CI it fails until the layout exists.

- [ ] **Step 3: Implement** the fixture layout (set old timestamps with `SetFileTime`) and the example. The example's `--run` needs `yes` typed on stdin and prints the log path.

- [ ] **Step 4: Add the CI steps and run them.** In the `fixtures` job, after the equivalence test:
  - `cargo test -p space-hunter-core --test cleanup -- --ignored --nocapture` with `SPACE_HUNTER_SYSTEM_TESTS: "1"`;
  - `cargo run --release -p space-hunter-core --example cleanup -- $env:SystemDrive --plan safe` (a dry run, reported, never `--run` on the runner's system drive).

  Push and confirm `fixtures` is green on the PR. If a fixture assertion fails because Windows behaves differently from this plan (for example, POSIX delete semantics on the VHDX), stop and report. Do not loosen the assertion.

- [ ] **Step 5: Commit.** `git commit -m "test(core): cleanup end-to-end on the fixture disk; cleanup example"`

---

## Done when

- `cargo test --workspace` passes on macOS/Linux (pure modules) and on both Windows CI targets. The `fixtures` job is green, including `fixture_safe_cleanup`.
- `cargo clippy --workspace --all-targets -- -D warnings` is clean, and `space-hunter-core` still has no UI dependency.
- By hand on a real Windows machine:
  - `cleanup -- C: --list` shows Temp, browser and developer findings whose estimates are within 10% of Explorer's "Size on disk" for the same folders.
  - `--plan safe --run` frees space, writes `space-hunter.log`, and its `free_space_delta` is within 10% of `freed_now`. Locked files appear as skipped in both the report and the log.
- `docs/roadmap.md` links this plan and records Plan 2's status and deferred follow-ups.

# Roadmap

Spec: [docs/superpowers/specs/2026-12-18-space-hunter-design.md](superpowers/specs/2026-12-18-space-hunter-design.md). One plan per subsystem; each ends in working, testable software.

1. **Core scan engine**: tree, Volumes, Walk Scan, MFT Scan, fixtures, benchmarks, `scan` example CLI. → [plan](superpowers/plans/2026-12-18-core-scan-engine.md)
2. **Cleanup engine**: Categories, Custom Rules, Risk Levels, Protected Paths, Cleanup Plan, deletion, log. → [plan](superpowers/plans/2026-12-19-cleanup-engine.md) (rulings R16–R23 confirmed; ready to start)
3. **Tunables**: pagefile, hibernation, System Restore, Reserved Storage, Recycle Bin quota, VHDX compaction, revert. *(plan to be written)*
4. **GPUI app**: drive list, treemap, tree table, by-type view, Cleanup view, elevation relaunch, settings, theming. *(plan to be written)*
5. **Release**: portable `.exe` for x64/ARM64, size and startup checks, GitHub releases. *(plan to be written)*
6. **v1.1**: Snapshots and "what grew". *(later)*

## Plan 1 status (2026-12-18)

Implemented and CI-green (Windows x64 + ARM64, NTFS/exFAT/WOF fixture equivalence). Rulings R1–R15 are recorded in the plan and spec.

**Still required by Plan 1's "Done when":** a release `scan` example run on a real NVMe machine to confirm the < 5 s / 2M-entry MFT target (CI runner: 1.45M entries in 10.2 s, disk-bound).

**Known follow-ups (from reviews, deferred):**
- Progress: semantics differ (MFT counts slots, Walk counts entries); no reset on MFT→Walk fallback; add phase/total hints before Plan 4.
- `scan()` fallback drops the original MFT error if Walk also fails.
- MFT chunk-buffer pool is unbounded (≈ (9 + threads) × 4 MiB); bound it or document.
- Don't call `mft_scan` from inside the global rayon pool ("Scan all" must use plain threads).
- Bound the MFT read by the boot-sector volume size rather than the quota-limited `total_bytes`.
- `list_volumes()` can block on disconnected network drives (call off the UI thread); misses folder-mounted volumes; `free`/`total` mix quota and disk-wide figures.
- Expose MFT damaged/bad record counts in `ScanResult`; make `ntfs` module non-public API.
- Walk: re-read the listing class flag once per folder; R14 costs one query per zero-allocation file on SMB shares that report 0 for everything.
- Unaccounted Space breakdown (metafiles, `$I30`, `$Extend`, ADS) so the UI can explain it.
- Bench's bytes/entry assert reduces to `size_of::<Node>() <= 64`; add an in-memory MFT parse benchmark; build() peak ≈ 2.5× final.
- Test gaps: mid-scan cancel, FAT32 fixture, tree edge cases (non-root `parent()`, orphan subtrees).
- Example/xtask polish: progress thread drop guard, `human()` rounding, arg parsing, `$CARGO`, fixture `destroy` error reporting.

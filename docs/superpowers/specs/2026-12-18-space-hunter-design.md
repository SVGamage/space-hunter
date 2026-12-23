# Space Hunter — Design

Agreed 2026-12-18. Vocabulary: [GLOSSARY.md](../../../GLOSSARY.md). Decisions: [docs/adr/](../../adr/).

## Product

A portable Windows desktop tool for power users that shows where a Volume's space went and gets it back. Rust; open source (MIT OR Apache-2.0); no network access at all (ADR 0003).

## Scanning

- Start screen: every Volume with used/free space; pick one to Scan, or "Scan all".
- MFT Scan when elevated on NTFS; parallel Walk Scan otherwise (FAT/exFAT, network, not elevated). Both produce the same in-memory tree (ADR 0001).
- Headline size is **Allocated Size**, hard links counted once; Logical Size is a second column.
- v1 keeps Scans in memory only; the data layout must allow a **Snapshot** ("what grew since last time") in v1.1.

## Views

Treemap (squarified, cushion-shaded) and tree table (Allocated Size, Logical Size, file count, % of parent, last modified), linked by selection; a by-file-type breakdown; a Cleanup view.

## Getting space back

- **Removable** Categories (built-in, declarative data in `core`):
  - Windows Safe: user/system Temp, Recycle Bin, `SoftwareDistribution\Download`, Delivery Optimization cache, crash dumps and WER reports, thumbnail cache.
  - Windows Review: `Windows.old`, old installers in Downloads.
  - Windows Expert: component store cleanup via DISM `/StartComponentCleanup`.
  - Browsers Safe: Chrome, Edge, Firefox, Brave caches, all profiles.
  - Developer Safe/Review: `node_modules`, Cargo `target`, npm/pnpm/yarn/pip/NuGet/Gradle caches.
- **Tunables**, applied by the app through official interfaces (`powercfg`, WMI `Win32_PageFileSetting`, `vssadmin resize shadowstorage`, DISM), each showing current value → proposed value → space gained, a "requires reboot" flag and one-click revert where Windows allows: pagefile size, hibernation file, System Restore quota, Reserved Storage, Recycle Bin maximum size, WSL/Docker virtual disk compaction.
- **Custom Rules**: user TOML patterns that mark paths Removable with a chosen Risk Level.
- **Risk Levels**: Safe / Review / Expert. **Protected Paths** cannot be touched, not even by Custom Rules.
- Nothing destructive happens outside a **Cleanup Plan**; running one writes a log.
- Safe Categories delete permanently; Review/Expert and hand-picked items go to the Recycle Bin; the plan shows "freed now" and "freed after emptying Recycle Bin" (ADR 0005).
- Locked files are skipped and reported; warn before cleaning an open browser's cache. Never kill processes; no delete-on-reboot in v1.

## Platform

- Windows 10 1809+ and Windows 11, x64 and ARM64.
- UI: GPUI + gpui-component, pinned to an exact version; all logic in `space-hunter-core` with no UI dependency (ADR 0002).
- Starts non-elevated; relaunches itself elevated when needed (ADR 0004).
- Follows Windows light/dark and accent colour; English only, strings in one place.
- Settings and Custom Rules: `space-hunter.toml` next to the `.exe` if writable, else `%APPDATA%\SpaceHunter\`.
- Portable single `.exe`, static CRT.

## Performance targets (acceptance criteria)

- MFT Scan of ~2M entries < 5 s on NVMe.
- Walk Scan disk-bound, all cores.
- ≤ 64 bytes per entry in memory; names in one shared pool.
- 60 fps at 4K while navigating treemap and tree.
- Cold start to drive list < 300 ms.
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
- Scans never open file contents, so cloud placeholders (OneDrive) are never downloaded; a placeholder's Allocated Size is what is actually on disk.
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

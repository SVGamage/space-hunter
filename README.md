# Space Hunter

A fast, portable Windows tool that shows where a drive's space went and what can be done to get it back.

- **Scan** a Volume in seconds by reading the NTFS MFT directly (with admin rights), or by walking folders in parallel otherwise.
- **See** where space went: a treemap and a tree table that stay in sync, plus a breakdown by file type, all measured in Allocated Size.
- **Reclaim** space with a reviewed Cleanup Plan: Removable Categories (temp files, caches, developer junk), Tunables (pagefile, hibernation file, System Restore), and your own Custom Rules. Every action has a Risk Level.
- **Offline**: no network access, no telemetry.

Windows 10 1809+ / Windows 11, x64 and ARM64. Written in Rust with [GPUI](https://gpui.rs).

## Docs

- [GLOSSARY.md](GLOSSARY.md): the project's vocabulary
- [docs/adr/](docs/adr/): architectural decisions
- [docs/roadmap.md](docs/roadmap.md): roadmap and implementation plans

## Build

```
cargo build --release
cargo test
cargo xtask <task>
```

## License

Dual-licensed under MIT or Apache-2.0, at your option.

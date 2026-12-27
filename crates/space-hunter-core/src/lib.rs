//! Space Hunter core: everything that is not drawing.
//!
//! Vocabulary follows `GLOSSARY.md` at the repository root; architectural
//! decisions live in `docs/adr/`. This crate must never depend on a UI crate
//! (ADR 0002).
pub mod cleanup;
pub mod config;
pub mod duplicates;
pub mod export;
#[cfg(windows)]
mod fs;
pub mod ntfs;
pub mod scan;
pub mod search;
pub mod snapshot;
#[cfg(windows)]
pub mod system;
pub mod tree;
pub mod tunable;
pub mod update;
pub mod view;
#[cfg(windows)]
pub mod volume;

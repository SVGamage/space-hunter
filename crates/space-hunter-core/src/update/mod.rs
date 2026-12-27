//! Updates of the app itself, only when the user asks for one (ADR 0007).
//!
//! A release has a small signed file that names its version and its files
//! ([`notice`]). The app fetches it, and then the new .exe, and refuses both
//! if they are not what the owner signed.
#[cfg(windows)]
mod cng;
pub mod keys;
mod notice;
pub mod signature;
#[cfg(windows)]
mod swap;
mod version;
#[cfg(windows)]
pub mod web;

#[cfg(windows)]
pub use notice::read;
pub use notice::{MAX_NOTICE, Machine, Notice, NoticeError, Offered};
#[cfg(windows)]
pub use swap::{
    CannotUpdate, IsRunning, PrepareError, StartError, SwapError, Waiting, is_this_program,
    possible, prepare, tidy,
};
pub use version::Version;

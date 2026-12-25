//! Finding files and folders in a finished Scan by name, size, age and kind.
//!
//! Pure, on every OS: it only reads the [`Tree`](crate::tree::Tree), never
//! the Volume.

mod text;

pub use text::Text;

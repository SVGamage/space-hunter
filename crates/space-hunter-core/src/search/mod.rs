//! Finding files and folders in a finished Scan by name, size, age and kind.
//!
//! Pure, on every OS: it only reads the [`Tree`](crate::tree::Tree), never
//! the Volume.

mod empty;
mod run;
mod text;

pub use empty::is_empty_folder;
pub use run::{Changed, Found, LIMIT, Query, What, search};
pub use text::Text;

#[cfg(test)]
pub(crate) mod testing {
    use super::{Changed, Query, Text, What};
    use crate::tree::{NodeFlags, Sizes, Tree, TreeBuilder};
    use crate::view::testing::{Rng, u};

    pub fn everything(tree: &Tree) -> Query {
        Query {
            text: Text::default(),
            what: What::FilesAndFolders,
            kind: None,
            at_least: 0,
            changed: Changed::Any,
            under: tree.root(),
        }
    }

    pub fn every_what() -> [What; 5] {
        [
            What::FilesAndFolders,
            What::Files,
            What::Folders,
            What::EmptyFiles,
            What::EmptyFolders,
        ]
    }

    /// Random entries with all that makes a search hard: further links,
    /// flags, missing dates, nothing in them, and a few folders.
    pub fn wild_tree(rng: &mut Rng, n: u64) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut folders = vec![0];
        for i in 1..=n {
            let parent = folders[rng.below(folders.len() as u64) as usize];
            let ext = ["", ".mp4", ".txt"][rng.below(3) as usize];
            let name = u(&format!(
                "{}{i}{ext}",
                ["a", "B", "c"][rng.below(3) as usize]
            ));
            let modified = rng.below(50) as i64 - 3;
            let flags = match rng.below(12) {
                0 => NodeFlags::REPARSE,
                1 => NodeFlags::CLOUD,
                2 => NodeFlags::SPECIAL,
                _ => NodeFlags::empty(),
            };
            if rng.below(2) == 0 {
                b.push_dir(i, parent, &name, modified, flags);
                if flags.is_empty() {
                    folders.push(i);
                }
            } else {
                let allocated = rng.below(4) * rng.below(1 << 21);
                let sizes = Sizes {
                    allocated,
                    logical: rng.below(3) * allocated / 2,
                };
                let link = (rng.below(4) == 0).then(|| rng.below(1 + n / 10).into());
                b.push_file(parent, &name, sizes, modified, flags, link);
            }
        }
        b.build()
    }
}

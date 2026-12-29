//! What a Tree looks like: the text, rows and pictures the app draws.
//!
//! Pure, on every OS, and without any UI type (ADR 0002).

pub mod folder_map;
pub mod format;
pub mod kinds;
pub mod paint;
pub mod places;
pub mod rows;
pub mod treemap;

#[cfg(test)]
pub(crate) mod testing {
    use std::collections::HashMap;

    use crate::tree::{NodeFlags, NodeId, Sizes, Tree, TreeBuilder};

    pub struct Rng(pub u64);

    impl Rng {
        pub fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    pub fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// A tree rooted at `C:` from `(file below it, allocated)`; folders are
    /// made as needed, and a path that ends in `\` is an empty one.
    pub fn tree(files: &[(&str, u64)]) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut keys: HashMap<&str, u64> = HashMap::new();
        for &(path, allocated) in files {
            let mut parent = 0;
            for (i, _) in path.match_indices('\\') {
                let next = keys.len() as u64 + 1;
                let folder = &path[..i];
                parent = *keys.entry(folder).or_insert_with(|| {
                    let name = folder.rsplit('\\').next().unwrap();
                    b.push_dir(next, parent, &u(name), 0, NodeFlags::empty());
                    next
                });
            }
            let name = path.rsplit('\\').next().unwrap();
            if !name.is_empty() {
                let sizes = Sizes {
                    allocated,
                    logical: allocated,
                };
                b.push_file(parent, &u(name), sizes, 0, NodeFlags::empty(), None);
            }
        }
        b.build()
    }

    /// `n` entries in random folders; one in five is a folder, and some
    /// files are empty.
    pub fn random_tree(rng: &mut Rng, n: u64) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut folders = vec![0];
        for i in 1..=n {
            let parent = folders[rng.below(folders.len() as u64) as usize];
            let name = u(&format!("{}{i}", ["a", "B", "c"][rng.below(3) as usize]));
            let modified = rng.below(50) as i64;
            if rng.below(5) == 0 {
                b.push_dir(i, parent, &name, modified, NodeFlags::empty());
                folders.push(i);
            } else {
                let allocated = rng.below(8) * rng.below(1 << 20);
                let sizes = Sizes {
                    allocated,
                    logical: rng.below(allocated + 1),
                };
                b.push_file(parent, &name, sizes, modified, NodeFlags::empty(), None);
            }
        }
        b.build()
    }

    pub fn node(t: &Tree, path: &str) -> NodeId {
        path.split('\\').fold(t.root(), |n, name| {
            t.children(n)
                .find(|&c| t.name_lossy(c) == name)
                .unwrap_or_else(|| panic!("no {name} in {path}"))
        })
    }
}

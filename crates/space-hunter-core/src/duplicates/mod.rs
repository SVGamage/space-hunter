//! Finding Duplicates: files on one Volume with the same contents.
//!
//! What could be one is picked from the [`Tree`], without reading anything:
//! files that share their Logical Size, outside the places where copies are
//! normal.

mod places;
#[cfg(windows)]
pub(crate) mod read;
pub(crate) mod search;
mod suggest;

pub use places::Place;
#[cfg(windows)]
pub use read::OnVolume;
pub use search::{
    Contents, Duplicates, Facts, FileCopy, FileId, GroupId, Part, Phase, SAMPLE, SearchProgress,
    SearchState, Stays, Unread, search,
};
pub use suggest::{Why, suggested};

use crate::cleanup::{Environment, Finding, ProtectionIndex};
use crate::tree::{NodeFlags, NodeId, NodeKind, Tree};
use places::Known;

/// What the user can choose before a search.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct SearchOptions {
    /// Only what is below this folder; the root for the whole Volume.
    pub under: NodeId,
    /// Logical Size, in bytes.
    pub min_size: u64,
}

/// What one reason left out.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct LeftOutPlace {
    pub folders: u64,
    /// Allocated Size.
    pub allocated: u64,
}

/// The files that share their Logical Size with another one.
#[derive(Clone, Debug, Default)]
pub struct Candidates {
    /// Logical Size and file, the largest first; none is alone.
    files: Vec<(u64, NodeId)>,
    left_out: [LeftOutPlace; Place::ALL.len()],
}

impl Candidates {
    pub fn files(&self) -> usize {
        self.files.len()
    }

    /// What a search reads at most.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|(size, _)| size).sum()
    }

    /// The topmost folders left out for this reason.
    pub fn left_out(&self, why: Place) -> LeftOutPlace {
        self.left_out[why as usize]
    }

    fn leave_out(&mut self, tree: &Tree, folder: NodeId, why: Place) {
        let place = &mut self.left_out[why as usize];
        place.folders += 1;
        place.allocated += tree.sizes(folder).allocated;
    }
}

/// Picks the files a search has to read.
pub fn candidates(
    tree: &Tree,
    env: &Environment,
    protection: &ProtectionIndex,
    findings: &[Finding],
    options: &SearchOptions,
) -> Candidates {
    let mut out = Candidates::default();
    if tree.is_empty() {
        return out;
    }
    let known = Known::new(tree, env, findings);

    // From the root to the chosen folder: what may never be looked at.
    let mut way = vec![options.under];
    while let Some(above) = tree.parent(way[way.len() - 1]) {
        way.push(above);
    }
    let mut cursor = protection.cursor();
    for &folder in way.iter().rev() {
        cursor = cursor.child(tree.name_utf16(folder));
        if let Some(why) = never(&known, tree, folder, cursor.is_protected()) {
            out.leave_out(tree, options.under, why);
            return out;
        }
    }

    // Never a link or a file from the cloud, and nothing the app made up.
    const NOT_HERE: NodeFlags = NodeFlags::EXTRA_LINK
        .union(NodeFlags::REPARSE)
        .union(NodeFlags::CLOUD)
        .union(NodeFlags::SPECIAL)
        .union(NodeFlags::SYNTHETIC);
    let at_least = options.min_size.max(1);
    let mut stack = vec![(options.under, cursor)];
    while let Some((folder, cursor)) = stack.pop() {
        for child in tree.children(folder) {
            let below = cursor.child(tree.name_utf16(child));
            if tree.kind(child) == NodeKind::File {
                let size = tree.sizes(child).logical;
                let here = !tree.flags(child).intersects(NOT_HERE);
                if here && size >= at_least && below.may_delete() {
                    out.files.push((size, child));
                }
                continue;
            }
            let why = never(&known, tree, child, below.is_protected());
            match why.or_else(|| known.kind(tree, child)) {
                Some(why) => out.leave_out(tree, child, why),
                None if tree.flags(child).intersects(NOT_HERE) => {}
                None => stack.push((child, below)),
            }
        }
    }

    out.files
        .sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let alone: Vec<bool> = (0..out.files.len())
        .map(|i| {
            let size = |i: usize| out.files.get(i).map(|f| f.0);
            let before = i.checked_sub(1).and_then(size);
            before != size(i) && size(i + 1) != size(i)
        })
        .collect();
    let mut alone = alone.iter();
    out.files.retain(|_| !alone.next().unwrap());
    out.files.shrink_to_fit();
    out
}

/// Why a folder is left out even if the user chose it. A folder of a cloud
/// service is a Protected Path too, but the user should read which it is.
fn never(known: &Known, tree: &Tree, folder: NodeId, protected: bool) -> Option<Place> {
    let cloud = tree
        .flags(folder)
        .contains(NodeFlags::CLOUD)
        .then_some(Place::Cloud);
    known
        .always(folder)
        .or(cloud)
        .or(protected.then_some(Place::Protected))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::cleanup::{
        FoundTarget, Protect, ProtectedPaths, RiskLevel, Scope, Source, UserProfile,
    };
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::u;

    const NONE: NodeFlags = NodeFlags::empty();

    /// A tree rooted at `C:` of `(file below it, size, flags)`; one that ends
    /// in `\` is a folder with these flags.
    fn tree(rows: &[(&str, u64, NodeFlags)]) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut keys: HashMap<&str, u64> = HashMap::new();
        for &(path, size, flags) in rows {
            let mut parent = 0;
            for (i, _) in path.match_indices('\\') {
                let next = keys.len() as u64 + 1;
                let folder = &path[..i];
                let of = if i + 1 == path.len() { flags } else { NONE };
                parent = *keys.entry(folder).or_insert_with(|| {
                    b.push_dir(next, parent, &u(folder.rsplit('\\').next().unwrap()), 0, of);
                    next
                });
            }
            let name = path.rsplit('\\').next().unwrap();
            if !name.is_empty() {
                let sizes = Sizes {
                    allocated: size,
                    logical: size,
                };
                b.push_file(parent, &u(name), sizes, 0, flags, None);
            }
        }
        b.build()
    }

    fn plain(files: &[&str]) -> Tree {
        tree(&files.iter().map(|f| (*f, 100, NONE)).collect::<Vec<_>>())
    }

    fn env() -> Environment {
        let user = |name: &str| UserProfile {
            sid: name.into(),
            path: u(&format!(r"C:\Users\{name}")),
        };
        Environment {
            volume_root: u("C:"),
            windir: Some(u(r"C:\Windows")),
            program_files: vec![u(r"C:\Program Files")],
            users: vec![user("a"), user("b")],
            current_user: Some(0),
            sync_roots: vec![u(r"C:\Users\a\OneDrive")],
            ..Environment::default()
        }
    }

    fn at(t: &Tree, path: &str) -> NodeId {
        path.split('\\').fold(t.root(), |n, name| {
            let mut children = t.children(n);
            children.find(|&c| t.name_lossy(c) == name).expect(path)
        })
    }

    fn pick(t: &Tree, env: &Environment, findings: &[Finding], under: &str) -> Candidates {
        let mut p = ProtectedPaths::builtin(env);
        p.add(&u(r"C:\mine"), Protect::Hard);
        let options = SearchOptions {
            under: if under.is_empty() {
                t.root()
            } else {
                at(t, under)
            },
            min_size: 10,
        };
        candidates(t, env, &ProtectionIndex::new(&p), findings, &options)
    }

    fn paths(t: &Tree, c: &Candidates) -> Vec<String> {
        let path = |n| String::from_utf16_lossy(&t.path_utf16(n))[3..].to_string();
        let mut paths: Vec<String> = c.files.iter().map(|&(_, n)| path(n)).collect();
        paths.sort();
        paths
    }

    fn found(t: &Tree, env: &Environment, under: &str) -> Vec<String> {
        paths(t, &pick(t, env, &[], under))
    }

    #[test]
    fn only_shared_sizes_are_candidates() {
        let t = tree(&[
            (r"x\a", 100, NONE),
            (r"y\b", 100, NONE),
            (r"y\c", 101, NONE),
            (r"x\d", 200, NONE),
            (r"e", 200, NONE),
            (r"y\f", 200, NONE),
            (r"g", 300, NONE),
        ]);
        let c = pick(&t, &env(), &[], "");
        assert_eq!(paths(&t, &c), ["e", r"x\a", r"x\d", r"y\b", r"y\f"]);
        assert_eq!((c.files(), c.bytes()), (5, 800));
        assert!(c.files.is_sorted_by_key(|f| std::cmp::Reverse(f.0)));
        let nothing = pick(&TreeBuilder::new(0, &u("C:")).build(), &env(), &[], "");
        assert_eq!(nothing.files(), 0);
    }

    #[test]
    fn small_links_and_cloud_files_are_not() {
        let t = tree(&[
            (r"x\small", 9, NONE),
            (r"y\small", 9, NONE),
            (r"x\empty", 0, NONE),
            (r"y\empty", 0, NONE),
            (r"x\link", 50, NodeFlags::EXTRA_LINK),
            (r"x\symlink", 50, NodeFlags::REPARSE),
            (r"x\online", 50, NodeFlags::CLOUD),
            (r"x\alias", 50, NodeFlags::SPECIAL),
            (r"x\orphan", 50, NodeFlags::SYNTHETIC),
            (r"x\real", 50, NONE),
            (r"x\packed", 60, NodeFlags::COMPRESSED),
            (r"y\packed", 60, NodeFlags::SPARSE),
        ]);
        assert_eq!(found(&t, &env(), ""), [r"x\packed", r"y\packed"]);
        // Also not when the user asks for files of any size.
        let options = SearchOptions {
            under: t.root(),
            min_size: 0,
        };
        let open = ProtectionIndex::new(&ProtectedPaths::default());
        let c = candidates(&t, &env(), &open, &[], &options);
        assert_eq!(c.files(), 4);
    }

    #[test]
    fn projects_programs_and_app_data_are_left_out() {
        let t = plain(&[
            r"pics\1",
            r"repo\.git\x",
            r"repo\pics\1",
            r"further\.GIT",
            r"further\1",
            r"old\.svn\x",
            r"old\1",
            r"tool\run.exe",
            r"tool\run.DLL",
            r"tool\data\1",
            r"setups\one.exe",
            r"setups\two.exe",
            r"Users\a\AppData\Local\1",
            r"Users\a\.cache\1",
            r"Games\SteamApps\common\1",
            r"XboxGames\1",
            r"FileHistory\1",
            r"WindowsImageBackup\1",
            r"Windows\1",
            r"Program Files\1",
            r"mine\1",
        ]);
        let c = pick(&t, &env(), &[], "");
        assert_eq!(
            paths(&t, &c),
            [r"pics\1", r"setups\one.exe", r"setups\two.exe"]
        );
        let folders = Place::ALL.map(|p| (p, c.left_out(p).folders));
        assert_eq!(
            folders,
            [
                (Place::Protected, 3),
                (Place::Cloud, 0),
                (Place::AppData, 2),
                (Place::OtherUser, 0),
                (Place::Cleaned, 0),
                (Place::Project, 3),
                (Place::Program, 1),
                (Place::Library, 2),
                (Place::Backup, 2),
            ]
        );
    }

    #[test]
    fn downloads_with_a_dll_is_no_program() {
        let t = plain(&[
            "x.exe",
            "x.dll",
            r"Users\a\Downloads\setup.exe",
            r"Users\a\Downloads\some.dll",
            r"Moved\downloads\setup.exe",
            r"Moved\downloads\some.dll",
        ]);
        assert_eq!(found(&t, &env(), "").len(), 6);
    }

    #[test]
    fn other_profiles_are_left_out() {
        let t = plain(&[
            r"Users\a\Videos\1",
            r"Users\B\Videos\1",
            r"Users\Public\Videos\1",
        ]);
        let own = [r"Users\Public\Videos\1", r"Users\a\Videos\1"];
        assert_eq!(found(&t, &env(), ""), own);
        // Not even by choosing a folder in one.
        let c = pick(&t, &env(), &[], r"Users\B\Videos");
        assert_eq!((c.files(), c.left_out(Place::OtherUser).folders), (0, 1));
    }

    #[test]
    fn unknown_user_leaves_out_all_profiles() {
        let t = plain(&[r"Users\a\1", r"Users\b\1", r"x\1", r"y\1"]);
        let env = Environment {
            current_user: None,
            ..env()
        };
        let c = pick(&t, &env, &[], "");
        assert_eq!(paths(&t, &c), [r"x\1", r"y\1"]);
        assert_eq!(c.left_out(Place::OtherUser).folders, 2);
    }

    #[test]
    fn folders_of_findings_are_left_out_but_not_files() {
        let t = plain(&[r"build\out\1", r"build\2", r"Users\a\Downloads\old.msi"]);
        let target = |path: &str| FoundTarget {
            node: at(&t, path),
            path: u(&format!(r"C:\{path}")),
            scope: Scope::Whole,
            sizes: Sizes::default(),
        };
        let finding = Finding {
            source: Source::CustomRule("r".into()),
            name: "r".into(),
            risk: RiskLevel::Safe,
            targets: vec![target(r"build\out"), target(r"Users\a\Downloads\old.msi")],
            estimate: None,
            blocked: 0,
            filter: Default::default(),
        };
        let c = pick(&t, &env(), &[finding], "");
        assert_eq!(paths(&t, &c), [r"Users\a\Downloads\old.msi", r"build\2"]);
        assert_eq!(c.left_out(Place::Cleaned).folders, 1);
    }

    #[test]
    fn chosen_folder_may_be_a_project() {
        let t = plain(&[
            r"repo\.git\x",
            r"repo\pics\1",
            r"repo\pics\2",
            r"repo\inner\.git\x",
            r"repo\inner\1",
            r"other\1",
        ]);
        // Below it the rules count again, and nothing beside it.
        assert_eq!(found(&t, &env(), "repo"), [r"repo\pics\1", r"repo\pics\2"]);
        assert_eq!(found(&t, &env(), r"repo\pics").len(), 2);
    }

    #[test]
    fn chosen_folder_still_honours_protected_paths() {
        let t = plain(&[r"mine\x\1", r"mine\x\2", r"Windows\1", r"Windows\2"]);
        for under in [r"mine\x", "mine", "Windows"] {
            let c = pick(&t, &env(), &[], under);
            let left = c.left_out(Place::Protected);
            assert_eq!((c.files(), left.folders), (0, 1), "{under}");
            assert_eq!(left.allocated, 200);
        }
    }

    #[test]
    fn cloud_folders_stay_out_and_are_named() {
        let t = tree(&[
            (r"Users\a\OneDrive\Pictures\1", 100, NONE),
            (r"Users\a\OneDrive\Pictures\2", 100, NONE),
            (r"Users\a\Other\", 0, NodeFlags::CLOUD),
            (r"Users\a\Other\1", 100, NONE),
        ]);
        let c = pick(&t, &env(), &[], "");
        assert_eq!(c.files(), 0);
        let cloud = LeftOutPlace {
            folders: 2,
            allocated: 300,
        };
        assert_eq!(c.left_out(Place::Cloud), cloud);
        assert_eq!(c.left_out(Place::Protected).folders, 0);
        let c = pick(&t, &env(), &[], r"Users\a\OneDrive\Pictures");
        assert_eq!((c.files(), c.left_out(Place::Cloud).folders), (0, 1));
    }

    #[test]
    fn what_was_left_out_is_counted_once() {
        let t = plain(&[
            r"Users\b\AppData\1",
            r"Users\b\repo\.git\1",
            r"repo\.git\1",
            r"repo\tool\x.exe",
            r"repo\tool\x.dll",
        ]);
        let c = pick(&t, &env(), &[], "");
        let sum = Place::ALL.map(|p| c.left_out(p)).into_iter();
        let (folders, bytes) = sum.fold((0, 0), |s, p| (s.0 + p.folders, s.1 + p.allocated));
        assert_eq!((folders, bytes), (2, 500));
    }

    #[test]
    fn deep_tree_does_not_overflow() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let deep = 100_000;
        for i in 0..deep {
            b.push_dir(i + 1, i, &u("d"), 0, NONE);
        }
        let sizes = Sizes {
            allocated: 100,
            logical: 100,
        };
        for name in ["1", "2"] {
            b.push_file(deep, &u(name), sizes, 0, NONE, None);
        }
        let t = b.build();
        assert_eq!(pick(&t, &env(), &[], "").files(), 2);
    }
}

//! Where a search for Duplicates doesn't look: files that are the same are
//! normal there, and something breaks when one of them goes.

use std::collections::HashMap;

use crate::cleanup::path::{eq_ignore_case, segments};
use crate::cleanup::{Environment, Finding};
use crate::tree::{NodeId, NodeKind, Tree};

/// Why a folder is left out.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Place {
    /// Protected Paths.
    Protected,
    /// What a cloud service keeps the same as its own copy.
    Cloud,
    /// `AppData`, and folders whose name starts with a dot.
    AppData,
    OtherUser,
    /// What a Category or Custom Rule found.
    Cleaned,
    /// Under version control.
    Project,
    /// Programs that were put somewhere else than in Program Files.
    Program,
    /// Games.
    Library,
    Backup,
}

impl Place {
    pub const ALL: [Place; 9] = [
        Place::Protected,
        Place::Cloud,
        Place::AppData,
        Place::OtherUser,
        Place::Cleaned,
        Place::Project,
        Place::Program,
        Place::Library,
        Place::Backup,
    ];
}

const LIBRARIES: [&str; 2] = ["steamapps", "XboxGames"];
const BACKUPS: [&str; 2] = ["FileHistory", "WindowsImageBackup"];
const VERSION_CONTROL: [&str; 3] = [".git", ".hg", ".svn"];

/// People put programs in these, and that makes them no program folder. By
/// name, because Windows lets people move them to another drive.
const PERSONAL: [&str; 7] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Pictures",
    "Music",
    "Videos",
    "Favorites",
];

fn is_any(name: &[u16], of: &[&str]) -> bool {
    of.iter().any(|n| {
        n.len() == name.len() && eq_ignore_case(name, &n.encode_utf16().collect::<Vec<_>>())
    })
}

fn ends_with(name: &[u16], ending: &str) -> bool {
    let from = name.len().checked_sub(ending.len());
    from.is_some_and(|from| is_any(&name[from..], &[ending]))
}

/// The folders of one Volume that are left out for where they are.
pub(super) struct Known(HashMap<NodeId, Place>);

impl Known {
    pub(super) fn new(tree: &Tree, env: &Environment, findings: &[Finding]) -> Self {
        let mut known = HashMap::new();
        let found = findings.iter().flat_map(|f| &f.targets);
        for t in found.filter(|t| tree.kind(t.node) == NodeKind::Dir) {
            known.insert(t.node, Place::Cleaned);
        }
        // The later ones say more, and count wherever they are.
        for (i, user) in env.users.iter().enumerate() {
            if env.current_user != Some(i) {
                known.extend(node_at(tree, &user.path).map(|n| (n, Place::OtherUser)));
            }
        }
        for path in &env.sync_roots {
            known.extend(node_at(tree, path).map(|n| (n, Place::Cloud)));
        }
        Known(known)
    }

    /// Left out also when the user chose it, or something in it.
    pub(super) fn always(&self, folder: NodeId) -> Option<Place> {
        let place = self.0.get(&folder).copied();
        place.filter(|p| matches!(p, Place::OtherUser | Place::Cloud))
    }

    /// Left out for what it is, unless the user chose it.
    pub(super) fn kind(&self, tree: &Tree, folder: NodeId) -> Option<Place> {
        if let Some(&place) = self.0.get(&folder) {
            return Some(place);
        }
        let name = tree.name_utf16(folder);
        if name.first() == Some(&u16::from(b'.')) || is_any(name, &["AppData"]) {
            return Some(Place::AppData);
        }
        if is_any(name, &LIBRARIES) {
            return Some(Place::Library);
        }
        if is_any(name, &BACKUPS) {
            return Some(Place::Backup);
        }
        by_contents(tree, folder, !is_any(name, &PERSONAL))
    }
}

fn by_contents(tree: &Tree, folder: NodeId, may_be_program: bool) -> Option<Place> {
    let (mut exe, mut dll) = (false, false);
    for child in tree.children(folder) {
        let name = tree.name_utf16(child);
        // In a further working folder of Git, `.git` is a file.
        if is_any(name, &VERSION_CONTROL) {
            return Some(Place::Project);
        }
        if may_be_program && tree.kind(child) == NodeKind::File {
            exe |= ends_with(name, ".exe");
            dll |= ends_with(name, ".dll");
        }
    }
    (exe && dll).then_some(Place::Program)
}

/// The entry at this path, if the Scan has it.
fn node_at(tree: &Tree, path: &[u16]) -> Option<NodeId> {
    if tree.is_empty() {
        return None;
    }
    let mut names = segments(path);
    let mut at = tree.root();
    if !eq_ignore_case(names.next()?, tree.name_utf16(at)) {
        return None;
    }
    for name in names {
        at = tree
            .children(at)
            .find(|&c| eq_ignore_case(tree.name_utf16(c), name))?;
    }
    Some(at)
}

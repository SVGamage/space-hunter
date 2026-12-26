//! The compact in-memory file tree that scanners feed through [`TreeBuilder`].
//!
//! Nodes live in one `Vec` laid out so each folder's children are contiguous;
//! all names share a single UTF-16 pool. Sizes follow `GLOSSARY.md`:
//! *allocated* is the headline number, *logical* the content length.

mod builder;

use bitflags::bitflags;
#[cfg_attr(not(windows), allow(unused_imports))]
pub(crate) use builder::Dropped;
pub use builder::{ORPHANED_NAME, TreeBuilder};

/// Index of a node within a [`Tree`].
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct NodeId(u32);

impl NodeId {
    /// Position in the Tree, below [`Tree::len`]; for tables with one entry
    /// per node.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Allocated and logical size. For folders: subtree totals.
#[derive(Copy, Clone, Default, Eq, PartialEq, Debug)]
pub struct Sizes {
    pub allocated: u64,
    pub logical: u64,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum NodeKind {
    Dir,
    File,
}

bitflags! {
    #[derive(Copy, Clone, Default, Eq, PartialEq, Debug)]
    pub struct NodeFlags: u16 {
        /// A further path to an already-counted hard-linked file.
        const EXTRA_LINK    = 1 << 0;
        /// Junction/symlink, not followed.
        const REPARSE       = 1 << 1;
        /// Folder could not be opened.
        const ACCESS_DENIED = 1 << 2;
        /// Cloud placeholder (RECALL_ON_DATA_ACCESS / OFFLINE).
        const CLOUD         = 1 << 3;
        const COMPRESSED    = 1 << 4;
        const SPARSE        = 1 << 5;
        /// Made by the builder, e.g. the orphan node.
        const SYNTHETIC     = 1 << 6;
        /// A reparse point that is no link, WOF or cloud file: an app alias,
        /// a socket. It can look empty and is not.
        const SPECIAL       = 1 << 7;
    }
}

const NO_PARENT: u32 = u32::MAX;

/// One file or folder. Kept at or under 64 bytes.
pub struct Node {
    parent: u32,
    first_child: u32,
    child_count: u32,
    name_start: u32,
    file_count: u32,
    allocated: u64,
    logical: u64,
    modified: i64,
    name_len: u16,
    flags: u16,
    kind: u8,
}

const KIND_DIR: u8 = 0;
const KIND_FILE: u8 = 1;

/// The finished, read-only tree.
pub struct Tree {
    nodes: Vec<Node>,
    names: Vec<u16>,
}

impl Tree {
    /// Size of one node record in bytes (the per-entry memory budget is 64).
    pub const NODE_SIZE: usize = std::mem::size_of::<Node>();

    /// Length of the shared name pool in UTF-16 units (bytes = 2x).
    pub fn name_pool_units(&self) -> usize {
        self.names.len()
    }

    fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn kind(&self, id: NodeId) -> NodeKind {
        if self.node(id).kind == KIND_DIR {
            NodeKind::Dir
        } else {
            NodeKind::File
        }
    }

    pub fn flags(&self, id: NodeId) -> NodeFlags {
        NodeFlags::from_bits_truncate(self.node(id).flags)
    }

    /// The entries at these positions. A folder comes before everything in
    /// it; the root is the first.
    pub(crate) fn ids(
        &self,
        range: std::ops::Range<usize>,
    ) -> impl DoubleEndedIterator<Item = NodeId> + use<> {
        debug_assert!(range.end <= self.nodes.len());
        (range.start as u32..range.end as u32).map(NodeId)
    }

    /// How many entries have all of these flags.
    pub fn count_with(&self, flags: NodeFlags) -> usize {
        let bits = flags.bits();
        self.nodes.iter().filter(|n| n.flags & bits == bits).count()
    }

    /// Folders: subtree totals.
    pub fn sizes(&self, id: NodeId) -> Sizes {
        let n = self.node(id);
        Sizes {
            allocated: n.allocated,
            logical: n.logical,
        }
    }

    /// Folders: files in the subtree, excluding `EXTRA_LINK` entries.
    pub fn file_count(&self, id: NodeId) -> u64 {
        u64::from(self.node(id).file_count)
    }

    /// FILETIME (100 ns since 1601). Folders: max of the subtree.
    pub fn modified(&self, id: NodeId) -> i64 {
        self.node(id).modified
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        match self.node(id).parent {
            NO_PARENT => None,
            p => Some(NodeId(p)),
        }
    }

    /// Children by allocated size descending, then name.
    pub fn children(&self, id: NodeId) -> impl ExactSizeIterator<Item = NodeId> + '_ {
        let n = self.node(id);
        (n.first_child..n.first_child + n.child_count).map(NodeId)
    }

    pub fn name_utf16(&self, id: NodeId) -> &[u16] {
        let n = self.node(id);
        let start = n.name_start as usize;
        &self.names[start..start + usize::from(n.name_len)]
    }

    pub fn name_lossy(&self, id: NodeId) -> String {
        String::from_utf16_lossy(self.name_utf16(id))
    }

    /// Root name and ancestors joined with `\`, e.g. `C:\Users\a`.
    pub fn path_utf16(&self, id: NodeId) -> Vec<u16> {
        let mut chain = vec![id];
        let mut cur = id;
        while let Some(p) = self.parent(cur) {
            chain.push(p);
            cur = p;
        }
        let mut path = Vec::new();
        for (i, &n) in chain.iter().rev().enumerate() {
            if i > 0 {
                path.push(u16::from(b'\\'));
            }
            path.extend_from_slice(self.name_utf16(n));
        }
        path
    }
}

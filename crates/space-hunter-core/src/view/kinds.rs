//! Files by kind and extension.

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::cleanup::path::fold;
use crate::tree::{NodeFlags, NodeId, NodeKind, Sizes, Tree};

#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum FileKind {
    Video,
    Image,
    Audio,
    Document,
    Archive,
    Code,
    App,
    System,
    Other,
}

impl FileKind {
    pub const ALL: [FileKind; 9] = [
        FileKind::Video,
        FileKind::Image,
        FileKind::Audio,
        FileKind::Document,
        FileKind::Archive,
        FileKind::Code,
        FileKind::App,
        FileKind::System,
        FileKind::Other,
    ];
    pub const COUNT: usize = Self::ALL.len();
}

/// Longer ones are not extensions but names with a dot in them.
const MAX_EXTENSION: usize = 16;

/// What follows the last dot; empty for `.gitignore`, `name.` and the like.
fn extension(name: &[u16]) -> &[u16] {
    const DOT: u16 = b'.' as u16;
    match name.iter().rposition(|&u| u == DOT) {
        Some(dot) if dot > 0 && name.len() - dot - 1 <= MAX_EXTENSION => &name[dot + 1..],
        _ => &[],
    }
}

/// The kind of a file, by its extension.
pub fn kind_of(name: &[u16]) -> FileKind {
    let ext = extension(name);
    let mut lower = [0u8; MAX_EXTENSION];
    for (l, &u) in lower.iter_mut().zip(ext) {
        match u8::try_from(u) {
            Ok(b) if b.is_ascii() => *l = b.to_ascii_lowercase(),
            _ => return FileKind::Other,
        }
    }
    match &lower[..ext.len()] {
        b"mp4" | b"mkv" | b"avi" | b"mov" | b"wmv" | b"webm" | b"m4v" | b"mpg" | b"mpeg"
        | b"flv" | b"m2ts" | b"mts" | b"vob" | b"3gp" | b"ogv" => FileKind::Video,
        b"jpg" | b"jpeg" | b"png" | b"gif" | b"bmp" | b"webp" | b"tif" | b"tiff" | b"heic"
        | b"heif" | b"avif" | b"svg" | b"ico" | b"raw" | b"cr2" | b"cr3" | b"nef" | b"arw"
        | b"dng" | b"orf" | b"psd" | b"xcf" | b"dds" | b"tga" | b"exr" | b"hdr" => FileKind::Image,
        b"mp3" | b"wav" | b"flac" | b"m4a" | b"aac" | b"ogg" | b"opus" | b"wma" | b"aif"
        | b"aiff" | b"mid" | b"midi" => FileKind::Audio,
        b"pdf" | b"doc" | b"docx" | b"xls" | b"xlsx" | b"ppt" | b"pptx" | b"odt" | b"ods"
        | b"odp" | b"rtf" | b"txt" | b"md" | b"csv" | b"epub" | b"mobi" | b"one" | b"pst"
        | b"ost" | b"eml" | b"msg" => FileKind::Document,
        b"zip" | b"rar" | b"7z" | b"tar" | b"gz" | b"tgz" | b"bz2" | b"xz" | b"zst" | b"lz4"
        | b"cab" | b"iso" | b"img" | b"wim" | b"esd" | b"vhd" | b"vhdx" | b"vmdk" | b"vdi"
        | b"qcow2" | b"bak" => FileKind::Archive,
        b"c" | b"h" | b"cc" | b"cpp" | b"cxx" | b"hpp" | b"cs" | b"rs" | b"go" | b"java"
        | b"kt" | b"swift" | b"py" | b"pyc" | b"ipynb" | b"rb" | b"php" | b"js" | b"mjs"
        | b"cjs" | b"jsx" | b"ts" | b"tsx" | b"map" | b"html" | b"htm" | b"css" | b"scss"
        | b"json" | b"xml" | b"yaml" | b"yml" | b"toml" | b"sql" | b"sh" | b"ps1" | b"psm1"
        | b"bat" | b"cmd" | b"lua" | b"vue" | b"o" | b"obj" | b"lib" | b"a" | b"rlib"
        | b"rmeta" | b"pdb" | b"class" => FileKind::Code,
        b"exe" | b"dll" | b"msi" | b"msix" | b"msixbundle" | b"appx" | b"appxbundle" | b"msp"
        | b"msu" | b"jar" | b"apk" | b"node" | b"pyd" | b"so" | b"ocx" | b"cpl" => FileKind::App,
        b"sys" | b"mui" | b"dat" | b"etl" | b"evtx" | b"log" | b"log1" | b"log2" | b"tmp"
        | b"dmp" | b"mdmp" | b"cat" | b"inf" | b"mum" | b"manifest" | b"pnf" | b"pf" | b"reg"
        | b"ttf" | b"ttc" | b"otf" | b"fon" | b"nls" | b"efi" => FileKind::System,
        _ => FileKind::Other,
    }
}

#[derive(Clone)]
pub struct KindTotal {
    pub kind: FileKind,
    pub sizes: Sizes,
    pub files: u64,
    /// Largest first.
    pub extensions: Vec<ExtTotal>,
}

#[derive(Clone)]
pub struct ExtTotal {
    /// Lowercase and without the dot; empty for files that have none.
    pub ext: String,
    pub sizes: Sizes,
    pub files: u64,
}

fn grow(sizes: &mut Sizes, by: Sizes) {
    // Damaged sizes can be too large to add up.
    sizes.allocated = sizes.allocated.saturating_add(by.allocated);
    sizes.logical = sizes.logical.saturating_add(by.logical);
}

/// The files below `under` by kind, largest first. Kinds without files are
/// left out, and a hard-linked file counts once.
pub fn by_kind(tree: &Tree, under: NodeId) -> Vec<KindTotal> {
    // Folded units; no name holds a zero, so the padding is unambiguous.
    type Key = [u16; MAX_EXTENSION];
    let mut index: HashMap<Key, usize> = HashMap::new();
    let mut totals: Vec<(Key, FileKind, Sizes, u64)> = Vec::new();
    let mut folders = vec![under];
    while let Some(folder) = folders.pop() {
        // Files of one folder tend to share their extension.
        let mut last: Option<usize> = None;
        for n in tree.children(folder) {
            if tree.kind(n) == NodeKind::Dir {
                folders.push(n);
                continue;
            }
            if tree.flags(n).contains(NodeFlags::EXTRA_LINK) {
                continue;
            }
            let name = tree.name_utf16(n);
            let mut key = [0u16; MAX_EXTENSION];
            for (k, &u) in key.iter_mut().zip(extension(name)) {
                *k = fold(u);
            }
            let i = match last {
                Some(i) if totals[i].0 == key => i,
                _ => *index.entry(key).or_insert_with(|| {
                    totals.push((key, kind_of(name), Sizes::default(), 0));
                    totals.len() - 1
                }),
            };
            last = Some(i);
            grow(&mut totals[i].2, tree.sizes(n));
            totals[i].3 += 1;
        }
    }

    let mut kinds: Vec<KindTotal> = FileKind::ALL
        .into_iter()
        .map(|kind| KindTotal {
            kind,
            sizes: Sizes::default(),
            files: 0,
            extensions: Vec::new(),
        })
        .collect();
    for (key, kind, sizes, files) in totals {
        let k = &mut kinds[kind as usize];
        grow(&mut k.sizes, sizes);
        k.files += files;
        let units = key.split(|&u| u == 0).next().unwrap_or_default();
        k.extensions.push(ExtTotal {
            ext: String::from_utf16_lossy(units).to_lowercase(),
            sizes,
            files,
        });
    }
    kinds.retain(|k| k.files > 0);
    kinds.sort_by_key(|k| Reverse(k.sizes.allocated));
    for k in &mut kinds {
        k.extensions.sort_by(|a, b| {
            let size = b.sizes.allocated.cmp(&a.sizes.allocated);
            size.then_with(|| a.ext.cmp(&b.ext))
        });
    }
    kinds
}

/// Allocated Size by kind, in the order of [`FileKind::ALL`].
pub(super) type KindSums = [u64; FileKind::COUNT];

/// The main kind of every folder: the one with the most Allocated Size below
/// it. One byte per entry.
pub struct MainKinds {
    kinds: Vec<FileKind>,
    /// Folders with files of more than one kind, in the order of the Tree, and
    /// where their sums are. All others have only their main kind.
    mixed: Vec<(NodeId, u32)>,
    sums: Vec<KindSums>,
}

impl MainKinds {
    /// Looks at the whole Tree once. A hard-linked file counts once.
    pub fn new(tree: &Tree) -> Self {
        let mut kinds = file_kinds(tree);
        // The folders on the way to the current one, with what was found in
        // them so far. Not recursive: a Tree can be deeper than the stack.
        let mut open = vec![(tree.root(), tree.children(tree.root()))];
        let mut sums = vec![[0u64; FileKind::COUNT]];
        let (mut mixed, mut mixed_sums) = (Vec::new(), Vec::new());
        while let (Some((folder, rest)), Some(sum)) = (open.last_mut(), sums.last_mut()) {
            match rest.next() {
                Some(child) if tree.kind(child) == NodeKind::Dir => {
                    open.push((child, tree.children(child)));
                    sums.push([0; FileKind::COUNT]);
                }
                Some(file) => {
                    if !tree.flags(file).contains(NodeFlags::EXTRA_LINK) {
                        let sum = &mut sum[kinds[file.index()] as usize];
                        *sum = sum.saturating_add(tree.sizes(file).allocated);
                    }
                }
                None => {
                    let done = *sum;
                    kinds[folder.index()] = largest(&done);
                    if done.iter().filter(|&&bytes| bytes > 0).count() > 1 {
                        mixed.push((*folder, mixed_sums.len() as u32));
                        mixed_sums.push(done);
                    }
                    open.pop();
                    sums.pop();
                    if let Some(above) = sums.last_mut() {
                        add(above, &done);
                    }
                }
            }
        }
        // Most folders are done long before the one that they are in.
        mixed.sort_unstable_by_key(|m| m.0);
        MainKinds {
            kinds,
            mixed,
            sums: mixed_sums,
        }
    }

    /// Of a folder, the main kind; `Other` if it takes up nothing. Of a file,
    /// its own.
    pub fn get(&self, node: NodeId) -> FileKind {
        self.kinds[node.index()]
    }

    /// Adds what an entry takes up, by kind. `bytes` is all of it.
    pub(super) fn add_to(&self, sums: &mut KindSums, tree: &Tree, node: NodeId, bytes: u64) {
        let is_folder = tree.kind(node) == NodeKind::Dir;
        let mixed = is_folder.then(|| self.mixed.binary_search_by_key(&node, |m| m.0));
        if let Some(Ok(at)) = mixed {
            add(sums, &self.sums[self.mixed[at].1 as usize]);
        } else {
            let sum = &mut sums[self.get(node) as usize];
            *sum = sum.saturating_add(bytes);
        }
    }
}

/// The kind of every file, and `Other` for folders. The names take most of the
/// time, so all processors share them.
fn file_kinds(tree: &Tree) -> Vec<FileKind> {
    let mut kinds = vec![FileKind::Other; tree.len()];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let share = kinds.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (i, part) in kinds.chunks_mut(share).enumerate() {
            s.spawn(move || {
                let from = i * share;
                for (kind, node) in part.iter_mut().zip(tree.ids(from..tree.len())) {
                    if tree.kind(node) == NodeKind::File {
                        *kind = kind_of(tree.name_utf16(node));
                    }
                }
            });
        }
    });
    kinds
}

pub(super) fn add(sums: &mut KindSums, more: &KindSums) {
    for (sum, more) in sums.iter_mut().zip(more) {
        *sum = sum.saturating_add(*more);
    }
}

/// Of kinds that are equal, the first in [`FileKind::ALL`].
fn largest(sums: &KindSums) -> FileKind {
    let mut best = FileKind::Other;
    for kind in FileKind::ALL.into_iter().rev() {
        let sum = sums[kind as usize];
        if sum > 0 && sum >= sums[best as usize] {
            best = kind;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::TreeBuilder;
    use crate::view::testing::{Rng, node, random_tree, tree, u};

    #[test]
    fn kinds_ignore_case() {
        for (name, kind) in [
            ("film.MKV", FileKind::Video),
            ("Photo.JpEg", FileKind::Image),
            ("archive.tar.gz", FileKind::Archive),
            ("setup.EXE", FileKind::App),
            ("main.rs", FileKind::Code),
            ("hiberfil.sys", FileKind::System),
            ("what.ever", FileKind::Other),
            ("файл.док", FileKind::Other),
        ] {
            assert_eq!(kind_of(&u(name)), kind, "{name}");
        }
        let t = tree(&[(r"a\x.TXT", 1), (r"b\y.txt", 2), ("z.Док", 4), ("w.дОК", 8)]);
        let kinds = by_kind(&t, t.root());
        let ext = |i: usize| (kinds[i].extensions[0].ext.as_str(), kinds[i].files);
        assert_eq!((ext(0), ext(1)), (("док", 2), ("txt", 2)));
        assert_eq!(kinds[1].sizes.allocated, 3);
    }

    #[test]
    fn kinds_are_in_the_order_of_their_numbers() {
        for (i, k) in FileKind::ALL.into_iter().enumerate() {
            assert_eq!(k as usize, i);
        }
    }

    #[test]
    fn kinds_add_up_to_the_tree() {
        let mut rng = Rng(11);
        let t = random_tree(&mut rng, 3000);
        for under in [t.root(), t.children(t.root()).next().unwrap()] {
            let kinds = by_kind(&t, under);
            let mut sum = (Sizes::default(), 0);
            for k in &kinds {
                grow(&mut sum.0, k.sizes);
                sum.1 += k.files;
                let mut ext = (Sizes::default(), 0);
                for e in &k.extensions {
                    grow(&mut ext.0, e.sizes);
                    ext.1 += e.files;
                }
                assert_eq!(ext, (k.sizes, k.files));
            }
            if t.kind(under) == NodeKind::Dir {
                assert_eq!(sum, (t.sizes(under), t.file_count(under)));
            }
        }
    }

    /// Adds up everything below each folder anew.
    fn slow_main_kind(t: &Tree, folder: NodeId) -> FileKind {
        let kinds = by_kind(t, folder);
        let size = |kind| {
            let found = kinds.iter().find(|k| k.kind == kind);
            found.map_or(0, |k| k.sizes.allocated)
        };
        let most = FileKind::ALL.into_iter().map(size).max().unwrap();
        let first = FileKind::ALL.into_iter().find(|&k| size(k) == most);
        first.filter(|_| most > 0).unwrap_or(FileKind::Other)
    }

    #[test]
    fn main_kinds_are_those_of_the_slow_way() {
        const NAMES: [&str; 6] = ["a.mp4", "b.jpg", "c.rs", "d.dll", "e.log", "f"];
        let mut rng = Rng(5);
        for n in [0, 1, 10, 100, 2000] {
            let mut b = TreeBuilder::new(0, &u("C:"));
            let mut folders = vec![0];
            for i in 1..=n {
                let parent = folders[rng.below(folders.len() as u64) as usize];
                if rng.below(3) == 0 {
                    b.push_dir(i, parent, &u("d"), 0, NodeFlags::empty());
                    folders.push(i);
                    continue;
                }
                // Small numbers, so that some kinds are equal or nothing.
                let link = (rng.below(5) == 0).then(|| rng.below(9));
                let allocated = link.unwrap_or_else(|| rng.below(4));
                let sizes = Sizes {
                    allocated,
                    logical: 1,
                };
                let name = u(NAMES[rng.below(6) as usize]);
                b.push_file(
                    parent,
                    &name,
                    sizes,
                    0,
                    NodeFlags::empty(),
                    link.map(u128::from),
                );
            }
            let t = b.build();
            let kinds = MainKinds::new(&t);
            for node in t.ids(0..t.len()) {
                let want = match t.kind(node) {
                    NodeKind::Dir => slow_main_kind(&t, node),
                    NodeKind::File => kind_of(t.name_utf16(node)),
                };
                assert_eq!(kinds.get(node), want);
            }
        }
    }

    #[test]
    fn a_folder_that_takes_nothing_is_other() {
        let t = tree(&[(r"empty\", 0), (r"zero\x.mp4", 0), ("y.jpg", 1)]);
        let kinds = MainKinds::new(&t);
        for name in ["empty", "zero"] {
            assert_eq!(kinds.get(node(&t, name)), FileKind::Other);
        }
        assert_eq!(kinds.get(t.root()), FileKind::Image);
    }

    #[test]
    fn sizes_that_overflow_stay_the_largest() {
        let t = tree(&[(r"a\x.mp4", 1 << 63), (r"b\y.mp4", 1 << 63), ("z.jpg", 1)]);
        assert_eq!(MainKinds::new(&t).get(t.root()), FileKind::Video);
        assert_eq!(by_kind(&t, t.root())[0].sizes.allocated, u64::MAX);
    }

    #[test]
    fn hard_links_count_once() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let sizes = Sizes {
            allocated: 8,
            logical: 5,
        };
        for name in ["a.iso", "b.iso"] {
            b.push_file(0, &u(name), sizes, 0, NodeFlags::empty(), Some(7));
        }
        let t = b.build();
        let kinds = by_kind(&t, t.root());
        assert_eq!((kinds[0].files, kinds[0].sizes), (1, sizes));
    }

    #[test]
    fn dotfiles_have_no_extension() {
        for name in [
            ".gitignore",
            "README",
            "name.",
            "Mr. Somebody Somewhere's file",
        ] {
            assert!(extension(&u(name)).is_empty(), "{name}");
        }
        assert_eq!(extension(&u(".config.json")), u("json"));
        let t = tree(&[(r"d\.mp4", 5)]);
        let kinds = by_kind(&t, node(&t, "d"));
        assert_eq!(kinds[0].kind, FileKind::Other);
        assert_eq!(kinds[0].extensions[0].ext, "");
    }
}

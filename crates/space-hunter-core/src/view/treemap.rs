//! Where each file goes in a treemap: a squarified layout by Allocated Size
//! (Bruls, Huizing and van Wijk, "Squarified Treemaps").

use super::cushion::{HEIGHT, SCALE, add_ridges};
use crate::scan::CancelToken;
use crate::tree::{NodeFlags, NodeId, NodeKind, Tree};

/// Items below this many pixels share one area: about 3 × 3 (R37).
const MIN_AREA: f64 = 9.0;

/// In whole pixels.
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum CellKind {
    File(NodeId),
    /// Children of `folder` too small to draw on their own.
    Rest {
        folder: NodeId,
        items: u32,
    },
    /// The strip with the name of a folder directly inside the shown one.
    Heading(NodeId),
    /// The whole picture, when the folder takes up nothing.
    EmptyFolderSpace(NodeId),
}

#[derive(Copy, Clone, Debug)]
pub struct Cell {
    pub rect: Rect,
    pub kind: CellKind,
    /// For [`shade`](super::cushion::shade).
    pub surface: [f32; 4],
}

struct Folder {
    node: NodeId,
    rect: Rect,
    /// Where its own cells begin; they end where the next folder's begin.
    cells: usize,
    /// The first folder after this one that is not inside it.
    next: usize,
}

/// Cells that cover every pixel exactly once.
pub struct Treemap {
    pub cells: Vec<Cell>,
    /// Each one is followed by those inside it.
    folders: Vec<Folder>,
    width: u32,
    height: u32,
}

/// A rectangle before rounding. Neighbours share the very same edge, so they
/// still share it once rounded: no gaps and no overlaps.
#[derive(Copy, Clone, Debug)]
pub(super) struct Edges {
    pub x0: f64,
    pub x1: f64,
    pub y0: f64,
    pub y1: f64,
}

impl Edges {
    fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    /// `None` when no pixel is left.
    fn pixels(&self) -> Option<Rect> {
        // Never negative, and `f64::round` is a slow library call.
        let round = |edge: f64| (edge + 0.5) as u32;
        let (x, y) = (round(self.x0), round(self.y0));
        let (w, h) = (round(self.x1) - x, round(self.y1) - y);
        (w > 0 && h > 0).then_some(Rect {
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
        })
    }
}

/// Splits `rect` into one rectangle per area, in order. The areas are
/// largest first and add up to that of `rect`.
fn squarify(areas: &[f64], mut rect: Edges, out: &mut Vec<Edges>) {
    out.clear();
    let mut rest = areas;
    while let Some(&largest) = rest.first() {
        // A row goes along the shorter side, and takes areas for as long as
        // that makes its worst rectangle no longer and thinner.
        let side = rect.width().min(rect.height());
        let worst = |sum: f64, smallest: f64| {
            let (s, t) = (side * side, sum * sum);
            (s * largest / t).max(t / (s * smallest))
        };
        let (mut n, mut sum) = (1, largest);
        let mut ratio = worst(sum, largest);
        for &area in &rest[1..] {
            let with = worst(sum + area, area);
            if with > ratio {
                break;
            }
            (n, sum, ratio) = (n + 1, sum + area, with);
        }
        let (row, after) = rest.split_at(n);
        rest = after;

        let stacked = rect.width() >= rect.height();
        let (start, end) = if stacked {
            (rect.x0, rect.x1)
        } else {
            (rect.y0, rect.y1)
        };
        // The last ones end at the edge itself, whatever rounding did.
        let far = if rest.is_empty() {
            end
        } else {
            (start + sum / side).min(end)
        };
        let (from, to) = if stacked {
            (rect.y0, rect.y1)
        } else {
            (rect.x0, rect.x1)
        };
        let (mut at, mut used) = (from, 0.0);
        for (i, area) in row.iter().enumerate() {
            used += area;
            let next = if i + 1 == n {
                to
            } else {
                (from + (to - from) * (used / sum)).min(to)
            };
            out.push(if stacked {
                Edges {
                    x0: start,
                    x1: far,
                    y0: at,
                    y1: next,
                }
            } else {
                Edges {
                    x0: at,
                    x1: next,
                    y0: start,
                    y1: far,
                }
            });
            at = next;
        }
        if stacked {
            rect.x0 = far;
        } else {
            rect.y0 = far;
        }
    }
}

/// What an entry takes up; a further link to a file takes up nothing.
fn size(tree: &Tree, node: NodeId) -> u64 {
    if tree.flags(node).contains(NodeFlags::EXTRA_LINK) {
        0
    } else {
        tree.sizes(node).allocated
    }
}

/// A folder still to be divided.
struct Todo {
    node: NodeId,
    edges: Edges,
    rect: Rect,
    surface: [f32; 4],
    /// Ridge height of its children.
    height: f32,
    /// The strip above its children.
    heading: Option<Rect>,
    depth: u32,
}

/// Takes a strip of `heading` pixels off the top of a folder that is large
/// enough for one: 90 × 60 for a heading of 20.
fn take_heading(edges: &mut Edges, rect: Rect, heading: u32) -> Option<Rect> {
    let strip = heading as f32;
    if heading == 0 || rect.w * 2.0 < strip * 9.0 || rect.h < strip * 3.0 {
        return None;
    }
    // A whole pixel, so that nothing below is rounded into the strip.
    edges.y0 = f64::from(rect.y) + f64::from(heading);
    Some(Rect { h: strip, ..rect })
}

/// Lays out what is below `root` in a picture of `width` × `height` pixels.
/// The folders directly inside it get a heading of `heading` pixels where
/// there is room; 0 is for none. `None` when cancelled.
pub fn layout(
    tree: &Tree,
    root: NodeId,
    width: u32,
    height: u32,
    heading: u32,
    cancel: &CancelToken,
) -> Option<Treemap> {
    let mut map = Treemap {
        cells: Vec::new(),
        folders: Vec::new(),
        width,
        height,
    };
    let edges = Edges {
        x0: 0.0,
        x1: f64::from(width),
        y0: 0.0,
        y1: f64::from(height),
    };
    let Some(rect) = edges.pixels() else {
        return (!cancel.is_cancelled()).then_some(map);
    };
    let whole = |kind| Cell {
        rect,
        kind,
        surface: [0.0; 4],
    };
    if tree.kind(root) == NodeKind::File {
        map.cells.push(whole(CellKind::File(root)));
        return Some(map);
    }
    if size(tree, root) == 0 {
        map.cells.push(whole(CellKind::EmptyFolderSpace(root)));
        return Some(map);
    }

    let mut todo = vec![Todo {
        node: root,
        edges,
        rect,
        surface: [0.0; 4],
        height: HEIGHT * SCALE,
        heading: None,
        depth: 0,
    }];
    let mut depths = Vec::new();
    // Reused for every folder.
    let mut items: Vec<(f64, CellKind)> = Vec::new();
    let mut areas: Vec<f64> = Vec::new();
    let mut parts: Vec<Edges> = Vec::new();
    while let Some(folder) = todo.pop() {
        if cancel.is_cancelled() {
            return None;
        }
        map.folders.push(Folder {
            node: folder.node,
            rect: folder.rect,
            cells: map.cells.len(),
            next: 0,
        });
        depths.push(folder.depth);
        if let Some(rect) = folder.heading {
            map.cells.push(Cell {
                rect,
                kind: CellKind::Heading(folder.node),
                // Flat.
                surface: [0.0; 4],
            });
        }

        divide(tree, &folder, &mut items);
        areas.clear();
        areas.extend(items.iter().map(|i| i.0));
        squarify(&areas, folder.edges, &mut parts);
        for (&(_, kind), edges) in items.iter().zip(&parts) {
            let Some(rect) = edges.pixels() else {
                continue;
            };
            let mut surface = folder.surface;
            let node = match kind {
                CellKind::File(n) => n,
                // Plain: no cushion of its own.
                CellKind::Rest { .. } | CellKind::Heading(_) | CellKind::EmptyFolderSpace(_) => {
                    map.cells.push(Cell {
                        rect,
                        kind,
                        surface,
                    });
                    continue;
                }
            };
            let mut edges = *edges;
            let is_folder = tree.kind(node) == NodeKind::Dir;
            let strip = if is_folder && folder.depth == 0 {
                take_heading(&mut edges, rect, heading)
            } else {
                None
            };
            add_ridges(&mut surface, &edges, folder.height);
            if is_folder {
                todo.push(Todo {
                    node,
                    edges,
                    rect,
                    surface,
                    height: folder.height * SCALE,
                    heading: strip,
                    depth: folder.depth + 1,
                });
            } else {
                map.cells.push(Cell {
                    rect,
                    kind,
                    surface,
                });
            }
        }
    }

    // A folder ends where the next one at its depth or above begins.
    let mut open: Vec<usize> = Vec::new();
    for (i, &depth) in depths.iter().enumerate() {
        for ended in open.drain(depth as usize..) {
            map.folders[ended].next = i;
        }
        open.push(i);
    }
    for i in open {
        map.folders[i].next = depths.len();
    }
    Some(map)
}

/// The areas a folder is divided into, largest first; folders in it are
/// `File` here. Children that are too small become one `Rest`.
fn divide(tree: &Tree, folder: &Todo, items: &mut Vec<(f64, CellKind)>) {
    items.clear();
    let total = size(tree, folder.node);
    let scale = folder.edges.width() * folder.edges.height() / total as f64;
    let mut left = total;
    // The Tree lists the largest first, and those without a size last.
    let mut children = tree
        .children(folder.node)
        .take_while(|&c| tree.sizes(c).allocated > 0)
        .map(|c| (size(tree, c), c))
        .filter(|&(size, _)| size > 0)
        .peekable();
    while let Some((size, child)) = children.next_if(|c| c.0 as f64 * scale >= MIN_AREA) {
        items.push((size as f64 * scale, CellKind::File(child)));
        left -= size;
    }
    let Some((_, first)) = children.next() else {
        return;
    };
    let kind = match children.count() {
        // One alone can just as well be itself.
        0 => CellKind::File(first),
        more => CellKind::Rest {
            folder: folder.node,
            items: more as u32 + 1,
        },
    };
    let area = left as f64 * scale;
    let at = items.partition_point(|i| i.0 >= area);
    items.insert(at, (area, kind));
}

impl Treemap {
    /// Pixels across and down.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The cell at a point.
    pub fn hit(&self, x: f32, y: f32) -> Option<&Cell> {
        let own = |i: usize| {
            let end = self
                .folders
                .get(i + 1)
                .map_or(self.cells.len(), |f| f.cells);
            let cells = &self.cells[self.folders[i].cells..end];
            cells.iter().find(|c| c.rect.contains(x, y))
        };
        if self.folders.is_empty() {
            return self.cells.iter().find(|c| c.rect.contains(x, y));
        }
        let (mut i, mut end) = (0, self.folders.len());
        while i < end {
            let folder = &self.folders[i];
            if !folder.rect.contains(x, y) {
                i = folder.next;
                continue;
            }
            if let Some(cell) = own(i) {
                return Some(cell);
            }
            end = folder.next;
            i += 1;
        }
        None
    }

    /// Where a file or folder is; `None` for what is too small to be drawn
    /// on its own.
    pub fn rect_of(&self, node: NodeId) -> Option<Rect> {
        let folder = self.folders.iter().find(|f| f.node == node);
        folder.map(|f| f.rect).or_else(|| {
            let mut cells = self.cells.iter();
            let cell = cells.find(|c| match c.kind {
                CellKind::File(n) | CellKind::EmptyFolderSpace(n) => n == node,
                CellKind::Rest { .. } | CellKind::Heading(_) => false,
            });
            cell.map(|c| c.rect)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::{Rng, node, random_tree, tree, u};

    fn map(t: &Tree, root: NodeId, w: u32, h: u32) -> Treemap {
        layout(t, root, w, h, 0, &CancelToken::default()).unwrap()
    }

    fn random_maps(mut check: impl FnMut(&Tree, &Treemap)) {
        let mut rng = Rng(3);
        for n in [1, 5, 50, 500, 5000] {
            for (w, h) in [(1, 1), (7, 300), (200, 3), (320, 240)] {
                let t = random_tree(&mut rng, n);
                for heading in [0, 20] {
                    let cancel = CancelToken::default();
                    let m = layout(&t, t.root(), w, h, heading, &cancel);
                    check(&t, &m.unwrap());
                }
            }
        }
    }

    #[test]
    fn every_pixel_has_one_cell() {
        random_maps(|_, m| {
            let mut hits = vec![0u8; (m.width * m.height) as usize];
            for c in &m.cells {
                let r = c.rect;
                assert!(r.w >= 1.0 && r.h >= 1.0);
                for y in r.y as u32..(r.y + r.h) as u32 {
                    for x in r.x as u32..(r.x + r.w) as u32 {
                        hits[(y * m.width + x) as usize] += 1;
                    }
                }
            }
            assert!(hits.iter().all(|&n| n == 1));
        });
    }

    #[test]
    fn area_matches_size() {
        random_maps(|t, m| {
            if m.cells
                .iter()
                .any(|c| matches!(c.kind, CellKind::Heading(_)))
            {
                return;
            }
            let scale = f64::from(m.width * m.height) / size(t, t.root()).max(1) as f64;
            for c in &m.cells {
                if let CellKind::File(n) = c.kind {
                    let want = size(t, n) as f64 * scale;
                    // Each edge moved by half a pixel at most.
                    let slack = c.rect.w + c.rect.h + 1.01;
                    let got = c.rect.w * c.rect.h;
                    assert!((f64::from(got) - want).abs() <= f64::from(slack));
                }
            }
        });
    }

    #[test]
    fn small_items_are_merged_not_dropped() {
        let mut files = vec![("big".to_string(), 1_000_000)];
        files.extend((0..500).map(|i| (format!(r"many\{i}"), 100)));
        files.push((r"one\tiny".into(), 100));
        files.push((r"many\empty".into(), 0));
        let files: Vec<(&str, u64)> = files.iter().map(|(n, s)| (n.as_str(), *s)).collect();
        let t = tree(&files);
        let m = map(&t, t.root(), 200, 200);
        let rest = |kind| CellKind::Rest {
            folder: node(&t, kind),
            items: 500,
        };
        assert!(m.cells.iter().any(|c| c.kind == rest("many")));
        // It is the one small child of the root, so it is drawn if it can be.
        assert!(m.cells.iter().all(|c| !matches!(c.kind,
            CellKind::Rest { folder, .. } if folder == t.root())));
        // Large enough, everything with a size is there.
        let m = map(&t, t.root(), 4000, 4000);
        assert_eq!(m.cells.len(), 502);
    }

    #[test]
    fn extra_links_take_no_space() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let sizes = |n| Sizes {
            allocated: n,
            logical: n,
        };
        for name in ["a", "b", "c"] {
            b.push_file(0, &u(name), sizes(50), 0, NodeFlags::empty(), Some(1));
        }
        b.push_file(0, &u("small"), sizes(50), 0, NodeFlags::empty(), None);
        let t = b.build();
        let m = map(&t, t.root(), 100, 100);
        assert_eq!(m.cells.len(), 2);
        assert!(m.cells.iter().all(|c| c.rect.w * c.rect.h == 5000.0));
    }

    /// The example in the paper: 6 × 4 with areas 6, 6, 4, 3, 2, 2 and 1.
    #[test]
    fn cells_are_squarish() {
        let mut out = Vec::new();
        let rect = Edges {
            x0: 0.0,
            x1: 6.0,
            y0: 0.0,
            y1: 4.0,
        };
        squarify(&[6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0], rect, &mut out);
        let size = |e: &Edges| (e.width(), e.height());
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() + (a.1 - b.1).abs() < 1e-9;
        for (got, want) in out.iter().zip([
            (3.0, 2.0),
            (3.0, 2.0),
            (12.0 / 7.0, 7.0 / 3.0),
            (9.0 / 7.0, 7.0 / 3.0),
            (1.2, 5.0 / 3.0),
        ]) {
            assert!(near(size(got), want), "{got:?} is not {want:?}");
        }
        assert_eq!(out.len(), 7);
    }

    #[test]
    fn empty_and_tiny_windows() {
        let t = tree(&[(r"a\x", 5), ("y", 3), (r"none\", 0)]);
        assert!(map(&t, t.root(), 0, 0).cells.is_empty());
        assert!(map(&t, t.root(), 10, 0).hit(1.0, 0.0).is_none());
        assert_eq!(map(&t, t.root(), 1, 1).cells.len(), 1);
        let none = node(&t, "none");
        let m = map(&t, none, 10, 10);
        assert_eq!(m.cells[0].kind, CellKind::EmptyFolderSpace(none));
        assert!(m.hit(5.0, 5.0).is_some() && m.rect_of(none).is_some());
        let file = node(&t, "y");
        assert_eq!(map(&t, file, 9, 9).rect_of(file).unwrap().w, 9.0);
    }

    #[test]
    fn very_deep_tree_does_not_overflow() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        const DEPTH: u64 = 20_000;
        for i in 1..=DEPTH {
            b.push_dir(i, i - 1, &u("d"), 0, NodeFlags::empty());
        }
        let sizes = Sizes {
            allocated: 9,
            logical: 9,
        };
        b.push_file(DEPTH, &u("f"), sizes, 0, NodeFlags::empty(), None);
        let t = b.build();
        let m = map(&t, t.root(), 50, 50);
        assert_eq!((m.cells.len(), m.folders.len()), (1, DEPTH as usize + 1));
        assert!(m.cells[0].surface.iter().all(|s| s.is_finite()));
        assert!(m.hit(49.0, 0.0).is_some());
    }

    #[test]
    fn hit_finds_the_cell_under_every_corner() {
        random_maps(|_, m| {
            for c in &m.cells {
                let r = c.rect;
                for x in [r.x, r.x + r.w - 0.5] {
                    for y in [r.y, r.y + r.h - 0.5] {
                        assert!(std::ptr::eq(m.hit(x, y).unwrap(), c));
                    }
                }
            }
            for (x, y) in [(-1.0, 0.0), (0.0, m.height as f32), (f32::NAN, 0.0)] {
                assert!(m.hit(x, y).is_none());
            }
        });
    }

    #[test]
    fn folders_hold_their_cells() {
        random_maps(|t, m| {
            for c in &m.cells {
                let (CellKind::File(n)
                | CellKind::Rest { folder: n, .. }
                | CellKind::Heading(n)
                | CellKind::EmptyFolderSpace(n)) = c.kind;
                let mut up = Some(n);
                while let Some(p) = up {
                    if t.kind(p) == NodeKind::Dir {
                        assert!(m.rect_of(p).unwrap().contains(c.rect.x, c.rect.y));
                    }
                    up = t.parent(p);
                }
            }
        });
    }

    fn with_headings(t: &Tree, w: u32, h: u32) -> Treemap {
        layout(t, t.root(), w, h, 20, &CancelToken::default()).unwrap()
    }

    fn headings(m: &Treemap) -> Vec<(NodeId, Rect)> {
        let heading = |c: &Cell| match c.kind {
            CellKind::Heading(n) => Some((n, c.rect)),
            _ => None,
        };
        m.cells.iter().filter_map(heading).collect()
    }

    #[test]
    fn no_heading_on_small_folders() {
        // Two halves side by side, with folders inside them.
        let t = tree(&[(r"a\in\x", 5), (r"b\in\y", 5)]);
        let (a, b) = (node(&t, "a"), node(&t, "b"));
        let m = with_headings(&t, 180, 60);
        let found = headings(&m);
        // Only what is directly inside the shown folder has one.
        assert_eq!(found.len(), 2);
        for (n, strip) in found {
            assert!(n == a || n == b);
            let whole = m.rect_of(n).unwrap();
            assert_eq!((strip.x, strip.y, strip.w), (whole.x, whole.y, whole.w));
            assert_eq!((strip.h, whole.h), (20.0, 60.0));
            assert_eq!(m.hit(strip.x, 19.5).unwrap().kind, CellKind::Heading(n));
            assert!(matches!(
                m.hit(strip.x, 20.0).unwrap().kind,
                CellKind::File(_)
            ));
        }
        assert!(headings(&with_headings(&t, 178, 60)).is_empty());
        assert!(headings(&with_headings(&t, 180, 59)).is_empty());
        // Files have none, however large.
        assert!(headings(&with_headings(&tree(&[("x", 5)]), 500, 500)).is_empty());
    }

    #[test]
    fn areas_inside_a_folder_stay_true() {
        let t = tree(&[(r"a\x", 300), (r"a\y", 200), (r"a\z", 100), ("b", 600)]);
        let m = with_headings(&t, 800, 400);
        let area = |path: &str| {
            let r = m.rect_of(node(&t, path)).unwrap();
            f64::from(r.w * r.h)
        };
        let of = area(r"a\x") + area(r"a\y") + area(r"a\z");
        assert_eq!(of, area("a") - 400.0 * 20.0);
        for (path, share) in [(r"a\x", 0.5), (r"a\y", 1.0 / 3.0), (r"a\z", 1.0 / 6.0)] {
            assert!((area(path) / of - share).abs() < 0.01, "{path}");
        }
    }

    /// A fingerprint of what this made before there were headings.
    #[test]
    fn heading_zero_changes_nothing() {
        let mut rng = Rng(11);
        let mut print = 0xcbf2_9ce4_8422_2325u64;
        let mut add = |v: u64| print = (print ^ v).wrapping_mul(0x0100_0000_01b3);
        for (w, h) in [(320, 240), (900, 700)] {
            let t = random_tree(&mut rng, 3000);
            for c in &map(&t, t.root(), w, h).cells {
                let r = c.rect;
                for v in [r.x, r.y, r.w, r.h] {
                    add(v as u64);
                }
                add(match c.kind {
                    CellKind::Rest { items, .. } => u64::from(items),
                    _ => 0,
                });
            }
        }
        assert_eq!(print, 0x2dff_7d37_4924_c391);
    }

    #[test]
    fn cancel_stops_early() {
        let t = tree(&[(r"a\x", 5), ("y", 3)]);
        let cancel = CancelToken::default();
        let m = layout(&t, t.root(), 9, 9, 0, &cancel).unwrap();
        let palette = [[1; 3]; crate::view::cushion::COLOURS];
        cancel.cancel();
        assert!(layout(&t, t.root(), 9, 9, 0, &cancel).is_none());
        assert!(crate::view::cushion::shade(&m, &t, &palette, &cancel).is_none());
    }
}

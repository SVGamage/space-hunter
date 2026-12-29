//! Where each folder goes in the map of folders (R173).
//!
//! The folders directly inside the shown one are groups. In them, a folder is
//! opened for as long as most of its pieces have room for a name. Space is
//! never hidden: what is too small becomes a cell of its own, together.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use super::kinds::{self, FileKind, KindSums, MainKinds};
use super::treemap::{Edges, Rect, size, squarify};
use crate::scan::CancelToken;
use crate::tree::{NodeId, NodeKind, Tree};

// Areas in square pixels, lengths in pixels, both at 100% scaling.

/// Items from here on have a cell of their own.
const CELL_AREA: f64 = 260.0;
/// Folders from here on, and the files beside them, have a group of their own.
const GROUP_AREA: f64 = 900.0;
/// Room for a name.
const NAME_AREA: f64 = 3_200.0;
/// A folder of folders is opened from here on.
const OPEN_FOLDERS: f64 = 24_000.0;
/// A folder of files. Files are only shown one by one where they are large.
const OPEN_FILES: f64 = 60_000.0;
/// So much of an opened folder has room for a name.
const READABLE: f64 = 0.6;
/// A folder is passed through if one other takes so much of it.
const PASS_PERCENT: u128 = 95;

const GROUP_GAP: f32 = 6.0;
const CELL_GAP: f32 = 4.0;
/// Between the edge of a group and its cells, beside half a gap.
const PADDING: f32 = 4.0;
/// The gap where there is little room.
const THIN_GAP: f32 = 1.0;
/// Something thinner could not be seen, whatever its area is.
const THINNEST_GROUP: f64 = 8.0;
const THINNEST_CELL: f64 = 4.0;
/// Below a heading, and across: smaller groups have none.
const LEAST_BODY: f32 = 46.0;
const LEAST_WIDTH: f32 = 80.0;

/// The picture to fill.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Picture {
    /// In pixels of the screen, as all that is laid out.
    pub width: u32,
    pub height: u32,
    /// 1.0 for 100%. The limits grow with it.
    pub scale: f32,
    /// Height of a heading, in pixels of the screen; 0 is for none.
    pub heading: u32,
}

/// What a cell or a group is.
#[derive(Copy, Clone, Eq, Hash, PartialEq, Debug)]
pub enum Item {
    Node(NodeId),
    /// Items too small to draw on their own. All of them are somewhere below
    /// `folder`, most often directly in it.
    Smaller {
        folder: NodeId,
        items: u32,
    },
    /// The files directly in the shown folder.
    Files {
        folder: NodeId,
        items: u32,
    },
    /// The whole picture, when the shown folder takes up nothing.
    Empty(NodeId),
}

#[derive(Copy, Clone, Debug)]
pub struct Cell {
    /// Without the gap around it.
    pub rect: Rect,
    pub item: Item,
    /// Allocated Size.
    pub bytes: u64,
    /// The main kind of a folder, or the kind of a file. Of several items
    /// together, the one that has more than half of their bytes, if any has.
    pub kind: Option<FileKind>,
    /// The folder it is in, unless that is the shown folder or in the heading.
    pub folder: Option<NodeId>,
}

#[derive(Clone, Debug)]
pub struct Group {
    /// Without the gap around it.
    pub rect: Rect,
    pub item: Item,
    /// Allocated Size, the sum of its cells.
    pub bytes: u64,
    /// The strip for its name. Without one the group is often a single cell of
    /// the same size; otherwise its cells tell which folder they are in.
    pub heading: Option<Rect>,
    pub cells: Vec<Cell>,
}

/// What lies at a point, as positions in [`FolderMap::groups`] and
/// [`Group::cells`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct Hit {
    pub group: usize,
    /// `None` for the heading and the gaps between cells.
    pub cell: Option<usize>,
}

/// Where an entry can be seen.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Shown {
    pub rect: Rect,
    /// The entry itself, not just something that contains it.
    pub itself: bool,
}

/// A place that is divided into cells.
struct Area {
    /// The folder that fills all of it.
    folder: NodeId,
    rect: Rect,
    /// The cell with the smaller items in it.
    smaller: Option<Rect>,
}

#[derive(Copy, Clone)]
enum Spot {
    Cell(Rect),
    /// Position in `areas`.
    Area(usize),
}

pub struct FolderMap {
    pub groups: Vec<Group>,
    shown: NodeId,
    width: u32,
    height: u32,
    areas: Vec<Area>,
    /// Where drawn and opened entries are.
    spots: HashMap<NodeId, Spot>,
    /// Positions in `areas`: files of the shown folder, and small items in it.
    files: Option<usize>,
    smaller: Option<usize>,
}

/// Items that share a cell.
#[derive(Default)]
struct Smaller {
    bytes: u64,
    items: u32,
    /// The folder that has all of them below it, and any one of them.
    of: Option<(NodeId, NodeId)>,
    by_kind: KindSums,
}

impl Smaller {
    fn add(&mut self, bytes: u64, items: u32, folder: NodeId, one: NodeId) {
        self.bytes = self.bytes.saturating_add(bytes);
        self.items += items;
        // They come from folders that lie in each other, and a folder comes
        // before everything in it.
        let above = self.of.map_or(folder, |(f, _)| f.min(folder));
        self.of = Some((above, one));
    }

    /// Adds an entry that has no place of its own.
    fn join(&mut self, tree: &Tree, kinds: &MainKinds, bytes: u64, node: NodeId) {
        self.add(bytes, 1, tree.parent(node).unwrap_or(node), node);
        kinds.add_to(&mut self.by_kind, tree, node, bytes);
    }

    /// Adds all of the others.
    fn merge(&mut self, others: &Smaller) {
        if let Some((folder, one)) = others.of {
            self.add(others.bytes, others.items, folder, one);
            kinds::add(&mut self.by_kind, &others.by_kind);
        }
    }

    /// The kind with more than half of the bytes.
    fn kind(&self) -> Option<FileKind> {
        let half = self.bytes / 2;
        let mut kinds = FileKind::ALL.into_iter();
        kinds.find(|&kind| self.by_kind[kind as usize] > half)
    }

    fn item(&self) -> Option<Item> {
        let (folder, one) = self.of?;
        // One alone can just as well be itself.
        Some(if self.items == 1 {
            Item::Node(one)
        } else {
            Item::Smaller {
                folder,
                items: self.items,
            }
        })
    }
}

/// What a place is divided into.
#[derive(Default)]
struct Pieces {
    /// Largest first.
    own: Vec<(u64, Item)>,
    smaller: Smaller,
    /// The files of the shown folder, if they are one of `own`.
    files: Smaller,
}

impl Pieces {
    /// `scale` is in square pixels per byte.
    fn new(
        tree: &Tree,
        kinds: &MainKinds,
        items: impl Iterator<Item = (u64, NodeId)>,
        scale: f64,
        least: f64,
    ) -> Self {
        let mut pieces = Pieces::default();
        for (bytes, node) in items {
            if bytes as f64 * scale >= least {
                pieces.own.push((bytes, Item::Node(node)));
            } else {
                pieces.smaller.join(tree, kinds, bytes, node);
            }
        }
        pieces
    }
}

#[derive(Copy, Clone)]
struct Placed {
    bytes: u64,
    item: Item,
    /// Of several items together.
    kind: Option<FileKind>,
    edges: Edges,
}

/// A folder that is opened.
struct Opened {
    /// The folder, and those that are passed through on the way in.
    way: Vec<NodeId>,
    placed: Vec<Placed>,
}

struct Layout<'a> {
    tree: &'a Tree,
    kinds: &'a MainKinds,
    picture: Picture,
    cancel: &'a CancelToken,
    map: FolderMap,
}

/// Lays out the folder `shown`, or a single file. `None` when cancelled.
pub fn layout(
    tree: &Tree,
    kinds: &MainKinds,
    shown: NodeId,
    mut picture: Picture,
    cancel: &CancelToken,
) -> Option<FolderMap> {
    // Also for NaN.
    picture.scale = picture.scale.max(1.0);
    let map = FolderMap {
        groups: Vec::new(),
        shown,
        width: picture.width,
        height: picture.height,
        areas: Vec::new(),
        spots: HashMap::new(),
        files: None,
        smaller: None,
    };
    let mut layout = Layout {
        tree,
        kinds,
        picture,
        cancel,
        map,
    };
    layout.groups()?;
    (!cancel.is_cancelled()).then_some(layout.map)
}

fn edges_of(rect: Rect) -> Edges {
    Edges {
        x0: f64::from(rect.x),
        x1: f64::from(rect.x + rect.w),
        y0: f64::from(rect.y),
        y1: f64::from(rect.y + rect.h),
    }
}

fn area(edges: &Edges) -> f64 {
    edges.width() * edges.height()
}

/// What takes up space directly in a folder, largest first.
fn children(tree: &Tree, folder: NodeId) -> impl Iterator<Item = (u64, NodeId)> + '_ {
    // Those without a size are last; further links can be anywhere.
    tree.children(folder)
        .take_while(|&c| tree.sizes(c).allocated > 0)
        .map(|c| (size(tree, c), c))
        .filter(|c| c.0 > 0)
}

/// Divides `edges` by size. The parts are largest first.
fn divide(parts: &[(u64, Item)], edges: Edges) -> Vec<Placed> {
    // Not in whole numbers: damaged sizes could be too large for them.
    let total: f64 = parts.iter().map(|p| p.0 as f64).sum();
    let scale = area(&edges) / total;
    let areas: Vec<f64> = parts.iter().map(|p| p.0 as f64 * scale).collect();
    let mut places = Vec::new();
    squarify(&areas, edges, &mut places);
    let placed = parts.iter().zip(places);
    placed
        .map(|(&(bytes, item), edges)| Placed {
            bytes,
            item,
            kind: None,
            edges,
        })
        .collect()
}

/// Cuts a strip off the right, or off the bottom: what is left, and the strip.
fn cut_strip(edges: Edges, right: bool, thickness: f64) -> (Edges, Edges) {
    let (mut left, mut strip) = (edges, edges);
    if right {
        left.x1 -= thickness;
        strip.x0 = left.x1;
    } else {
        left.y1 -= thickness;
        strip.y0 = left.y1;
    }
    (left, strip)
}

/// Like [`divide`], for a last part that would be too thin: it gets the end of
/// a strip that it shares with the smallest others, and is `thinnest` long at
/// least. With a single other one it has the whole strip.
fn divide_with_last(
    own: &[(u64, Item)],
    last: (u64, Item),
    edges: Edges,
    thinnest: f64,
) -> Vec<Placed> {
    let right = edges.width() >= edges.height();
    let (long, short) = if right {
        (edges.width(), edges.height())
    } else {
        (edges.height(), edges.width())
    };
    let total: f64 = own.iter().map(|p| p.0 as f64).sum::<f64>() + last.0 as f64;
    let thickness = |bytes: f64| long * bytes / total;
    // As few as make the strip wide enough for them too, but no large one if
    // it can be avoided.
    let (mut shared, mut sum) = (own.len(), last.0 as f64);
    while shared > 1 && thickness(sum) < thinnest * 3.0 {
        let more = sum + own[shared - 1].0 as f64;
        if thickness(sum) >= thinnest && thickness(more) > thinnest * 6.0 {
            break;
        }
        (shared, sum) = (shared - 1, more);
    }
    let (left, strip) = cut_strip(edges, right, thickness(sum).max(thinnest));
    let mut placed = divide(&own[..shared], left);
    let mut end = strip;
    if shared < own.len() {
        let length = (short * last.0 as f64 / sum).max(thinnest);
        let (rest, cut) = cut_strip(strip, !right, length);
        placed.extend(divide(&own[shared..], rest));
        end = cut;
    }
    placed.push(Placed {
        bytes: last.0,
        item: last.1,
        kind: None,
        edges: end,
    });
    placed
}

/// Divides `edges` among the pieces, each by its size. What would be too thin
/// to be seen joins the smaller items. If even they are too thin together,
/// they get a corner that can be seen, or a strip beside a single large piece.
/// That can be many times their share, but it is as small as can be seen.
fn place(
    tree: &Tree,
    kinds: &MainKinds,
    pieces: &mut Pieces,
    edges: Edges,
    thinnest: f64,
) -> Vec<Placed> {
    let mut placed = place_all(tree, kinds, pieces, edges, thinnest);
    for p in &mut placed {
        p.kind = match p.item {
            Item::Smaller { .. } => pieces.smaller.kind(),
            Item::Files { .. } => pieces.files.kind(),
            Item::Node(_) | Item::Empty(_) => None,
        };
    }
    placed
}

fn place_all(
    tree: &Tree,
    kinds: &MainKinds,
    pieces: &mut Pieces,
    edges: Edges,
    thinnest: f64,
) -> Vec<Placed> {
    // A little less, because the strip is rounded too.
    let is_thin = |p: &Placed| p.edges.width().min(p.edges.height()) < thinnest * 0.99;
    loop {
        let smaller = pieces.smaller.item().map(|i| (pieces.smaller.bytes, i));
        let is_smaller = |p: &Placed| smaller.is_some_and(|s| s.1 == p.item);
        let mut parts = pieces.own.clone();
        if let Some(part) = smaller {
            parts.insert(parts.partition_point(|p| p.0 > part.0), part);
        }
        let mut placed = divide(&parts, edges);
        if placed.len() < 2 {
            return placed;
        }
        if let Some(smaller) = smaller {
            let mut thin = placed.iter().filter(|p| is_thin(p));
            if thin.next().is_some_and(is_smaller) && thin.next().is_none() {
                placed = divide_with_last(&pieces.own, smaller, edges, thinnest);
            }
        }
        if !placed.iter().any(is_thin) {
            return placed;
        }
        pieces.own.clear();
        for p in placed.iter().filter(|p| !is_smaller(p)) {
            if is_thin(p) {
                match p.item {
                    Item::Node(n) => pieces.smaller.join(tree, kinds, p.bytes, n),
                    _ => pieces.smaller.merge(&pieces.files),
                }
            } else {
                pieces.own.push((p.bytes, p.item));
            }
        }
    }
}

fn is_node(placed: &Placed) -> bool {
    matches!(placed.item, Item::Node(_))
}

impl Layout<'_> {
    fn length(&self, at_100: f32) -> f32 {
        (at_100 * self.picture.scale).round()
    }

    fn area(&self, at_100: f64) -> f64 {
        at_100 * f64::from(self.picture.scale) * f64::from(self.picture.scale)
    }

    fn thinnest(&self, at_100: f64) -> f64 {
        at_100 * f64::from(self.picture.scale)
    }

    /// Leaves half a gap free on every side, a thin one where there is little
    /// room, and none where nothing would be left.
    fn without_gap(&self, rect: Rect, gap: f32) -> Rect {
        let side = rect.w.min(rect.h);
        let mut gap = self.length(gap);
        if side < gap * 2.5 {
            gap = self.length(THIN_GAP);
        }
        if side < gap * 2.0 {
            return rect;
        }
        let before = (gap / 2.0).floor();
        Rect {
            x: rect.x + before,
            y: rect.y + before,
            w: rect.w - gap,
            h: rect.h - gap,
        }
    }

    fn groups(&mut self) -> Option<()> {
        let (tree, shown) = (self.tree, self.map.shown);
        let whole = Edges {
            x0: 0.0,
            x1: f64::from(self.picture.width),
            y0: 0.0,
            y1: f64::from(self.picture.height),
        };
        if whole.pixels().is_none() {
            return Some(());
        }
        let bytes = size(tree, shown);
        let alone = match tree.kind(shown) {
            NodeKind::File => Some(Item::Node(shown)),
            NodeKind::Dir if bytes == 0 => Some(Item::Empty(shown)),
            NodeKind::Dir => None,
        };
        if let Some(item) = alone {
            let placed = Placed {
                bytes,
                item,
                kind: None,
                edges: whole,
            };
            return self.group(&placed, &HashSet::new(), false);
        }

        let (scale, least) = (area(&whole) / bytes as f64, self.area(GROUP_AREA));
        let mut pieces = Pieces::default();
        // All files together, whatever the size of each.
        let mut files = Smaller::default();
        for (bytes, node) in children(tree, shown) {
            if tree.kind(node) == NodeKind::File {
                files.join(tree, self.kinds, bytes, node);
            } else if bytes as f64 * scale >= least {
                pieces.own.push((bytes, Item::Node(node)));
            } else {
                pieces.smaller.join(tree, self.kinds, bytes, node);
            }
        }
        let item = files.item().map(|item| match item {
            Item::Smaller { folder, items } => Item::Files { folder, items },
            other => other,
        });
        if let Some(item) = item {
            if files.bytes as f64 * scale >= least {
                let at = pieces.own.partition_point(|p| p.0 >= files.bytes);
                pieces.own.insert(at, (files.bytes, item));
                pieces.files = files;
            } else {
                pieces.smaller.merge(&files);
            }
        }

        let thinnest = self.thinnest(THINNEST_GROUP);
        let groups = place(tree, self.kinds, &mut pieces, whole, thinnest);
        let nodes = groups.iter().filter_map(|p| match p.item {
            Item::Node(n) => Some(n),
            _ => None,
        });
        let drawn: HashSet<NodeId> = nodes.collect();
        let has_files = groups.iter().any(|p| matches!(p.item, Item::Files { .. }));
        for placed in &groups {
            self.group(placed, &drawn, has_files)?;
        }
        Some(())
    }

    /// Adds a group. `drawn` are the folders with a group of their own, and
    /// `has_files` tells whether the files have one.
    fn group(&mut self, placed: &Placed, drawn: &HashSet<NodeId>, has_files: bool) -> Option<()> {
        if self.cancel.is_cancelled() {
            return None;
        }
        let Some(rect) = placed.edges.pixels() else {
            return Some(());
        };
        let (tree, shown) = (self.tree, self.map.shown);
        let rect = self.without_gap(rect, GROUP_GAP);
        let index = self.map.groups.len();
        self.map.groups.push(Group {
            rect,
            item: placed.item,
            bytes: placed.bytes,
            heading: None,
            cells: Vec::new(),
        });

        let body = self.body(rect);
        let edges = body.unwrap_or(edges_of(rect));
        // As any folder: straight through to where the pieces are.
        let opened = self.open(&Placed { edges, ..*placed });
        let mut way = Vec::new();
        let parts = if let Some(opened) = opened {
            way = opened.way;
            Some(opened.placed)
        } else if matches!(placed.item, Item::Node(_)) && body.is_none() {
            // Without a heading it is only worth it if the cells can be read.
            None
        } else {
            let is_file = |n| tree.kind(n) == NodeKind::File;
            let fill = |items: &mut dyn Iterator<Item = (u64, NodeId)>| {
                let scale = area(&edges) / placed.bytes as f64;
                let least = self.area(CELL_AREA);
                let mut pieces = Pieces::new(tree, self.kinds, items, scale, least);
                let thinnest = self.thinnest(THINNEST_CELL);
                place(tree, self.kinds, &mut pieces, edges, thinnest)
            };
            Some(match placed.item {
                Item::Node(n) => fill(&mut children(tree, n)),
                Item::Files { .. } => fill(&mut children(tree, shown).filter(|c| is_file(c.1))),
                Item::Smaller { .. } => fill(&mut children(tree, shown).filter(|c| {
                    let elsewhere = has_files && is_file(c.1);
                    !elsewhere && !drawn.contains(&c.1)
                })),
                Item::Empty(_) => Vec::new(),
            })
        };
        // Nothing but smaller items says less than the group as one cell.
        let parts = parts.filter(|p| p.iter().any(is_node));
        let area = self.map.areas.len();
        match (placed.item, &parts) {
            (Item::Node(n), Some(_)) => self.add_area(n, rect),
            // One cell, which is noted as such.
            (Item::Node(_) | Item::Empty(_), _) => {}
            (Item::Files { .. }, _) => {
                self.map.files = Some(area);
                self.add_area(shown, rect);
            }
            (Item::Smaller { .. }, _) => {
                self.map.smaller = Some(area);
                self.add_area(shown, rect);
            }
        }
        let Some(parts) = parts else {
            self.cell(index, placed, rect, area);
            return Some(());
        };
        for folder in way {
            self.map.spots.insert(folder, Spot::Area(area));
        }
        let has_heading = body.is_some() && self.picture.heading > 0;
        self.map.groups[index].heading = has_heading.then_some(Rect {
            h: self.picture.heading as f32,
            ..rect
        });
        self.cells(index, parts, area)
    }

    /// The place for the cells below a heading; `None` if there is no room for
    /// one. The cells then fill the whole group.
    fn body(&self, rect: Rect) -> Option<Edges> {
        let (heading, padding) = (self.picture.heading as f32, self.length(PADDING));
        if rect.w < self.length(LEAST_WIDTH) || rect.h < heading + self.length(LEAST_BODY) {
            return None;
        }
        let top = if heading > 0.0 { heading } else { padding };
        Some(edges_of(Rect {
            x: rect.x + padding,
            y: rect.y + top,
            w: rect.w - 2.0 * padding,
            h: rect.h - top - padding,
        }))
    }

    /// Makes the cells of a group, and opens folders on the way.
    fn cells(&mut self, group: usize, parts: Vec<Placed>, area: usize) -> Option<()> {
        // A list and not recursion, so that no Tree is too deep.
        let mut todo = vec![(parts, area)];
        while let Some((parts, area)) = todo.pop() {
            if self.cancel.is_cancelled() {
                return None;
            }
            for placed in &parts {
                let Some(slot) = placed.edges.pixels() else {
                    continue;
                };
                let Some(opened) = self.open(placed) else {
                    let rect = self.without_gap(slot, CELL_GAP);
                    self.cell(group, placed, rect, area);
                    continue;
                };
                let inside = self.map.areas.len();
                self.add_area(opened.way[0], slot);
                for folder in opened.way {
                    self.map.spots.insert(folder, Spot::Area(inside));
                }
                todo.push((opened.placed, inside));
            }
        }
        Some(())
    }

    fn add_area(&mut self, folder: NodeId, rect: Rect) {
        self.map
            .spots
            .insert(folder, Spot::Area(self.map.areas.len()));
        self.map.areas.push(Area {
            folder,
            rect,
            smaller: None,
        });
    }

    fn cell(&mut self, group: usize, placed: &Placed, rect: Rect, area: usize) {
        let kind = match placed.item {
            Item::Node(n) => {
                self.map.spots.insert(n, Spot::Cell(rect));
                Some(self.kinds.get(n))
            }
            Item::Smaller { .. } | Item::Files { .. } => {
                self.map.areas[area].smaller = Some(rect);
                placed.kind
            }
            Item::Empty(_) => None,
        };
        let group = &mut self.map.groups[group];
        let folder = match placed.item {
            Item::Node(n) => self.tree.parent(n),
            Item::Smaller { folder, .. } | Item::Files { folder, .. } => Some(folder),
            Item::Empty(_) => None,
        };
        let is_known = |&f: &NodeId| {
            let has_name = group.heading.is_some() && group.item == Item::Node(f);
            f == self.map.shown || has_name || placed.item == group.item
        };
        group.cells.push(Cell {
            rect,
            item: placed.item,
            bytes: placed.bytes,
            kind,
            folder: folder.filter(|f| !is_known(f)),
        });
    }

    /// Looks into a folder that is large enough, straight through those that
    /// hold hardly anything but one other. `None` if it stays closed: most of
    /// what is in it would have no room for a name.
    fn open(&self, placed: &Placed) -> Option<Opened> {
        let Item::Node(node) = placed.item else {
            return None;
        };
        let (tree, room) = (self.tree, area(&placed.edges));
        if tree.kind(node) == NodeKind::File || room < self.area(OPEN_FOLDERS) {
            return None;
        }
        let mut way = vec![node];
        let mut folder = node;
        while let Some((bytes, child)) = children(tree, folder).next() {
            let most = u128::from(bytes) * 100 >= u128::from(placed.bytes) * PASS_PERCENT;
            if !most || tree.kind(child) == NodeKind::File {
                break;
            }
            way.push(child);
            folder = child;
        }

        let scale = room / placed.bytes as f64;
        let has_room = |bytes: u64, least: f64| bytes as f64 * scale >= self.area(least);
        // The large ones first: they decide, and there are few of them.
        let mut large: Vec<(u64, NodeId)> = Vec::new();
        for (i, &folder) in way.iter().enumerate() {
            // What lies beside the way in counts too, or it would be hidden.
            let beside = children(tree, folder).skip(usize::from(i + 1 < way.len()));
            large.extend(beside.take_while(|c| has_room(c.0, CELL_AREA)));
        }
        large.sort_by_key(|c| Reverse(c.0));
        let least = match tree.kind(large.first()?.1) {
            NodeKind::Dir => OPEN_FOLDERS,
            NodeKind::File => OPEN_FILES,
        };
        let named = large.iter().take_while(|c| has_room(c.0, NAME_AREA));
        let named: f64 = named.map(|c| c.0 as f64).sum();
        if room < self.area(least) || named < READABLE * placed.bytes as f64 {
            return None;
        }

        let mut pieces = Pieces {
            own: large.iter().map(|c| (c.0, Item::Node(c.1))).collect(),
            ..Pieces::default()
        };
        for &folder in &way {
            // The next one on the way is never small.
            for (bytes, child) in children(tree, folder) {
                if !has_room(bytes, CELL_AREA) {
                    pieces.smaller.join(tree, self.kinds, bytes, child);
                }
            }
        }
        let thinnest = self.thinnest(THINNEST_CELL);
        let placed = place(tree, self.kinds, &mut pieces, placed.edges, thinnest);
        placed.iter().any(is_node).then_some(Opened { way, placed })
    }
}

impl FolderMap {
    /// Pixels across and down.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// What lies at a point; `None` between the groups.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let group = self.groups.iter().position(|g| g.rect.contains(x, y))?;
        let mut cells = self.groups[group].cells.iter();
        let cell = cells.position(|c| c.rect.contains(x, y));
        Some(Hit { group, cell })
    }

    /// Where an entry of the shown folder is: its own cell, its group, or the
    /// place of a folder that was opened. Otherwise the smallest of these that
    /// has it inside, or the cell with the smaller items that it is one of.
    /// `None` for what is not in the shown folder.
    pub fn rect_of(&self, tree: &Tree, node: NodeId) -> Option<Shown> {
        if self.groups.is_empty() {
            return None;
        }
        let inside = |rect| {
            Some(Shown {
                rect,
                itself: false,
            })
        };
        // The entry below `at` on the way up; what takes no space is in no
        // cell with smaller items.
        let mut below = None;
        for at in std::iter::successors(Some(node), |&n| tree.parent(n)) {
            let counted = below.is_some_and(|n| size(tree, n) > 0);
            if at == self.shown {
                let whole = Rect {
                    x: 0.0,
                    y: 0.0,
                    w: self.width as f32,
                    h: self.height as f32,
                };
                let is_file = below.is_some_and(|n| tree.kind(n) == NodeKind::File);
                let area = self.files.filter(|_| is_file).or(self.smaller);
                return match area.map(|i| &self.areas[i]) {
                    Some(area) if counted => inside(area.smaller.unwrap_or(area.rect)),
                    _ => Some(Shown {
                        rect: whole,
                        itself: node == at,
                    }),
                };
            }
            match self.spots.get(&at) {
                Some(&Spot::Cell(rect)) => {
                    return Some(Shown {
                        rect,
                        itself: node == at,
                    });
                }
                Some(&Spot::Area(i)) => {
                    let area = &self.areas[i];
                    let smaller = area.smaller.filter(|_| counted);
                    return Some(Shown {
                        rect: smaller.unwrap_or(area.rect),
                        itself: node == at && node == area.folder,
                    });
                }
                None => below = Some(at),
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::testing::mixed_tree;
    use crate::tree::{NodeFlags, Sizes, TreeBuilder};
    use crate::view::kinds::kind_of;
    use crate::view::testing::{Rng, node, random_tree, tree, u};

    fn picture(width: u32, height: u32) -> Picture {
        Picture {
            width,
            height,
            scale: 1.0,
            heading: 24,
        }
    }

    fn map_in(t: &Tree, shown: NodeId, picture: Picture) -> FolderMap {
        let cancel = CancelToken::default();
        layout(t, &MainKinds::new(t), shown, picture, &cancel).unwrap()
    }

    fn map(t: &Tree) -> FolderMap {
        map_in(t, t.root(), picture(1000, 600))
    }

    fn file(b: &mut TreeBuilder, parent: u64, name: &str, bytes: u64) {
        let sizes = Sizes {
            allocated: bytes,
            logical: bytes,
        };
        b.push_file(parent, &u(name), sizes, 0, NodeFlags::empty(), None);
    }

    /// Every second folder holds hardly anything but the next one.
    fn lopsided_tree(rng: &mut Rng, depth: u64) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut id = depth;
        for i in 1..=depth {
            b.push_dir(i, i - 1, &u("d"), 0, NodeFlags::empty());
            for k in 0..rng.below(4) {
                let most = 16 << rng.below(24);
                let bytes = 1 + rng.below(most);
                if rng.below(2) == 0 {
                    file(&mut b, i - 1, &format!("f{k}.jpg"), bytes);
                } else {
                    id += 1;
                    b.push_dir(id, i - 1, &u(&format!("e{k}")), 0, NodeFlags::empty());
                    file(&mut b, id, "x.mp4", bytes);
                }
            }
        }
        for k in 0..40 {
            file(&mut b, depth, &format!("big{k}"), rng.below(1 << 30));
        }
        b.build()
    }

    fn random_maps(mut check: impl FnMut(&Tree, &FolderMap)) {
        let mut rng = Rng(17);
        // One picture is enough, or the checks would take minutes.
        let deep = lopsided_tree(&mut rng, 10_000);
        check(&deep, &map(&deep));
        let mut trees = Vec::new();
        for n in [1, 5, 50, 500, 5000] {
            trees.push(random_tree(&mut rng, n));
            trees.push(mixed_tree(&mut rng, n));
            trees.push(lopsided_tree(&mut rng, n.min(60)));
        }
        for t in &trees {
            for (w, h) in [(1, 1), (3, 3), (7, 300), (900, 3), (320, 240), (1300, 800)] {
                for (scale, heading) in [(1.0, 24), (1.5, 36), (2.0, 0)] {
                    let picture = Picture {
                        width: w,
                        height: h,
                        scale,
                        heading,
                    };
                    check(t, &map_in(t, t.root(), picture));
                    let first = t.children(t.root()).next().unwrap();
                    check(t, &map_in(t, first, picture));
                }
            }
        }
    }

    fn cells(m: &FolderMap) -> impl Iterator<Item = &Cell> {
        m.groups.iter().flat_map(|g| &g.cells)
    }

    fn is_inside(t: &Tree, node: NodeId, folder: NodeId) -> bool {
        std::iter::successors(Some(node), |&n| t.parent(n)).any(|n| n == folder)
    }

    fn is_within(inner: Rect, outer: Rect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && inner.x + inner.w <= outer.x + outer.w
            && inner.y + inner.h <= outer.y + outer.h
    }

    /// What has bytes but no cell, and lies directly in a folder of which
    /// something else is drawn: it must be in a cell with smaller items.
    fn without_cell(t: &Tree, m: &FolderMap) -> Vec<NodeId> {
        let mut drawn = HashSet::new();
        let mut divided = HashSet::from([m.shown]);
        for c in cells(m) {
            if let Item::Node(n) = c.item {
                assert!(drawn.insert(n), "drawn twice");
                let up = std::iter::successors(t.parent(n), |&n| t.parent(n));
                for folder in up.take_while(|_| n != m.shown) {
                    if folder == m.shown || !divided.insert(folder) {
                        break;
                    }
                }
            }
        }
        // Nothing is drawn beside a cell that has it inside already.
        assert!(drawn.iter().all(|n| *n == m.shown || !divided.contains(n)));
        if drawn.contains(&m.shown) {
            return Vec::new();
        }
        let all = divided.iter().flat_map(|&f| children(t, f)).map(|c| c.1);
        all.filter(|n| !drawn.contains(n) && !divided.contains(n))
            .collect()
    }

    fn nothing_is_missing(t: &Tree, m: &FolderMap) {
        let missing = without_cell(t, m);
        let several = |c: &Cell| match c.item {
            Item::Smaller { folder, items } | Item::Files { folder, items } => {
                Some((folder, u64::from(items), c.bytes))
            }
            _ => None,
        };
        let shared: Vec<_> = cells(m).filter_map(several).collect();
        let items: u64 = shared.iter().map(|s| s.1).sum();
        let bytes: u64 = shared.iter().map(|s| s.2).sum();
        assert_eq!(items, missing.len() as u64);
        assert_eq!(bytes, missing.iter().map(|&n| size(t, n)).sum::<u64>());
        for n in missing {
            assert!(shared.iter().any(|s| is_inside(t, n, s.0)));
        }
    }

    #[test]
    fn cells_add_up_to_the_folder() {
        random_maps(|t, m| {
            for g in &m.groups {
                assert_eq!(g.cells.iter().map(|c| c.bytes).sum::<u64>(), g.bytes);
                if let Item::Node(n) = g.item {
                    assert_eq!(size(t, n), g.bytes);
                }
            }
            for c in cells(m) {
                if let Item::Node(n) = c.item {
                    assert_eq!(size(t, n), c.bytes);
                }
            }
            let all: u64 = m.groups.iter().map(|g| g.bytes).sum();
            assert_eq!(all, size(t, m.shown));
        });
    }

    #[test]
    fn nothing_is_hidden() {
        random_maps(nothing_is_missing);
    }

    /// What is in a folder by kind, or a file, looked at one by one.
    fn add_kinds(t: &Tree, node: NodeId, sums: &mut [u64; FileKind::COUNT]) {
        let mut todo = vec![node];
        while let Some(n) = todo.pop() {
            match t.kind(n) {
                NodeKind::Dir => todo.extend(t.children(n)),
                NodeKind::File => sums[kind_of(t.name_utf16(n)) as usize] += size(t, n),
            }
        }
    }

    /// Files in a few folders, and in folders in them.
    fn tree_of_all_kinds(rng: &mut Rng, n: u64) -> Tree {
        const NAMES: [&str; 6] = ["a.mp4", "a.jpg", "a.mp3", "a.zip", "a.rs", "a"];
        let mut b = TreeBuilder::new(0, &u("C:"));
        let folders = n / 5;
        for i in 1..=folders {
            b.push_dir(i, rng.below(i.min(9)), &u("d"), 0, NodeFlags::empty());
        }
        for _ in 0..n {
            let name = NAMES[rng.below(6) as usize];
            file(&mut b, rng.below(folders + 1), name, 1 + rng.below(1 << 20));
        }
        b.build()
    }

    #[test]
    fn several_items_have_the_kind_of_more_than_half() {
        let mut with_kind = [0, 0];
        let mut check = |t: &Tree, m: &FolderMap| {
            let mut sums: HashMap<Item, [u64; FileKind::COUNT]> = HashMap::new();
            for n in without_cell(t, m) {
                let shown = m.rect_of(t, n).unwrap();
                let cell = cells(m).find(|c| c.rect == shown.rect).unwrap();
                add_kinds(t, n, sums.entry(cell.item).or_default());
            }
            for cell in cells(m) {
                let Some(sums) = sums.get(&cell.item) else {
                    continue;
                };
                let mut kinds = FileKind::ALL.into_iter();
                let most = kinds.find(|&k| sums[k as usize] * 2 > cell.bytes);
                assert_eq!(cell.kind, most, "{sums:?} of {}", cell.bytes);
                with_kind[usize::from(most.is_some())] += 1;
            }
        };
        random_maps(&mut check);
        let mut rng = Rng(23);
        for n in [50, 500, 5000] {
            let t = tree_of_all_kinds(&mut rng, n);
            for (w, h) in [(60, 40), (320, 240), (1300, 800)] {
                check(&t, &map_in(&t, t.root(), picture(w, h)));
            }
        }
        assert!(with_kind.iter().all(|&n| n > 10), "{with_kind:?}");
    }

    #[test]
    fn a_folder_of_many_photos_shows_what_they_are() {
        let photos: Vec<String> = (0..5000).map(|i| format!("{i}.jpg")).collect();
        let mut files: Vec<(&str, u64)> = photos.iter().map(|p| (p.as_str(), 100)).collect();
        files.push(("notes.txt", 100));
        let t = tree(&files);
        let m = map(&t);
        let cell = cells(&m).next().unwrap();
        assert!(matches!(cell.item, Item::Files { items: 5001, .. }));
        assert_eq!(cell.kind, Some(FileKind::Image));
    }

    #[test]
    fn what_lies_beside_the_way_in_is_shown() {
        const DEPTH: u64 = 30;
        // One folder with 2% of everything, at each depth in turn; and small
        // ones at every depth.
        for at in 0..=DEPTH {
            let mut b = TreeBuilder::new(0, &u("C:"));
            for i in 1..=DEPTH {
                b.push_dir(i, i - 1, &u("d"), 0, NodeFlags::empty());
                b.push_dir(100 + i, i, &u("small"), 0, NodeFlags::empty());
                file(&mut b, 100 + i, "x", 10);
            }
            b.push_dir(50, at, &u("beside"), 0, NodeFlags::empty());
            file(&mut b, 50, "x", 20_000);
            for name in ["one", "two"] {
                let id = 60 + name.len() as u64 + u64::from(name == "two");
                b.push_dir(id, DEPTH, &u(name), 0, NodeFlags::empty());
                file(&mut b, id, "x", 490_000);
            }
            let t = b.build();
            let m = map(&t);
            let named = |name: &str| {
                let found = t.ids(0..t.len()).filter(|&n| t.name_lossy(n) == name);
                found.collect::<Vec<_>>()
            };
            let beside = Item::Node(named("beside")[0]);
            assert!(cells(&m).any(|c| c.item == beside), "at depth {at}");
            // Those at the top may have a cell of their own, all others are
            // counted in one.
            let mut left = 0;
            for n in named("small") {
                let shown = m.rect_of(&t, n).unwrap();
                let cell = cells(&m).find(|c| c.rect == shown.rect).unwrap();
                left += u32::from(!shown.itself);
                if let Item::Smaller { folder, .. } = cell.item {
                    assert!(is_inside(&t, n, folder));
                } else {
                    assert_eq!(cell.item, Item::Node(n));
                }
            }
            let counted = cells(&m).map(|c| match c.item {
                Item::Smaller { items, .. } => items,
                _ => 0,
            });
            assert_eq!(counted.sum::<u32>(), left);
            nothing_is_missing(&t, &m);
        }
    }

    #[test]
    fn no_two_cells_overlap() {
        random_maps(|_, m| {
            let mut used = vec![false; (m.width * m.height) as usize];
            let mut fill = |r: Rect| {
                assert!(r.w >= 1.0 && r.h >= 1.0);
                for y in r.y as u32..(r.y + r.h) as u32 {
                    for x in r.x as u32..(r.x + r.w) as u32 {
                        let pixel = &mut used[(y * m.width + x) as usize];
                        assert!(!std::mem::replace(pixel, true));
                    }
                }
            };
            for g in &m.groups {
                g.heading.into_iter().for_each(&mut fill);
                g.cells.iter().for_each(|c| fill(c.rect));
                let mut inside = g.cells.iter().map(|c| c.rect).chain(g.heading);
                assert!(inside.all(|r| is_within(r, g.rect)));
            }
            // Nor do groups.
            used.fill(false);
            let mut fill = |r: Rect| {
                for y in r.y as u32..(r.y + r.h) as u32 {
                    for x in r.x as u32..(r.x + r.w) as u32 {
                        let pixel = &mut used[(y * m.width + x) as usize];
                        assert!(!std::mem::replace(pixel, true));
                    }
                }
            };
            m.groups.iter().for_each(|g| fill(g.rect));
        });
    }

    #[test]
    fn hit_finds_the_cell_that_is_drawn() {
        random_maps(|_, m| {
            for (i, g) in m.groups.iter().enumerate() {
                for (k, c) in g.cells.iter().enumerate() {
                    let r = c.rect;
                    let hit = Hit {
                        group: i,
                        cell: Some(k),
                    };
                    for x in [r.x, r.x + r.w - 0.5] {
                        for y in [r.y, r.y + r.h - 0.5] {
                            assert_eq!(m.hit(x, y), Some(hit));
                        }
                    }
                }
                if let Some(r) = g.heading {
                    let hit = Hit {
                        group: i,
                        cell: None,
                    };
                    assert_eq!(m.hit(r.x, r.y), Some(hit));
                }
            }
            for (x, y) in [(-1.0, 0.0), (0.0, m.height as f32), (f32::NAN, 0.0)] {
                assert_eq!(m.hit(x, y), None);
            }
        });
    }

    #[test]
    fn everything_in_the_shown_folder_has_a_place() {
        random_maps(|t, m| {
            let drawn: HashMap<NodeId, Rect> = cells(m)
                .filter_map(|c| match c.item {
                    Item::Node(n) => Some((n, c.rect)),
                    _ => None,
                })
                .collect();
            // Not every one of a large Tree, for the same reason.
            let step = 1 + t.len() / 700;
            for n in t.ids(0..t.len()).step_by(step) {
                let found = m.rect_of(t, n);
                assert_eq!(found.is_some(), is_inside(t, n, m.shown));
                let Some(&rect) = drawn.get(&n) else {
                    continue;
                };
                if n != m.shown {
                    assert_eq!(found, Some(Shown { rect, itself: true }));
                }
            }
            for n in without_cell(t, m) {
                let shown = m.rect_of(t, n).unwrap();
                let at = cells(m).find(|c| c.rect == shown.rect).unwrap();
                let (Item::Smaller { folder, .. } | Item::Files { folder, .. }) = at.item else {
                    panic!("{:?}", at.item);
                };
                assert!(!shown.itself && is_inside(t, n, folder));
            }
        });
    }

    #[test]
    fn an_opened_folder_has_a_place() {
        let t = tree(&[
            (r"Users\Sam\Films\a.mp4", 300),
            (r"Users\Sam\Music\b.mp3", 300),
            (r"Users\Sam\Empty\", 0),
            (r"Users\Public\c", 90),
        ]);
        // Too small to open the folders with the files.
        let m = map_in(&t, t.root(), picture(400, 300));
        let at = |path: &str| m.rect_of(&t, node(&t, path)).unwrap();
        let (sam, films) = (at(r"Users\Sam"), at(r"Users\Sam\Films"));
        assert!(sam.itself && films.itself);
        assert!(is_within(films.rect, sam.rect) && is_within(sam.rect, at("Users").rect));
        // Inside a cell, and in none.
        let film = at(r"Users\Sam\Films\a.mp4");
        assert_eq!((film.rect, film.itself), (films.rect, false));
        let empty = at(r"Users\Sam\Empty");
        assert_eq!((empty.rect, empty.itself), (sam.rect, false));
        // A cell tells which folder it is in, unless that is the group.
        let films = cells(&m).find(|c| c.item == Item::Node(node(&t, r"Users\Sam\Films")));
        let films = films.unwrap();
        assert_eq!(films.folder, Some(node(&t, r"Users\Sam")));
        assert_eq!(films.kind, Some(FileKind::Video));
        // Outside of the shown folder.
        let m = map_in(&t, node(&t, r"Users\Sam\Music"), picture(500, 500));
        assert_eq!(m.rect_of(&t, node(&t, r"Users\Sam\Films")), None);
        assert_eq!(m.rect_of(&t, t.root()), None);
    }

    #[test]
    fn a_huge_neighbour_hides_nothing() {
        let t = tree(&[
            (r"huge\a\x", 1 << 40),
            (r"huge\b", 1),
            (r"tiny\x", 1),
            ("loose", 1),
        ]);
        let m = map(&t);
        assert_eq!(m.groups.len(), 2);
        assert_eq!(m.groups[0].cells.len(), 2);
        let root = t.root();
        let smaller = Item::Smaller {
            folder: root,
            items: 2,
        };
        assert_eq!(m.groups[1].item, smaller);
        nothing_is_missing(&t, &m);
    }

    #[test]
    fn loose_files_are_a_group() {
        let t = tree(&[(r"a\x", 500), (r"a\y", 500), ("p.sys", 600), ("q.sys", 400)]);
        let m = map(&t);
        let files = m.groups.iter().find(|g| {
            let folder = t.root();
            g.item == Item::Files { folder, items: 2 }
        });
        let files = files.unwrap();
        assert!(files.heading.is_some());
        assert_eq!(files.cells.len(), 2);
        assert!(files.cells.iter().all(|c| c.folder.is_none()));
    }

    #[test]
    fn a_narrow_group_still_shows_its_large_files() {
        let mut files = vec![(r"a\x".to_string(), 94_000), ("large.sys".into(), 5_000)];
        files.extend((0..200).map(|i| (format!("small{i}"), 5)));
        let files: Vec<(&str, u64)> = files.iter().map(|f| (f.0.as_str(), f.1)).collect();
        let t = tree(&files);
        let m = map(&t);
        let group = m
            .groups
            .iter()
            .find(|g| matches!(g.item, Item::Files { .. }));
        let group = group.unwrap();
        assert!(group.rect.w < 80.0 && group.heading.is_none());
        let large = Item::Node(node(&t, "large.sys"));
        assert!(group.cells.iter().any(|c| c.item == large));
        nothing_is_missing(&t, &m);
    }

    #[test]
    fn a_narrow_folder_is_opened_like_any_other() {
        let t = tree(&[
            (r"wide\x", 930),
            (r"narrow\in\a\x", 35),
            (r"narrow\in\b\x", 34),
            (r"narrow\c", 1),
        ]);
        let m = map(&t);
        let narrow = node(&t, "narrow");
        let group = m.groups.iter().find(|g| g.item == Item::Node(narrow));
        let group = group.unwrap();
        assert!(group.rect.w < 80.0 && group.heading.is_none());
        // Without a heading, each cell says where it is.
        let folder = |path: &str| {
            let item = Item::Node(node(&t, path));
            group.cells.iter().find(|c| c.item == item).unwrap().folder
        };
        assert_eq!(folder(r"narrow\in\a"), Some(node(&t, r"narrow\in")));
        assert_eq!(folder(r"narrow\c"), Some(narrow));
        let place = m.rect_of(&t, narrow).unwrap();
        assert_eq!((place.rect, place.itself), (group.rect, true));
        nothing_is_missing(&t, &m);
    }

    #[test]
    fn small_items_keep_their_share_beside_others() {
        // Alone they would be a strip of 4 x 600 for 400 square pixels.
        let mut files = vec![("a", 390_000), ("b", 205_000), ("c", 4_600)];
        files.extend(["e", "f", "g", "h"].map(|name| (name, 100)));
        let t = tree(&files);
        let whole = Rect {
            w: 1000.0,
            h: 600.0,
            ..Rect::default()
        };
        let kinds = MainKinds::new(&t);
        let mut pieces = Pieces::new(&t, &kinds, children(&t, t.root()), 1.0, CELL_AREA);
        for placed in place(&t, &kinds, &mut pieces, edges_of(whole), THINNEST_CELL) {
            assert!((area(&placed.edges) - placed.bytes as f64).abs() < 1.0);
        }
    }

    #[test]
    fn tiny_items_get_a_corner_and_not_a_strip() {
        let files = [
            ("a", 390_000),
            ("b", 205_000),
            ("c", 4_998),
            ("e", 1),
            ("f", 1),
        ];
        let t = tree(&files);
        let whole = Rect {
            w: 1000.0,
            h: 600.0,
            ..Rect::default()
        };
        let kinds = MainKinds::new(&t);
        let mut pieces = Pieces::new(&t, &kinds, children(&t, t.root()), 1.0, CELL_AREA);
        let placed = place(&t, &kinds, &mut pieces, edges_of(whole), THINNEST_CELL);
        assert_eq!(placed.len(), 4);
        // 4 x 8 pixels here; beside `b`, 4 x 205.
        let smaller = placed.iter().find(|p| p.bytes == 2).unwrap();
        assert!(area(&smaller.edges) < 4.0 * 206.0);
    }

    #[test]
    fn sizes_that_overflow_are_drawn() {
        let t = tree(&[
            (r"a\x", 1 << 63),
            (r"b\x", 1 << 63),
            ("c", 1 << 63),
            ("d", 1 << 63),
        ]);
        let m = map(&t);
        assert_eq!(m.groups.len(), 3);
        assert!(
            m.groups
                .iter()
                .all(|g| g.rect.w > 100.0 && g.rect.h > 100.0)
        );
        assert_eq!(cells(&map_in(&t, t.root(), picture(3, 3))).count(), 1);
    }

    #[test]
    fn thousands_of_equal_children() {
        for (name, own) in [("f", 2000), (r"d\x", 2000), ("f", 5000)] {
            let paths: Vec<String> = (0..own)
                .map(|i| name.replacen(['f', 'd'], &format!("n{i}"), 1))
                .collect();
            let files: Vec<(&str, u64)> = paths.iter().map(|p| (p.as_str(), 100)).collect();
            let t = tree(&files);
            let m = map(&t);
            assert_eq!(m.groups.len(), 1);
            // 600,000 pixels: 300 for each of 2000, and too few for 5000.
            assert_eq!(cells(&m).count(), if own == 2000 { 2000 } else { 1 });
            nothing_is_missing(&t, &m);
        }
    }

    #[test]
    fn empty_and_tiny_pictures() {
        let t = tree(&[(r"a\x", 5), ("y", 3), (r"none\", 0)]);
        for (w, h) in [(0, 0), (10, 0), (0, 10)] {
            let m = map_in(&t, t.root(), picture(w, h));
            assert!(m.groups.is_empty() && m.hit(0.0, 0.0).is_none());
            assert_eq!(m.rect_of(&t, t.root()), None);
            assert_eq!(m.dimensions(), (w, h));
        }
        assert_eq!(cells(&map_in(&t, t.root(), picture(3, 3))).count(), 1);
        let none = node(&t, "none");
        let m = map_in(&t, none, picture(300, 300));
        assert_eq!(cells(&m).next().unwrap().item, Item::Empty(none));
        assert!(m.rect_of(&t, none).unwrap().itself);
        let y = node(&t, "y");
        let m = map_in(&t, y, picture(300, 300));
        assert_eq!(cells(&m).next().unwrap().item, Item::Node(y));
        assert!(m.rect_of(&t, y).unwrap().itself);
        // A scale that is none.
        for scale in [0.0, f32::NAN] {
            let picture = Picture {
                scale,
                ..picture(300, 300)
            };
            assert_eq!(cells(&map_in(&t, t.root(), picture)).count(), 2);
        }
    }

    #[test]
    fn a_larger_scale_shows_the_same() {
        let t = lopsided_tree(&mut Rng(9), 20);
        let items = |scale: u32| {
            let m = map_in(
                &t,
                t.root(),
                Picture {
                    width: 1000 * scale,
                    height: 600 * scale,
                    scale: scale as f32,
                    heading: 24 * scale,
                },
            );
            cells(&m).map(|c| c.item).collect::<Vec<_>>()
        };
        assert!(items(1).len() > 5);
        assert_eq!(items(1), items(2));
    }

    #[test]
    fn extra_links_take_no_space() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let sizes = Sizes {
            allocated: 50,
            logical: 50,
        };
        for name in ["a", "b", "c"] {
            b.push_file(0, &u(name), sizes, 0, NodeFlags::empty(), Some(1));
        }
        file(&mut b, 0, "small", 50);
        let m = map(&b.build());
        assert_eq!(cells(&m).map(|c| c.bytes).collect::<Vec<_>>(), [50, 50]);
    }

    #[test]
    fn cancel_stops_early() {
        let t = tree(&[(r"a\x", 5), ("y", 3)]);
        let cancel = CancelToken::default();
        cancel.cancel();
        let kinds = MainKinds::new(&t);
        assert!(layout(&t, &kinds, t.root(), picture(9, 9), &cancel).is_none());
        assert!(layout(&t, &kinds, t.root(), picture(0, 0), &cancel).is_none());
    }
}

//! The map of what is in a folder: its parts are worked out by a job, and
//! painted as plain rectangles with names on them.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, Context, Div, Entity, FocusHandle, FontWeight, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Role, ShapedLine, SharedString, Task, TextAlign,
    TextRun, WeakEntity, Window, anchored, canvas, deferred, div, point, px, quad, size,
};
use gpui_component::ActiveTheme;
use gpui_component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::tree::{NodeId, NodeKind, Tree};
use space_hunter_core::view::folder_map::{self, Cell, FolderMap, Group, Item, Shown};
use space_hunter_core::view::format::{count, display_name, size as size_text};
use space_hunter_core::view::kinds::{FileKind, MainKinds};
use space_hunter_core::view::treemap::Rect;

use super::parts::{kind_swatch, text};
use super::theme::{
    CELL_CORNER, CellLook, GROUP_CORNER, SMALL, TICK_CORNER, cell_look, current, group_look,
};
use super::tree_table::{menu_for, name};
use super::volume::{SEPARATOR, VolumeView};
use crate::session::{Scanned, Session, Slot};
use crate::strings;

/// The window has to keep its size for this long before the map is made
/// again. Until then the old one is stretched.
const SETTLE: Duration = Duration::from_millis(100);
/// Smaller cells have no name on them.
const LABEL_SIZE: (f32, f32) = (52., 24.);
const LINE_HEIGHT: Pixels = px(16.);
/// Of the strip with a folder's name.
const HEADING: f32 = 26.;
/// Between the edge of a cell and its text, across and down.
const INSIDE: (Pixels, Pixels) = (px(8.), px(4.));
/// Between a name and what follows in the same line.
const AFTER_NAME: Pixels = px(6.);
/// Around what is selected, and what the mouse is on.
const FRAME: Pixels = px(2.5);
const THIN_FRAME: Pixels = px(1.5);
/// From the mouse to what is said about the place it is on.
const FROM_MOUSE: Pixels = px(14.);
const TIP_WIDTH: Pixels = px(340.);
/// The most of a name that is said at a frame.
const FLAG_WIDTH: Pixels = px(240.);

/// What a map shows, and how large it is.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Look {
    folder: NodeId,
    /// In pixels of the screen.
    width: u32,
    height: u32,
    scale: f32,
}

/// The texts of a cell, from the most to the least important.
struct Label {
    name: SharedString,
    size: SharedString,
    kind: Option<SharedString>,
    folder: Option<SharedString>,
}

struct GroupLabel {
    heading: Option<Label>,
    /// As many as there are cells. `None` where there is no room.
    cells: Vec<Option<Label>>,
}

struct Picture {
    look: Look,
    map: FolderMap,
    labels: Vec<GroupLabel>,
}

/// What the mouse can be on, or what was clicked.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Pointed {
    pub item: Item,
    /// Allocated Size.
    pub bytes: u64,
    /// What takes up the most of it, if that is known.
    pub kind: Option<FileKind>,
}

/// A part of the map, in pixels of the screen.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Spot {
    at: Pointed,
    rect: Rect,
}

pub fn item_name(tree: &Tree, item: Item) -> String {
    match item {
        Item::Node(node) => name(tree, node),
        Item::Smaller { items, .. } => strings::small_ones(&count(items.into())),
        Item::Files { folder, .. } => strings::files_in(&name(tree, folder)),
        Item::Empty(folder) => strings::takes_nothing(&name(tree, folder)),
    }
}

fn cell_label(tree: &Tree, cell: &Cell, scale: f32) -> Option<Label> {
    let room = cell.rect.w >= LABEL_SIZE.0 * scale && cell.rect.h >= LABEL_SIZE.1 * scale;
    room.then(|| Label {
        name: item_name(tree, cell.item).into(),
        size: size_text(cell.bytes).into(),
        kind: cell.kind.map(|kind| strings::kind(kind).into()),
        folder: cell
            .folder
            .map(|folder| strings::inside(&name(tree, folder)).into()),
    })
}

fn group_label(tree: &Tree, group: &Group, scale: f32) -> GroupLabel {
    let heading = group.heading.map(|_| Label {
        name: item_name(tree, group.item).into(),
        size: size_text(group.bytes).into(),
        kind: None,
        folder: None,
    });
    let cells = group.cells.iter();
    GroupLabel {
        heading,
        cells: cells.map(|cell| cell_label(tree, cell, scale)).collect(),
    }
}

fn make(tree: &Tree, kinds: &MainKinds, look: Look, cancel: &CancelToken) -> Option<Picture> {
    let picture = folder_map::Picture {
        width: look.width,
        height: look.height,
        scale: look.scale,
        heading: (HEADING * look.scale).round() as u32,
    };
    let map = folder_map::layout(tree, kinds, look.folder, picture, cancel)?;
    let groups = map.groups.iter();
    let labels = groups.map(|group| group_label(tree, group, look.scale));
    let labels = labels.collect();
    Some(Picture { look, map, labels })
}

pub struct TreemapView {
    view: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    /// Of the Tree in `scanned`, once the first map was made.
    kinds: Arc<OnceLock<MainKinds>>,
    pub focus: FocusHandle,
    /// Where it was drawn last.
    bounds: Bounds<Pixels>,
    wanted: Option<Look>,
    picture: Option<Picture>,
    /// Runs while the size changes.
    settling: Option<Task<()>>,
    /// The selected entry and where it is; looking for it takes a while.
    selected: Option<(NodeId, Option<Shown>)>,
    hover: Option<Spot>,
    mouse: Point<Pixels>,
    /// What was clicked. Nothing is said about it while the mouse stays there,
    /// or it would lie over the menu.
    pressed: Option<Spot>,
    /// The same for several items together, if they are selected.
    several: Option<(Item, Option<Rect>)>,
}

impl TreemapView {
    pub fn new(
        view: WeakEntity<VolumeView>,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            let slot = this.slot();
            this.session.update(cx, |s, _| s.cancel(&slot));
        })
        .detach();
        TreemapView {
            view,
            session,
            scanned,
            kinds: Arc::default(),
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            wanted: None,
            picture: None,
            settling: None,
            selected: None,
            hover: None,
            mouse: Point::default(),
            pressed: None,
            several: None,
        }
    }

    fn slot(&self) -> Slot {
        Slot::Layout(self.scanned.volume.root.clone())
    }

    fn tree(&self) -> &Tree {
        &self.scanned.result.tree
    }

    /// Lets go of the map. It is made again when the page is shown again.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        self.wanted = None;
        self.settling = None;
        self.selected = None;
        self.several = None;
        self.leave();
        self.picture = None;
        let slot = self.slot();
        self.session.update(cx, |s, _| s.cancel(&slot));
    }

    /// It isn't shown any more, so the mouse can't be on it.
    pub fn leave(&mut self) {
        self.hover = None;
        self.pressed = None;
    }

    /// Called with every frame; starts a new map when there has to be one.
    fn want(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.wanted == Some(look) || look.width == 0 || look.height == 0 {
            return;
        }
        // The first one is wanted at once, even if the page is still finding
        // its shape.
        let resized =
            self.picture.is_some() && self.wanted.is_some_and(|w| w.folder == look.folder);
        self.wanted = Some(look);
        self.settling = None;
        if !resized {
            self.start(cx);
            return;
        }
        self.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            // It fails when the page is closed.
            let _ = this.update(cx, |this, cx| this.start(cx));
        }));
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(look) = self.wanted else { return };
        if self.picture.as_ref().is_some_and(|p| p.look == look) {
            // Back to what it was. Nothing else may take its place now.
            let slot = self.slot();
            self.session.update(cx, |s, _| s.cancel(&slot));
            return;
        }
        let (scanned, this, slot) = (self.scanned.clone(), cx.weak_entity(), self.slot());
        let kinds = self.kinds.clone();
        let work = move |cancel: &CancelToken| {
            let tree = &scanned.result.tree;
            make(
                tree,
                kinds.get_or_init(|| MainKinds::new(tree)),
                look,
                cancel,
            )
        };
        let done = move |picture: Option<Picture>, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                if let Some(picture) = picture {
                    this.show(picture, cx);
                }
            });
        };
        self.session
            .update(cx, |s, cx| s.work(slot, work, done, cx));
    }

    fn show(&mut self, picture: Picture, cx: &mut Context<Self>) {
        if self.wanted != Some(picture.look) {
            // Too late: the one for the new size is on its way.
            return;
        }
        self.picture = Some(picture);
        self.selected = None;
        self.several = None;
        self.pressed = None;
        self.set_hover(None, cx);
        let view = self.view.clone();
        cx.defer(move |cx| {
            let _ = view.update(cx, |v, cx| v.treemap_changed(cx));
        });
        cx.notify();
    }

    /// The map, if it is of the folder that is open now.
    fn current(&self) -> Option<&Picture> {
        let folder = self.wanted?.folder;
        self.picture.as_ref().filter(|p| p.look.folder == folder)
    }

    fn hit(&self, at: Point<Pixels>) -> Option<Spot> {
        let picture = self.current()?;
        if !self.bounds.contains(&at) {
            return None;
        }
        let at = at - self.bounds.origin;
        let x = at.x / self.bounds.size.width * picture.look.width as f32;
        let y = at.y / self.bounds.size.height * picture.look.height as f32;
        let hit = picture.map.hit(x, y)?;
        let group = &picture.map.groups[hit.group];
        let (item, bytes, kind, rect) = match hit.cell {
            Some(i) => {
                let cell = &group.cells[i];
                (cell.item, cell.bytes, cell.kind, cell.rect)
            }
            // The heading and the gaps stand for all of the group.
            None => (group.item, group.bytes, None, group.rect),
        };
        let at = Pointed { item, bytes, kind };
        Some(Spot { at, rect })
    }

    /// Where something is that isn't an entry of its own.
    fn rect_of(&self, item: Item) -> Option<Rect> {
        let groups = &self.current()?.map.groups;
        let group = groups.iter().find(|group| group.item == item);
        let mut cells = groups.iter().flat_map(|group| &group.cells);
        group
            .map(|group| group.rect)
            .or_else(|| Some(cells.find(|cell| cell.item == item)?.rect))
    }

    /// Whether this has a part of the map, as far as that is known.
    pub fn has(&self, item: Item) -> bool {
        self.current().is_none() || self.rect_of(item).is_some()
    }

    /// The largest of the items that share a place, if it is directly in their
    /// folder.
    pub fn first_of(&self, item: Item) -> Option<NodeId> {
        let (Item::Smaller { folder, .. } | Item::Files { folder, .. }) = item else {
            return None;
        };
        let (map, tree) = (&self.current()?.map, self.tree());
        let s = self.rect_of(item)?;
        let is_in =
            |r: Rect| r.x >= s.x && r.y >= s.y && r.x + r.w <= s.x + s.w && r.y + r.h <= s.y + s.h;
        tree.children(folder)
            .take_while(|&n| tree.sizes(n).allocated > 0)
            .find(|&n| map.rect_of(tree, n).is_some_and(|shown| is_in(shown.rect)))
    }

    /// Whether the selected entry has a place of its own, which is framed.
    pub fn marks_selected(&self) -> bool {
        self.current().is_some()
            && self
                .selected
                .is_some_and(|(_, shown)| shown.is_some_and(|shown| shown.itself))
    }

    /// Whether this kind takes the most of any part.
    fn has_kind(&self, kind: FileKind) -> bool {
        let groups = self.picture.iter().flat_map(|p| &p.map.groups);
        let mut cells = groups.flat_map(|group| &group.cells);
        cells.any(|cell| cell.kind == Some(kind))
    }

    fn set_hover(&mut self, hover: Option<Spot>, cx: &mut Context<Self>) {
        if self.hover == hover {
            return;
        }
        self.hover = hover;
        self.pressed = None;
        let view = self.view.clone();
        cx.defer(move |cx| {
            let _ = view.update(cx, |v, cx| v.set_hover(hover.map(|h| h.at), cx));
        });
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event.button, MouseButton::Left | MouseButton::Right) {
            return;
        }
        self.focus.focus(window, cx);
        let menu = event.button == MouseButton::Right;
        let Some(spot) = self.hit(event.position) else {
            if menu {
                // It would be for something that is somewhere else.
                cx.stop_propagation();
            }
            return;
        };
        self.pressed = Some(spot);
        cx.notify();
        let item = spot.at.item;
        let enter = !menu && event.click_count == 2;
        let first = enter.then(|| self.first_of(item)).flatten();
        if menu && matches!(item, Item::Empty(_)) {
            cx.stop_propagation();
        }
        // It fails when the page is closed.
        let _ = self.view.update(cx, |v, cx| {
            if enter {
                v.enter_item(item, first, cx);
            } else {
                v.select_item(spot.at, cx);
            }
        });
    }

    /// The menu of what is selected, with its name: its row may be out of
    /// sight. Several items together only lead to the list, because an action
    /// on the folder they are in would be for more than what was clicked.
    fn menu(this: &WeakEntity<Self>, menu: PopupMenu, cx: &mut App) -> PopupMenu {
        let Some(this) = this.upgrade() else {
            return menu;
        };
        let (view, scanned) = (this.read(cx).view.clone(), this.read(cx).scanned.clone());
        let Some(selection) = view.upgrade().map(|v| v.read(cx).selection()) else {
            return menu;
        };
        let tree = &scanned.result.tree;
        if let Some(Pointed { item, .. }) = selection.several {
            let show = PopupMenuItem::new(strings::SHOW_IN_LIST).on_click(move |_, window, cx| {
                let _ = view.update(cx, |v, cx| v.list_item(item, window, cx));
            });
            return menu.label(item_name(tree, item)).item(show);
        }
        match selection.node.map(|node| name(tree, node)) {
            Some(name) => menu_for(menu.label(name), &view, cx),
            None => menu,
        }
    }

    /// Where the selected entry is, or what it is in.
    fn find_selected(&mut self, node: Option<NodeId>) {
        let Some(node) = node else {
            self.selected = None;
            return;
        };
        if self.selected.is_some_and(|s| s.0 == node) {
            return;
        }
        let shown = self
            .current()
            .map(|picture| picture.map.rect_of(self.tree(), node));
        self.selected = shown.map(|shown| (node, shown));
    }

    fn find_several(&mut self, item: Option<Item>) {
        let known = self.several.map(|several| several.0);
        if known != item || item.is_none() {
            let found = |item| self.current().map(|_| (item, self.rect_of(item)));
            self.several = item.and_then(found);
        }
    }

    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        chosen: Option<FileKind>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(picture) = &self.picture else { return };
        let look = picture.look;
        let across = bounds.size.width / look.width as f32;
        let down = bounds.size.height / look.height as f32;
        let place = |r: &Rect| Bounds {
            origin: bounds.origin + point(across * r.x, down * r.y),
            size: size(across * r.w, down * r.h),
        };
        let contrast = current(cx).windows.contrast.is_some();
        let ink = cx.theme().foreground;
        let (back, line) = group_look(cx);
        for (group, labels) in picture.map.groups.iter().zip(&picture.labels) {
            // A single cell is as large as its group.
            let alone = matches!(&group.cells[..], [cell] if cell.rect == group.rect);
            if !alone {
                paint_box(place(&group.rect), GROUP_CORNER, back, line, window);
            }
            if let (Some(rect), Some(label)) = (&group.heading, &labels.heading) {
                paint_heading(label, place(rect), ink, window, cx);
            }
            for (cell, label) in group.cells.iter().zip(&labels.cells) {
                let at = place(&cell.rect);
                let CellLook { back, line, ink } = cell_look(cell.kind, chosen, cx);
                paint_box(at, CELL_CORNER, back, line, window);
                if let Some(label) = label {
                    paint_label(label, contrast, at, ink, window, cx);
                }
            }
        }
        if self.current().is_none() {
            return;
        }
        if let Some(spot) = &self.hover {
            let corner = corner_of(picture, &spot.rect);
            paint_frame(place(&spot.rect), corner, THIN_FRAME, true, window, cx);
        }
        if let Some((_, Some(rect))) = &self.several {
            let corner = corner_of(picture, rect);
            paint_frame(place(rect), corner, FRAME, true, window, cx);
        }
        if let Some((node, Some(shown))) = &self.selected {
            let corner = corner_of(picture, &shown.rect);
            let at = place(&shown.rect);
            paint_frame(at, corner, FRAME, shown.itself, window, cx);
            if !shown.itself {
                let says = strings::is_in_here(&name(self.tree(), *node));
                paint_flag(says.into(), at, bounds, window, cx);
            }
        }
    }

    /// What is under the mouse, in full. Most cells have no room for it.
    fn tip(&self, window: &Window, cx: &App) -> Option<impl IntoElement + use<>> {
        let spot = self.hover.filter(|_| self.hover != self.pressed)?;
        let tree = self.tree();
        let path = |node| display_name(&tree.path_utf16(node));
        let kind_of = |node| Some(strings::kind(self.kinds.get()?.get(node)));
        let mut facts = vec![size_text(spot.at.bytes)];
        let place = match spot.at.item {
            Item::Node(node) => {
                facts.extend(kind_of(node).map(|kind| match tree.kind(node) {
                    NodeKind::File => kind.into(),
                    NodeKind::Dir => strings::mostly(kind),
                }));
                path(node)
            }
            Item::Smaller { folder, .. } | Item::Files { folder, .. } => {
                let kind = spot.at.kind.map(strings::kind);
                facts.extend(kind.map(strings::mostly));
                path(folder)
            }
            Item::Empty(_) => return None,
        };
        let theme = cx.theme();
        let tip = div()
            .debug_selector(|| "map-tip".into())
            .max_w(TIP_WIDTH.min(window.viewport_size().width / 2.))
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .text_size(SMALL)
            .text_color(theme.popover_foreground)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(item_name(tree, spot.at.item)),
            )
            .child(facts.join(SEPARATOR))
            .child(div().text_color(theme.muted_foreground).child(place));
        let at = self.mouse + point(FROM_MOUSE, FROM_MOUSE);
        Some(deferred(
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(8.))
                .child(tip),
        ))
    }

    /// What the colours stand for, or which kind stands out.
    fn legend(&self, chosen: Option<FileKind>, cx: &App) -> Div {
        let row = div()
            .flex_none()
            .debug_selector(|| "legend".into())
            .flex()
            .text_size(SMALL)
            .text_color(cx.theme().muted_foreground);
        let contrast = current(cx).windows.contrast.is_some();
        if let Some(kind) = chosen {
            let says = strings::kind(kind);
            let says = match self.has_kind(kind) {
                true => strings::stands_out(says),
                false => strings::nothing_mostly(says),
            };
            return row
                .items_center()
                .gap_2()
                .when(!contrast, |row| row.child(kind_swatch(kind, cx)))
                .child(text("legend-says", says).min_w_0().truncate());
        }
        // There the cells have the names of their kinds on them.
        let kinds = FileKind::ALL.into_iter().filter(|_| !contrast);
        row.flex_wrap().gap_x_3().children(kinds.map(|kind| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(kind_swatch(kind, cx))
                .child(strings::kind(kind))
        }))
    }
}

/// Groups have wider corners than cells.
fn corner_of(picture: &Picture, rect: &Rect) -> Pixels {
    let mut groups = picture.map.groups.iter();
    let is_group = |g: &Group| g.rect == *rect && g.cells.iter().all(|cell| cell.rect != *rect);
    match groups.any(is_group) {
        true => GROUP_CORNER,
        false => CELL_CORNER,
    }
}

/// A corner that leaves something of a small box.
fn fitting(corner: Pixels, bounds: Bounds<Pixels>) -> Pixels {
    corner.min(bounds.size.width.min(bounds.size.height) / 3.)
}

fn paint_box(bounds: Bounds<Pixels>, corner: Pixels, back: Hsla, line: Hsla, window: &mut Window) {
    let corner = fitting(corner, bounds);
    window.paint_quad(quad(bounds, corner, back, px(1.), line, BorderStyle::Solid));
}

/// Around a part, in the gap beside it. A line in the colour of the page
/// between them shows it on every colour. It is broken if the entry it is for
/// is only somewhere inside.
fn paint_frame(
    bounds: Bounds<Pixels>,
    corner: Pixels,
    width: Pixels,
    itself: bool,
    window: &mut Window,
    cx: &App,
) {
    let (ink, gap) = (cx.theme().foreground, cx.theme().background);
    let corner = fitting(corner, bounds);
    let mut ring = |bounds: Bounds<Pixels>, corner, width, colour, style| {
        let clear = gpui::transparent_black();
        window.paint_quad(quad(bounds, corner, clear, width, colour, style));
    };
    let outside = bounds.dilate(width);
    ring(bounds, corner, THIN_FRAME, gap, BorderStyle::Solid);
    if itself {
        ring(outside, corner + width, width, ink, BorderStyle::Solid);
    } else {
        ring(outside, corner + width, width, gap, BorderStyle::Solid);
        ring(outside, corner + width, width, ink, BorderStyle::Dashed);
    }
}

/// Says at a frame what is inside, at its lower end and always in the map.
fn paint_flag(
    says: SharedString,
    at: Bounds<Pixels>,
    map: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let (back, ink) = (cx.theme().foreground, cx.theme().background);
    let room = FLAG_WIDTH.min(map.size.width - INSIDE.0 * 2.);
    if room <= px(0.) || map.size.height < LINE_HEIGHT {
        return;
    }
    let line = shape(&says, ink, true, room, window);
    let flag = size(line.width + INSIDE.0 * 2., LINE_HEIGHT + INSIDE.1);
    let left = at.origin.x.min(map.right() - flag.width);
    let top = (at.bottom() - flag.height).max(map.origin.y);
    let flag = Bounds {
        origin: point(left, top),
        size: flag,
    };
    paint_box(flag, TICK_CORNER, back, back, window);
    let origin = flag.origin + point(INSIDE.0, INSIDE.1 / 2.);
    let _ = line.paint(origin, LINE_HEIGHT, TextAlign::Left, None, window, cx);
}

/// One line of text, cut with "…" if there is not enough room.
fn shape(text: &SharedString, ink: Hsla, bold: bool, room: Pixels, window: &Window) -> ShapedLine {
    let mut font = window.text_style().font();
    if bold {
        font.weight = FontWeight::SEMIBOLD;
    }
    let shape = |text: SharedString| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: ink,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(text, SMALL, &[run], None)
    };
    let line = shape(text.clone());
    if line.width <= room {
        return line;
    }
    let dots = shape("…".into()).width;
    let mut end = line
        .index_for_x((room - dots).max(px(0.)))
        .unwrap_or(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    shape(format!("{}…", &text[..end]).into())
}

/// The name, and behind it the size if there is room for all of it.
fn paint_line(
    label: &Label,
    with_size: bool,
    origin: Point<Pixels>,
    room: Pixels,
    ink: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let name = shape(&label.name, ink, true, room, window);
    let after = name.width + AFTER_NAME;
    let _ = name.paint(origin, LINE_HEIGHT, TextAlign::Left, None, window, cx);
    let size = shape(&label.size, ink, false, Pixels::MAX, window);
    if with_size && after + size.width <= room {
        let at = origin + point(after, px(0.));
        let _ = size.paint(at, LINE_HEIGHT, TextAlign::Left, None, window, cx);
    }
}

fn paint_heading(
    label: &Label,
    bounds: Bounds<Pixels>,
    ink: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let room = bounds.size.width - INSIDE.0 * 2.;
    let down = (bounds.size.height - LINE_HEIGHT) / 2.;
    let origin = bounds.origin + point(INSIDE.0, down);
    paint_line(label, true, origin, room, ink, window, cx);
}

/// As much as there is room for. A size is never cut: half of one is a wrong
/// one. In a contrast theme no colour says the kind, so it is written there.
fn paint_label(
    label: &Label,
    contrast: bool,
    bounds: Bounds<Pixels>,
    ink: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let room = bounds.size.width - INSIDE.0 * 2.;
    let lines = ((bounds.size.height - INSIDE.1 * 2.) / LINE_HEIGHT).floor();
    let mut origin = bounds.origin + point(INSIDE.0, INSIDE.1);
    if lines < 2. {
        // In the middle, as the line is all there is.
        origin.y = bounds.origin.y + (bounds.size.height - LINE_HEIGHT) / 2.;
    }
    // While the window changes its size, a cell can be smaller than it was.
    let mask = gpui::ContentMask { bounds };
    window.with_content_mask(Some(mask), |window| {
        paint_line(label, lines < 2., origin, room, ink, window, cx);
        let kind = label.kind.as_ref().filter(|_| contrast);
        // Without a gap where there is no room for the size.
        let size = shape(&label.size, ink, false, Pixels::MAX, window);
        let size = Some(size).filter(|size| size.width <= room);
        let rest = [kind, label.folder.as_ref()].into_iter().flatten();
        let rest: Vec<_> = rest
            .map(|text| shape(text, ink, false, room, window))
            .collect();
        let below = size.into_iter().chain(rest);
        for (i, line) in below.take(lines.max(1.) as usize - 1).enumerate() {
            let at = origin + point(px(0.), LINE_HEIGHT * (i + 1) as f32);
            let _ = line.paint(at, LINE_HEIGHT, TextAlign::Left, None, window, cx);
        }
    });
}

impl Render for TreemapView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view.upgrade();
        let selection = view.as_ref().map(|v| v.read(cx).selection());
        // The frame and the details are never about two different things.
        let about_kind = view.as_ref().is_some_and(|v| v.read(cx).is_about_kind());
        let chosen = view.and_then(|v| v.read(cx).chosen_kind(cx));
        let (this, painted) = (cx.entity(), cx.entity());
        let prepaint = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let Some(selection) = selection else { return };
            let scale = window.scale_factor();
            let pixels = |p: Pixels| (f32::from(p) * scale).round().max(0.) as u32;
            let look = Look {
                folder: selection.view_root,
                width: pixels(bounds.size.width),
                height: pixels(bounds.size.height),
                scale,
            };
            this.update(cx, |this, cx| {
                this.bounds = bounds;
                this.want(look, cx);
                this.find_selected(selection.node.filter(|_| !about_kind));
                let several = selection.several.filter(|_| !about_kind);
                this.find_several(several.map(|several| several.item));
            });
        };
        let paint = move |bounds, (), window: &mut Window, cx: &mut App| {
            painted.update(cx, |this, cx| this.paint(bounds, chosen, window, cx));
        };
        let this = cx.weak_entity();
        let map = div()
            .id("treemap")
            .debug_selector(|| "treemap".into())
            .key_context("Treemap")
            .track_focus(&self.focus)
            // The table says it all, and better.
            .role(Role::Image)
            .aria_label(strings::TREEMAP)
            .w_full()
            .flex_1()
            .min_h_0()
            // Before the menu opens, which is for what is selected.
            .capture_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.mouse = event.position;
                let hover = this.hit(event.position);
                this.set_hover(hover, cx);
                cx.notify();
            }))
            .on_hover(cx.listener(|this, inside, _, cx| {
                if !inside {
                    this.set_hover(None, cx);
                    cx.notify();
                }
            }))
            .child(canvas(prepaint, paint).size_full())
            .context_menu(move |menu, _, cx| Self::menu(&this, menu, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(map)
            .child(self.legend(chosen, cx))
            .children(self.tip(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::super::volume::Place;
    use super::super::volume::tests::{find, open, rows};
    use super::*;
    use crate::session::testing::Fake;

    fn treemap(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Entity<TreemapView> {
        view.read_with(cx, |v, _| v.treemap().clone())
    }

    /// The middle of an entry's place on the screen.
    fn place(view: &Entity<VolumeView>, name: &str, cx: &VisualTestContext) -> Point<Pixels> {
        let node = find(view, name, cx);
        treemap(view, cx).read_with(cx, |t, _| {
            let p = t.current().expect("no picture");
            let shown = p.map.rect_of(t.tree(), node);
            let r = shown.expect("not in the picture").rect;
            let at = point(
                px((r.x + r.w / 2.) / p.look.scale),
                px((r.y + r.h / 2.) / p.look.scale),
            );
            t.bounds.origin + at
        })
    }

    fn press(button: MouseButton, at: Point<Pixels>, count: usize, cx: &mut VisualTestContext) {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::default(),
            button,
            click_count: count,
            first_mouse: false,
        });
    }

    fn click(at: Point<Pixels>, count: usize, cx: &mut VisualTestContext) {
        press(MouseButton::Left, at, count, cx);
    }

    fn look(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Look {
        let look = |t: &TreemapView| t.picture.as_ref().expect("no picture").look;
        treemap(view, cx).read_with(cx, |t, _| look(t))
    }

    /// Where many small files share a place in the open folder, and what it is.
    fn several(view: &Entity<VolumeView>, cx: &VisualTestContext) -> (Point<Pixels>, Pointed) {
        treemap(view, cx).read_with(cx, |t, _| {
            let p = t.current().expect("no picture");
            let cells = p.map.groups.iter().flat_map(|g| &g.cells);
            let is_many = |i| matches!(i, Item::Smaller { .. } | Item::Files { .. });
            let cell = cells.into_iter().find(|c| is_many(c.item));
            let cell = cell.expect("no smaller items");
            let r = cell.rect;
            let at = point(px(r.x + r.w / 2.), px(r.y + r.h / 2.)) / p.look.scale;
            let what = Pointed {
                item: cell.item,
                bytes: cell.bytes,
                kind: cell.kind,
            };
            (t.bounds.origin + at, what)
        })
    }

    fn settle(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(SETTLE);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn click_selects_and_double_click_enters(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let at = place(&view, "note.txt", cx);
        click(at, 1, cx);
        assert_eq!(rows(&view, cx)[3], "  *note.txt");
        assert!(treemap(&view, cx).read_with(cx, |t, _| t.marks_selected()));
        click(at, 2, cx);
        fake.run_jobs(cx);
        assert_eq!(rows(&view, cx), ["*note.txt"]);
        // It is in the folder that is open already.
        let at = place(&view, "note.txt", cx);
        click(at, 2, cx);
        assert_eq!(rows(&view, cx), ["*note.txt"]);
    }

    #[gpui::test]
    fn backspace_goes_up_and_stops_at_the_root(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let at = place(&view, "old", cx);
        click(at, 1, cx);
        click(at, 2, cx);
        fake.run_jobs(cx);
        cx.simulate_keystrokes("backspace");
        assert_eq!(rows(&view, cx), ["big.bin", "*old"]);
        cx.simulate_keystrokes("backspace backspace backspace");
        assert_eq!(rows(&view, cx)[0], "*docs");
        // The other keys work here too.
        cx.simulate_keystrokes("enter");
        assert_eq!(rows(&view, cx)[0], "*big.bin");
        cx.simulate_keystrokes("ctrl-c");
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some("C:\\docs\\big.bin"));
    }

    #[gpui::test]
    fn no_clicks_on_the_picture_of_another_folder(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let at = place(&view, "a", cx);
        let docs = find(&view, "docs", cx);
        view.update(cx, |v, cx| v.enter(docs, cx));
        cx.run_until_parked();
        click(at, 1, cx);
        assert_eq!(rows(&view, cx), ["*big.bin", "old"]);
    }

    #[gpui::test]
    fn hover_is_told_and_forgotten(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let at = place(&view, "big.bin", cx);
        cx.simulate_mouse_move(at, None, Modifiers::default());
        let status = view.read_with(cx, |v, _| v.status());
        assert_eq!(status, "400.0 MiB  ·  Other  ·  C:\\docs\\big.bin");
        cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
        let status = view.read_with(cx, |v, _| v.status());
        assert_eq!(status, "500.0 MiB  ·  C:\\docs");
    }

    #[gpui::test]
    fn old_picture_is_dropped(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let first = look(&view, cx);
        let docs = find(&view, "docs", cx);
        view.update(cx, |v, cx| v.enter(docs, cx));
        cx.run_until_parked();
        // It stays until there is the new one.
        assert_eq!(look(&view, cx), first);
        fake.run_jobs(cx);
        assert_eq!(look(&view, cx).folder, docs);
        // Nobody looks at it on another page.
        view.update(cx, |v, cx| v.hide(cx));
        treemap(&view, cx).read_with(cx, |t, _| assert!(t.picture.is_none()));
    }

    #[gpui::test]
    fn late_layout_for_another_size_is_ignored(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let first = look(&view, cx);
        cx.simulate_resize(size(px(900.), px(700.)));
        settle(cx);
        assert_eq!(fake.waiting_jobs(), 1);
        cx.simulate_resize(size(px(1000.), px(800.)));
        cx.run_until_parked();
        // The new size has not settled, but the old one is of no use.
        fake.run_one(cx);
        assert_eq!(look(&view, cx), first);
        settle(cx);
        fake.run_jobs(cx);
        assert!(look(&view, cx) != first);
        treemap(&view, cx).read_with(cx, |t, _| {
            assert_eq!(t.wanted, t.picture.as_ref().map(|p| p.look));
        });
    }

    #[gpui::test]
    fn scale_factor_changes_the_picture(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let width = |cx: &VisualTestContext| {
            treemap(&view, cx).read_with(cx, |t, _| t.picture.as_ref().unwrap().look.width)
        };
        let before = width(cx);
        cx.simulate_scale_factor_change(1.0);
        settle(cx);
        fake.run_jobs(cx);
        // Half a pixel is rounded up.
        assert_eq!(width(cx), before.div_ceil(2));
    }

    #[gpui::test]
    fn small_items_share_a_cell(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| crate::session::testing::tree_of(root, 300_000));
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        // The first one is selected at the start.
        cx.simulate_keystrokes("down");
        let (at, rest) = several(&view, cx);
        view.update(cx, |v, cx| v.set_hover(Some(rest), cx));
        let status = view.read_with(cx, |v, _| v.status());
        assert!(status.contains("300,002 files in C:"), "{status}");
        assert!(status.starts_with(&size_text(rest.bytes)), "{status}");
        let before = view.read_with(cx, |v, _| v.selection());
        click(at, 1, cx);
        // A double click leads to the first of them in the list.
        click(at, 2, cx);
        let after = view.read_with(cx, |v, _| v.selection());
        assert_eq!(after.view_root, before.view_root);
        assert!(after.node.is_some() && after.node != before.node);
        cx.run_until_parked();
        treemap(&view, cx).read_with(cx, |t, _| {
            assert!(!t.marks_selected());
            let shown = t.selected.unwrap().1.unwrap();
            let picture = t.current().unwrap();
            let hit = picture.map.hit(shown.rect.x + 1., shown.rect.y + 1.);
            let hit = hit.unwrap();
            let cell = &picture.map.groups[hit.group].cells[hit.cell.unwrap()];
            assert_eq!(cell.item, rest.item);
        });
    }

    /// An action on the folder they are in would be for more than what was
    /// clicked.
    #[gpui::test]
    fn menu_of_small_items_only_leads_to_the_list(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| crate::session::testing::tree_of(root, 300_000));
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let state = |cx: &VisualTestContext| {
            view.read_with(cx, |v, cx| {
                let picked = v.session().read(cx).chosen_count("C:\\");
                (v.selection().node, picked)
            })
        };
        let first_in_menu = |at, cx: &mut VisualTestContext| {
            press(MouseButton::Right, at, 1, cx);
            cx.run_until_parked();
            cx.simulate_keystrokes("down enter");
            cx.run_until_parked();
        };
        // The first one is selected at the start.
        cx.simulate_keystrokes("down");
        let before = state(cx);
        let (at, _) = several(&view, cx);
        first_in_menu(at, cx);
        let after = state(cx);
        assert!(after.0 != before.0 && after.1 == 0, "{after:?}");
        // An entry of its own has all the actions.
        let one = treemap(&view, cx).read_with(cx, |t, _| {
            let p = t.current().unwrap();
            let mut cells = p.map.groups.iter().flat_map(|g| &g.cells);
            let r = cells
                .find(|c| matches!(c.item, Item::Node(_)))
                .unwrap()
                .rect;
            t.bounds.origin + point(px(r.x + 2.), px(r.y + 2.)) / p.look.scale
        });
        first_in_menu(one, cx);
        assert_eq!(state(cx).1, 1);
    }

    fn photos(root: &str) -> Tree {
        let names = (0..200_000).map(|i| (&*format!("{i}.jpg").leak(), 1));
        crate::session::testing::tree_of_files(root, &names.collect::<Vec<_>>())
    }

    /// Small files have no part of their own, but they are photos all the same.
    #[gpui::test]
    fn many_small_photos_stand_out_by_kind(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(photos);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let (_, all) = several(&view, cx);
        assert_eq!(all.kind, Some(FileKind::Image));
        treemap(&view, cx).read_with(cx, |t, _| {
            assert!(t.has_kind(FileKind::Image) && !t.has_kind(FileKind::Video));
        });
    }

    /// Several items are no entry: nothing may be done to one that was
    /// selected before, or to all of their folder.
    #[gpui::test]
    fn keys_do_nothing_to_several_items(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(photos);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down");
        let (at, all) = several(&view, cx);
        let picked = |cx: &VisualTestContext| {
            view.read_with(cx, |v, cx| v.session().read(cx).chosen_count("C:\\"))
        };
        click(at, 1, cx);
        cx.run_until_parked();
        let before = view.read_with(cx, |v, _| v.selection());
        assert_eq!((before.node, before.several), (None, Some(all)));
        assert!(treemap(&view, cx).read_with(cx, |t, _| t.several.is_some()));
        cx.simulate_keystrokes("delete ctrl-c enter delete");
        cx.run_until_parked();
        assert_eq!(picked(cx), 0);
        assert!(cx.read_from_clipboard().is_none());
        assert_eq!(view.read_with(cx, |v, _| v.selection()), before);
        // The strip has no action either, only a way to the list.
        assert!(cx.debug_bounds("details-pick").is_none());
        let show = cx.debug_bounds("details-list").expect("no way to the list");
        cx.simulate_click(show.center(), Modifiers::default());
        cx.run_until_parked();
        let after = view.read_with(cx, |v, _| v.selection());
        assert!(after.node.is_some() && after.several.is_none());
        assert!(cx.debug_bounds("details-pick").is_some());
        assert_eq!(picked(cx), 0);
        // So does the keyboard.
        click(at, 1, cx);
        let focus = |v: &mut VolumeView, window: &mut Window, cx: &mut Context<VolumeView>| {
            v.focus(window, cx);
        };
        view.update_in(cx, focus);
        cx.simulate_keystrokes("delete");
        assert_eq!(picked(cx), 0);
        cx.simulate_keystrokes("down delete");
        assert_eq!(picked(cx), 1);
        let last = view.read_with(cx, |v, _| v.selection());
        assert!(last.node.is_some() && last.several.is_none());
    }

    /// In a larger map some of them have parts of their own.
    #[gpui::test]
    fn several_items_go_with_their_part_of_the_map(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| {
            let names = (1..3000).map(|i| (&*format!("{i}.jpg").leak(), i));
            crate::session::testing::tree_of_files(root, &names.collect::<Vec<_>>())
        });
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let (at, all) = several(&view, cx);
        click(at, 1, cx);
        cx.run_until_parked();
        let chosen = |cx: &VisualTestContext| view.read_with(cx, |v, _| v.selection().several);
        assert_eq!(chosen(cx), Some(all));
        cx.simulate_resize(size(px(1900.), px(1200.)));
        settle(cx);
        fake.run_jobs(cx);
        cx.run_until_parked();
        assert_ne!(several(&view, cx).1.item, all.item);
        assert_eq!(chosen(cx), None);
    }

    #[gpui::test]
    fn hover_ends_with_the_map(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(size(px(720.), px(480.)));
        settle(cx);
        fake.run_jobs(cx);
        // Not the one that the mouse will be on.
        cx.simulate_keystrokes("down");
        let status = |cx: &VisualTestContext| view.read_with(cx, |v, _| v.status());
        let selected = status(cx);
        for by_keyboard in [true, false] {
            let at = place(&view, "big.bin", cx);
            cx.simulate_mouse_move(at, None, Modifiers::default());
            cx.run_until_parked();
            assert!(cx.debug_bounds("map-tip").is_some());
            assert_ne!(status(cx), selected);
            if by_keyboard {
                // The map goes, and comes back.
                cx.simulate_keystrokes("ctrl-i");
                cx.run_until_parked();
                assert!(cx.debug_bounds("treemap").is_none());
                cx.simulate_keystrokes("ctrl-i");
            } else {
                for place in [Place::Find, Place::Files] {
                    view.update_in(cx, |v, window, cx| v.set_place(place, window, cx));
                    cx.run_until_parked();
                }
            }
            cx.run_until_parked();
            assert!(cx.debug_bounds("treemap").is_some());
            assert!(cx.debug_bounds("map-tip").is_none(), "{by_keyboard}");
            assert_eq!(status(cx), selected, "{by_keyboard}");
        }
    }

    #[gpui::test]
    fn what_has_no_place_is_shown_where_it_is(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| {
            let files = [(r"docs\big.bin", 40_000), (r"docs\a", 1), (r"docs\b", 1)];
            crate::session::testing::tree_of_files(root, &files)
        });
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for (name, itself) in [("big.bin", true), ("a", false), ("docs", true)] {
            let node = find(&view, name, cx);
            view.update(cx, |v, cx| v.select(node, cx));
            cx.run_until_parked();
            treemap(&view, cx).read_with(cx, |t, _| {
                let (selected, shown) = t.selected.expect("not looked for");
                assert_eq!(selected, node);
                assert_eq!(shown.expect("not found").itself, itself, "{name}");
                assert_eq!(t.marks_selected(), itself, "{name}");
            });
        }
    }

    /// A click says what it is for by the frame; the tip would lie on it.
    #[gpui::test]
    fn tip_says_the_rest_until_a_click(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let at = place(&view, "big.bin", cx);
        assert!(cx.debug_bounds("map-tip").is_none());
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("map-tip").is_some());
        click(at, 1, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("map-tip").is_none());
    }

    #[gpui::test]
    fn heading_selects_its_folder(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        settle(cx);
        fake.run_jobs(cx);
        let docs = find(&view, "docs", cx);
        let heading = treemap(&view, cx).read_with(cx, |t, _| {
            let picture = t.current().expect("no picture");
            let r = picture.map.rect_of(t.tree(), docs).unwrap().rect;
            t.bounds.origin + point(px(r.x + 5.), px(r.y + 5.)) / picture.look.scale
        });
        cx.simulate_keystrokes("down");
        assert_eq!(rows(&view, cx)[0], "docs");
        cx.simulate_mouse_move(heading, None, Modifiers::default());
        view.read_with(cx, |v, _| {
            assert!(v.status().ends_with("C:\\docs"), "{}", v.status());
        });
        click(heading, 1, cx);
        assert_eq!(rows(&view, cx)[0], "*docs");
        click(heading, 2, cx);
        assert_eq!(rows(&view, cx), ["*big.bin", "old"]);
    }

    #[gpui::test]
    fn labels_can_be_read_on_their_colour(cx: &mut TestAppContext) {
        use super::super::theme::contrast;
        use gpui::Rgba;
        use space_hunter_core::tree::{NodeFlags, Sizes, TreeBuilder};
        let names = [
            "a.mp4", "a.jpg", "a.mp3", "a.pdf", "a.zip", "a.rs", "a.exe", "a.sys", "a",
        ];
        let sizes = Sizes {
            allocated: 1 << 20,
            logical: 1 << 20,
        };
        let mut b = TreeBuilder::new(0, &[67, 58]);
        for name in names {
            let name: Vec<u16> = name.encode_utf16().collect();
            b.push_file(0, &name, sizes, 0, NodeFlags::empty(), None);
        }
        // Too many to draw each.
        let photos: Vec<u16> = "Photos".encode_utf16().collect();
        b.push_dir(7, 0, &photos, 0, NodeFlags::empty());
        let small = Sizes {
            allocated: 50,
            logical: 50,
        };
        for _ in 0..20_000 {
            b.push_file(7, &[97], small, 0, NodeFlags::empty(), None);
        }
        let tree = b.build();
        let kinds = MainKinds::new(&tree);
        let look = Look {
            folder: tree.root(),
            width: 900,
            height: 600,
            scale: 1.,
        };
        let picture = make(&tree, &kinds, look, &CancelToken::default()).unwrap();
        let mut said = Vec::new();
        for (group, labels) in picture.map.groups.iter().zip(&picture.labels) {
            for (cell, label) in group.cells.iter().zip(&labels.cells) {
                let label = label.as_ref().expect("room for a name");
                said.push((label.name.to_string(), cell.kind));
                assert_eq!(label.size, size_text(cell.bytes));
            }
        }
        for name in names {
            assert!(said.iter().any(|s| s.0 == name), "{name}: {said:?}");
        }
        assert!(
            said.iter()
                .any(|s| s.0 == "20,000 smaller items" || s.0 == "Photos")
        );
        cx.update(gpui_component::init);
        for mode in [
            gpui_component::ThemeMode::Light,
            gpui_component::ThemeMode::Dark,
        ] {
            cx.update(|cx| {
                gpui_component::Theme::change(mode, None, cx);
                let used = |colour: Hsla| {
                    let c = Rgba::from(colour);
                    [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8)
                };
                for (name, kind) in &said {
                    let look = cell_look(*kind, None, cx);
                    let ratio = contrast(used(look.back), used(look.ink));
                    assert!(ratio >= 4.5, "{name}: {ratio}");
                }
            });
        }
    }
}

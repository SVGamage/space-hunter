//! The treemap: one picture made by a job, with names and frames on top.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, Context, Corners, Entity, FocusHandle, FontWeight, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, RenderImage, Role, ShapedLine, SharedString,
    Task, TextAlign, TextRun, WeakEntity, Window, canvas, div, fill, outline, point, px, size,
};
use gpui_component::ActiveTheme;
use gpui_component::menu::ContextMenuExt;
use image::{Frame, RgbaImage};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::tree::{NodeId, Tree};
use space_hunter_core::view::format::{count, size as size_text};
use space_hunter_core::view::kinds::FileKind;
use space_hunter_core::view::paint;
use space_hunter_core::view::treemap::{CellKind, Rect, Treemap, layout};

use super::parts::kind_swatch;
use super::theme::{SMALL, colour, palette, text_on_all};
use super::tree_table::{menu_for, name};
use super::volume::VolumeView;
use crate::session::{Scanned, Session, Slot};
use crate::strings;

/// The window has to keep its size for this long before the picture is made
/// again. Until then the old one is stretched.
const SETTLE: Duration = Duration::from_millis(100);
/// Smaller cells have no name on them.
const LABEL_SIZE: (f32, f32) = (70., 22.);
const LINE_HEIGHT: Pixels = px(16.);
/// Of the strip with a folder's name.
const HEADING: f32 = 20.;

/// What a picture shows, and how.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Look {
    folder: NodeId,
    /// In pixels of the screen.
    width: u32,
    height: u32,
    scale: f32,
    dark: bool,
}

struct Label {
    rect: Rect,
    name: SharedString,
    kind: LabelKind,
}

enum LabelKind {
    /// In black or white.
    File(Hsla),
    /// With the folder's size.
    Folder(SharedString),
}

struct Picture {
    look: Look,
    map: Treemap,
    image: Arc<RenderImage>,
    labels: Vec<Label>,
}

fn make(tree: &Tree, look: Look, cancel: &CancelToken) -> Option<Picture> {
    let heading = (HEADING * look.scale).round() as u32;
    let map = layout(tree, look.folder, look.width, look.height, heading, cancel)?;
    let palette = palette(look.dark);
    let gap = (look.scale.round() as u32).max(1);
    let pixels = paint::paint(&map, tree, palette, gap, cancel)?;
    // GPUI wants the bytes in the order that `paint` writes them, whatever
    // the name of this type says.
    let (width, height) = (LABEL_SIZE.0 * look.scale, LABEL_SIZE.1 * look.scale);
    let labels = map.cells.iter().filter_map(|cell| {
        let room = cell.rect.w >= width && cell.rect.h >= height;
        let on_it = || {
            let backs = under_label(&pixels, &look, &cell.rect);
            LabelKind::File(colour(text_on_all(&backs)))
        };
        let (name, kind) = match cell.kind {
            CellKind::File(node) if room => (name(tree, node), on_it()),
            // A folder with thousands of photos is one such cell.
            CellKind::Rest { folder, items } if room => {
                let items = count(items.into());
                (strings::small_ones(&name(tree, folder), &items), on_it())
            }
            CellKind::Heading(node) => {
                let size = size_text(tree.sizes(node).allocated);
                (name(tree, node), LabelKind::Folder(size.into()))
            }
            _ => return None,
        };
        Some(Label {
            rect: cell.rect,
            name: name.into(),
            kind,
        })
    });
    let labels = labels.collect();
    let pixels = RgbaImage::from_raw(look.width, look.height, pixels)?;
    Some(Picture {
        look,
        map,
        image: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
        labels,
    })
}

/// Some of the colours that a file's name will lie on.
fn under_label(pixels: &[u8], look: &Look, rect: &Rect) -> Vec<[u8; 3]> {
    let line = f32::from(LINE_HEIGHT) * look.scale;
    let top = rect.y + (rect.h - line) / 2.;
    let mut found = Vec::new();
    for row in 0..3 {
        let y = (top + line * row as f32 / 2.).min(look.height as f32 - 1.) as usize;
        for column in 0..7 {
            let x = (rect.x + rect.w * (column as f32 + 0.5) / 7.) as usize;
            let at = (y * look.width as usize + x) * 4;
            // Blue comes first.
            if let Some(&[blue, green, red, _]) = pixels.get(at..at + 4) {
                found.push([red, green, blue]);
            }
        }
    }
    found
}

/// What the colours stand for.
pub fn legend(cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .flex_wrap()
        .gap_x_3()
        .text_size(SMALL)
        .text_color(muted)
        .children(FileKind::ALL.map(|kind| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(kind_swatch(kind, cx))
                .child(strings::kind(kind))
        }))
}

pub struct TreemapView {
    view: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    pub focus: FocusHandle,
    /// Where it was drawn last.
    bounds: Bounds<Pixels>,
    wanted: Option<Look>,
    picture: Option<Picture>,
    /// Runs while the size changes.
    settling: Option<Task<()>>,
    /// The selected entry and where it is; looking for it takes a while.
    selected: Option<(NodeId, Option<Rect>)>,
    hover: Option<(CellKind, Rect)>,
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
            if let Some(old) = this.picture.take() {
                cx.drop_image(old.image, None);
            }
        })
        .detach();
        TreemapView {
            view,
            session,
            scanned,
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            wanted: None,
            picture: None,
            settling: None,
            selected: None,
            hover: None,
        }
    }

    fn slot(&self) -> Slot {
        Slot::Layout(self.scanned.volume.root.clone())
    }

    /// Lets go of the picture, which lies in the memory of the graphics
    /// card. It is made again when the page is shown again.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        self.wanted = None;
        self.settling = None;
        self.selected = None;
        self.hover = None;
        let slot = self.slot();
        self.session.update(cx, |s, _| s.cancel(&slot));
        if let Some(old) = self.picture.take() {
            cx.drop_image(old.image, None);
        }
    }

    /// Called with every frame; starts a new picture when there has to be
    /// one.
    fn want(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.wanted == Some(look) || look.width == 0 || look.height == 0 {
            return;
        }
        // The first one is wanted at once, even if the page is still finding
        // its shape.
        let resized = self.picture.is_some()
            && self
                .wanted
                .is_some_and(|w| (w.folder, w.dark) == (look.folder, look.dark));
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
        let work = move |cancel: &CancelToken| make(&scanned.result.tree, look, cancel);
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
        if let Some(old) = self.picture.replace(picture) {
            // It would stay in the memory of the graphics card.
            cx.drop_image(old.image, None);
        }
        self.selected = None;
        self.set_hover(None, cx);
        cx.notify();
    }

    /// The picture, if it is of the folder that is open now.
    fn current(&self) -> Option<&Picture> {
        let folder = self.wanted?.folder;
        self.picture.as_ref().filter(|p| p.look.folder == folder)
    }

    fn hit(&self, at: Point<Pixels>) -> Option<(CellKind, Rect)> {
        let picture = self.current()?;
        if !self.bounds.contains(&at) {
            return None;
        }
        let at = at - self.bounds.origin;
        let x = at.x / self.bounds.size.width * picture.look.width as f32;
        let y = at.y / self.bounds.size.height * picture.look.height as f32;
        let cell = picture.map.hit(x, y)?;
        let rect = match cell.kind {
            // It stands for all of the folder.
            CellKind::Heading(folder) => picture.map.rect_of(folder)?,
            _ => cell.rect,
        };
        Some((cell.kind, rect))
    }

    fn set_hover(&mut self, hover: Option<(CellKind, Rect)>, cx: &mut Context<Self>) {
        if self.hover == hover {
            return;
        }
        self.hover = hover;
        let view = self.view.clone();
        cx.defer(move |cx| {
            let _ = view.update(cx, |v, cx| v.set_hover(hover.map(|h| h.0), cx));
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
        let Some((kind, _)) = self.hit(event.position) else {
            return;
        };
        let enter = event.button == MouseButton::Left && event.click_count == 2;
        // It fails when the page is closed.
        let _ = self.view.update(cx, |v, cx| {
            if enter {
                v.enter_around(kind, cx);
            } else {
                v.select_cell(kind, cx);
            }
        });
    }

    /// Where the selected entry is. One that is too small to be seen is
    /// somewhere in the folder that is framed instead.
    fn find_selected(&mut self, node: Option<NodeId>) {
        let Some(node) = node else {
            self.selected = None;
            return;
        };
        if self.selected.is_some_and(|s| s.0 == node) {
            return;
        }
        let Some(picture) = self.current() else {
            self.selected = None;
            return;
        };
        let tree = &self.scanned.result.tree;
        let up = std::iter::successors(Some(node), |&n| tree.parent(n));
        let rect = up
            .take_while(|&n| n != picture.look.folder)
            .find_map(|n| picture.map.rect_of(n));
        self.selected = Some((node, rect));
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Some(picture) = &self.picture else { return };
        let look = picture.look;
        let _ = window.paint_image(
            bounds,
            bounds,
            Corners::default(),
            picture.image.clone(),
            0,
            false,
        );
        let across = bounds.size.width / look.width as f32;
        let down = bounds.size.height / look.height as f32;
        let place = |r: &Rect| Bounds {
            origin: bounds.origin + point(across * r.x, down * r.y),
            size: size(across * r.w, down * r.h),
        };
        for label in &picture.labels {
            paint_label(label, place(&label.rect), window, cx);
        }
        if self.current().is_none() {
            return;
        }
        if let Some((_, rect)) = &self.hover {
            frame(place(rect), px(1.), window);
        }
        if let Some((_, Some(rect))) = &self.selected {
            frame(place(rect), px(2.), window);
        }
    }
}

/// White in black, to be seen on every colour.
fn frame(bounds: Bounds<Pixels>, width: Pixels, window: &mut Window) {
    let white = outline(bounds, gpui::white(), BorderStyle::Solid).border_widths(width);
    let inside = bounds.inset(width);
    window.paint_quad(white);
    if inside.size.width > px(2.) && inside.size.height > px(2.) {
        window.paint_quad(outline(inside, gpui::black(), BorderStyle::Solid));
    }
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

fn paint_label(label: &Label, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let inner = bounds.inset(px(4.));
    let room = inner.size.width;
    let top = bounds.origin.y + (bounds.size.height - LINE_HEIGHT) / 2.;
    let ink = cx.theme().foreground;
    let (name, left, size) = match &label.kind {
        LabelKind::File(ink) => {
            let name = shape(&label.name, *ink, false, room, window);
            let left = (room - name.width) / 2.;
            (name, left.max(px(0.)), None)
        }
        LabelKind::Folder(size) => {
            let name = shape(&label.name, ink, true, room, window);
            let size = shape(size, ink, false, Pixels::MAX, window);
            let at = name.width + px(6.);
            let size = (at + size.width <= room).then_some((size, at));
            (name, px(0.), size)
        }
    };
    let mask = gpui::ContentMask { bounds };
    window.with_content_mask(Some(mask), |window| {
        let parts = [Some((name, left)), size];
        for (line, left) in parts.into_iter().flatten() {
            let at = point(inner.origin.x + left, top);
            let _ = line.paint(at, LINE_HEIGHT, TextAlign::Left, None, window, cx);
        }
    });
}

impl Render for TreemapView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selection = self.view.upgrade().map(|v| v.read(cx).selection());
        let dark = cx.theme().is_dark();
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
                dark,
            };
            this.update(cx, |this, cx| {
                this.bounds = bounds;
                this.want(look, cx);
                this.find_selected(selection.node);
            });
        };
        let paint = move |bounds, (), window: &mut Window, cx: &mut App| {
            window.paint_quad(fill(bounds, cx.theme().muted));
            painted.update(cx, |this, cx| this.paint(bounds, window, cx));
        };
        let view = self.view.clone();
        div()
            .id("treemap")
            .debug_selector(|| "treemap".into())
            .key_context("Treemap")
            .track_focus(&self.focus)
            // The table says it all, and better.
            .role(Role::Image)
            .aria_label(strings::TREEMAP)
            .size_full()
            // Before the menu opens, which is for what is selected.
            .capture_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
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
            .context_menu(move |menu, _, cx| menu_for(menu, &view, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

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
            let r = p.map.rect_of(node).expect("not in the picture");
            let at = point(
                px((r.x + r.w / 2.) / p.look.scale),
                px((r.y + r.h / 2.) / p.look.scale),
            );
            t.bounds.origin + at
        })
    }

    fn click(at: Point<Pixels>, count: usize, cx: &mut VisualTestContext) {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: count,
            first_mouse: false,
        });
    }

    fn image(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Arc<RenderImage> {
        let picture = |t: &TreemapView| t.picture.as_ref().expect("no picture").image.clone();
        treemap(view, cx).read_with(cx, |t, _| picture(t))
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
        treemap(&view, cx).read_with(cx, |t, _| {
            assert!(t.selected.is_some_and(|s| s.1.is_some()));
        });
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
        let at = place(&view, "note.txt", cx);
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
        let first = image(&view, cx);
        assert!(cx.update(|w, _| w.has_image_atlas_entry(&first)));
        let docs = find(&view, "docs", cx);
        view.update(cx, |v, cx| v.enter(docs, cx));
        fake.run_jobs(cx);
        let second = image(&view, cx);
        assert!(first.id != second.id);
        // A frame that still shows it may be on its way to the screen.
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        assert!(!cx.update(|w, _| w.has_image_atlas_entry(&first)));
        assert!(cx.update(|w, _| w.has_image_atlas_entry(&second)));
    }

    #[gpui::test]
    fn late_layout_for_another_size_is_ignored(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let first = image(&view, cx).id;
        cx.simulate_resize(size(px(900.), px(700.)));
        settle(cx);
        assert_eq!(fake.waiting_jobs(), 1);
        cx.simulate_resize(size(px(1000.), px(800.)));
        cx.run_until_parked();
        // The new size has not settled, but the old one is of no use.
        fake.run_one(cx);
        assert_eq!(image(&view, cx).id, first);
        settle(cx);
        fake.run_jobs(cx);
        assert!(image(&view, cx).id != first);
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
        let rest = treemap(&view, cx).read_with(cx, |t, _| {
            let mut cells = t.picture.as_ref().unwrap().map.cells.iter();
            cells
                .find(|c| matches!(c.kind, CellKind::Rest { .. }))
                .unwrap()
                .kind
        });
        view.update(cx, |v, cx| v.set_hover(Some(rest), cx));
        let status = view.read_with(cx, |v, _| v.status());
        assert!(status.contains("smaller items in C:"), "{status}");
        // The folder is open already, and it has no row of its own.
        let before = view.read_with(cx, |v, _| v.selection());
        view.update(cx, |v, cx| v.select_cell(rest, cx));
        view.update(cx, |v, cx| v.enter_around(rest, cx));
        assert_eq!(view.read_with(cx, |v, _| v.selection()), before);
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
            let r = picture.map.rect_of(docs).unwrap();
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

    #[test]
    fn labels_can_be_read_on_their_colour() {
        use super::super::theme::contrast;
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
        for dark in [false, true] {
            let look = Look {
                folder: tree.root(),
                width: 900,
                height: 600,
                scale: 1.,
                dark,
            };
            let picture = make(&tree, look, &CancelToken::default()).unwrap();
            let bytes = picture.image.as_bytes(0).unwrap();
            let mut on_cells = 0;
            for label in &picture.labels {
                let LabelKind::File(ink) = label.kind else {
                    continue;
                };
                on_cells += 1;
                let ink = if ink.l > 0.5 { [255; 3] } else { [0; 3] };
                for back in under_label(bytes, &look, &label.rect) {
                    let ratio = contrast(back, ink);
                    assert!(ratio >= 4.5, "{}: {ratio} on {back:x?}", label.name);
                }
            }
            assert_eq!(on_cells, names.len() + 1);
            let small = "Photos: 20,000 small";
            assert!(picture.labels.iter().any(|l| l.name == small));
        }
    }
}

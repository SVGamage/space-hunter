//! What is known about the selected entry, or the chosen kind of file, as a
//! strip below the table and the treemap.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyView, App, Context, Div, Entity, FocusHandle, FontWeight, Pixels, Role, SharedString, Size,
    Stateful, Task, WeakEntity, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::snapshot::ChangeState;
use space_hunter_core::tree::{NodeId, NodeKind, Tree};
use space_hunter_core::view::folder_map::Item;
use space_hunter_core::view::format::{count, date, display_name, percent, size};
use space_hunter_core::view::kinds::{FileKind, KindTotal, by_kind, kind_of};

use super::icons::Extra;
use super::overview::WIDEST;
use super::parts::{button, card, kind_swatch, swatch, tag, text};
use super::theme::{GROUP_CORNER, PART, PART_CORNER, SMALL, colour, group_look, palette, track};
use super::tree_table::{marks, name, share};
use super::treemap::{Pointed, item_name};
use super::types::extension_name;
use super::volume::{STACKED_FROM, VolumeView};
use crate::session::{Compared, Scanned, Session, Slot, UtcOffset};
use crate::strings;

/// In windows narrower than this, it has the name, the size and the buttons.
const LONG_FROM: Pixels = px(960.);
/// From this width on there is room for more on a page.
pub const EXTRA_FROM: Pixels = px(1240.);
/// The selection has to stay for this long before the kinds are counted.
const PAUSE: Duration = Duration::from_millis(150);
/// That many kinds are named; what is left is one more line.
const KINDS: usize = 4;
/// And that many extensions of a kind.
const EXTENSIONS: usize = 4;
/// The same for every entry, or the treemap would be made again with each.
const HEIGHT: Pixels = px(108.);
const LOW_HEIGHT: Pixels = px(52.);
const TILE: Pixels = px(40.);
const BAR: Size<Pixels> = Size {
    width: px(120.),
    height: px(8.),
};

pub struct DetailsView {
    view: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    pub focus: FocusHandle,
    /// The entry that is shown, or was when the strip was last drawn.
    wanted: Option<NodeId>,
    /// Until the selection has stopped moving.
    waiting: Option<Task<()>>,
    /// What takes up most of this folder; `None` is for the rest.
    kinds: Option<(NodeId, Vec<Part>)>,
}

/// A kind of file, or all that are not named, and what it takes up.
type Part = (Option<FileKind>, u64);

/// A name and a value.
type Fact = (&'static str, String);

/// The largest kinds in a folder, and the rest as one.
fn parts(tree: &Tree, folder: NodeId) -> Vec<Part> {
    let mut all = by_kind(tree, folder);
    all.retain(|k| k.sizes.allocated > 0);
    let rest = all.iter().skip(KINDS).map(|k| k.sizes.allocated).sum();
    let named = all.iter().take(KINDS);
    let mut parts: Vec<Part> = named.map(|k| (Some(k.kind), k.sizes.allocated)).collect();
    if rest > 0 {
        parts.push((None, rest));
    }
    parts
}

/// What is known at once.
fn facts(tree: &Tree, node: NodeId) -> Vec<Fact> {
    let sizes = tree.sizes(node);
    let mut facts = vec![
        (strings::ALLOCATED, size(sizes.allocated)),
        (strings::LOGICAL, size(sizes.logical)),
    ];
    if let Some((part, of)) = share(tree, node) {
        facts.push((strings::SHARE, percent(part, of)));
    }
    facts.push(match tree.kind(node) {
        NodeKind::Dir => (strings::FILES, count(tree.file_count(node))),
        NodeKind::File => (
            strings::KIND,
            strings::kind(kind_of(tree.name_utf16(node))).into(),
        ),
    });
    facts
}

/// What the short strip has no room for: the path, and what is special.
fn more(tree: &Tree, node: NodeId) -> Vec<SharedString> {
    let path = display_name(&tree.path_utf16(node));
    let marks = marks(tree.flags(node)).into_iter();
    std::iter::once(path.into())
        .chain(marks.map(|mark| mark.1.into()))
        .collect()
}

fn modified(tree: &Tree, node: NodeId, utc_offset: UtcOffset) -> String {
    let time = tree.modified(node);
    strings::modified(&date(time, utc_offset(time)))
}

/// Whether there is anything to count.
fn has_kinds(tree: &Tree, node: NodeId) -> bool {
    tree.kind(node) == NodeKind::Dir && tree.sizes(node).allocated > 0
}

impl DetailsView {
    pub fn new(
        view: WeakEntity<VolumeView>,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        cx: &mut Context<Self>,
    ) -> Self {
        DetailsView {
            view,
            session,
            scanned,
            focus: cx.focus_handle(),
            wanted: None,
            waiting: None,
            kinds: None,
        }
    }

    fn slot(&self) -> Slot {
        Slot::Details(self.scanned.volume.root.clone())
    }

    /// Nobody looks at it any more.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.wanted.take().is_some() {
            self.cancel(cx);
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        let slot = self.slot();
        self.session.update(cx, |s, _| s.cancel(&slot));
    }

    /// Called with every frame.
    fn follow(&mut self, node: NodeId, cx: &mut Context<Self>) {
        if self.wanted == Some(node) {
            return;
        }
        self.wanted = Some(node);
        self.cancel(cx);
        let known = self.kinds.as_ref().is_some_and(|k| k.0 == node);
        if known || !has_kinds(&self.scanned.result.tree, node) {
            return;
        }
        self.waiting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            // It fails when the page is closed.
            let _ = this.update(cx, |this, cx| this.count(node, cx));
        }));
    }

    fn count(&mut self, folder: NodeId, cx: &mut Context<Self>) {
        let (scanned, this) = (self.scanned.clone(), cx.weak_entity());
        let work = move |_: &CancelToken| parts(&scanned.result.tree, folder);
        let done = move |parts, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                if this.wanted == Some(folder) {
                    this.kinds = Some((folder, parts));
                    cx.notify();
                }
            });
        };
        let slot = self.slot();
        self.session
            .update(cx, |s, cx| s.work(slot, work, done, cx));
    }

    /// What became of it since the Snapshot that the Volume is compared with.
    fn grew(&self, node: NodeId, cx: &App) -> Option<String> {
        let session = self.session.read(cx);
        let growth = session.growth(&self.scanned.volume.root)?;
        let (Compared::Done(c), Some(before)) = (&growth.compared, growth.before()) else {
            return None;
        };
        let change = c.get(c.of(&self.scanned.result.tree, node)?);
        let date = date(before.taken, session.utc_offset()(before.taken));
        match change.state {
            ChangeState::New => Some(strings::new_since(&date)),
            ChangeState::Changed if change.change != 0 => {
                Some(strings::grew_since(change.change, &date))
            }
            // What is certain about them takes more than a line.
            _ => None,
        }
    }

    /// The largest kinds as one bar, and by name as far as there is room. A
    /// tooltip has all of them.
    fn kinds(&self, node: NodeId, window: &Window, cx: &App) -> Div {
        let parts = match &self.kinds {
            Some((of, parts)) if *of == node => &parts[..],
            _ => &[],
        };
        let total: u64 = parts.iter().map(|p| p.1).sum();
        let paint = |kind: Option<FileKind>| match kind {
            Some(kind) => colour(palette(cx.theme().is_dark())[kind as usize]),
            None => cx.theme().muted_foreground,
        };
        let says = |&(kind, bytes): &Part| {
            let name = kind.map_or(strings::REST, strings::kind);
            format!("{name} {}", percent(bytes, total))
        };
        let all = parts.iter().map(says).collect::<Vec<_>>().join(", ");
        let bar = div()
            .w(BAR.width)
            .h(BAR.height)
            .flex_none()
            .flex()
            .gap(px(1.))
            .rounded(PART_CORNER)
            .overflow_hidden()
            .bg(track(cx))
            .children(parts.iter().map(|&(kind, bytes)| {
                let share = bytes as f32 / total.max(1) as f32;
                div().h_full().w(relative(share)).bg(paint(kind))
            }));
        let named = match window.viewport_size().width {
            width if width >= WIDEST => KINDS + 1,
            width if width >= EXTRA_FROM => 2,
            _ => 0,
        };
        let names = parts.iter().take(named).map(|part| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(swatch(paint(part.0), cx))
                .child(says(part))
        });
        let tip: SharedString = all.clone().into();
        let kinds = div()
            .id("details-kinds")
            .role(Role::Label)
            .aria_value(format!("{}: {all}", strings::LARGEST_KINDS))
            .flex()
            .items_center()
            .gap_3()
            .child(strings::LARGEST_KINDS)
            .child(bar)
            .children(names)
            .when(!parts.is_empty(), |kinds| kinds.tooltip(tip_of(tip)));
        div().flex_none().child(kinds)
    }

    /// What the menu offers, by the same functions.
    fn buttons(&self, node: NodeId, picked: bool) -> [Button; 3] {
        let act = |act: fn(&mut VolumeView, NodeId, &mut Context<VolumeView>)| {
            let view = self.view.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |v, cx| act(v, node, cx));
            }
        };
        let icon = |id: &'static str, icon, says: &'static str| {
            Button::new(id)
                .debug_selector(|| id.into())
                .icon(icon)
                .tooltip(says)
                .accessibility_label(says)
        };
        let pick = if picked {
            button("details-pick", strings::REMOVE)
                .icon(IconName::Minus)
                .accessibility_label(strings::REMOVE_FROM_PLAN)
                .on_click(act(VolumeView::unpick))
        } else {
            button("details-pick", strings::ADD)
                .icon(IconName::Plus)
                .accessibility_label(strings::ADD_TO_PLAN)
                .on_click(act(VolumeView::pick))
        };
        [
            icon(
                "details-explorer",
                IconName::ExternalLink,
                strings::SHOW_IN_EXPLORER,
            )
            .on_click(act(VolumeView::show_in_explorer)),
            icon("details-copy", IconName::Copy, strings::COPY_PATH)
                .on_click(act(VolumeView::copy_path)),
            pick.primary(),
        ]
    }

    /// About the selected entry: all that is known, on two lines.
    fn entry(&self, node: NodeId, picked: bool, window: &Window, cx: &App) -> Div {
        let tree = &self.scanned.result.tree;
        let mut said = marks(tree.flags(node));
        if picked {
            said.insert(0, strings::MARK_PICKED);
        }
        let tags = said.iter().enumerate().map(|(i, &(word, sentence))| {
            let tag = tag(cx).id(("details-tag", i)).child(word);
            tag.tooltip(tip_of(sentence.into()))
        });
        let above = div()
            .flex()
            .items_center()
            .gap_4()
            .child(tile(entry_icon(tree, node), cx))
            .child(
                named(name(tree, node), tags)
                    .flex_1()
                    .child(path(tree, node, cx)),
            )
            .child(figures(facts(tree, node), cx))
            .child(buttons(self.buttons(node, picked)));
        let modified = modified(tree, node, self.session.read(cx).utc_offset());
        let sentences = said.iter().enumerate().map(|(i, &(_, sentence))| {
            text(("details-mark", i), sentence)
                .min_w_0()
                .truncate()
                .tooltip(tip_of(sentence.into()))
        });
        let below = div()
            .flex()
            .items_center()
            .gap_4()
            .text_size(SMALL)
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        text("details-modified", modified)
                            .flex_none()
                            .whitespace_nowrap(),
                    )
                    .children(self.grew(node, cx).map(|grew| {
                        text("details-grew", grew)
                            .debug_selector(|| "details-grew".into())
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(cx.theme().foreground)
                    }))
                    .children(sentences),
            )
            .when(has_kinds(tree, node), |below| {
                below.child(self.kinds(node, window, cx))
            });
        div()
            .h(HEIGHT)
            .flex()
            .flex_col()
            .justify_center()
            .gap_3()
            .child(above)
            .child(below)
    }

    /// The same where there is little room: what it is, how large, and what
    /// can be done.
    fn short_entry(&self, node: NodeId, picked: bool, cx: &App) -> Div {
        let tree = &self.scanned.result.tree;
        let bytes = tree.sizes(node).allocated;
        let says = match tree.kind(node) {
            NodeKind::Dir => strings::size_and_files(bytes, tree.file_count(node)),
            NodeKind::File => size(bytes),
        };
        let icon = Icon::new(entry_icon(tree, node)).flex_none();
        let buttons = self.buttons(node, picked).map(|b| b.small());
        let name = title(name(tree, node))
            .id("details-more")
            .tooltip(tip_of_lines(more(tree, node)));
        short(icon, name, says, cx).children(buttons)
    }

    /// About several items that share a part of the treemap. There is nothing
    /// to do with them but to look at them one by one.
    fn several(&self, at: Pointed, is_short: bool, cx: &App) -> Div {
        let tree = &self.scanned.result.tree;
        let (Item::Smaller { folder, .. } | Item::Files { folder, .. }) = at.item else {
            return div();
        };
        let view = self.view.clone();
        let list = button("details-list", strings::SHOW_IN_LIST)
            .icon(IconName::ArrowRight)
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |v, cx| v.list_item(at.item, window, cx));
            });
        let icon = Icon::from(Extra::Layers).flex_none();
        let says = item_name(tree, at.item);
        if is_short {
            let bytes = strings::together(&size(at.bytes));
            return short(icon, title(says), bytes, cx).child(list.small());
        }
        let place = display_name(&tree.path_utf16(folder));
        let mut facts = vec![(strings::ALLOCATED, size(at.bytes))];
        facts.extend(
            at.kind
                .map(|kind| (strings::MOST_OF_IT, strings::kind(kind).into())),
        );
        div()
            .h(HEIGHT)
            .flex()
            .items_center()
            .gap_4()
            .child(tile(icon, cx))
            .child(
                title(says)
                    .flex_1()
                    .child(small("details-place", strings::inside(&place), cx)),
            )
            .child(figures(facts, cx))
            .child(list)
    }

    /// About all files of the chosen kind in the shown folder. There is
    /// nothing to do with them together.
    fn kind(&self, chosen: &KindTotal, of: u64, is_short: bool, cx: &App) -> Div {
        let name = strings::kind(chosen.kind);
        let bytes = chosen.sizes.allocated;
        let square = kind_swatch(chosen.kind, cx);
        if is_short {
            let says = strings::size_and_files(bytes, chosen.files);
            return short(square, title(name.into()), says, cx);
        }
        let named = chosen.extensions.iter().filter(|e| !e.ext.is_empty());
        let first: Vec<String> = named
            .take(EXTENSIONS)
            .map(|e| extension_name(&e.ext))
            .collect();
        let more = chosen.extensions.len() - first.len();
        let extensions = match first.is_empty() {
            true => strings::NO_EXTENSION.into(),
            false => strings::extensions(&first, more),
        };
        let facts = vec![
            (strings::ALLOCATED, size(bytes)),
            (strings::LOGICAL, size(chosen.sizes.logical)),
            (strings::SHARE, percent(bytes, of)),
            (strings::FILES, count(chosen.files)),
        ];
        div()
            .h(HEIGHT)
            .flex()
            .items_center()
            .gap_4()
            .child(tile(square, cx))
            .child(
                title(name.into())
                    .flex_1()
                    .child(small("details-extensions", extensions, cx)),
            )
            .child(figures(facts, cx))
    }
}

fn tip_of(says: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| Tooltip::new(says.clone()).build(window, cx)
}

pub(super) fn tip_of_lines(
    says: Vec<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| {
        let lines = says.clone();
        let tip = Tooltip::element(move |_, _| div().flex().flex_col().children(lines.clone()));
        tip.build(window, cx)
    }
}

fn entry_icon(tree: &Tree, node: NodeId) -> IconName {
    match tree.kind(node) {
        NodeKind::Dir => IconName::Folder,
        NodeKind::File => IconName::File,
    }
}

/// What it is, as a picture at the start of the strip.
fn tile(what: impl IntoElement, cx: &App) -> Div {
    let (back, line) = group_look(cx);
    div()
        .size(TILE)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(GROUP_CORNER)
        .border_1()
        .border_color(line)
        .bg(back)
        .child(what)
}

/// The name, and what is special about it.
fn named(name: String, tags: impl Iterator<Item = impl IntoElement>) -> Div {
    let name = text("details-name", name)
        .min_w_0()
        .truncate()
        .text_size(PART)
        .font_weight(FontWeight::SEMIBOLD);
    let line = div().flex().items_center().gap_2().child(name);
    div().min_w_0().flex().flex_col().child(line.children(tags))
}

fn title(name: String) -> Div {
    named(name, std::iter::empty::<Div>())
}

/// Below a name.
fn small(id: &'static str, says: String, cx: &App) -> Stateful<Div> {
    text(id, says)
        .text_size(SMALL)
        .text_color(cx.theme().muted_foreground)
        .truncate()
}

/// Each value below its name, read out as one.
fn figures(facts: Vec<Fact>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let facts = facts.into_iter().enumerate().map(|(i, (name, value))| {
        div()
            .id(("details-fact", i))
            .role(Role::Label)
            .aria_value(format!("{name}, {value}"))
            .whitespace_nowrap()
            .child(div().text_size(SMALL).text_color(muted).child(name))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(value))
    });
    let figures = div().flex_none().flex().gap_5().children(facts);
    figures.debug_selector(|| "details-facts".into())
}

fn buttons(buttons: [Button; 3]) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .children(buttons)
}

/// On one line.
fn short(what: impl IntoElement, name: impl IntoElement, says: String, cx: &App) -> Div {
    let says = text("details-size", says)
        .flex_none()
        .text_color(cx.theme().muted_foreground);
    div()
        .h(LOW_HEIGHT)
        .flex()
        .items_center()
        .gap_2()
        .child(what)
        .child(name)
        .child(says)
        .child(div().flex_1())
}

/// The path. One that is too long is cut, but not in its tooltip.
fn path(tree: &Tree, node: NodeId, cx: &App) -> impl IntoElement + use<> {
    let path = display_name(&tree.path_utf16(node));
    small("details-path", path.clone(), cx)
        .debug_selector(|| "details-path".into())
        .tooltip(tip_of(path.into()))
}

/// Whether there is only room for one line.
pub fn is_short(window: &Window) -> bool {
    let size = window.viewport_size();
    size.width < LONG_FROM || size.height < STACKED_FROM
}

impl Render for DetailsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let short = is_short(window);
        let all = card(cx)
            .debug_selector(|| "details".into())
            .track_focus(&self.focus)
            .min_h(if short { LOW_HEIGHT } else { HEIGHT })
            .px_4()
            .overflow_hidden();
        let Some(view) = self.view.upgrade() else {
            return all;
        };
        if view.read(cx).is_about_kind() {
            self.stop(cx);
            let types = view.read(cx).types().read(cx);
            let chosen = types.chosen_total(cx);
            return all.children(chosen.map(|(kind, of)| self.kind(kind, of, short, cx)));
        }
        let selection = view.read(cx).selection();
        let Some(node) = selection.node else {
            self.stop(cx);
            let several = selection.several;
            return all.children(several.map(|at| self.several(at, short, cx)));
        };
        self.follow(node, cx);
        let picked = view.read(cx).is_picked(node, cx);
        all.child(match short {
            true => self.short_entry(node, picked, cx),
            false => self.entry(node, picked, window, cx),
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext, size as window_size};

    use super::super::volume::Place;
    use super::super::volume::tests::{find, open, rows};
    use super::*;
    use crate::session::testing::Fake;

    type View = Entity<VolumeView>;

    fn wide(width: f32, cx: &mut VisualTestContext) {
        cx.simulate_resize(window_size(px(width), px(860.)));
        cx.run_until_parked();
    }

    /// The selection stays where it is for long enough.
    fn pause(fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(PAUSE);
        fake.run_jobs(cx);
    }

    /// The kinds that are drawn for the selected entry.
    fn counted(view: &View, cx: &VisualTestContext) -> Option<Vec<Part>> {
        view.read_with(cx, |v, cx| {
            let details = v.details().read(cx);
            let (node, parts) = details.kinds.as_ref()?;
            (Some(*node) == v.selection().node).then(|| parts.clone())
        })
    }

    fn waits(view: &View, cx: &VisualTestContext) -> bool {
        view.read_with(cx, |v, cx| v.details().read(cx).waiting.is_some())
    }

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        fake.run_jobs(cx);
    }

    #[gpui::test]
    fn details_follow_the_selection(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        wide(1360., cx);
        pause(&fake, cx);
        const MIB: u64 = 1 << 20;
        let docs = vec![
            (Some(FileKind::Other), 400 * MIB),
            (Some(FileKind::Document), 100 * MIB),
        ];
        assert_eq!(counted(&view, cx), Some(docs));
        let says = |name: &str, cx: &VisualTestContext| {
            let node = find(&view, name, cx);
            view.read_with(cx, |v, _| {
                let facts = facts(&v.scanned().result.tree, node);
                facts.into_iter().map(|f| f.1).collect::<Vec<_>>()
            })
        };
        assert_eq!(says("docs", cx), ["500.0 MiB", "500.0 MiB", "71.4%", "2"]);
        assert_eq!(says("note.txt", cx)[3], "Documents");
        let docs = find(&view, "docs", cx);
        let modified = view.read_with(cx, |v, _| modified(&v.scanned().result.tree, docs, |_| 60));
        assert_eq!(modified, "Last modified 2026-12-23 15:05");
        // There is nothing to count in a file.
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        assert!(counted(&view, cx).is_none() && !waits(&view, cx));
        cx.simulate_keystrokes("up enter down");
        pause(&fake, cx);
        assert_eq!(rows(&view, cx)[1], "*old");
        assert_eq!(counted(&view, cx).unwrap().len(), 1);
    }

    #[test]
    fn the_rest_is_in_a_tooltip_where_the_strip_is_short() {
        use space_hunter_core::tree::{NodeFlags, TreeBuilder};
        let name = |name: &str| name.encode_utf16().collect::<Vec<_>>();
        let mut b = TreeBuilder::new(0, &name("C:"));
        b.push_dir(1, 0, &name("locked"), 0, NodeFlags::ACCESS_DENIED);
        let tree = b.build();
        let locked = tree.children(tree.root()).next().unwrap();
        let says = more(&tree, locked);
        assert_eq!(says[0], "C:\\locked");
        assert_eq!(says[1..], [marks(NodeFlags::ACCESS_DENIED)[0].1]);
    }

    #[gpui::test]
    fn late_answer_is_dropped(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        wide(1360., cx);
        cx.executor().advance_clock(Duration::from_millis(100));
        fake.run_jobs(cx);
        // Still moving, so nothing is asked.
        assert!(waits(&view, cx) && counted(&view, cx).is_none());
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
        assert_eq!(fake.waiting_jobs(), 1);
        // On to another folder before the first one is counted.
        cx.simulate_keystrokes("right down down");
        cx.run_until_parked();
        assert_eq!(rows(&view, cx)[2], " *old");
        fake.run_jobs(cx);
        view.read_with(cx, |v, cx| assert!(v.details().read(cx).kinds.is_none()));
        pause(&fake, cx);
        assert_eq!(counted(&view, cx).unwrap()[0].0, Some(FileKind::Document));
    }

    #[gpui::test]
    fn buttons_do_what_the_menu_does(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        wide(1360., cx);
        let docs = find(&view, "docs", cx);
        let picked = |cx: &VisualTestContext| view.read_with(cx, |v, cx| v.is_picked(docs, cx));
        click("details-pick", &fake, cx);
        assert!(picked(cx));
        click("details-pick", &fake, cx);
        assert!(!picked(cx));
        click("details-explorer", &fake, cx);
        assert_eq!(fake.shown(), ["C:\\docs"]);
        click("details-copy", &fake, cx);
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some("C:\\docs"));
    }

    #[gpui::test]
    fn hidden_panel_asks_for_nothing(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        wide(1360., cx);
        assert!(waits(&view, cx));
        cx.simulate_keystrokes("ctrl-i");
        cx.run_until_parked();
        assert!(!waits(&view, cx));
        cx.simulate_keystrokes("down up");
        pause(&fake, cx);
        assert!(counted(&view, cx).is_none());
        cx.simulate_keystrokes("ctrl-i");
        cx.run_until_parked();
        assert!(waits(&view, cx));
        // "Clean up" has a panel of its own.
        view.update_in(cx, |v, window, cx| v.set_place(Place::Cleanup, window, cx));
        cx.run_until_parked();
        assert!(!waits(&view, cx));
        assert!(cx.debug_bounds("details").is_none());
    }

    #[gpui::test]
    fn ctrl_i_hides_and_shows(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        wide(1360., cx);
        let shown = |cx: &mut VisualTestContext| cx.debug_bounds("details").is_some();
        assert!(shown(cx));
        cx.simulate_keystrokes("ctrl-i");
        assert!(!shown(cx));
        click("details-toggle", &fake, cx);
        assert!(shown(cx));
        // The keyboard is not lost with the panel.
        let focus = view.read_with(cx, |v, cx| v.details().read(cx).focus.clone());
        cx.update(|window, cx| focus.focus(window, cx));
        cx.simulate_keystrokes("ctrl-i down");
        assert!(!shown(cx));
        assert_eq!(rows(&view, cx)[1], "*a");
    }

    #[gpui::test]
    fn small_window_starts_without_it(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for (width, height) in [(720., 480.), (819., 480.), (819., 619.)] {
            cx.simulate_resize(window_size(px(width), px(height)));
            cx.run_until_parked();
            assert!(cx.debug_bounds("details").is_none(), "{width}");
            // In the place of the treemap, and the other way round.
            cx.simulate_keystrokes("ctrl-i");
            assert!(cx.debug_bounds("treemap").is_none(), "{width}");
            let panel = cx.debug_bounds("details").expect("not opened");
            for button in ["details-pick", "details-explorer", "details-copy"] {
                let button = cx.debug_bounds(button).expect("no button");
                assert!(button.bottom() <= panel.bottom() && button.right() <= panel.right());
            }
            cx.simulate_keystrokes("ctrl-i");
            assert!(cx.debug_bounds("treemap").is_some(), "{width}");
        }
    }

    #[gpui::test]
    fn strip_is_below_the_table_and_the_treemap(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for (width, height) in [
            (720., 620.),
            (820., 480.),
            (959., 860.),
            (960., 860.),
            (1240., 860.),
            (3840., 2160.),
        ] {
            cx.simulate_resize(window_size(px(width), px(height)));
            cx.run_until_parked();
            let strip = cx.debug_bounds("details").expect("no strip");
            assert!(strip.right() <= px(width) && strip.bottom() <= px(height));
            for above in ["table", "treemap"] {
                let above = cx.debug_bounds(above).expect("not there");
                assert!(
                    above.bottom() <= strip.top(),
                    "{width}: {above:?} {strip:?}"
                );
            }
            for button in ["details-pick", "details-explorer", "details-copy"] {
                let button = cx.debug_bounds(button).expect("no button");
                assert!(button.bottom() <= strip.bottom() && button.right() <= strip.right());
            }
            // The path is for where there is room.
            assert_eq!(cx.debug_bounds("details-path").is_some(), width >= 960.);
            // Another entry must not move the treemap.
            cx.simulate_keystrokes("down");
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("details"), Some(strip), "{width}");
            cx.simulate_keystrokes("up");
        }
    }

    /// There is nothing to do with all files of a kind at once.
    #[gpui::test]
    fn strip_is_about_the_chosen_kind(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        wide(1360., cx);
        view.update_in(cx, |v, window, cx| v.set_by_kind(true, window, cx));
        fake.run_jobs(cx);
        let state = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let actions = cx.debug_bounds("details-pick").is_some();
            let chosen = view.read_with(cx, |v, cx| v.chosen_kind(cx));
            (chosen, actions)
        };
        assert_eq!(state(cx), (Some(FileKind::Other), false));
        cx.simulate_keystrokes("down");
        assert_eq!(state(cx), (Some(FileKind::Document), false));
        // The figures of the folder before are not those of the new one.
        let figures = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.debug_bounds("details-facts").is_some()
        };
        assert!(figures(cx));
        let folder = find(&view, "docs", cx);
        view.update(cx, |v, cx| v.enter(folder, cx));
        view.update_in(cx, |v, window, cx| v.set_by_kind(true, window, cx));
        assert!(!figures(cx));
        fake.run_jobs(cx);
        assert!(figures(cx));
        view.update(cx, |v, cx| v.go_up(cx));
        fake.run_jobs(cx);
        view.update_in(cx, |v, window, cx| v.set_by_kind(true, window, cx));
        assert_eq!(state(cx), (Some(FileKind::Document), false));
        // An entry of the treemap, as after a click there.
        let docs = find(&view, "docs", cx);
        view.update(cx, |v, cx| v.select(docs, cx));
        assert_eq!(state(cx), (Some(FileKind::Document), true));
        cx.simulate_keystrokes("up");
        assert_eq!(state(cx), (Some(FileKind::Other), false));
        view.update_in(cx, |v, window, cx| v.set_by_kind(false, window, cx));
        assert_eq!(state(cx), (None, true));
    }
}

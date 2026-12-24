//! What is known about the selected entry.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, FontWeight, Pixels, Role, Task, WeakEntity,
    Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::snapshot::ChangeState;
use space_hunter_core::tree::{NodeId, NodeKind, Tree};
use space_hunter_core::view::format::{count, date, display_name, percent, size};
use space_hunter_core::view::kinds::{FileKind, by_kind, kind_of};

use super::parts::{button, subheading, swatch, text};
use super::theme::{PART, SMALL, colour, palette, track};
use super::tree_table::{marks, name, share};
use super::volume::{BESIDE_FROM, VolumeView};
use crate::session::{Compared, Scanned, Session, Slot, UtcOffset};
use crate::strings;

/// Next to the table and the treemap.
pub const WIDTH: Pixels = px(280.);
/// In windows narrower than this it only takes the place of the treemap.
pub const EXTRA_FROM: Pixels = px(1240.);
/// The selection has to stay for this long before the kinds are counted.
const PAUSE: Duration = Duration::from_millis(150);
/// That many kinds are named; what is left is one more line.
const KINDS: usize = 4;
const LINE: Pixels = px(24.);
const BAR: Pixels = px(8.);

pub struct DetailsView {
    view: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    pub focus: FocusHandle,
    /// The entry that is shown, or was when the panel was last drawn.
    wanted: Option<NodeId>,
    /// Until the selection has stopped moving.
    waiting: Option<Task<()>>,
    /// What takes up most of this folder; `None` is for the rest.
    kinds: Option<(NodeId, Vec<Part>)>,
}

/// A kind of file, or all that are not named, and what it takes up.
type Part = (Option<FileKind>, u64);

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

/// What is known at once: a name and a value each.
fn facts(tree: &Tree, node: NodeId, utc_offset: UtcOffset) -> Vec<(&'static str, String)> {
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
    let time = tree.modified(node);
    facts.push((strings::MODIFIED, date(time, utc_offset(time))));
    facts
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

    /// The largest kinds as one bar, and by name. It is as high before they
    /// are counted.
    fn kinds(&self, node: NodeId, cx: &App) -> Div {
        let parts = match &self.kinds {
            Some((of, parts)) if *of == node => &parts[..],
            _ => &[],
        };
        let total: u64 = parts.iter().map(|p| p.1).sum();
        let paint = |kind: Option<FileKind>| match kind {
            Some(kind) => colour(palette(cx.theme().is_dark())[kind as usize]),
            None => cx.theme().muted_foreground,
        };
        let bar = div()
            .h(BAR)
            .flex()
            .gap(px(1.))
            .rounded(px(4.))
            .overflow_hidden()
            .bg(track(cx))
            .children(parts.iter().map(|&(kind, bytes)| {
                let share = bytes as f32 / total.max(1) as f32;
                div().h_full().w(relative(share)).bg(paint(kind))
            }));
        let lines = parts.iter().enumerate().map(|(i, &(kind, bytes))| {
            let name = kind.map_or(strings::REST, strings::kind);
            let square = swatch(paint(kind), cx).into_any_element();
            line(
                ("details-kind", i),
                Some(square),
                name,
                percent(bytes, total),
                cx,
            )
        });
        let lines = div()
            .min_h(LINE * (KINDS + 1) as f32)
            .flex()
            .flex_col()
            .children(lines);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subheading("details-kinds", strings::LARGEST_KINDS))
            .child(bar)
            .child(lines)
    }

    /// What the menu offers, by the same functions.
    fn buttons(&self, node: NodeId, picked: bool) -> [Button; 3] {
        let act = |act: fn(&mut VolumeView, NodeId, &mut Context<VolumeView>)| {
            let view = self.view.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |v, cx| act(v, node, cx));
            }
        };
        let pick = if picked {
            button("details-pick", strings::REMOVE_FROM_PLAN).on_click(act(VolumeView::unpick))
        } else {
            button("details-pick", strings::ADD_TO_PLAN).on_click(act(VolumeView::pick))
        };
        [
            pick.primary(),
            button("details-explorer", strings::SHOW_IN_EXPLORER)
                .icon(IconName::ExternalLink)
                .on_click(act(VolumeView::show_in_explorer)),
            button("details-copy", strings::COPY_PATH)
                .icon(IconName::Copy)
                .on_click(act(VolumeView::copy_path)),
        ]
    }
}

/// A name and a value, read out as one.
fn line(
    id: (&'static str, usize),
    before: Option<AnyElement>,
    name: &'static str,
    value: String,
    cx: &App,
) -> impl IntoElement + use<> {
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(format!("{name}, {value}"))
        .h(LINE)
        .flex()
        .items_center()
        .gap_2()
        .children(before)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(div().flex_none().child(value))
}

/// The whole path; a new line begins after a backslash.
fn path(tree: &Tree, node: NodeId, cx: &App) -> impl IntoElement + use<> {
    let path = display_name(&tree.path_utf16(node));
    let steps: Vec<String> = path.split_inclusive('\\').map(str::to_string).collect();
    div()
        .id("details-path")
        .debug_selector(|| "details-path".into())
        .role(Role::Label)
        .aria_value(path)
        .flex()
        .flex_wrap()
        .text_size(SMALL)
        .text_color(cx.theme().muted_foreground)
        // A longer name than fits is broken inside.
        .children(steps.into_iter().map(|step| div().max_w_full().child(step)))
}

impl Render for DetailsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = div()
            .debug_selector(|| "details".into())
            .size_full()
            .track_focus(&self.focus);
        let view = self.view.upgrade();
        let Some((view, node)) = view.and_then(|v| {
            let node = v.read(cx).selection().node?;
            Some((v, node))
        }) else {
            self.stop(cx);
            return all;
        };
        self.follow(node, cx);
        let picked = view.read(cx).is_picked(node, cx);
        let tree = &self.scanned.result.tree;
        let icon = match tree.kind(node) {
            NodeKind::Dir => IconName::Folder,
            NodeKind::File => IconName::File,
        };
        let title = div()
            .flex()
            .gap_2()
            .child(Icon::new(icon).flex_none().mt_1())
            .child(
                text("details-name", name(tree, node))
                    .flex_1()
                    .min_w_0()
                    .text_size(PART)
                    .font_weight(FontWeight::SEMIBOLD),
            );
        let facts = facts(tree, node, self.session.read(cx).utc_offset());
        let facts = facts.into_iter().enumerate();
        let facts = facts.map(|(i, (name, value))| {
            line(("details-fact", i), None, name, value, cx).into_any_element()
        });
        let mut said = marks(tree.flags(node));
        if picked {
            said.insert(0, strings::MARK_PICKED);
        }
        let said = said.into_iter().enumerate().map(|(i, (_, sentence))| {
            let icon = Icon::new(IconName::Info).small().flex_none().mt_1();
            let sentence = text(("details-mark", i), sentence).flex_1().min_w_0();
            div().flex().gap_2().child(icon).child(sentence)
        });
        let body =
            div()
                .id("details-body")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_4()
                .child(title)
                .child(div().flex().flex_col().children(facts))
                .children(self.grew(node, cx).map(|grew| {
                    text("details-grew", grew).debug_selector(|| "details-grew".into())
                }))
                .children(said)
                .child(path(tree, node, cx))
                .when(has_kinds(tree, node), |body| {
                    body.child(self.kinds(node, cx))
                });
        // Always in sight. In a low panel they stand beside the rest.
        let low = window.viewport_size().width < BESIDE_FROM;
        let buttons = self.buttons(node, picked);
        let buttons = div()
            .flex_none()
            .flex()
            .flex_col()
            .children(buttons.map(|b| if low { b.small() } else { b }));
        if low {
            return all.flex().gap_4().child(body).child(buttons.gap_1());
        }
        all.flex()
            .flex_col()
            .gap_4()
            .child(body)
            .child(buttons.gap_2())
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
                let facts = facts(&v.scanned().result.tree, node, |_| 60);
                facts.into_iter().map(|f| f.1).collect::<Vec<_>>()
            })
        };
        assert_eq!(
            says("docs", cx),
            ["500.0 MiB", "500.0 MiB", "71.4%", "2", "2026-12-23 15:05"]
        );
        assert_eq!(says("note.txt", cx)[3], "Documents");
        // There is nothing to count in a file.
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        assert!(counted(&view, cx).is_none() && !waits(&view, cx));
        cx.simulate_keystrokes("up enter down");
        pause(&fake, cx);
        assert_eq!(rows(&view, cx)[1], "*old");
        assert_eq!(counted(&view, cx).unwrap().len(), 1);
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
    fn narrow_window_starts_without_it(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for width in [720., 960., 1239.] {
            wide(width, cx);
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
        // Wide enough for both.
        wide(1240., cx);
        assert!(cx.debug_bounds("details").is_some() && cx.debug_bounds("treemap").is_some());
    }
}

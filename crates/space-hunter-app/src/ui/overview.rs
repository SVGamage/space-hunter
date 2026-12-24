//! The first page of a scanned Volume: what holds the space, what grew and
//! what can be freed.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, FontWeight, KeyDownEvent,
    Pixels, Role, ScrollHandle, SharedString, Stateful, WeakEntity, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{Freeable, RiskLevel};
use space_hunter_core::snapshot::{ChangeId, ChangeState, Comparison};
use space_hunter_core::tree::{NodeFlags, NodeId, NodeKind, Tree};
use space_hunter_core::view::format::{change, date, display_name, size};
use space_hunter_core::view::places::largest_places;

use super::details::EXTRA_FROM;
use super::growth::{GrowthView, grown};
use super::parts::{
    Fill, InSight, button, explained, figure_of, fill, raised, scrolling, space_bar, subheading,
    text,
};
use super::sidebar;
use super::theme::{
    FIGURE, PART, PartLook, SMALL, TITLE, free_look, part_look, track, unexplained,
};
use super::volume::{BESIDE_FROM, Place, VolumeView};
use crate::session::{Compared, Found, Looking, Scanned, Session};
use crate::strings;

/// Wider lines are hard to follow.
pub const WIDEST: Pixels = px(1480.);
/// A name and a size need this much of the bar.
const NAMED_FROM: Pixels = px(104.);
const ROW: Pixels = px(48.);
/// In windows lower than this the button would not be in sight beside the
/// lists.
const BESIDE_FROM_HEIGHT: Pixels = px(680.);
/// Folders at the top that get a part of their own in the bar.
const PARTS: usize = 4;
/// Kinds of Safe things that are named.
const NAMED_SAFE: usize = 4;

/// What a part of the bar stands for.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Part {
    Entry(NodeId),
    /// So many smaller ones.
    More(usize),
    Unaccounted,
    Free,
}

/// The whole Volume, from left to right.
fn parts(tree: &Tree, unaccounted: u64, total: u64) -> Vec<(Part, u64)> {
    let size = |n: NodeId| tree.sizes(n).allocated;
    // No folder counts a further link of a file.
    let counts = |&n: &NodeId| size(n) > 0 && !tree.flags(n).contains(NodeFlags::EXTRA_LINK);
    let mut entries: Vec<NodeId> = tree.children(tree.root()).filter(counts).collect();
    entries.sort_by_key(|&n| std::cmp::Reverse(size(n)));
    // "1 more" says less than its name.
    let named = if entries.len() == PARTS + 1 {
        PARTS + 1
    } else {
        PARTS.min(entries.len())
    };
    let files = size(tree.root());
    let mut parts: Vec<(Part, u64)> = entries[..named]
        .iter()
        .map(|&n| (Part::Entry(n), size(n)))
        .collect();
    let rest = files - parts.iter().map(|p| p.1).sum::<u64>();
    parts.push((Part::More(entries.len() - named), rest));
    parts.push((Part::Unaccounted, unaccounted));
    // As of the Scan, or the bar would not add up.
    let used = files.saturating_add(unaccounted);
    parts.push((Part::Free, total.saturating_sub(used)));
    parts.retain(|p| p.1 > 0);
    parts
}

/// One line of the two lists.
struct Line {
    id: SharedString,
    kind: NodeKind,
    name: String,
    /// The folder it is in.
    of: String,
    figure: String,
    note: Option<&'static str>,
    goal: Goal,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Goal {
    File(NodeId),
    Place(Place),
}

/// The changes to name, of which comparison, and how many.
struct Main {
    of: Arc<Comparison>,
    ways: Vec<Vec<ChangeId>>,
}

pub struct OverviewView {
    page: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    places: Vec<NodeId>,
    parts: Vec<(Part, u64)>,
    /// Of the parts of the bar.
    handles: Vec<FocusHandle>,
    changes: Option<Main>,
    /// The explanation of Unaccounted Space is open.
    explains: bool,
    scroll: ScrollHandle,
    /// Has the keyboard until the user goes on.
    focus: FocusHandle,
}

/// The most lines a list can have.
const MOST_LINES: usize = 5;

impl OverviewView {
    pub fn new(
        page: WeakEntity<VolumeView>,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        cx: &mut Context<Self>,
    ) -> Self {
        let r = &scanned.result;
        let parts = parts(&r.tree, r.unaccounted, scanned.volume.total_bytes);
        cx.observe(&session, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        OverviewView {
            page,
            session,
            places: largest_places(&r.tree, MOST_LINES),
            handles: parts.iter().map(|_| cx.focus_handle()).collect(),
            parts,
            scanned,
            changes: None,
            explains: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    fn root(&self) -> &str {
        &self.scanned.volume.root
    }

    fn tree(&self) -> &Tree {
        &self.scanned.result.tree
    }

    /// Picks the changes to name once there is a new comparison.
    pub fn follow(&mut self, cx: &App) {
        let growth = self.session.read(cx).growth(self.root());
        let Some(Compared::Done(c)) = growth.map(|g| &g.compared) else {
            self.changes = None;
            return;
        };
        if !self.changes.as_ref().is_some_and(|m| Arc::ptr_eq(&m.of, c)) {
            self.changes = Some(Main {
                of: c.clone(),
                ways: c.main_changes(MOST_LINES),
            });
        }
    }

    /// Goes to another page of the Volume.
    fn go(&self, goal: Goal, window: &mut Window, cx: &mut App) {
        let page = self.page.clone();
        // The page may be what is being updated right now.
        window.defer(cx, move |window, cx| {
            // It fails when the page is closed.
            let _ = page.update(cx, |page, cx| match goal {
                Goal::File(node) => page.show_in_files(node, window, cx),
                Goal::Place(place) => page.set_place(place, window, cx),
            });
        });
    }

    fn part_name(&self, part: Part) -> String {
        match part {
            Part::Entry(node) => display_name(self.tree().name_utf16(node)),
            Part::More(n) => strings::more(n),
            Part::Unaccounted => strings::UNACCOUNTED_SPACE.into(),
            Part::Free => strings::FREE.into(),
        }
    }

    fn part_look(i: usize, part: Part, cx: &App) -> PartLook {
        match part {
            Part::Entry(_) | Part::More(_) => part_look(i, cx),
            Part::Unaccounted => unexplained(cx),
            Part::Free => free_look(cx),
        }
    }

    /// Left and right go from part to part.
    fn bar_key(&mut self, key: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let right = match key.keystroke.key.as_str() {
            "right" => true,
            "left" => false,
            _ => return,
        };
        let Some(at) = self.handles.iter().position(|h| h.is_focused(window)) else {
            return;
        };
        let to = if right { at + 1 } else { at.wrapping_sub(1) };
        // The last one is what is free. There is nothing to go to.
        let free = self.parts.get(to).is_none_or(|p| p.0 == Part::Free);
        if let Some(handle) = self.handles.get(to).filter(|_| !free) {
            handle.focus(window, cx);
        }
        cx.stop_propagation();
    }

    fn on_part(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        match part {
            Part::Entry(node) => self.go(Goal::File(node), window, cx),
            Part::More(_) => self.go(Goal::Place(Place::Files), window, cx),
            Part::Unaccounted => {
                self.explains = self.is_much_unaccounted();
                cx.notify();
            }
            Part::Free => {}
        }
    }

    /// A little is always left over.
    fn is_much_unaccounted(&self) -> bool {
        self.scanned.result.unaccounted > self.scanned.volume.used_bytes() / 100
    }

    /// How much is used, the bar with what it is, and what is too narrow
    /// there to be named.
    fn space(&self, width: Pixels, short: bool, cx: &mut Context<Self>) -> Div {
        let volume = &self.scanned.volume;
        // What is free now, not what was when the Volume was scanned.
        let now = self.session.read(cx).volume(self.root()).unwrap_or(volume);
        let (used, free, total) = (now.used_bytes(), now.free_bytes, now.total_bytes);
        let full = strings::is_full(used as f32 / total.max(1) as f32);
        let theme = cx.theme();
        let full_colour = match fill(used, total) {
            Fill::Normal => theme.muted_foreground,
            Fill::High => theme.warning,
            Fill::AlmostFull => theme.danger,
        };
        let line = div()
            .flex()
            .items_baseline()
            .gap_3()
            .child(
                text("used", strings::used_of(used, total))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(text("full", full).text_color(full_colour))
            .child(
                text("free", strings::is_free(free))
                    .debug_selector(|| "free".into())
                    .font_weight(FontWeight::SEMIBOLD),
            );
        let whole: u64 = self.parts.iter().map(|p| p.1).sum();
        let share = |bytes: u64| (bytes as f64 / whole.max(1) as f64) as f32;
        let named = |bytes: u64| !short && width * share(bytes) >= NAMED_FROM;
        let bar = self.parts.iter().enumerate().map(|(i, &(part, bytes))| {
            let element = self.bar_part(i, part, bytes, named(bytes), cx);
            (share(bytes), element)
        });
        let bar = space_bar(px(if short { 32. } else { 60. }), bar.collect(), cx);
        let legend = self.parts.iter().enumerate();
        let legend = legend.filter(|(_, (part, bytes))| {
            *part == Part::Unaccounted || (*part != Part::Free && !named(*bytes))
        });
        let legend: Vec<AnyElement> = legend
            .map(|(i, &(part, bytes))| self.legend(i, part, bytes, cx))
            .collect();
        let handler = cx.listener(Self::bar_key);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(line)
            .child(div().on_key_down(handler).child(bar))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_4()
                    .min_h(px(24.))
                    .text_size(SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .children(legend),
            )
    }

    fn bar_part(
        &self,
        i: usize,
        part: Part,
        bytes: u64,
        named: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id: SharedString = match part {
            Part::Entry(_) | Part::More(_) => format!("bar-{i}").into(),
            Part::Unaccounted => "bar-unaccounted".into(),
            Part::Free => "bar-free".into(),
        };
        let (name_of_part, selector) = (self.part_name(part), id.to_string());
        // What is free now, as in the line above the bar.
        let session = self.session.read(cx);
        let bytes = match session.volume(self.root()) {
            Some(now) if part == Part::Free => now.free_bytes,
            _ => bytes,
        };
        let says: SharedString = strings::say(&name_of_part, &size(bytes)).into();
        let look = Self::part_look(i, part, cx);
        let ring = cx.theme().ring;
        let written = named && !matches!(part, Part::Unaccounted);
        let leads = part != Part::Free && (part != Part::Unaccounted || self.is_much_unaccounted());
        let tip = says.clone();
        let element = div()
            .id(id)
            .debug_selector(move || selector)
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .overflow_hidden()
            .bg(look.back)
            .text_color(look.ink)
            .border_2()
            .border_color(look.line)
            .aria_label(says)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .when(written, |e| {
                let name = div().truncate().font_weight(FontWeight::SEMIBOLD);
                e.px_2()
                    .child(name.child(name_of_part))
                    .child(div().truncate().text_size(SMALL).child(size(bytes)))
            });
        if !leads {
            return element.role(Role::Label).into_any_element();
        }
        element
            .role(Role::Button)
            .track_focus(&self.handles[i])
            .tab_index(0)
            .focus_visible(|s| s.border_color(ring))
            .hover(|s| s.opacity(0.85))
            .on_click(cx.listener(move |this, _, window, cx| this.on_part(part, window, cx)))
            .into_any_element()
    }

    /// Next to the square: what it is, and how much.
    fn legend(&self, i: usize, part: Part, bytes: u64, cx: &mut Context<Self>) -> AnyElement {
        let look = Self::part_look(i, part, cx);
        let square = div()
            .size(px(12.))
            .flex_none()
            .rounded(px(3.))
            .border_1()
            .border_color(look.line)
            .bg(look.back);
        let says = if part == Part::Unaccounted {
            strings::unaccounted(bytes)
        } else {
            format!("{} {}", self.part_name(part), size(bytes))
        };
        let item = div().flex().items_center().gap_1().child(square);
        if part != Part::Unaccounted || !self.is_much_unaccounted() {
            return item
                .child(text(("legend", i), says).max_w(px(260.)).truncate())
                .into_any_element();
        }
        let page = self.page.clone();
        let lines = move |cx: &App| {
            let lines = page.read_with(cx, |page, cx| page.about_unaccounted(cx));
            lines.unwrap_or_default()
        };
        let view = cx.weak_entity();
        let why = explained("why", "unaccounted", says, lines)
            .open(self.explains)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = view.update(cx, |v, cx| {
                    v.explains = open;
                    cx.notify();
                });
            });
        item.child(why).into_any_element()
    }

    fn place_lines(&self, most: usize) -> Vec<Line> {
        let tree = self.tree();
        let places = self.places.iter().take(most).enumerate();
        places
            .map(|(i, &node)| Line {
                id: format!("place-{i}").into(),
                kind: tree.kind(node),
                name: display_name(tree.name_utf16(node)),
                of: tree
                    .parent(node)
                    .map(|p| folder(display_name(&tree.path_utf16(p))))
                    .unwrap_or_default(),
                figure: size(tree.sizes(node).allocated),
                note: None,
                goal: Goal::File(node),
            })
            .collect()
    }

    fn change_lines(&self, most: usize) -> Vec<Line> {
        let Some(Main { of, ways }) = &self.changes else {
            return Vec::new();
        };
        let line = |(i, way): (usize, &Vec<ChangeId>)| {
            let (last, above) = way.split_last()?;
            let c = of.get(*last);
            let names: Vec<String> = above.iter().map(|&n| display_name(of.name(n))).collect();
            Some(Line {
                id: format!("grew-{i}").into(),
                kind: c.kind,
                name: display_name(of.name(*last)),
                of: folder(names.join("\\")),
                figure: change(c.change),
                note: match c.state {
                    ChangeState::New => Some(strings::NOTE_NEW),
                    ChangeState::Gone => Some(strings::NOTE_GONE),
                    ChangeState::Changed
                    | ChangeState::NewOrWasSmall
                    | ChangeState::LinkMoved
                    | ChangeState::NotCompared => None,
                },
                // What is gone can only be seen in the comparison.
                goal: c.node.map_or(Goal::Place(Place::Growth), Goal::File),
            })
        };
        ways.iter()
            .take(most)
            .enumerate()
            .filter_map(line)
            .collect()
    }

    fn line(&self, line: Line, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, ring) = (theme.muted_foreground, theme.ring);
        let (hover, on_hover) = (theme.accent, theme.accent_foreground);
        let icon = match line.kind {
            NodeKind::Dir => IconName::Folder,
            NodeKind::File => IconName::File,
        };
        let says = strings::line_in_list(&line.name, &line.figure, line.note, &line.of);
        let (goal, selector) = (line.goal, line.id.to_string());
        let two = || div().flex().flex_col();
        let row = div()
            .id(line.id.clone())
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(says)
            .h(ROW)
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .tab_index(0)
            .focus_visible(|s| s.border_color(ring))
            .hover(|s| s.bg(hover).text_color(on_hover))
            .on_click(cx.listener(move |this, _, window, cx| this.go(goal, window, cx)))
            .child(Icon::new(icon).small().flex_none().text_color(muted))
            .child(
                two()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(line.name))
                    .child(small(line.of, cx).truncate()),
            )
            .child(
                two()
                    .flex_none()
                    .items_end()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(line.figure))
                    .children(line.note.map(|note| small(note, cx))),
            );
        InSight::new(
            ElementId::Name(format!("see-{}", line.id).into()),
            &self.scroll,
            row,
        )
    }

    /// A list under its title. Its height stays, whatever is in it.
    fn list(
        &self,
        id: &'static str,
        (title, about): (SharedString, String),
        most: usize,
        lines: Result<Vec<Line>, Instead>,
        all: (&'static str, &'static str, Place),
        cx: &mut Context<Self>,
    ) -> Div {
        let lines: Vec<AnyElement> = match lines {
            Ok(lines) => lines
                .into_iter()
                .map(|line| self.line(line, cx).into_any_element())
                .collect(),
            Err(Instead::Waiting) => (0..most).map(|_| waiting_line(cx)).collect(),
            Err(Instead::Says(why)) => vec![
                text(ElementId::Name(format!("{id}-says").into()), why)
                    .debug_selector(move || format!("{id}-says"))
                    .p_2()
                    .into_any_element(),
            ],
        };
        let (selector, label, place) = all;
        let go = cx.listener(move |this, _, window, cx| {
            this.go(Goal::Place(place), window, cx);
        });
        let all = button(selector, label)
            .link()
            .child(Icon::new(IconName::ArrowRight).small())
            .on_click(go);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .pb_1()
                    .child(
                        div()
                            .id(id)
                            .debug_selector(move || id.into())
                            .role(Role::Heading)
                            .aria_label(title.clone())
                            .text_size(PART)
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(small(about, cx).truncate()),
            )
            .child(
                div()
                    .min_h(ROW * most as f32)
                    .flex()
                    .flex_col()
                    .children(lines),
            )
            .child(InSight::new(
                selector,
                &self.scroll,
                div().flex().child(all),
            ))
    }

    fn most(&self, lines: usize, cx: &mut Context<Self>) -> Div {
        let found = self.place_lines(lines);
        let found = if found.is_empty() {
            Err(Instead::Says(strings::EMPTY_VOLUME.into()))
        } else {
            Ok(found)
        };
        self.list(
            "most",
            (strings::TAKES_MOST.into(), strings::ABOUT_MOST.into()),
            lines,
            found,
            ("all-files", strings::ALL_FILES, Place::Files),
            cx,
        )
    }

    fn grew(&self, lines: usize, cx: &mut Context<Self>) -> Div {
        let session = self.session.read(cx);
        let growth = session.growth(self.root()).cloned().unwrap_or_default();
        let title = match (&growth.compared, growth.before()) {
            (Compared::Done(_), Some(before)) => {
                let offset = session.utc_offset()(before.taken);
                let since = strings::since(
                    &date(before.taken, offset),
                    &strings::in_time(self.scanned.taken - before.taken),
                );
                (strings::grew(grown(&self.scanned, before)).into(), since)
            }
            _ => (strings::PLACE_GROWTH.into(), strings::ABOUT_GROWTH.into()),
        };
        let found = self.change_lines(lines);
        let found = match (GrowthView::says(&growth), &growth.compared) {
            (_, Compared::NotYet | Compared::Running) => Err(Instead::Waiting),
            (Some(why), _) => Err(Instead::Says(why)),
            (None, _) if found.is_empty() => Err(Instead::Says(strings::ONLY_SMALL_CHANGES.into())),
            (None, _) => Ok(found),
        };
        self.list(
            "grew",
            title,
            lines,
            found,
            ("all-changes", strings::ALL_CHANGES, Place::Growth),
            cx,
        )
    }

    fn choose(&self, accent: bool, cx: &mut Context<Self>) -> Button {
        let go = cx.listener(|this, _, window, cx| {
            this.go(Goal::Place(Place::Cleanup), window, cx);
        });
        let choose = button("choose", strings::CHOOSE);
        choose.when(accent, |b| b.primary()).on_click(go)
    }

    fn freeable(&self, cx: &mut Context<Self>) -> Freeing {
        let session = self.session.read(cx);
        let cleanup = session.cleanup(self.root());
        let mut freeing = Freeing::default();
        let says = |line: Stateful<Div>| line.into_any_element();
        if session.is_out_of_date(self.root()) {
            let line = text("freeable-says", strings::SCAN_TO_KNOW);
            freeing.says.push(says(line));
            return freeing;
        }
        let found = match cleanup.map(|c| &c.looking) {
            Some(Looking::Done(found)) => found.clone(),
            Some(Looking::Failed(why)) => {
                let line = text("freeable-says", why.clone()).text_color(cx.theme().danger);
                let again = cx.listener(|this, _, _, cx| {
                    this.session
                        .update(cx, |s, cx| s.open_overview(&this.scanned, cx));
                });
                freeing.says.push(says(line));
                freeing.act = Some(button("find-again", strings::TRY_AGAIN).on_click(again));
                return freeing;
            }
            Some(Looking::NotYet | Looking::Running) | None => {
                let bar = Skeleton::new().h(px(28.)).w(px(140.)).rounded(px(4.));
                freeing.says.push(bar.into_any_element());
                freeing.says.push(says(text("finding", strings::FINDING)));
                return freeing;
            }
        };
        let sum = found.freeable;
        let any = sum.safe > 0 || sum.review > 0 || sum.unknown > 0;
        let muted = cx.theme().muted_foreground;
        if sum.safe > 0 {
            freeing.safe = Some(size(sum.safe));
            let about = text("about-safe", strings::ABOUT_SAFE).text_color(muted);
            freeing.says.push(says(about));
        } else {
            let line = if any {
                strings::NOTHING_SAFE
            } else {
                strings::NOTHING_TO_CLEAN
            };
            freeing.says.push(says(text("freeable-says", line)));
        }
        let (review, unknown) = besides(sum);
        if let Some(line) = review {
            let line = text("after-a-look", line).debug_selector(|| "after-a-look".into());
            freeing.says.push(says(line));
        }
        if let Some(line) = unknown {
            freeing
                .says
                .push(says(text("unknown", line).text_color(muted)));
        }
        freeing.act = Some(self.choose(any, cx));
        freeing.kinds = safe_kinds(&found, cx);
        freeing
    }

    /// At the side of the lists, or above them where there is no room.
    fn freeable_panel(&self, beside: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let freeing = self.freeable(cx);
        let title = match freeing.safe {
            Some(safe) => {
                let size = if beside { FIGURE } else { TITLE };
                let figure = figure_of(size, strings::CAN_BE_FREED, safe, cx);
                figure.text_color(cx.theme().success)
            }
            None => subheading("freeable-title", strings::CAN_BE_FREED),
        };
        let chosen = self.session.read(cx).chosen_count(self.root());
        let hint = match chosen {
            0 => strings::NOTHING_TICKED.into(),
            n => strings::chosen(n),
        };
        let muted = cx.theme().muted_foreground;
        let hint = text("chosen", hint).text_size(SMALL).text_color(muted);
        let hint = freeing.act.is_some().then_some(hint);
        let act = freeing.act;
        let act = act.map(|act| InSight::new("see-act", &self.scroll, act));
        let panel = raised(cx)
            .id("freeable")
            .debug_selector(|| "freeable".into());
        if !beside {
            let says = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .text_size(SMALL)
                .children(freeing.says);
            let act = div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .gap_1()
                .children(act)
                .children(hint);
            // As high as it gets, so that nothing below it moves.
            return panel
                .h(px(116.))
                .flex()
                .items_center()
                .gap_6()
                .px_4()
                .child(title.flex_none())
                .child(says)
                .child(act);
        }
        panel
            .w(px(332.))
            .min_h(ROW * (MOST_LINES + 2) as f32)
            .p_5()
            .flex()
            .flex_col()
            .gap_2()
            .child(title)
            .children(freeing.says)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .py_2()
                    .children(freeing.kinds),
            )
            .child(div().flex_1())
            .children(act)
            .children(hint)
    }
}

/// What can be freed, as far as that is known.
#[derive(Default)]
struct Freeing {
    /// How much of it is Safe.
    safe: Option<String>,
    says: Vec<AnyElement>,
    act: Option<Button>,
    /// The kinds of what is Safe.
    kinds: Vec<Stateful<Div>>,
}

/// What there is besides the headline: what needs a look, and what has no
/// size yet.
fn besides(sum: Freeable) -> (Option<String>, Option<String>) {
    let review = (sum.review > 0).then(|| strings::after_a_look(&size(sum.review)));
    let unknown = (sum.unknown > 0).then(|| strings::sizes_unknown(sum.unknown));
    (review, unknown)
}

/// Why there are no lines.
enum Instead {
    Waiting,
    Says(String),
}

/// `C:` alone would be the drive, not a folder of it.
fn folder(path: String) -> String {
    if path.ends_with(':') {
        path + "\\"
    } else {
        path
    }
}

fn small(what: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(SMALL)
        .text_color(cx.theme().muted_foreground)
        .child(what.into())
}

fn waiting_line(cx: &App) -> AnyElement {
    let bar = |width: f32| {
        div()
            .h(px(10.))
            .w(relative(width))
            .rounded(px(3.))
            .bg(track(cx))
    };
    div()
        .h(ROW)
        .px_2()
        .flex()
        .flex_col()
        .justify_center()
        .gap_2()
        .child(bar(0.45))
        .child(bar(0.7))
        .into_any_element()
}

/// The largest kinds of what is Safe, and the rest in one line.
fn safe_kinds(found: &Found, cx: &App) -> Vec<Stateful<Div>> {
    let safe = found.findings.iter().filter(|f| f.risk == RiskLevel::Safe);
    let known = safe.filter_map(|f| Some((&f.name, f.estimate?.allocated)));
    let mut kinds: Vec<_> = known.filter(|k| k.1 > 0).collect();
    kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
    let row = |name: String, bytes: u64| {
        let says = strings::say(&name, &size(bytes));
        div()
            .id(SharedString::from(format!("safe-{name}")))
            .role(Role::Label)
            .aria_value(says)
            .flex()
            .gap_3()
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(size(bytes)))
    };
    let shown = &kinds[..kinds.len().min(NAMED_SAFE)];
    let mut rows: Vec<_> = shown
        .iter()
        .map(|(name, bytes)| row((*name).clone(), *bytes))
        .collect();
    let more = kinds.len() - shown.len();
    if more > 0 {
        let named: u64 = shown.iter().map(|k| k.1).sum();
        // Two of them may have found the same.
        let rest = found.freeable.safe.saturating_sub(named);
        let muted = cx.theme().muted_foreground;
        rows.push(row(strings::more(more), rest).text_color(muted));
    }
    rows
}

impl Render for OverviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let seen = window.viewport_size();
        // Between the sidebar and the edge, less what the page keeps free.
        let width = (seen.width - sidebar::width(window) - px(32.)).min(WIDEST);
        let beside = seen.width >= EXTRA_FROM && seen.height >= BESIDE_FROM_HEIGHT;
        let lines = if seen.width >= BESIDE_FROM {
            MOST_LINES
        } else {
            3
        };
        let short = seen.width < BESIDE_FROM || seen.height < px(560.);
        let lists = div()
            .flex()
            .items_start()
            .gap_6()
            .child(self.most(lines, cx))
            .child(self.grew(lines, cx));
        let panel = self.freeable_panel(beside, cx);
        let page = div()
            .flex()
            .flex_col()
            .gap_4()
            .pb_4()
            .child(self.space(width, short, cx));
        let page = if beside {
            page.child(lists.child(panel))
        } else {
            page.child(panel).child(lists)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .child(scrolling("overview", &self.scroll, page))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::volume::VolumeEntry;

    use super::super::volume::tests::first;
    use super::*;
    use crate::session::testing::{Fake, cleanable, numbered, tree_of, tree_of_files};

    const C: &str = "C:\\";
    const DAY: i64 = 24 * 60 * 60 * 10_000_000;

    fn fake() -> Fake {
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(numbered(C)));
        fake.set_tree(cleanable);
        fake
    }

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn is_there(selector: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(selector).is_some()
    }

    fn wide(cx: &mut VisualTestContext) {
        cx.simulate_resize(gpui::size(px(1360.), px(900.)));
        cx.run_until_parked();
    }

    fn overview(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Entity<OverviewView> {
        view.read_with(cx, |v, _| v.overview().clone())
    }

    #[gpui::test]
    fn overview_is_the_first_page_after_a_scan(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Overview));
        wide(cx);
        for what in ["bar-0", "bar-free", "place-0", "grew", "freeable", "choose"] {
            assert!(is_there(what, cx), "{what}");
        }
        let lines = overview(&view, cx).read_with(cx, |o, _| o.place_lines(MOST_LINES));
        assert!(lines.iter().all(|l| l.name != "Users" && l.name != "me"));
        assert_eq!((&*lines[0].name, &*lines[0].figure), ("stuff", "110.0 MiB"));
    }

    #[gpui::test]
    fn headline_counts_safe_only(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = first(&fake, cx);
        let found = view.read_with(&cx, |v, cx| {
            match &v.session().read(cx).cleanup(C).unwrap().looking {
                Looking::Done(found) => found.clone(),
                _ => panic!("not found"),
            }
        });
        let sum = |risk| -> u64 {
            let of = found.findings.iter().filter(|f| f.risk == risk);
            of.filter_map(|f| f.estimate).map(|e| e.allocated).sum()
        };
        assert!(sum(RiskLevel::Safe) > 0 && sum(RiskLevel::Review) > 0);
        assert_eq!(found.freeable.safe, sum(RiskLevel::Safe));
        assert_eq!(found.freeable.review, sum(RiskLevel::Review));
        assert!(is_there("figure", &mut cx) && is_there("after-a-look", &mut cx));
    }

    #[test]
    fn unknown_estimates_are_named() {
        let sum = |review, unknown| Freeable {
            safe: 7 << 30,
            review,
            unknown,
        };
        assert_eq!(besides(sum(0, 0)), (None, None));
        let (review, unknown) = besides(sum(2 << 30, 3));
        assert!(review.unwrap().starts_with("2.0 GiB more"));
        assert_eq!(unknown.unwrap(), "The sizes of 3 more are not known.");
    }

    #[gpui::test]
    fn nothing_is_ticked_by_the_overview(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        wide(cx);
        let session = view.read_with(cx, |v, _| v.session().clone());
        let chosen = |cx: &VisualTestContext| {
            session.read_with(cx, |s, _| {
                assert!(s.cleanup(C).is_none_or(|c| c.planned.is_none()));
                s.chosen_count(C)
            })
        };
        assert_eq!(chosen(cx), 0);
        click("choose", &fake, cx);
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Cleanup));
        session.read_with(cx, |s, _| assert_eq!(s.chosen_count(C), 0));
        assert!(fake.runs().is_empty() && fake.reverts().is_empty());
    }

    #[gpui::test]
    fn a_place_opens_in_files(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        wide(cx);
        for (what, n) in [("place-1", Some(1)), ("bar-0", None)] {
            view.update_in(cx, |v, window, cx| {
                v.set_place(Place::Overview, window, cx);
            });
            let wanted = overview(&view, cx).read_with(cx, |o, _| match n {
                Some(n) => o.places[n],
                None => match o.parts[0].0 {
                    Part::Entry(node) => node,
                    part => panic!("{part:?}"),
                },
            });
            click(what, &fake, cx);
            view.read_with(cx, |v, _| {
                assert_eq!(v.place(), Place::Files, "{what}");
                assert_eq!(v.selection().node, Some(wanted), "{what}");
            });
        }
    }

    #[gpui::test]
    fn keys_go_along_the_bar(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        wide(cx);
        let overview = overview(&view, cx);
        overview.update_in(cx, |o, window, cx| o.handles[0].focus(window, cx));
        cx.simulate_keystrokes("right");
        overview.update_in(cx, |o, window, _| assert!(o.handles[1].is_focused(window)));
        cx.simulate_keystrokes("left left");
        overview.update_in(cx, |o, window, _| assert!(o.handles[0].is_focused(window)));
    }

    #[gpui::test]
    fn first_scan_has_no_growth(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = first(&fake, cx);
        assert!(is_there("grew-says", &mut cx) && !is_there("grew-0", &mut cx));
        let session = view.read_with(&cx, |v, _| v.session().clone());
        session.read_with(&cx, |s, _| {
            let says = GrowthView::says(s.growth(C).unwrap());
            assert_eq!(says.as_deref(), Some(strings::FIRST_SNAPSHOT));
        });
    }

    #[gpui::test]
    fn what_grew_is_named_with_its_folder(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -3 * DAY, |root| {
            tree_of_files(root, &[(r"stuff\kept\two", 60), (r"Windows\gone", 9)])
        });
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        wide(cx);
        let lines = overview(&view, cx).read_with(cx, |o, _| o.change_lines(MOST_LINES));
        let gone = lines.iter().find(|l| l.name == "gone").expect("not named");
        assert_eq!(
            (gone.of.as_str(), gone.goal),
            ("C:\\Windows", Goal::Place(Place::Growth))
        );
        assert_eq!(gone.note, Some(strings::NOTE_GONE));
        assert!(gone.figure.starts_with('\u{2212}'));
        assert!(lines[0].figure.starts_with('+'));
        click("grew-0", &fake, cx);
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Files));
    }

    #[gpui::test]
    fn each_state_offers_one_way_on(cx: &mut TestAppContext) {
        let fake = fake();
        fake.fail("setup");
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        wide(cx);
        assert!(is_there("find-again", cx) && !is_there("choose", cx));
        // Nothing can be cleaned once a cleanup has made it out of date.
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.update(cx, |s, cx| s.make_out_of_date(C, cx));
        assert!(is_there("old", cx) && is_there("again-C:\\", cx));
        assert!(!is_there("find-again", cx) && !is_there("choose", cx));
    }

    #[gpui::test]
    fn an_empty_volume_says_so(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(|root| tree_of_files(root, &[]));
        let (_, mut cx) = first(&fake, cx);
        assert!(is_there("most-says", &mut cx) && is_there("choose", &mut cx));
        assert!(!is_there("figure", &mut cx));
    }

    #[gpui::test]
    fn rows_do_not_move_when_answers_arrive(cx: &mut TestAppContext) {
        for (width, height) in [(1360., 900.), (900., 700.), (720., 480.)] {
            let fake = fake();
            let (_, cx) = &mut first(&fake, cx);
            cx.simulate_resize(gpui::size(px(width), px(height)));
            let places = |cx: &mut VisualTestContext| {
                cx.run_until_parked();
                let all = ["bar-0", "place-0", "grew", "freeable", "all-files"];
                all.map(|what| cx.debug_bounds(what).expect(what).origin)
            };
            // A new Scan, and nothing but that.
            click("again-C:\\", &fake, cx);
            let after = places(cx);
            let again = cx.debug_bounds("again-C:\\").unwrap().center();
            cx.simulate_click(again, Modifiers::default());
            let release = fake.hold_jobs("Find", cx);
            assert!(!is_there("choose", cx));
            let before = places(cx);
            release();
            fake.run_jobs(cx);
            assert!(is_there("choose", cx));
            assert_eq!(before, after, "{width}");
            assert_eq!(places(cx), after, "{width}");
        }
    }

    #[test]
    fn parts_fill_the_bar() {
        for more in [0, 1, 2, 3, 400] {
            let tree = tree_of(C, more);
            let files = tree.sizes(tree.root()).allocated;
            for (unaccounted, total) in [(0, files), (5 << 20, files * 3), (9, files / 2)] {
                let parts = parts(&tree, unaccounted, total);
                let sum: u64 = parts.iter().map(|p| p.1).sum();
                assert_eq!(sum, total.max(files + unaccounted), "{more}");
                assert!(parts.iter().all(|p| p.1 > 0 && p.0 != Part::More(1)));
                assert!(parts.len() <= PARTS + 4);
            }
        }
    }
}

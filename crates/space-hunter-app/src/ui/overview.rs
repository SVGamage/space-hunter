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
    Fill, InSight, amount, blue_card, button, card, fill, fill_colour, on_blue_card, part_swatch,
    scrolling, subheading, text,
};
use super::ring::ring;
use super::theme::{
    FIGURE, HEADLINE, LOW_FIGURE, NOTE, PART, PART_CORNER, PartLook, SMALL, part_look, track,
    unexplained,
};
use super::volume::{BESIDE_FROM, Place, VolumeView};
use super::{LEFT, RIGHT};
use crate::session::{Compared, Found, Looking, Scanned, Session};
use crate::strings;

/// Wider lines are hard to follow.
pub const WIDEST: Pixels = px(1480.);
/// Between cards.
const BETWEEN: Pixels = px(12.);
/// Folders at the top that get a part of their own in the ring.
const PARTS: usize = 4;
/// Kinds of Safe things that are named.
const NAMED_SAFE: usize = 4;
/// From here on the list beside the ring has room for bars, and for longer
/// ones.
const BARS_FROM: Pixels = px(300.);
const LONG_BARS_FROM: Pixels = px(390.);

/// How large things are, in a large window and in a small one.
struct Shape {
    roomy: bool,
    /// The ring: how large, and how thick.
    ring: (Pixels, Pixels),
    /// The figures in it and on the card beside it.
    figure: Pixels,
    /// Inside the cards.
    pad: Pixels,
    /// The upper cards are at least this high, so that nothing below them
    /// moves when it is known what can be freed.
    height: Pixels,
    /// The card with what can be freed.
    freeable: Pixels,
    /// A line of the list beside the ring.
    part: Pixels,
    /// A line of the lists below.
    row: Pixels,
    /// The bars beside the ring, if there is room for them.
    bar: Option<Pixels>,
    /// So many lines have the lists below.
    lines: usize,
}

impl Shape {
    /// `width` is that of the page.
    fn of(window: &Window, width: Pixels) -> Self {
        let seen = window.viewport_size();
        // In a lower window the button would not be in sight.
        let roomy = seen.width >= EXTRA_FROM && seen.height >= px(680.);
        let shape = if roomy {
            Shape {
                roomy,
                ring: if width >= px(1060.) {
                    (px(276.), px(34.))
                } else {
                    (px(228.), px(28.))
                },
                figure: FIGURE,
                pad: px(24.),
                height: px(428.),
                freeable: px(316.),
                part: px(36.),
                row: px(46.),
                bar: None,
                lines: MOST_LINES,
            }
        } else {
            Shape {
                roomy,
                ring: (px(132.), px(18.)),
                figure: LOW_FIGURE,
                pad: px(12.),
                height: px(262.),
                freeable: px(236.),
                part: px(27.),
                row: px(58.),
                bar: None,
                lines: if seen.width >= BESIDE_FROM {
                    MOST_LINES
                } else {
                    3
                },
            }
        };
        let taken = BETWEEN + shape.freeable + shape.ring.0 + shape.pad * 3.;
        let list = width - taken;
        let bar = if list >= LONG_BARS_FROM {
            Some(px(120.))
        } else {
            (list >= BARS_FROM).then_some(px(64.))
        };
        Shape { bar, ..shape }
    }
}

/// What a part of the ring stands for.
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
    // As of the Scan, or the ring would not add up.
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
    /// How much it is, next to the largest of the list.
    share: f32,
    shrank: bool,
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
    /// Of the parts, in the list beside the ring.
    handles: Vec<FocusHandle>,
    changes: Option<Main>,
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
        let mut parts = parts(&r.tree, r.unaccounted, scanned.volume.total_bytes);
        // Also if there is none: that is worth knowing, and it leads to why.
        if parts.iter().all(|p| p.0 != Part::Unaccounted) {
            let end = parts.iter().position(|p| p.0 == Part::Free);
            parts.insert(end.unwrap_or(parts.len()), (Part::Unaccounted, 0));
        }
        cx.observe(&session, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        OverviewView {
            page,
            session,
            places: largest_places(&r.tree, MOST_LINES),
            handles: parts
                .iter()
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            parts,
            scanned,
            changes: None,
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
            Part::Unaccounted => unexplained(cx),
            Part::Entry(_) | Part::More(_) | Part::Free => part_look(i, cx),
        }
    }

    #[cfg(test)]
    pub fn bar_is_focused(&self, window: &Window) -> bool {
        self.handles.iter().any(|h| h.is_focused(window))
    }

    /// The arrows go from part to part.
    fn part_key(&mut self, key: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let on = match key.keystroke.key.as_str() {
            "right" | "down" => true,
            "left" | "up" => false,
            _ => return,
        };
        let Some(at) = self.handles.iter().position(|h| h.is_focused(window)) else {
            return;
        };
        let to = if on { at + 1 } else { at.wrapping_sub(1) };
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
            Part::Unaccounted => self.go(Goal::Place(Place::Unaccounted), window, cx),
            Part::Free => {}
        }
    }

    /// How much is used: the ring with what it is, and a list that says the
    /// same.
    fn space(&self, shape: &Shape, cx: &mut Context<Self>) -> Div {
        let volume = &self.scanned.volume;
        // What is free now, not what was when the Volume was scanned.
        let now = self.session.read(cx).volume(self.root()).unwrap_or(volume);
        let (used, free, total) = (now.used_bytes(), now.free_bytes, now.total_bytes);
        let whole: u64 = self.parts.iter().map(|p| p.1).sum();
        let share = |bytes: u64| (bytes as f64 / whole.max(1) as f64) as f32;
        let held = |p: &&(Part, u64)| p.0 != Part::Free;
        let arcs = self.parts.iter().enumerate().filter(|(_, p)| held(p));
        let arcs = arcs.map(|(i, &(part, bytes))| {
            let look = Self::part_look(i, part, cx);
            (share(bytes), look.mark)
        });
        let full = strings::is_full(used as f32 / total.max(1) as f32);
        // Of a drive that says no size, only the files are known.
        let ((above, figure, below), says, ring_says) = if total == 0 {
            let (figure, below) = strings::short_size(whole);
            let says = strings::say(strings::USED, &size(whole));
            (
                (strings::USED.into(), figure, below),
                format!("{says}. {}", strings::SIZE_NOT_KNOWN),
                strings::SIZE_NOT_KNOWN.to_string(),
            )
        } else {
            let lines = strings::used_in_lines(used, total);
            (lines, strings::used_of(used, total), full.clone())
        };
        let muted = cx.theme().muted_foreground;
        let quiet = |what: String| div().text_color(muted).child(what);
        let middle = div()
            .id("used")
            .debug_selector(|| "used".into())
            .role(Role::Label)
            .aria_value(says)
            .flex()
            .flex_col()
            .items_center()
            .text_size(if shape.roomy { NOTE } else { SMALL })
            .child(quiet(above))
            .child(
                div()
                    .text_size(shape.figure)
                    .line_height(relative(1.1))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(figure),
            )
            .child(quiet(below));
        let (across, thick) = shape.ring;
        let says = Some(ring_says.into());
        let circle = ring(across, thick, arcs.collect(), track(cx), says, cx).child(middle);
        let old = size(used) != size(volume.used_bytes());
        let old = old.then(|| text("parts-of-scan", strings::PARTS_OF_SCAN));
        let old = old.map(|old| {
            let old = old.debug_selector(|| "parts-of-scan".into());
            old.w(across)
                .text_center()
                .text_size(SMALL)
                .text_color(muted)
        });
        let ring = div().flex_none().flex().flex_col().gap_2();
        let ring = ring.child(circle).children(old);
        let most = self.parts.iter().filter(held).map(|p| p.1).max();
        let most = most.unwrap_or(0).max(1) as f32;
        let parts = self.parts.iter().enumerate().filter(|(_, p)| held(p));
        let parts: Vec<AnyElement> = parts
            .map(|(i, &(part, bytes))| {
                let row = self.part_row(i, part, bytes, bytes as f32 / most, shape, cx);
                InSight::new(("see-part", i), &self.scroll, row).into_any_element()
            })
            .collect();
        let handler = cx.listener(Self::part_key);
        let free = (total > 0).then(|| free_row(free, fill(used, total), full, cx));
        let list = div()
            .flex_1()
            .min_w_0()
            .on_key_down(handler)
            .children(parts)
            .children(free);
        card(cx)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(shape.pad)
            .px(shape.pad)
            .py_3()
            .child(ring)
            .child(list)
    }

    /// A line beside the ring: what it is, how much, and the way there.
    fn part_row(
        &self,
        i: usize,
        part: Part,
        bytes: u64,
        share: f32,
        shape: &Shape,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let unaccounted = part == Part::Unaccounted;
        let id: SharedString = if unaccounted {
            "bar-unaccounted".into()
        } else {
            format!("bar-{i}").into()
        };
        let (name, selector) = (self.part_name(part), id.to_string());
        let mut says = strings::say(&name, &size(bytes));
        if unaccounted {
            says = format!("{says}. {}", strings::WHAT_IT_CONSISTS_OF);
        }
        let look = Self::part_look(i, part, cx);
        let theme = cx.theme();
        let (ring, radius, muted) = (theme.ring, theme.radius, theme.muted_foreground);
        let (hover, on_hover) = (theme.accent, theme.accent_foreground);
        let bar = shape
            .bar
            .map(|width| amount(share, look.mark, cx).flex_none().w(width));
        // With little room its name comes first, which is long.
        let more = (unaccounted && shape.roomy).then(|| {
            Icon::new(IconName::Info)
                .small()
                .flex_none()
                .text_color(muted)
        });
        let label = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .child(div().min_w_0().truncate().child(name))
            .children(more);
        let tip = SharedString::from(says.clone());
        div()
            .id(id)
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(says)
            .h(shape.part)
            .flex()
            .items_center()
            .gap_2()
            .map(|row| match shape.roomy {
                true => row.px_2(),
                false => row.px_1().text_size(NOTE),
            })
            .rounded(radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .track_focus(&self.handles[i])
            .focus_visible(|s| s.border_color(ring))
            .hover(|s| s.bg(hover).text_color(on_hover))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.on_part(part, window, cx)))
            .child(part_swatch(look))
            .child(label.when(unaccounted, |l| l.debug_selector(|| "why".into())))
            .children(bar)
            .child(
                div()
                    .flex_none()
                    .when(shape.roomy, |figure| figure.min_w(px(76.)))
                    .text_right()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(size(bytes)),
            )
    }

    fn place_lines(&self, most: usize) -> Vec<Line> {
        let tree = self.tree();
        let taken = |node: NodeId| tree.sizes(node).allocated;
        let largest = self.places.first().map_or(0, |&n| taken(n)).max(1);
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
                figure: size(taken(node)),
                note: None,
                share: taken(node) as f32 / largest as f32,
                shrank: false,
                goal: Goal::File(node),
            })
            .collect()
    }

    fn change_lines(&self, most: usize) -> Vec<Line> {
        let Some(Main { of, ways }) = &self.changes else {
            return Vec::new();
        };
        let by = |way: &Vec<ChangeId>| way.last().map_or(0, |&c| of.get(c).change.unsigned_abs());
        let largest = ways.iter().take(most).map(by).max().unwrap_or(0).max(1);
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
                share: by(way) as f32 / largest as f32,
                shrank: c.change < 0,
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

    fn line(&self, line: Line, shape: &Shape, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, ring) = (theme.muted_foreground, theme.ring);
        let (hover, on_hover) = (theme.accent, theme.accent_foreground);
        let colour = if line.shrank {
            theme.success
        } else {
            theme.progress_bar
        };
        let bar = amount(line.share, colour.into(), cx);
        let icon = match line.kind {
            NodeKind::Dir => IconName::Folder,
            NodeKind::File => IconName::File,
        };
        let says = strings::line_in_list(&line.name, &line.figure, line.note, &line.of);
        let (goal, selector) = (line.goal, line.id.to_string());
        let icon = Icon::new(icon).small().flex_none().text_color(muted);
        let name = div()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .child(line.name);
        let folder = small(line.of, cx).truncate();
        let figure = div().font_weight(FontWeight::SEMIBOLD).child(line.figure);
        let note = line.note.map(|note| small(note, cx));
        let two = || div().flex().flex_col();
        let names = two().min_w_0().child(name).child(folder);
        let figures = two().flex_none().items_end().child(figure).children(note);
        let row = div()
            .id(line.id.clone())
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(says)
            .h(shape.row)
            .px_2()
            .flex()
            .rounded(theme.radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .tab_index(0)
            .focus_visible(|s| s.border_color(ring))
            .hover(|s| s.bg(hover).text_color(on_hover))
            .on_click(cx.listener(move |this, _, window, cx| this.go(goal, window, cx)));
        let row = if shape.roomy {
            row.items_center()
                .gap_3()
                .child(icon)
                .child(names.flex_none().w(relative(0.32)))
                .child(bar.flex_1())
                .child(figures.min_w(px(82.)))
        } else {
            // The bar is below, where it has all the width.
            let above = div().flex().items_center().gap_2().child(icon);
            row.flex_col()
                .justify_center()
                .gap_1()
                .child(above.child(names.flex_1()).child(figures))
                .child(bar)
        };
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
        shape: &Shape,
        lines: Result<Vec<Line>, Instead>,
        all: (&'static str, &'static str, Place),
        cx: &mut Context<Self>,
    ) -> Div {
        let lines: Vec<AnyElement> = match lines {
            Ok(lines) => lines
                .into_iter()
                .map(|line| self.line(line, shape, cx).into_any_element())
                .collect(),
            Err(Instead::Waiting) => (0..shape.lines)
                .map(|_| waiting_line(shape.row, cx))
                .collect(),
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
        let title = div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Heading)
            .aria_label(title.clone())
            .flex_1()
            .min_w_0()
            .text_size(PART)
            .font_weight(FontWeight::SEMIBOLD)
            .truncate()
            .child(title);
        card(cx)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .px(shape.pad - px(8.))
            .py_4()
            .child(
                div()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(title)
                    .child(InSight::new(selector, &self.scroll, all)),
            )
            .child(small(about, cx).px_2().pb_2().truncate())
            .child(
                div()
                    .min_h(shape.row * shape.lines as f32)
                    .flex()
                    .flex_col()
                    .children(lines),
            )
    }

    fn most(&self, shape: &Shape, cx: &mut Context<Self>) -> Div {
        let found = self.place_lines(shape.lines);
        let found = if found.is_empty() {
            Err(Instead::Says(strings::EMPTY_VOLUME.into()))
        } else {
            Ok(found)
        };
        self.list(
            "most",
            (strings::TAKES_MOST.into(), strings::ABOUT_MOST.into()),
            shape,
            found,
            ("all-files", strings::ALL_FILES, Place::Files),
            cx,
        )
    }

    fn grew(&self, shape: &Shape, cx: &mut Context<Self>) -> Div {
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
        let found = self.change_lines(shape.lines);
        let found = match (GrowthView::says(&growth), &growth.compared) {
            (_, Compared::NotYet | Compared::Running) => Err(Instead::Waiting),
            (Some(why), _) => Err(Instead::Says(why)),
            (None, _) if found.is_empty() => Err(Instead::Says(strings::ONLY_SMALL_CHANGES.into())),
            (None, _) => Ok(found),
        };
        self.list(
            "grew",
            title,
            shape,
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
                let bar = Skeleton::new().h(px(28.)).w(px(140.)).rounded(PART_CORNER);
                freeing.says.push(bar.into_any_element());
                let line = text("finding", strings::FINDING_FREEABLE);
                freeing
                    .says
                    .push(says(line.debug_selector(|| "finding".into())));
                return freeing;
            }
        };
        let sum = found.freeable;
        let any = sum.safe > 0 || sum.review > 0 || sum.unknown > 0;
        if sum.safe > 0 {
            freeing.safe = Some(size(sum.safe));
            freeing
                .says
                .push(says(text("about-safe", strings::ABOUT_SAFE)));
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
            freeing.besides.push(says(line));
        }
        if let Some(line) = unknown {
            freeing.besides.push(says(text("unknown", line)));
        }
        // On the blue card it has the look of that one.
        freeing.act = Some(self.choose(any && sum.safe == 0, cx));
        freeing.kinds = safe_kinds(&found);
        freeing
    }

    /// Beside the ring. Blue once something can go without a look at it: only
    /// that is in the large figure.
    fn freeable_card(&self, shape: &Shape, cx: &mut Context<Self>) -> Stateful<Div> {
        let freeing = self.freeable(cx);
        let blue = freeing.safe.is_some();
        let title = match freeing.safe {
            Some(safe) => div()
                .id("can-be-freed")
                .debug_selector(|| "figure".into())
                .role(Role::Label)
                .aria_value(strings::say(strings::CAN_BE_FREED, &safe))
                .font_weight(FontWeight::SEMIBOLD)
                .child(strings::CAN_BE_FREED)
                .child(
                    div()
                        .text_size(shape.figure)
                        .line_height(relative(1.2))
                        .child(safe),
                ),
            None => subheading("freeable-title", strings::CAN_BE_FREED),
        };
        let chosen = self.session.read(cx).chosen_count(self.root());
        let hint = match chosen {
            0 => strings::NOTHING_TICKED.into(),
            n => strings::chosen(n),
        };
        let hint = text("chosen", hint).text_size(SMALL);
        let hint = freeing.act.is_some().then_some(hint);
        let act = freeing.act.map(|act| {
            let act = act.w_full().h(px(if shape.roomy { 44. } else { 36. }));
            let act = if blue { on_blue_card(act, cx) } else { act };
            InSight::new("see-act", &self.scroll, act)
        });
        // With little room the kinds are left to Clean up.
        let kinds = freeing.kinds.into_iter().filter(|_| shape.roomy);
        let kinds = div().flex().flex_col().children(kinds);
        let besides = div().flex().flex_col().children(freeing.besides);
        let muted = cx.theme().muted_foreground;
        let says = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(if shape.roomy { NOTE } else { SMALL })
            .children(freeing.says)
            .when(shape.roomy && blue, |says| says.child(kinds))
            .child(besides);
        let back = if blue { blue_card(cx) } else { card(cx) };
        back.id("freeable")
            .debug_selector(|| "freeable".into())
            .flex_none()
            .w(shape.freeable)
            .p(shape.pad.max(px(16.)) - px(4.))
            .flex()
            .flex_col()
            .gap_2()
            .child(title)
            .child(says)
            .child(div().flex_1())
            .children(act)
            .children(hint.map(|hint| hint.when(!blue, |hint| hint.text_color(muted))))
    }
}

/// What can be freed, as far as that is known.
#[derive(Default)]
struct Freeing {
    /// How much of it is Safe.
    safe: Option<String>,
    says: Vec<AnyElement>,
    /// What is not in the figure.
    besides: Vec<AnyElement>,
    act: Option<Button>,
    /// The kinds of what is Safe.
    kinds: Vec<Stateful<Div>>,
}

/// What is free now, below the parts. The words say how full that is, not
/// only the colour.
fn free_row(free: u64, level: Fill, full: String, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let colour = fill_colour(level, theme.muted_foreground, cx);
    let sign = Icon::new(IconName::TriangleAlert).xsmall();
    let size = size(free);
    let says = strings::say(strings::FREE, &size);
    div()
        .id("bar-free")
        .debug_selector(|| "bar-free".into())
        .role(Role::Label)
        .aria_value(format!("{says}, {full}"))
        .mt_1()
        .pt_2()
        .px_2()
        .border_t_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .gap_1()
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().text_size(PART).mr_1().child(strings::FREE))
        .children((level == Fill::AlmostFull).then(|| sign.text_color(colour)))
        .child(
            div()
                .flex_1()
                .text_size(SMALL)
                .text_color(colour)
                .child(full),
        )
        .child(div().text_size(HEADLINE).child(size))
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

fn waiting_line(height: Pixels, cx: &App) -> AnyElement {
    let bar = |width: f32| {
        div()
            .h(px(10.))
            .w(relative(width))
            .rounded(PART_CORNER)
            .bg(track(cx))
    };
    div()
        .h(height)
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
fn safe_kinds(found: &Found) -> Vec<Stateful<Div>> {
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
        rows.push(row(strings::more(more), rest));
    }
    rows
}

impl Render for OverviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width - super::beside_page(window);
        let shape = Shape::of(window, width.min(WIDEST));
        let row = || div().flex().gap(BETWEEN);
        let page = div()
            .flex()
            .flex_col()
            .gap(BETWEEN)
            .pl(LEFT)
            .pr(RIGHT)
            .pb_4()
            .max_w(WIDEST + LEFT + RIGHT)
            .child(
                row()
                    .min_h(shape.height)
                    .child(self.space(&shape, cx))
                    .child(self.freeable_card(&shape, cx)),
            )
            .child(
                row()
                    .child(self.most(&shape, cx))
                    .child(self.grew(&shape, cx)),
            );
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
    use space_hunter_core::scan::ScanResult;
    use space_hunter_core::volume::{VolumeEntry, VolumeInfo};

    use super::super::volume::tests::first;
    use super::*;
    use crate::session::testing::{Fake, cleanable, numbered, result, tree_of, tree_of_files};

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

    /// It is said even if it is none, and it leads to why.
    #[gpui::test]
    fn unaccounted_space_is_never_left_out(cx: &mut TestAppContext) {
        for unaccounted in [0, 5 << 20] {
            let fake = fake();
            fake.set_result(if unaccounted == 0 {
                |root| ScanResult {
                    unaccounted: 0,
                    ..result(cleanable(root))
                }
            } else {
                |root| ScanResult {
                    unaccounted: 5 << 20,
                    ..result(cleanable(root))
                }
            });
            let (view, mut cx) = first(&fake, cx);
            let cx = &mut cx;
            let parts = overview(&view, cx).read_with(cx, |o, _| o.parts.clone());
            let shown = parts.iter().filter(|p| p.0 == Part::Unaccounted);
            let shown: Vec<_> = shown.map(|p| p.1).collect();
            assert_eq!(shown, [unaccounted]);
            click("bar-unaccounted", &fake, cx);
            view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Unaccounted));
        }
    }

    /// Nothing is said that nobody knows.
    #[gpui::test]
    fn a_volume_without_a_size_has_no_free_space(cx: &mut TestAppContext) {
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(VolumeInfo {
            total_bytes: 0,
            free_bytes: 0,
            ..numbered(C)
        }));
        fake.set_tree(cleanable);
        let (_, mut cx) = first(&fake, cx);
        assert!(is_there("bar-0", &mut cx) && is_there("bar-unaccounted", &mut cx));
        assert!(is_there("used", &mut cx) && !is_there("bar-free", &mut cx));
    }

    #[gpui::test]
    fn parts_say_when_they_are_older_than_the_figures(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        assert!(!is_there("parts-of-scan", cx));
        fake.remove(C);
        fake.add(VolumeEntry::Ready(VolumeInfo {
            free_bytes: 200 << 20,
            ..numbered(C)
        }));
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        assert!(is_there("parts-of-scan", cx));
        for width in [720., 1360.] {
            cx.simulate_resize(gpui::size(px(width), px(860.)));
            cx.run_until_parked();
            let line = cx.debug_bounds("parts-of-scan").unwrap();
            let list = cx.debug_bounds("bar-0").unwrap();
            assert!(line.right() < list.left(), "{width}: {line:?}");
        }
    }

    /// The blue card and its large figure are for what is Safe.
    #[gpui::test]
    fn the_card_is_blue_only_with_something_safe(cx: &mut TestAppContext) {
        for safe in [true, false] {
            let fake = fake();
            if !safe {
                fake.set_tree(|root| tree_of_files(root, &[(r"stuff\film", 60)]));
            }
            let (view, mut cx) = first(&fake, cx);
            let cx = &mut cx;
            let page = overview(&view, cx);
            let figure = page.update(cx, |o, cx| o.freeable(cx).safe);
            assert_eq!(figure.is_some(), safe);
            assert_eq!(is_there("figure", cx), safe);
            assert!(is_there("choose", cx));
        }
    }

    #[gpui::test]
    fn no_figure_while_looking_for_what_can_go(cx: &mut TestAppContext) {
        let fake = fake();
        let (_, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        let again = cx.debug_bounds("again-C:\\").unwrap().center();
        cx.simulate_click(again, Modifiers::default());
        let release = fake.hold_jobs("Find", cx);
        assert!(is_there("finding", cx));
        assert!(!is_there("figure", cx) && !is_there("choose", cx));
        release();
        fake.run_jobs(cx);
        assert!(is_there("figure", cx) && !is_there("finding", cx));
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

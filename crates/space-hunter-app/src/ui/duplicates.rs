//! Files that are on a Volume more than once, and which of them can go.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, DefiniteLength, Div, Entity, FocusHandle, Focusable,
    FontWeight, MouseButton, MouseDownEvent, Pixels, Role, ScrollHandle, ScrollStrategy,
    SharedString, Size, Stateful, Task, WeakEntity, Window, div, px, relative,
};
use gpui_component::button::Button;
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputEvent, InputState, MoveDown};
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::{PopupMenu, PopupMenuItem, ShowContextMenu};
use gpui_component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::{ActiveTheme, Disableable, FocusableExt, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{
    Basket, CannotTick, ChoiceId, Fate, PlanAction, RecycleCapacity, Source,
};
use space_hunter_core::duplicates::{
    Duplicates, GroupId, Phase, Place as LeftOut, SearchOptions, Why,
};
use space_hunter_core::tree::{NodeId, Tree};
use space_hunter_core::view::format::{count, date, display_name, size};
use space_hunter_core::view::kinds::kind_of;
use space_hunter_core::volume::VolumeKind;

use super::cleanup::source_name;
use super::columns::{self, HasWidths, Widths, fitted};
use super::entries::folder;
use super::find::places;
use super::icons::Extra;
use super::overview::WIDEST;
use super::parts::{
    InSight, PageOf, blue_card, button, card, choices_on_blue, explained, field, filter, icon_tile,
    notice, on_blue_card, page_of, reveal, scrolling, set_off, subheading, text,
};
use super::ring::{ring, turning_ring};
use super::theme::{
    BOX_CORNER, CELL_CORNER, HEADLINE, LOW_FIGURE, NOTE, PART, PART_CORNER, SMALL, TITLE, current,
    on_blue, page_picture, track,
};
use super::tree_table::name;
use super::volume::{AddToPlan, Collapse, CopyPath, Expand, GoInto, GoUp, Tick, VolumeView};
use super::{LEFT, RIGHT, beside_page};
use crate::session::{
    Big, Copies, Groups, Looking, Planned, Scanned, Session, UtcOffset, can_be_searched,
};
use crate::strings;

/// Of the two lines in a row.
const LINE: DefiniteLength = relative(1.3);
const TILE: Pixels = px(30.);
/// Room for two lines.
const ROW: Pixels = px(46.);
const HEAD_ROW: Pixels = px(32.);

/// In windows lower than this the page scrolls, and the list has this height.
const TALL_FROM: Pixels = px(620.);
/// The same where more is above and below the list, as the page is narrow.
const NARROW_TALL_FROM: Pixels = px(760.);
const LEAST_LIST: Pixels = px(200.);

const BETWEEN: Pixels = px(12.);
/// From this width of the page on, what is left out has a card beside the
/// rest.
const BESIDE_FROM: Pixels = px(880.);
const LEFT_OUT: Pixels = px(360.);
/// Of the page. Below it the buttons are below the figure.
const NARROW_BELOW: Pixels = px(800.);
/// From which height of the window and width of the card on there is room for
/// a picture.
const PICTURE_FROM: Size<Pixels> = Size {
    width: px(520.),
    height: px(780.),
};
/// Lines get no longer than this.
const READABLE: Pixels = px(480.);
const FILTER: Pixels = px(260.);
/// Of the room for what doesn't fit into the Recycle Bin.
const ONE_LINE: Pixels = px(26.);
const TWO_LINES: Pixels = px(36.);
/// The ring of a search and how thick it is, and the same in low windows.
const RING: (Pixels, Pixels) = (px(220.), px(20.));
const LOW_RING: (Pixels, Pixels) = (px(128.), px(12.));

/// More copies than this are two pages with a number.
const MOST_PAGES: usize = 8;

/// With more copies than this, the groups start closed.
const MOST_OPEN: usize = 200;

/// The menu of a copy offers its folder and at most so many above it.
const FOLDERS_ABOVE: usize = 4;

/// After the last key, before the list is filtered.
const PAUSE: Duration = Duration::from_millis(150);

const SIZES: [u64; 4] = [64 << 10, 1 << 20, 10 << 20, 100 << 20];

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Col {
    /// With a tick box, and what there is to know below it.
    Name,
    Folder,
    CanGo,
    Modified,
}

/// The first three are always in sight.
const COLUMNS: [(Col, &str, f32); 4] = [
    (Col::Name, strings::NAME, 240.),
    (Col::Folder, strings::IN_FOLDER, 164.),
    (Col::CanGo, strings::CAN_GO, 100.),
    (Col::Modified, strings::MODIFIED, 150.),
];

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Key {
    Name,
    CanGo,
}

impl Col {
    fn sort_key(self) -> Option<Key> {
        match self {
            Col::Name => Some(Key::Name),
            Col::CanGo => Some(Key::CanGo),
            Col::Folder | Col::Modified => None,
        }
    }
}

/// Groups go by their place in [`Groups::keep`], copies by theirs in the
/// group.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Row {
    Group(usize),
    Copy(usize, usize),
}

/// What is ticked, and what the button for many would tick in the groups in
/// the list.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
struct Sums {
    ticked: usize,
    bytes: u64,
    /// If all are ticked that can be, and one of each group stays.
    most: u64,
    more: usize,
    in_groups: usize,
}

/// What is known of the copies in a group. All that the page says of what
/// stays and what goes comes from here.
#[derive(Copy, Clone)]
struct InGroup {
    all: usize,
    ticked: usize,
    /// `None` until there is a plan of the choices as they are now.
    go: Option<usize>,
}

impl InGroup {
    /// So many of each kind of page.
    fn pages(self) -> [(PageOf, usize); 2] {
        match self.go {
            Some(go) => [
                (PageOf::Stays, self.all.saturating_sub(go)),
                (PageOf::Goes, go),
            ],
            None => [
                (PageOf::NotTicked, self.all.saturating_sub(self.ticked)),
                (PageOf::Ticked, self.ticked),
            ],
        }
    }

    /// The same in words, for a screen reader.
    fn says(self) -> String {
        match self.go {
            Some(go) => strings::copies_that_go(self.all, go),
            None => strings::copies_not_ticked(self.all.saturating_sub(self.ticked)),
        }
    }

    fn count(self) -> String {
        strings::copies_of_group(self.all, self.ticked, self.go)
    }
}

struct CopiesDelegate {
    view: WeakEntity<DuplicatesView>,
    page: WeakEntity<VolumeView>,
    session: Entity<Session>,
    /// `None` once the page is closed, as in the table of Files.
    scanned: Option<Arc<Scanned>>,
    groups: Option<Arc<Big<Groups>>>,
    /// The groups that fit the filter, in the order of the list.
    fit: Vec<usize>,
    open: HashSet<usize>,
    rows: Vec<Row>,
    order: (Key, bool),
    widths: Widths,
    /// Of the table.
    focus: Option<FocusHandle>,
    utc_offset: UtcOffset,
}

impl CopiesDelegate {
    fn of(&self) -> Option<(&Tree, &Groups)> {
        Some((&self.scanned.as_ref()?.result.tree, self.groups.as_ref()?))
    }

    fn group(&self, row: Row) -> usize {
        match row {
            Row::Group(g) | Row::Copy(g, _) => g,
        }
    }

    fn copy(&self, row: Row) -> Option<NodeId> {
        let Row::Copy(g, c) = row else { return None };
        let (_, groups) = self.of()?;
        Some(groups.found.copies(groups.keep.get(g)?.0).get(c)?.node)
    }

    fn basket<'a>(&self, cx: &'a App) -> Option<&'a Basket> {
        let root = &self.scanned.as_ref()?.volume.root;
        Some(&self.session.read(cx).cleanup(root)?.basket)
    }

    fn can_tick(&self, cx: &App) -> bool {
        let scanned = self.scanned.as_ref();
        scanned.is_some_and(|s| self.session.read(cx).can_tick_copies(&s.volume.root))
    }

    /// Whether it is ticked, and why it can't be if it isn't. `None` if there
    /// is nothing to tick.
    fn ticked(&self, row: Row, cx: &App) -> Option<(bool, Option<CannotTick>)> {
        if !self.can_tick(cx) {
            return None;
        }
        let (node, basket) = (self.copy(row)?, self.basket(cx)?);
        if basket.has_copy(node) {
            return Some((true, None));
        }
        Some((false, self.why_not(node, cx)))
    }

    /// Why a copy can't be ticked now.
    fn why_not(&self, node: NodeId, cx: &App) -> Option<CannotTick> {
        let found = &self.groups.as_ref()?.found;
        self.basket(cx)?.may_tick_copy(found, node).err()
    }

    /// `None` until there is a plan of the choices as they are now.
    fn planned<'a>(&self, cx: &'a App) -> Option<&'a Planned> {
        let root = &self.scanned.as_ref()?.volume.root;
        self.session.read(cx).plan_of_now(root)
    }

    fn fate(&self, node: NodeId, cx: &App) -> Option<Fate> {
        self.planned(cx)?.fate(node)
    }

    /// Why a copy goes that isn't ticked, or stays although it is.
    fn why(&self, node: NodeId, cx: &App) -> Option<String> {
        let planned = self.planned(cx)?;
        let (item, target) = match planned.fate(node)? {
            Fate::Goes => return None,
            Fate::HeldBack => return Some(strings::COPY_IS_HELD_BACK.into()),
            Fate::GoesWith { item, target } => (item, target),
        };
        let item = planned.built.plan.items().get(item)?;
        let PlanAction::Paths(targets) = &item.action else {
            return None;
        };
        let target = targets.get(target)?;
        if item.source != Source::HandPicked {
            let name = source_name(&item.source);
            return Some(match target.filter.min_age_days {
                Some(_) => strings::goes_if_old_enough(&name),
                None => strings::goes_with(&name),
            });
        }
        let (tree, _) = self.of()?;
        Some(match target.path == tree.path_utf16(node) {
            true => strings::GOES_BY_ITSELF.into(),
            false => strings::goes_with(&display_name(&target.path)),
        })
    }

    /// Why a copy can't be ticked. That it stays is said only if the plan of
    /// now is there and doesn't take it some other way.
    fn cannot_tick(&self, node: NodeId, why: CannotTick, cx: &App) -> String {
        match self.planned(cx).map(|planned| planned.fate(node)) {
            Some(Some(Fate::GoesWith { .. })) => strings::GOES_ALREADY.into(),
            Some(_) => strings::cannot_tick(why),
            None => strings::cannot_tick_now(why),
        }
    }

    /// What there is to know about a copy: that it goes or stays against
    /// what its box says, that it is the one to keep, and why it can't be
    /// ticked.
    fn note(&self, row: Row, cx: &App) -> Option<String> {
        let node = self.copy(row)?;
        let (_, groups) = self.of()?;
        let &(g, keep, why) = groups.keep.get(self.group(row))?;
        let copies = groups.found.copies(g);
        let stays = copies.iter().find(|c| c.node == node)?.stays;
        let goes = matches!(self.fate(node, cx), Some(Fate::GoesWith { .. }));
        // Also where there are no boxes.
        let stays = stays.map(CannotTick::HasToStay).filter(|_| !goes);
        let last = self.ticked(row, cx).and_then(|(_, why_not)| why_not);
        let last = last.filter(|why| *why == CannotTick::LastCopy && !goes);
        let notes = [
            self.why(node, cx),
            // First, as a long note is cut off at its end.
            last.map(|why| self.cannot_tick(node, why, cx)),
            // That it has to stay says more than that it is suggested.
            (node == keep && why != Why::HasToStay).then(|| strings::suggested(why)),
            stays.map(|why| self.cannot_tick(node, why, cx)),
        ];
        let notes: Vec<String> = notes.into_iter().flatten().collect();
        (!notes.is_empty()).then(|| notes.join(" · "))
    }

    fn cell(&self, row: Row, col: Col) -> Option<String> {
        let (tree, groups) = self.of()?;
        let &(g, keep, _) = groups.keep.get(self.group(row))?;
        let Some(node) = self.copy(row) else {
            return match col {
                Col::Name => Some(name(tree, keep)),
                Col::CanGo => Some(size(groups.found.gain(g))),
                Col::Folder | Col::Modified => None,
            };
        };
        Some(match col {
            Col::Name => name(tree, node),
            Col::Folder => folder(tree, node),
            Col::CanGo => {
                let copies = groups.found.copies(g);
                size(copies.iter().find(|c| c.node == node)?.allocated)
            }
            Col::Modified => {
                let time = tree.modified(node);
                date(time, (self.utc_offset)(time))
            }
        })
    }

    fn count(&self, group: usize) -> usize {
        self.of().map_or(0, |(_, groups)| {
            let group = groups.keep.get(group);
            group.map_or(0, |g| groups.found.copies(g.0).len())
        })
    }

    fn in_group(&self, group: usize, cx: &App) -> InGroup {
        let copies = self.of().and_then(|(_, groups)| {
            let group = groups.keep.get(group)?.0;
            Some(groups.found.copies(group))
        });
        let copies = copies.unwrap_or_default();
        let (basket, planned) = (self.basket(cx), self.planned(cx));
        let ticked = |basket: &Basket| copies.iter().filter(|c| basket.has_copy(c.node)).count();
        let goes = |fate| matches!(fate, Some(Fate::Goes | Fate::GoesWith { .. }));
        let go = planned.map(|p| copies.iter().filter(|c| goes(p.fate(c.node))).count());
        InGroup {
            all: copies.len(),
            ticked: basket.map_or(0, ticked),
            go,
        }
    }

    /// One small page per copy, first those that stay. Many of them are one
    /// page for each kind, with a number.
    fn pages(&self, group: usize, cx: &App) -> Div {
        let of = self.in_group(group, cx);
        let kinds = of.pages().into_iter();
        let pages: Vec<Div> = match of.all <= MOST_PAGES {
            true => kinds
                .flat_map(|(what, n)| (0..n).map(move |_| page_of(what, None, cx)))
                .collect(),
            false => kinds
                .filter(|(_, n)| *n > 0)
                .map(|(what, n)| page_of(what, Some(count(n as u64)), cx))
                .collect(),
        };
        div()
            .debug_selector(|| format!("copies-pages-{group}"))
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(3.))
            .children(pages)
    }

    /// Whether it is the one that the app suggests to keep.
    fn is_suggested(&self, row: Row) -> bool {
        let keep = self.of().and_then(|(_, g)| g.keep.get(self.group(row)));
        keep.is_some_and(|keep| self.copy(row) == Some(keep.1))
    }

    /// Makes the rows of the groups that fit.
    fn list(&mut self) {
        let mut rows = Vec::new();
        for &g in &self.fit {
            rows.push(Row::Group(g));
            if self.open.contains(&g) {
                rows.extend((0..self.count(g)).map(|c| Row::Copy(g, c)));
            }
        }
        self.rows = rows;
    }

    /// Finds the groups that fit the filter, and puts them in order.
    fn arrange(&mut self, filter: &str) {
        let Some((tree, groups)) = self.of() else {
            self.fit = Vec::new();
            self.rows = Vec::new();
            return;
        };
        let filter = filter.trim().to_lowercase();
        // Many copies are in the same folder.
        let mut folders: HashMap<NodeId, bool> = HashMap::new();
        let mut fits = |node: NodeId| {
            name(tree, node).to_lowercase().contains(&filter)
                || *folders
                    .entry(tree.parent(node).unwrap_or(node))
                    .or_insert_with(|| folder(tree, node).to_lowercase().contains(&filter))
        };
        let mut fit: Vec<usize> = (0..groups.keep.len()).collect();
        if !filter.is_empty() {
            fit.retain(|&g| {
                let copies = groups.found.copies(groups.keep[g].0);
                copies.iter().any(|c| fits(c.node))
            });
        }
        let (key, down) = self.order;
        match key {
            Key::Name => fit.sort_by_cached_key(|&g| name(tree, groups.keep[g].1).to_lowercase()),
            Key::CanGo => fit.sort_by_key(|&g| groups.found.gain(groups.keep[g].0)),
        }
        if down {
            // Of the same size, the first one stays first.
            match key {
                Key::Name => fit.reverse(),
                Key::CanGo => fit.sort_by_key(|&g| Reverse(groups.found.gain(groups.keep[g].0))),
            }
        }
        self.fit = fit;
        self.list();
    }

    fn sums(&self, cx: &App) -> Sums {
        let mut sums = Sums::default();
        let (Some((_, groups)), Some(basket)) = (self.of(), self.basket(cx)) else {
            return sums;
        };
        let mut listed = vec![false; groups.keep.len()];
        for &g in &self.fit {
            listed[g] = true;
        }
        // There can be very many, so each copy is looked up only once.
        for (&(g, keep, _), listed) in groups.keep.iter().zip(listed) {
            let copies = groups.found.copies(g);
            let sizes = || copies.iter().map(|c| c.allocated);
            sums.most += sizes().sum::<u64>() - sizes().min().unwrap_or(0);
            let (mut new, mut keeps_another) = (0, false);
            for c in copies {
                if basket.has_copy(c.node) {
                    sums.ticked += 1;
                    sums.bytes += c.allocated;
                    keeps_another |= c.node == keep;
                } else if c.node != keep && c.stays.is_none() {
                    new += 1;
                }
            }
            // As `tick_all_but_suggested` does.
            if listed && !keeps_another {
                sums.more += new;
                sums.in_groups += usize::from(new > 0);
            }
        }
        sums
    }

    fn name_cell(&self, at: usize, cx: &App) -> Option<AnyElement> {
        let row = *self.rows.get(at)?;
        let says = self.cell(row, Col::Name)?;
        let muted = cx.theme().muted_foreground;
        let line = div().flex().items_center().gap_2().size_full();
        if let Row::Group(g) = row {
            let view = self.view.clone();
            let icon = if self.open.contains(&g) {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            let arrow = div()
                .id(("copies-arrow", at))
                .debug_selector(|| format!("copies-arrow-{at}"))
                .w(px(16.))
                .flex_none()
                .child(Icon::new(icon).small())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    // It fails when the page is closed.
                    let _ = view.update(cx, |v, cx| v.toggle(g, cx));
                });
            let title = div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(says);
            let count = div()
                .truncate()
                .text_size(SMALL)
                .text_color(muted)
                .debug_selector(|| format!("copies-count-{g}"))
                // It says what is ticked too, as the group may be closed.
                .child(self.in_group(g, cx).count());
            let both = div().flex_1().min_w_0().line_height(LINE);
            let kind = self.of().and_then(|(tree, groups)| {
                let keep = groups.keep.get(g)?.1;
                Some(kind_of(tree.name_utf16(keep)))
            });
            return Some(
                line.child(arrow)
                    .child(icon_tile(kind, TILE, cx))
                    .child(both.child(title).child(count))
                    .into_any_element(),
            );
        }
        let node = self.copy(row)?;
        let tick = self.ticked(row, cx).map(|(on, why_not)| {
            let view = self.view.clone();
            let below = view.clone();
            let tick = Checkbox::new(("copy-tick", at))
                .checked(on)
                .disabled(why_not.is_some())
                // The space bar ticks the selected row.
                .tab_stop(false)
                .accessibility_label(says.clone())
                .when_some(why_not, |tick, why| {
                    tick.tooltip(self.cannot_tick(node, why, cx))
                })
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |v, cx| v.click_box(node, !on, cx));
                });
            div()
                .flex_none()
                .capture_any_mouse_down(move |press, _, cx| {
                    let _ = below.update(cx, |v, _| v.press(node, press.click_count));
                })
                .debug_selector(|| format!("copy-tick-{at}"))
                .child(tick)
        });
        let shield = self.is_suggested(row).then(|| {
            let shield = Icon::new(Extra::Shield).size(px(12.)).flex_none();
            shield.text_color(cx.theme().link)
        });
        let note = self.note(row, cx).map(|note| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(SMALL)
                .text_color(muted)
                .children(shield)
                .child(div().min_w_0().truncate().child(note))
        });
        let label = div()
            .flex_1()
            .min_w_0()
            .line_height(LINE)
            .child(div().truncate().child(says))
            .children(note);
        Some(
            line.pl(px(24.))
                .children(tick)
                .child(label)
                .into_any_element(),
        )
    }
}

impl HasWidths for CopiesDelegate {
    fn widths(&mut self) -> &mut Widths {
        &mut self.widths
    }
}

impl TableDelegate for CopiesDelegate {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let (what, title, _) = COLUMNS[col];
        let column = Column::new(title, title).width(self.widths.get(col));
        match what {
            Col::CanGo => column.text_right(),
            Col::Name | Col::Folder | Col::Modified => column,
        }
    }

    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (what, title, _) = COLUMNS[col];
        let now = match what.sort_key() {
            None => return div().child(title),
            Some(key) if key != self.order.0 => ColumnSort::Default,
            Some(_) if self.order.1 => ColumnSort::Descending,
            Some(_) => ColumnSort::Ascending,
        };
        div()
            .flex_1()
            .flex()
            .when(what == Col::CanGo, |cell| cell.justify_end())
            .child(columns::sorting(col, title, now, cx))
    }

    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let order = match (COLUMNS[col].0.sort_key(), sort) {
            (Some(key), ColumnSort::Ascending) => (key, false),
            (Some(key), ColumnSort::Descending) => (key, true),
            (_, ColumnSort::Default) | (None, _) => (Key::CanGo, true),
        };
        let view = self.view.clone();
        // The table is being updated right now, and the view will want it.
        cx.defer(move |cx| {
            let _ = view.update(cx, |v, cx| v.sort(order, cx));
        });
    }

    fn render_tr(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let view = self.view.upgrade();
        let selected = view.and_then(|v| v.read(cx).selected);
        let this = self.rows.get(row).copied();
        let selected = selected.is_some() && this == selected;
        let theme = cx.theme();
        let (line, soft) = (theme.border, theme.table_hover);
        // A contrast theme has no shade for that; there the indent says it.
        let inside = matches!(this, Some(Row::Copy(..)))
            && !selected
            && current(cx).windows.contrast.is_none();
        columns::row(row, selected, self.focus.as_ref(), window, cx)
            .border_b_1()
            .border_color(line)
            .when(inside, |row| row.bg(soft))
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let what = COLUMNS[col].0;
        if what == Col::Name {
            let cell = self.name_cell(row, cx);
            return div().size_full().children(cell).into_any_element();
        }
        let of = self.rows.get(row).copied();
        if let (Col::Folder, Some(Row::Group(g))) = (what, of) {
            return self.pages(g, cx).into_any_element();
        }
        let is_group = matches!(of, Some(Row::Group(_)));
        let says = of.and_then(|row| self.cell(row, what));
        div()
            .size_full()
            .flex()
            .items_center()
            .when(what == Col::CanGo, |cell| cell.justify_end())
            .when(is_group, |cell| cell.font_weight(FontWeight::SEMIBOLD))
            .when(what == Col::Modified, |cell| {
                cell.text_color(cx.theme().muted_foreground)
            })
            .children(says.map(|says| div().min_w_0().truncate().child(says)))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let row = *self.rows.get(row)?;
        let (what, title, _) = COLUMNS[col];
        if let (Col::Folder, Row::Group(g)) = (what, row) {
            return Some(self.in_group(g, cx).says().into());
        }
        let says = self.cell(row, what)?;
        let label = match (what, row) {
            (Col::Name, Row::Group(g)) => format!("{says}, {}", self.in_group(g, cx).count()),
            (Col::Name, Row::Copy(g, c)) => {
                let ticked = self.ticked(row, cx).map(|(on, _)| match on {
                    true => strings::TICKED.to_string(),
                    false => strings::NOT_TICKED.into(),
                });
                let parts = [
                    Some(says),
                    Some(strings::nth_copy(c + 1, self.count(g))),
                    ticked,
                    self.note(row, cx),
                ];
                parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
            }
            (Col::Folder, _) => strings::in_folder(&says),
            // Without the column's name nobody could tell them apart.
            (Col::CanGo | Col::Modified, _) => strings::say(title, &says),
        };
        Some(label.into())
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(&row) = self.rows.get(row) else {
            return menu;
        };
        let (Some(node), Some((tree, _))) = (self.copy(row), self.of()) else {
            return menu;
        };
        let page = self.page.clone();
        let files = PopupMenuItem::new(strings::SHOW_IN_FILES).on_click(move |_, window, cx| {
            let _ = page.update(cx, |page, cx| page.show_in_files(node, window, cx));
        });
        let page = self.page.clone();
        let path = PopupMenuItem::new(strings::COPY_PATH).on_click(move |_, _, cx| {
            let _ = page.update(cx, |page, cx| page.copy_path(node, cx));
        });
        let Some((on, why_not)) = self.ticked(row, cx) else {
            return menu.item(files).item(path);
        };
        let view = self.view.clone();
        let tick = PopupMenuItem::new(if on { strings::UNTICK } else { strings::TICK })
            .disabled(why_not.is_some())
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |v, cx| v.set_tick(node, !on, cx));
            });
        let menu = menu.item(tick).separator().item(files).item(path);
        let above = std::iter::successors(tree.parent(node), |&n| tree.parent(n));
        // The whole Volume is what the button is for.
        let folders: Vec<NodeId> = above
            .filter(|&n| n != tree.root())
            .take(1 + FOLDERS_ABOVE)
            .collect();
        if folders.is_empty() {
            return menu;
        }
        let menu = menu.separator().label(strings::TICK_COPIES_IN);
        folders.into_iter().fold(menu, |menu, folder| {
            let view = self.view.clone();
            let path = display_name(&tree.path_utf16(folder));
            menu.item(PopupMenuItem::new(path).on_click(move |_, _, cx| {
                let _ = view.update(cx, |v, cx| v.tick_in_folder(folder, cx));
            }))
        })
    }
}

/// What the page can show.
enum Body {
    /// Nothing can be searched for.
    Not(&'static str),
    /// What a search would do, before there was one.
    Before,
    Searching,
    NothingFound,
    NothingFits,
    List,
}

/// The room of the Cleanup Plan below the page, after the last tick is gone
/// and the plan with it. Without it the rows would move under the mouse.
#[derive(Copy, Clone, PartialEq)]
struct KeptRoom {
    /// Of the page while the plan was there.
    height: Pixels,
    window: Size<Pixels>,
    /// How far the list and the page are scrolled. Once that changes, the
    /// room is given back.
    scrolled: (Pixels, Pixels),
}

pub struct DuplicatesView {
    page: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    filter: Entity<InputState>,
    /// What the list is filtered by.
    filtered: String,
    /// Until the user stops typing.
    waiting: Option<Task<()>>,
    /// The copy whose box the first of several quick clicks was on.
    pressed: Option<NodeId>,
    /// This click is a later one, and the first was somewhere else.
    strays: bool,
    /// The mouse went down on a box, so that a double click leads nowhere.
    on_box: bool,
    selected: Option<Row>,
    /// What was selected when the page was last drawn, and in which row.
    drawn: Option<(Row, usize)>,
    table: Entity<TableState<CopiesDelegate>>,
    sums: Sums,
    /// The choices that those are of. `None` if the list is another one.
    counted: Option<usize>,
    /// The copy that the last tick was for if it did nothing, and why. What
    /// is said of that depends on the plan, and can change.
    refused: Option<(NodeId, CannotTick)>,
    /// Has the keyboard where there is nothing to choose.
    nothing: FocusHandle,
    /// Of the button that starts and stops a search.
    start: FocusHandle,
    scroll: ScrollHandle,
    /// Whether the window is so low that the page scrolls, and not only the
    /// list.
    scrolls: bool,
    /// Knows where the whole page is.
    place: ScrollHandle,
    /// The window's size when the page was last drawn.
    window: Size<Pixels>,
    kept: Option<KeptRoom>,
}

impl DuplicatesView {
    pub fn new(
        page: WeakEntity<VolumeView>,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(strings::FILTER_COPIES)
                .clean_on_escape()
        });
        cx.subscribe_in(&filter, window, Self::on_input).detach();
        let delegate = CopiesDelegate {
            view: cx.weak_entity(),
            page: page.clone(),
            session: session.clone(),
            scanned: Some(scanned.clone()),
            groups: None,
            fit: Vec::new(),
            open: HashSet::new(),
            rows: Vec::new(),
            order: (Key::CanGo, true),
            widths: Widths::new(COLUMNS.map(|c| c.2)).sharing(),
            focus: None,
            utc_offset: session.read(cx).utc_offset(),
        };
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
        });
        table.update(cx, |t, cx| {
            t.delegate_mut().focus = Some(t.focus_handle(cx))
        });
        cx.subscribe_in(&table, window, Self::on_table_event)
            .detach();
        cx.observe_in(&session, window, |this, _, window, cx| {
            this.follow(window, cx);
        })
        .detach();
        cx.on_release(|this, cx| {
            this.table.update(cx, |t, _| {
                let d = t.delegate_mut();
                (d.scanned, d.groups, d.rows) = (None, None, Vec::new());
            });
        })
        .detach();
        DuplicatesView {
            page,
            session,
            scanned,
            filter,
            filtered: String::new(),
            waiting: None,
            pressed: None,
            strays: false,
            on_box: false,
            selected: None,
            drawn: None,
            table,
            sums: Sums::default(),
            counted: None,
            refused: None,
            nothing: cx.focus_handle(),
            start: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            scrolls: false,
            place: ScrollHandle::new(),
            window: Size::default(),
            kept: None,
        }
    }

    fn copies<'a>(&self, cx: &'a App) -> Option<&'a Copies> {
        self.session.read(cx).copies(&self.scanned.volume.root)
    }

    fn body(&self, cx: &App) -> Body {
        let root = &self.scanned.volume.root;
        if !can_be_searched(&self.scanned.volume) {
            return Body::Not(strings::NO_COPIES_ON_NETWORK);
        }
        if self.session.read(cx).is_out_of_date(root) {
            // What is listed may be gone.
            return Body::Not(strings::SCAN_FOR_COPIES);
        }
        if self.copies(cx).is_some_and(|c| c.running.is_some()) {
            // Also in place of an earlier list: its boxes must not turn into
            // those of the next one under the mouse.
            return Body::Searching;
        }
        let delegate = self.table.read(cx).delegate();
        match &delegate.groups {
            None => Body::Before,
            Some(groups) if groups.keep.is_empty() => Body::NothingFound,
            Some(_) if delegate.rows.is_empty() => Body::NothingFits,
            Some(_) => Body::List,
        }
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The list was left, or is another one.
        self.kept = None;
        // What is not drawn gets no keys, not even Tab.
        match self.body(cx) {
            Body::Not(_) => self.nothing.focus(window, cx),
            Body::List => self.table.focus_handle(cx).focus(window, cx),
            Body::Before | Body::Searching | Body::NothingFound | Body::NothingFits => {
                self.start.focus(window, cx);
            }
        }
    }

    /// Shows a new result as soon as there is one.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let groups = self.copies(cx).and_then(|c| c.groups.clone());
        let shown = &self.table.read(cx).delegate().groups;
        if shown.as_ref().map(Arc::as_ptr) != groups.as_ref().map(Arc::as_ptr) {
            let filter = self.filtered.clone();
            self.table.update(cx, |t, _| {
                let d = t.delegate_mut();
                d.groups = groups;
                let all = d.of().map_or(0, |(_, groups)| groups.keep.len());
                let copies: usize = (0..all).map(|g| d.count(g)).sum();
                d.open = match copies <= MOST_OPEN {
                    true => (0..all).collect(),
                    false => HashSet::new(),
                };
                d.arrange(&filter);
            });
            self.selected = None;
            self.refused = None;
            self.counted = None;
            self.rows_changed(true, cx);
        }
        self.count(cx);
        // The table or the button goes, and must not take the keyboard with it.
        let gone = match self.body(cx) {
            Body::List => false,
            Body::Not(_) => {
                self.start.is_focused(window)
                    || self.filter.focus_handle(cx).is_focused(window)
                    || self.table.focus_handle(cx).is_focused(window)
            }
            Body::NothingFits => self.table.focus_handle(cx).is_focused(window),
            Body::Before | Body::Searching | Body::NothingFound => {
                self.filter.focus_handle(cx).is_focused(window)
                    || self.table.focus_handle(cx).is_focused(window)
            }
        };
        if gone {
            self.focus(window, cx);
        }
    }

    /// The Session changes often, and mostly for some other reason.
    fn count(&mut self, cx: &mut Context<Self>) {
        let now = self.session.read(cx);
        let now = now.choices_now(&self.scanned.volume.root);
        if now.is_none() || now != self.counted {
            self.sums = self.table.read(cx).delegate().sums(cx);
            self.counted = now;
        }
    }

    /// Selects the right row again after the rows have changed.
    fn rows_changed(&mut self, scroll: bool, cx: &mut Context<Self>) {
        let rows = &self.table.read(cx).delegate().rows;
        let find = |row: Row| rows.iter().position(|&r| r == row);
        let kept = self.selected.and_then(|s| {
            // A copy in a closed group is out of sight, its group is not.
            find(s).or_else(|| match s {
                Row::Copy(g, _) => find(Row::Group(g)),
                Row::Group(_) => None,
            })
        });
        let at = kept.unwrap_or(0);
        self.selected = rows.get(at).copied();
        let some = self.selected.is_some();
        self.table.update(cx, |t, cx| {
            t.refresh(cx);
            if some {
                t.set_selected_row(at, cx);
                if scroll {
                    t.scroll_to_row(at, cx);
                }
            } else {
                t.clear_selection(cx);
            }
        });
        cx.notify();
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let filter = self.filtered.clone();
        self.table
            .update(cx, |t, _| t.delegate_mut().arrange(&filter));
        self.rows_changed(true, cx);
        self.counted = None;
        self.count(cx);
    }

    fn sort(&mut self, order: (Key, bool), cx: &mut Context<Self>) {
        self.table.update(cx, |t, _| t.delegate_mut().order = order);
        self.arrange(cx);
    }

    fn select(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        self.refused = None;
        self.rows_changed(true, cx);
    }

    /// Opens or closes a group.
    fn toggle(&mut self, group: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            if !d.open.remove(&group) {
                d.open.insert(group);
            }
            d.list();
        });
        self.rows_changed(false, cx);
    }

    fn choose<R>(
        &mut self,
        change: impl FnOnce(&mut Basket, &Duplicates, &Tree) -> R,
        cx: &mut Context<Self>,
    ) -> Option<R> {
        let had = self.has_plan(cx);
        let result = self
            .session
            .update(cx, |s, cx| s.choose_copies(&self.scanned, change, cx));
        if had && !self.has_plan(cx) {
            self.kept = Some(self.room_now(self.place.bounds().size.height, cx));
        }
        self.refused = None;
        self.count(cx);
        cx.notify();
        result
    }

    /// Whether anything is chosen, so that the Cleanup Plan is below the page.
    fn has_plan(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        session.chosen_count(&self.scanned.volume.root) > 0
    }

    fn room_now(&self, height: Pixels, cx: &App) -> KeptRoom {
        let list = &self.table.read(cx).vertical_scroll_handle;
        let list = list.0.borrow().base_handle.offset().y;
        KeptRoom {
            height,
            window: self.window,
            scrolled: (list, self.scroll.offset().y),
        }
    }

    fn tick(&mut self, row: Row, cx: &mut Context<Self>) {
        let delegate = self.table.read(cx).delegate();
        let (Some(node), Some((on, _))) = (delegate.copy(row), delegate.ticked(row, cx)) else {
            return;
        };
        self.set_tick(node, !on, cx);
    }

    /// Not by its row: a menu can stay open while the list changes.
    fn set_tick(&mut self, node: NodeId, on: bool, cx: &mut Context<Self>) {
        let why_not = self.table.read(cx).delegate().why_not(node, cx);
        if let Some(why) = why_not.filter(|_| on) {
            // Nothing is chosen, so the plan holds and is not made again.
            self.refused = Some((node, why));
            cx.notify();
            return;
        }
        // It was asked above.
        let _ = self.choose(|b, d, _| b.tick_copy(d, node, on), cx);
    }

    /// Why the last tick did nothing, as long as that is the reason.
    fn why_refused(&self, cx: &App) -> Option<String> {
        let (node, why) = self.refused?;
        let delegate = self.table.read(cx).delegate();
        (delegate.why_not(node, cx) == Some(why)).then(|| delegate.cannot_tick(node, why, cx))
    }

    /// The mouse goes down on a box. Of a double click, the second one counts
    /// only where the first was: something may have moved in between.
    fn press(&mut self, node: NodeId, click_count: usize) {
        if click_count < 2 {
            self.pressed = Some(node);
        }
        self.strays = self.pressed != Some(node);
        self.on_box = true;
    }

    fn click_box(&mut self, node: NodeId, on: bool, cx: &mut Context<Self>) {
        if !self.strays {
            self.set_tick(node, on, cx);
        }
    }

    /// The mouse button is let go. What it was on has to hear of it first.
    /// After that a press comes from somewhere else, as a screen reader.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            // It fails when the page is closed.
            let _ = view.update(cx, |v, _| v.strays = false);
        });
    }

    /// The table brings a row that is clicked into sight, and the Cleanup Plan
    /// may just have come up over it. Under the mouse nothing may move.
    fn stay_there(&mut self, cx: &mut Context<Self>) {
        let list = self.table.read(cx).vertical_scroll_handle.clone();
        // The table has to hear of the click first.
        cx.defer(move |_| list.0.borrow_mut().deferred_scroll_to_item = None);
    }

    /// What the space bar does. Nobody ticks what they don't see.
    fn tick_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.for_key(cx) else { return };
        self.tick(row, cx);
        // The Cleanup Plan comes up below the list, which takes room. Only
        // for keys: under the mouse nothing may move.
        if let Some((_, at)) = self.selected_at(cx) {
            self.table.update(cx, |t, _| {
                let list = &t.vertical_scroll_handle;
                list.scroll_to_item(at, ScrollStrategy::Nearest);
            });
        }
    }

    fn selected_at(&self, cx: &App) -> Option<(Row, usize)> {
        let row = self.selected?;
        let rows = &self.table.read(cx).delegate().rows;
        Some((row, rows.iter().position(|&r| r == row)?))
    }

    /// Whether the selected row was drawn as such where it is now, and all of
    /// it is in sight.
    fn sees_selected(&self, cx: &App) -> bool {
        let Some((_, at)) = self.selected_at(cx).filter(|at| self.drawn == Some(*at)) else {
            return false;
        };
        let table = self.table.read(cx);
        // What was lost to rounding is no reason.
        let slack = px(1.);
        let place = columns::place_of(table, at, ROW);
        let page = self.scroll.bounds();
        columns::is_in_sight(table, at, ROW)
            && table.horizontal_scroll_handle.offset().x >= -slack
            && (!self.scrolls
                || place.start >= page.top() - slack && place.end <= page.bottom() + slack)
    }

    /// The row that a key is for. One that is out of sight only comes into
    /// sight, and the next press is for it.
    fn for_key(&mut self, cx: &mut Context<Self>) -> Option<Row> {
        let (row, at) = self.selected_at(cx)?;
        if self.sees_selected(cx) {
            return Some(row);
        }
        let table = self.table.read(cx);
        columns::bring_into_sight(table, at, ROW);
        if self.scrolls {
            let list = table.vertical_scroll_handle.0.borrow();
            let mut place = list.base_handle.bounds();
            let row = columns::place_of(table, at, ROW);
            place.origin.y = row.start;
            place.size.height = ROW;
            reveal(&self.scroll, place);
        }
        self.refused = None;
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
        None
    }

    /// The groups in the list, by the filter as it is typed now.
    fn listed(&mut self, cx: &mut Context<Self>) -> Vec<GroupId> {
        self.apply_filter(cx);
        let delegate = self.table.read(cx).delegate();
        let Some((_, groups)) = delegate.of() else {
            return Vec::new();
        };
        let fit = delegate.fit.iter().filter_map(|&g| groups.keep.get(g));
        fit.map(|g| g.0).collect()
    }

    /// In the groups in the list only.
    fn tick_all_but_suggested(&mut self, cx: &mut Context<Self>) {
        let listed = self.listed(cx);
        self.choose(|b, d, tree| b.tick_all_but_suggested(d, tree, &listed), cx);
    }

    /// In the groups in the list only.
    fn tick_in_folder(&mut self, folder: NodeId, cx: &mut Context<Self>) {
        let listed = self.listed(cx);
        self.choose(|b, d, tree| b.tick_in_folder(d, tree, &listed, folder), cx);
    }

    fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.waiting = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PAUSE).await;
                    // It fails when the page is closed.
                    let _ = this.update(cx, |this, cx| this.apply_filter(cx));
                }));
            }
            InputEvent::PressEnter { .. } => self.go_to_list(window, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        let typed = self.filter.read(cx).value().to_string();
        if typed != self.filtered {
            self.filtered = typed;
            self.arrange(cx);
        }
    }

    fn go_to_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_filter(cx);
        if matches!(self.body(cx), Body::List) {
            self.table.focus_handle(cx).focus(window, cx);
        }
    }

    fn on_table_event(
        &mut self,
        table: &Entity<TableState<CopiesDelegate>>,
        event: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let get = |row: usize, cx: &App| table.read(cx).delegate().rows.get(row).copied();
        match event {
            TableEvent::SelectRow(row) => {
                let row = get(*row, cx);
                if row.is_some() && row != self.selected {
                    self.selected = row;
                    self.refused = None;
                    // It was about another one.
                    let _ = self.page.update(cx, |page, cx| page.clear_notice(cx));
                    cx.notify();
                }
            }
            TableEvent::DoubleClickedRow(_) if self.on_box => {}
            TableEvent::DoubleClickedRow(row) => {
                if let Some(row) = get(*row, cx) {
                    self.enter(row, window, cx);
                }
            }
            TableEvent::ClearSelection => {
                let at = self.selected_at(cx).map(|(_, at)| at);
                if columns::was_let_go(table.read(cx), at) {
                    self.selected = None;
                    self.refused = None;
                    cx.notify();
                }
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths.dragged(&widths));
            }
            _ => {}
        }
    }

    /// Opens or closes a group, and shows a copy in Files.
    fn enter(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        if let Row::Group(g) = row {
            self.toggle(g, cx);
        } else if let Some(node) = self.table.read(cx).delegate().copy(row) {
            let page = self.page.clone();
            // The page may be what is being updated right now.
            window.defer(cx, move |window, cx| {
                let _ = page.update(cx, |page, cx| page.show_in_files(node, window, cx));
            });
        }
    }

    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Row::Group(g)) = self.selected {
            if self.table.read(cx).delegate().open.contains(&g) {
                self.select(Row::Copy(g, 0), cx);
            } else {
                self.toggle(g, cx);
            }
        }
    }

    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Copy(g, _)) => self.select(Row::Group(g), cx),
            Some(Row::Group(g)) if self.table.read(cx).delegate().open.contains(&g) => {
                self.toggle(g, cx);
            }
            _ => {}
        }
    }

    fn set_options(&mut self, options: SearchOptions, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.set_search_options(&self.scanned, options, cx));
    }

    fn start_or_stop(&mut self, cx: &mut Context<Self>) {
        let copies = self.copies(cx);
        let running = copies.is_some_and(|c| c.running.is_some());
        self.session.update(cx, |s, cx| match running {
            true => s.stop_comparing(&self.scanned.volume.root, cx),
            false => s.search_duplicates(&self.scanned, cx),
        });
    }

    /// Where to search and from which size.
    fn menus(&self, blue: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let copies = self.copies(cx);
        let Some(now) = copies.and_then(|c| c.options) else {
            return Vec::new();
        };
        let folders = places(&self.page, &self.scanned.result.tree, now.under, cx);
        let sizes = SIZES.map(|s| (Some(s), strings::files_from(s))).into();
        let (a, b) = (cx.weak_entity(), cx.weak_entity());
        let under = move |under, cx: &mut App| {
            // It fails when the page is closed.
            let _ = a.update(cx, |v, cx| {
                v.set_options(SearchOptions { under, ..now }, cx)
            });
        };
        let from = move |min_size, cx: &mut App| {
            let _ = b.update(cx, |v, cx| {
                v.set_options(SearchOptions { min_size, ..now }, cx)
            });
        };
        let (place, least) = (now.under, now.min_size);
        let (a, b) = (("copies-where", strings::SEARCH_IN), strings::FILES_FROM);
        if blue {
            return vec![
                choices_on_blue(a.0, a.1, place, folders, under, cx),
                choices_on_blue("copies-size", b, least, sizes, from, cx),
            ];
        }
        vec![
            filter(a.0, a.1, place, false, folders, under, cx),
            filter("copies-size", b, least, false, sizes, from, cx),
        ]
    }

    /// Starts and stops a search. Where it stands depends on what it does, so
    /// that Stop never turns into another button under the mouse. The
    /// keyboard stays on it.
    fn start_button(&self, cx: &mut Context<Self>) -> Button {
        let copies = self.copies(cx);
        let running = copies.is_some_and(|c| c.running.is_some());
        let ready = copies.and_then(|c| c.ahead.as_ref());
        let ready = ready.is_some_and(|files| files.files() > 0);
        let searched = copies.is_some_and(|c| c.groups.is_some());
        let (label, icon) = match (running, searched) {
            (true, _) => (strings::STOP, None),
            (false, true) => (strings::SEARCH_AGAIN, Some(IconName::RefreshCw)),
            (false, false) => (strings::FIND_COPIES, Some(IconName::Search)),
        };
        button("copies-start", label)
            .when_some(icon, |b, icon| b.icon(icon))
            .track_focus(&self.start)
            .disabled(!running && !ready)
            .on_click(cx.listener(|this, click, _, cx| {
                if is_first(click) {
                    this.start_or_stop(cx);
                }
            }))
    }

    /// What a search came to, for a screen reader and in words.
    fn result(&self, cx: &App) -> String {
        let copies = self.copies(cx);
        match copies.map(|c| (&c.failed, &c.groups)) {
            Some((Some(why), _)) => why.clone(),
            Some((None, Some(groups))) => {
                strings::found_copies(groups.keep.len(), gain_of(&groups.found))
            }
            _ => String::new(),
        }
    }

    /// What there is to know about what was found.
    fn about_found(&self, cx: &App) -> Option<Div> {
        let copies = self.copies(cx)?;
        let groups = copies.groups.as_ref()?;
        let unread = groups.found.unread();
        let not_read: u64 = unread.iter().map(|u| u.1).sum();
        let label = match not_read {
            0 => strings::ABOUT_COPIES_FOUND.into(),
            n => strings::could_not_read(n),
        };
        let unread: Vec<String> = unread.iter().map(|u| strings::unread(u.0, u.1)).collect();
        let shared = self.shares_space();
        let about = explained("copies-about", "copies-about-text", label, move |_| {
            strings::about_copies_found(unread.clone(), shared)
        });
        Some(div().flex_none().child(about))
    }

    /// That the list isn't from what the menus say now.
    fn other_choices(&self, cx: &App) -> Option<Stateful<Div>> {
        let copies = self.copies(cx)?;
        let groups = copies.groups.as_ref()?;
        (copies.options != Some(groups.options)).then(|| {
            text("copies-other", strings::OTHER_CHOICES)
                .debug_selector(|| "copies-other".into())
                .text_color(cx.theme().muted_foreground)
        })
    }

    fn shares_space(&self) -> bool {
        self.scanned.volume.file_system.eq_ignore_ascii_case("ReFS")
    }

    /// Why the last search came to nothing.
    fn failure(&self, cx: &App) -> Option<Div> {
        self.copies(cx)?.failed.as_ref()?;
        let danger = cx.theme().danger;
        let icon = Icon::new(IconName::TriangleAlert).small().flex_none();
        // The list below it has a live region too, with a name of its own.
        let says = LiveRegion::new("copies-failure", self.result(cx));
        let says = div().debug_selector(|| "copies-found".into()).child(says);
        Some(
            set_off(danger, cx)
                .flex_none()
                .flex()
                .items_center()
                .gap_3()
                .child(icon.text_color(danger))
                .child(says.flex_1().min_w_0()),
        )
    }

    /// Whether anything can be removed at all, before anything is ticked.
    fn no_bin(&self, cx: &App) -> Option<Div> {
        let volume = &self.scanned.volume;
        let bin = self.session.read(cx).bin(&volume.root);
        (bin == Some(RecycleCapacity::Disabled)).then(|| {
            let why = match volume.kind {
                VolumeKind::Removable => strings::NO_BIN,
                _ => strings::BIN_IS_OFF,
            };
            notice("copies-no-bin", IconName::Info, why, cx)
        })
    }

    /// Whether what is ticked fits. If it ever could not, there is always
    /// room for that, so that nothing moves under the mouse when it comes.
    fn too_much(&self, shape: Shape, cx: &App) -> Option<Div> {
        let bin = self.session.read(cx).bin(&self.scanned.volume.root);
        let Some(RecycleCapacity::Free(free)) = bin else {
            return None;
        };
        let says = (self.sums.bytes > free).then(|| {
            let says = strings::too_much_for_bin(self.sums.bytes, free);
            notice("copies-too-much", IconName::TriangleAlert, says, cx)
                .size_full()
                .py_0()
                .text_size(NOTE)
                .line_height(LINE)
        });
        let room = if shape.narrow { TWO_LINES } else { ONE_LINE };
        (self.sums.most > free).then(|| div().h(room).children(says))
    }

    /// How much is ticked.
    fn ticked_line(&self, cx: &App) -> Option<Stateful<Div>> {
        if !self.table.read(cx).delegate().can_tick(cx) {
            return None;
        }
        let bin = match self.session.read(cx).bin(&self.scanned.volume.root) {
            Some(RecycleCapacity::Free(free)) => Some(free),
            _ => None,
        };
        let says = strings::ticked_copies(self.sums.ticked, self.sums.bytes, bin);
        Some(
            text("copies-ticked", says)
                .debug_selector(|| "copies-ticked".into())
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD),
        )
    }

    /// What is ticked, below a page that scrolls: always in sight.
    fn foot(&self, shape: Shape, cx: &App) -> Option<Div> {
        let ticked = self.ticked_line(cx)?;
        let card = card(cx).px_4().py_1().flex().flex_col().gap_1();
        let card = card.text_size(NOTE).child(ticked);
        let card = card.children(self.too_much(shape, cx));
        let foot = page_shape().flex_none().child(card);
        // The Cleanup Plan keeps a distance of its own.
        Some(foot.when(self.has_plan(cx), |foot| foot.pb_0()))
    }

    /// Ticks for many copies at once. Neither button comes to where the
    /// other one was, and neither is blue: nobody is urged to tick.
    fn tick_buttons(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.table.read(cx).delegate().can_tick(cx) {
            return None;
        }
        let Sums {
            ticked,
            more,
            in_groups,
            ..
        } = self.sums;
        let says = strings::tick_copies(more, in_groups);
        let all = Button::new("tick-all-but")
            .debug_selector(|| "tick-all-but".into())
            .label(strings::tick_all_but(more))
            .disabled(more == 0)
            .accessibility_label(format!("{}. {says}", strings::TICK_ALL_BUT))
            .when(more > 0, |b| b.tooltip(says))
            .on_click(cx.listener(|this, click, _, cx| {
                if is_first(click) {
                    this.tick_all_but_suggested(cx);
                }
            }));
        let none = button("untick-all", strings::UNTICK_ALL)
            .disabled(ticked == 0)
            .on_click(cx.listener(|this, click, _, cx| {
                if is_first(click) {
                    this.choose(|b, _, _| b.remove(&ChoiceId::Duplicates), cx);
                }
            }));
        Some(div().flex_none().flex().gap_2().child(all).child(none))
    }

    fn filter_field(&self, cx: &mut Context<Self>) -> Div {
        let icon = Icon::new(IconName::Search)
            .small()
            .text_color(cx.theme().muted_foreground);
        let filter = field(&self.filter, cx)
            .aria_label(strings::FILTER_COPIES)
            .prefix(icon)
            .cleanable(true);
        div()
            .debug_selector(|| "copies-filter".into())
            .w(FILTER)
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.go_to_list(window, cx)))
            .child(filter)
    }

    /// What a search will do, or what it did if it found nothing.
    fn search_card(&self, found_nothing: bool, shape: Shape, cx: &mut Context<Self>) -> Div {
        let looking = self.session.read(cx).cleanup(&self.scanned.volume.root);
        let failed = match looking.map(|c| &c.looking) {
            Some(Looking::Failed(why)) => Some(why.clone()),
            _ => None,
        };
        let files = self.copies(cx).and_then(|c| c.ahead.clone());
        let nothing = files.as_ref().is_some_and(|files| files.files() == 0);
        let blue = !found_nothing && failed.is_none() && !nothing;
        let muted = match blue {
            true => on_blue(cx),
            false => cx.theme().muted_foreground,
        };
        let much = match (failed, files) {
            (Some(why), _) => text("copies-failed", why).text_color(cx.theme().danger),
            (None, None) => text("copies-counting", strings::COUNTING_FILES).text_color(muted),
            (None, Some(files)) => {
                let says = match files.files() {
                    0 => strings::NOTHING_TO_READ.into(),
                    n => strings::to_read(n, files.bytes()),
                };
                text("copies-much", says)
                    .debug_selector(|| "copies-much".into())
                    .font_weight(FontWeight::SEMIBOLD)
            }
        };
        let title = match found_nothing {
            // The failure above says it in place of this.
            true if self.copies(cx).is_some_and(|c| c.failed.is_some()) => None,
            true => {
                let says = LiveRegion::new("copies-found", self.result(cx));
                let says = div().debug_selector(|| "copies-found".into()).child(says);
                Some(says.text_size(HEADLINE).into_any_element())
            }
            false => {
                let title = subheading("copies-title", strings::FILES_YOU_HAVE_TWICE);
                let size = if shape.scrolls { HEADLINE } else { TITLE };
                Some(title.text_size(size).into_any_element())
            }
        };
        let title = title.map(|title| div().font_weight(FontWeight::SEMIBOLD).child(title));
        let start = self.start_button(cx);
        let start = match blue {
            true => on_blue_card(start, cx).h(px(44.)).px_5(),
            false => start,
        };
        let menus = self.menus(blue, cx);
        let menus = div().flex().flex_wrap().gap_2().children(menus);
        let controls = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_4()
            .child(menus)
            .child(start);
        let picture = (blue && shape.has_picture).then(|| picture(cx)).flatten();
        let says = div()
            .relative()
            .max_w(READABLE)
            .flex()
            .flex_col()
            .gap_3()
            .children(title)
            .child(text("copies-what", strings::ABOUT_SEARCH).text_color(muted))
            .children(found_nothing.then(|| self.about_found(cx)).flatten())
            .children(found_nothing.then(|| self.other_choices(cx)).flatten())
            .child(InSight::new("copies-controls", &self.scroll, controls))
            .child(much)
            .children(
                self.shares_space()
                    .then(|| text("copies-shared", strings::SHARED_SPACE)),
            );
        let back = if blue { blue_card(cx) } else { card(cx) };
        back.relative()
            .overflow_hidden()
            .p(if shape.scrolls { px(20.) } else { px(28.) })
            .children(picture)
            .child(says)
    }

    /// How far the search is.
    fn searching(&self, shape: Shape, cx: &mut Context<Self>) -> Div {
        let card = card(cx);
        let copies = self.copies(cx);
        let Some(running) = copies.and_then(|c| c.running.as_ref()) else {
            return card;
        };
        let (progress, options) = (running.progress.get(), copies.and_then(|c| c.options));
        let seconds = running.started.elapsed().as_secs();
        let theme = cx.theme();
        let (muted, blue) = (theme.muted_foreground, theme.progress_bar);
        let small = shape.scrolls;
        let (size, thickness) = if small { LOW_RING } else { RING };
        let starting = progress.phase == Phase::Starting || progress.files_total == 0;
        let ring = if starting {
            turning_ring(size, thickness, blue, track(cx), cx)
        } else {
            let share = progress.files as f32 / progress.files_total as f32;
            let parts = vec![(share, blue.into())];
            ring(size, thickness, parts, track(cx), None, cx).child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(if small { PART } else { LOW_FIGURE })
                            .line_height(relative(1.15))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(count(progress.files)),
                    )
                    .child(
                        div()
                            .text_size(if small { SMALL } else { NOTE })
                            .text_color(muted)
                            .child(strings::of_files(progress.files_total)),
                    ),
            )
        };
        let bytes = strings::bytes_compared(&progress);
        let bytes = (!starting).then(|| div().child(strings::and_seconds(&bytes, seconds)));
        let says = strings::and_seconds(&strings::search_progress(&progress), seconds);
        let says = div()
            .id("copies-progress")
            .debug_selector(|| "copies-progress".into())
            .role(Role::Label)
            .aria_value(says)
            .child(
                div()
                    .text_size(HEADLINE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(strings::search_phase(progress.phase)),
            )
            // Stop must not move when there is more to say.
            .child(div().min_h(px(22.)).text_color(muted).children(bytes));
        let scope = options.map(|now| {
            let tree = &self.scanned.result.tree;
            let under = match now.under == tree.root() {
                true => strings::WHOLE_VOLUME.into(),
                false => name(tree, now.under),
            };
            let says = [
                strings::say(strings::SEARCH_IN, &under),
                strings::say(strings::FILES_FROM, &strings::files_from(now.min_size)),
            ];
            text("copies-scope", says.join(" · "))
                .text_size(NOTE)
                .text_color(muted)
        });
        let card = card.p_5().flex().items_center();
        if small {
            let says = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .child(says)
                .children(scope);
            // Stop is below the page.
            return card.gap_5().child(ring).child(says);
        }
        card.flex_col()
            .justify_center()
            .text_center()
            .gap_5()
            .child(ring)
            .child(says)
            .children(scope)
            .child(self.start_button(cx))
    }

    /// Stop, where the page scrolls. A click on it can come too late, and at
    /// the lower right nothing that acts comes in its place: there the list
    /// says what is ticked.
    fn stop_below(&self, cx: &mut Context<Self>) -> Div {
        let stop = self.start_button(cx);
        let card = card(cx).px_4().py_2().flex().justify_end();
        page_shape().flex_none().child(card.child(stop))
    }

    /// The places where no copies are looked for, and why.
    fn left_out(&self, shape: Shape, cx: &App) -> Option<Div> {
        let files = self.copies(cx)?.ahead.clone()?;
        let theme = cx.theme();
        let (muted, line) = (theme.muted_foreground, theme.border);
        // Cloud folders first: they may hold all that the user cares about.
        let mut order = LeftOut::ALL;
        order.sort_by_key(|&place| place != LeftOut::Cloud);
        let places = order.into_iter().filter_map(|place| {
            let left = files.left_out(place);
            (left.folders > 0).then(|| {
                let much = strings::left_out_size(left.folders, left.allocated);
                (place, much)
            })
        });
        let places = places.enumerate().map(|(i, (place, much))| {
            let (what, why) = strings::left_out_place(place);
            let says = strings::say(what, &much);
            let title = div()
                .id(("left-out", i))
                .role(Role::Label)
                .aria_value(says)
                .flex()
                .flex_wrap()
                .justify_between()
                .gap_x_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(what))
                .child(div().text_size(SMALL).text_color(muted).child(much));
            let why = text(("left-out-why", i), why)
                .text_size(SMALL)
                .text_color(muted);
            let tile = div()
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(CELL_CORNER)
                .map(|tile| match current(cx).windows.contrast {
                    Some(_) => tile.border_1().border_color(line),
                    None => tile.bg(track(cx)),
                })
                .text_color(muted)
                .child(icon_of(place).small());
            div()
                .debug_selector(|| format!("copies-left-out-{i}"))
                .flex()
                .items_center()
                .gap_3()
                .py_2()
                .border_t_1()
                .border_color(line)
                .child(tile)
                .child(div().flex_1().min_w_0().child(title).child(why))
        });
        let places: Vec<_> = places.collect();
        (!places.is_empty()).then(|| {
            let why = text("copies-why-left-out", strings::SO_NOTHING_BREAKS);
            let head = div()
                .pb_3()
                .child(subheading("copies-leaves-out", strings::LEAVES_OUT))
                .child(why.text_size(NOTE).text_color(muted));
            card(cx)
                .flex_none()
                .when(shape.beside, |card| card.w(LEFT_OUT))
                .p_5()
                .child(head)
                .children(places)
        })
    }

    /// The page while there is no list.
    fn without_list(&self, body: &Body, shape: Shape, cx: &mut Context<Self>) -> Div {
        let main = match body {
            Body::Searching => self.searching(shape, cx),
            _ => self
                .search_card(matches!(body, Body::NothingFound), shape, cx)
                .debug_selector(|| "copies-before".into()),
        };
        let cards = div()
            .flex_1()
            .flex()
            .gap(BETWEEN)
            .when(!shape.beside, |cards| cards.flex_col())
            .child(main.flex_1().min_w_0())
            .children(self.left_out(shape, cx));
        let page = page_shape()
            .min_h(relative(1.))
            .children(self.no_bin(cx))
            .children(self.failure(cx))
            .child(cards);
        let stop = matches!(body, Body::Searching) && shape.scrolls;
        let stop = stop.then(|| self.stop_below(cx));
        let page = scrolling("copies-page", &self.scroll, page);
        with_foot(page, stop)
    }

    /// The gain, and the ticks for many copies at once. Where there is little
    /// room they are always below each other, so that nothing moves when they
    /// have less to say.
    fn head(&self, shape: Shape, cx: &mut Context<Self>) -> Div {
        let copies = self.copies(cx);
        let (count, gain) = copies
            .and_then(|c| c.groups.as_ref())
            .map_or((0, 0), |g| (g.keep.len(), gain_of(&g.found)));
        let says = LiveRegion::new("copies-found", strings::found_copies(count, gain));
        let muted = cx.theme().muted_foreground;
        let about = div()
            .flex()
            .items_center()
            .gap_1()
            .text_color(muted)
            .child(strings::groups(count))
            .children(self.about_found(cx));
        let figure = div()
            .debug_selector(|| "copies-found".into())
            .relative()
            .flex()
            .items_center()
            .gap_4()
            // A reader finds all of it in one sentence.
            .child(says.absolute().size_0().overflow_hidden())
            .child(
                div()
                    .debug_selector(|| "figure".into())
                    .flex_none()
                    .text_size(if shape.scrolls { TITLE } else { LOW_FIGURE })
                    .line_height(relative(1.2))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(size(gain)),
            )
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(strings::IN_EXTRA_COPIES),
                    )
                    .child(about),
            );
        div()
            .flex_none()
            .flex()
            .gap_3()
            .px_4()
            .py_3()
            .map(|head| match shape.narrow {
                true => head.flex_col(),
                false => head.items_center().justify_between(),
            })
            .child(figure)
            .children(self.tick_buttons(cx))
    }

    /// The path of the selected copy or why it can't be ticked, and what is
    /// ticked unless that is below the page.
    fn below(&self, shape: Shape, cx: &App) -> Div {
        let notice = self.page.upgrade().and_then(|p| p.read(cx).notice());
        let notice = self.why_refused(cx).map(SharedString::from).or(notice);
        let delegate = self.table.read(cx).delegate();
        let path = self.selected.and_then(|row| delegate.copy(row));
        let path = path.map(|node| display_name(&self.scanned.result.tree.path_utf16(node)));
        let muted = cx.theme().muted_foreground;
        let says = match notice {
            Some(notice) => LiveRegion::new("copies-notice", notice)
                .truncate()
                .into_any_element(),
            None => text("copies-path", path.unwrap_or_default())
                .text_color(muted)
                .truncate()
                .into_any_element(),
        };
        let (ticked, too_much) = match shape.scrolls {
            true => (None, None),
            false => (self.ticked_line(cx), self.too_much(shape, cx)),
        };
        let line = div()
            .debug_selector(|| "copies-line".into())
            .min_h(px(20.))
            .min_w_0()
            .child(says);
        let both = div()
            .flex()
            .gap_x_4()
            .text_size(NOTE)
            .map(|both| match shape.narrow {
                true => both.flex_col(),
                false => both.items_center(),
            })
            .children(ticked)
            .child(line.when(!shape.narrow, |line| line.flex_1()));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(both)
            .children(too_much)
    }

    /// The page with the groups, or with none if none fits the filter.
    fn with_list(&self, body: &Body, shape: Shape, cx: &mut Context<Self>) -> Div {
        let again = self.start_button(cx).h(px(32.)).px_3().text_size(NOTE);
        let controls = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(self.menus(false, cx))
            .child(again);
        let filter = self.filter_field(cx);
        let controls = div()
            .flex_none()
            .flex()
            .gap_2()
            .map(|both| match shape.narrow {
                true => both.flex_col().child(controls).child(filter.w_full()),
                false => both
                    .items_center()
                    .child(controls.flex_1().min_w_0())
                    .child(filter.flex_none()),
            });
        let above = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(BETWEEN)
            .child(controls)
            .children(self.no_bin(cx))
            .children(self.failure(cx))
            .children(self.other_choices(cx));
        let list = match body {
            Body::NothingFits => div()
                .size_full()
                .px_4()
                .py_2()
                .child(
                    text("copies-nothing-fits", strings::NO_COPIES_FIT)
                        .debug_selector(|| "copies-nothing-fits".into()),
                )
                .into_any_element(),
            _ => fitted(
                &self.table,
                DataTable::new(&self.table)
                    .bordered(false)
                    .with_size(gpui_component::Size::Size(ROW))
                    .header_row_height(HEAD_ROW)
                    .focus_ring(false)
                    .accessibility_label(strings::COPIES_TABLE),
            )
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.stay_there(cx)))
            // The table would bring the row into sight and open its menu at
            // once, but knows nothing of the page around it.
            .capture_action(cx.listener(|this, _: &ShowContextMenu, _, cx| {
                if this.for_key(cx).is_none() {
                    cx.stop_propagation();
                }
            }))
            .into_any_element(),
        };
        let list = div().px_2().child(list);
        let (head, below) = (self.head(shape, cx), self.below(shape, cx));
        let card = card(cx).flex().flex_col().overflow_hidden();
        if !shape.scrolls {
            let card = card.child(head);
            let card = card.child(list.flex_1().min_h_0()).child(below);
            return page_shape()
                .size_full()
                .child(above)
                .child(card.flex_1().min_h_0());
        }
        let list = div().child(list.h(LEAST_LIST)).child(below);
        let card = card
            .child(InSight::new("copies-head", &self.scroll, head))
            .child(InSight::new("copies-list", &self.scroll, list));
        let page = page_shape()
            .child(InSight::new("copies-controls", &self.scroll, above))
            .child(card);
        let page = scrolling("copies-page", &self.scroll, page);
        with_foot(page, self.foot(shape, cx))
    }
}

/// Not the second one of a double click. The first may have been on something
/// else that was there.
fn is_first(click: &ClickEvent) -> bool {
    click.click_count() < 2
}

fn gain_of(found: &Duplicates) -> u64 {
    found.groups().map(|g| found.gain(g)).sum()
}

fn icon_of(place: LeftOut) -> Icon {
    match place {
        LeftOut::Cloud => Extra::Cloud.into(),
        LeftOut::Protected => Extra::Shield.into(),
        LeftOut::AppData => Extra::Database.into(),
        LeftOut::OtherUser => Extra::Users.into(),
        LeftOut::Cleaned => Extra::Clean.into(),
        LeftOut::Project => Extra::GitBranch.into(),
        LeftOut::Program => Extra::Package.into(),
        LeftOut::Library => Extra::Gamepad.into(),
        LeftOut::Backup => Extra::Archive.into(),
    }
}

fn page_shape() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(BETWEEN)
        .max_w(WIDEST + LEFT + RIGHT)
        .pl(LEFT)
        .pr(RIGHT)
        .pb_4()
}

/// A page that scrolls, with something below it that is always in sight.
fn with_foot(page: Div, foot: Option<Div>) -> Div {
    let both = div().flex_1().min_h_0().flex().flex_col();
    both.child(page).children(foot)
}

/// Three pages in the corner of the blue card. A contrast theme has nothing
/// that is only pretty.
fn picture(cx: &App) -> Option<Div> {
    if current(cx).windows.contrast.is_some() {
        return None;
    }
    let (pages, ink) = page_picture();
    let line = |width: f32| div().w(px(width)).h(px(10.)).rounded(PART_CORNER).bg(ink);
    let pages = pages.into_iter().zip(0_u8..).map(|(paper, i)| {
        let i = f32::from(i);
        div()
            .absolute()
            .left(px(i * 84.))
            .top(px(40. - i * 20.))
            .w(px(150.))
            .h(px(220.))
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .rounded(BOX_CORNER)
            .bg(paper)
            .child(line(50.))
            .child(line(96.))
            .child(line(72.))
    });
    let room = div().absolute().right(px(32.)).bottom_0();
    Some(room.w(px(318.)).h(px(180.)).children(pages))
}

/// How the page shares its room.
#[derive(Copy, Clone)]
struct Shape {
    /// The window is so low that the page scrolls, and not only the list.
    scrolls: bool,
    /// What is left out stands beside the rest, not below it.
    beside: bool,
    /// The buttons are below the figure.
    narrow: bool,
    has_picture: bool,
}

impl Shape {
    fn of(window: &Window) -> Self {
        let size = window.viewport_size();
        let width = (size.width - beside_page(window)).min(WIDEST);
        let beside = width >= BESIDE_FROM;
        let card = if beside { width - LEFT_OUT } else { width };
        let narrow = width < NARROW_BELOW;
        let tall_from = if narrow { NARROW_TALL_FROM } else { TALL_FROM };
        Shape {
            scrolls: size.height < tall_from,
            beside,
            narrow,
            has_picture: size.height >= PICTURE_FROM.height && card >= PICTURE_FROM.width,
        }
    }
}

impl Render for DuplicatesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.body(cx);
        let shape = Shape::of(window);
        let list = matches!(body, Body::List);
        self.drawn = self.selected_at(cx).filter(|_| list);
        self.scrolls = shape.scrolls;
        self.window = window.viewport_size();
        let kept = self
            .kept
            .filter(|kept| list && !self.has_plan(cx) && *kept == self.room_now(kept.height, cx));
        self.kept = kept;
        let page = div()
            .id("duplicates-page")
            .track_scroll(&self.place)
            .debug_selector(|| "duplicates".into())
            .size_full()
            .when_some(kept, |page, kept| page.max_h(kept.height))
            .key_context("Duplicates")
            // Before the box under the mouse says which one it is.
            .capture_any_mouse_down(cx.listener(|this, press: &MouseDownEvent, _, _| {
                this.on_box = false;
                this.strays = false;
                if press.click_count < 2 {
                    this.pressed = None;
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.let_go(cx)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.let_go(cx)),
            )
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(|this, _: &GoInto, window, cx| {
                if let Some(row) = this.for_key(cx) {
                    this.enter(row, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Tick, _, cx| this.tick_selected(cx)))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| {
                let row = this.for_key(cx);
                let delegate = this.table.read(cx).delegate();
                if let Some(node) = row.and_then(|row| delegate.copy(row)) {
                    this.refused = None;
                    let _ = this.page.update(cx, |page, cx| page.copy_path(node, cx));
                }
            }))
            // They are for the entry selected in Files, which is out of
            // sight. A copy is ticked here, so that one of them stays.
            .on_action(|_: &AddToPlan, _, _| {})
            .on_action(|_: &GoUp, _, _| {})
            .flex()
            .flex_col();
        match body {
            Body::Not(why) => {
                let icon = Icon::new(IconName::Copy).flex_none();
                let icon = icon.text_color(cx.theme().muted_foreground);
                let says = text("copies-not", why)
                    .debug_selector(|| "copies-not".into())
                    .track_focus(&self.nothing);
                let card = card(cx).px_4().py_5().flex().items_center().gap_3();
                page.child(page_shape().child(card.child(icon).child(says.min_w_0())))
            }
            Body::Before | Body::NothingFound | Body::Searching => {
                page.child(self.without_list(&body, shape, cx))
            }
            Body::NothingFits | Body::List => page.child(self.with_list(&body, shape, cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::tree::{NodeFlags, Sizes, TreeBuilder};
    use space_hunter_core::volume::{VolumeEntry, VolumeInfo};

    use super::super::volume::Place;
    use super::super::volume::tests::{find, open, rows as files};
    use super::*;
    use crate::session::testing::{Fake, copies, tree_of_files, volume};
    use crate::session::{Stage, VolumeState};

    const C: &str = "C:\\";

    fn fake() -> Fake {
        fake_on(|_| ())
    }

    fn fake_on(change: impl FnOnce(&mut VolumeInfo)) -> Fake {
        let (fake, mut volume) = (Fake::default(), volume(C));
        change(&mut volume);
        fake.add(VolumeEntry::Ready(volume));
        fake.set_tree(copies);
        fake
    }

    struct Test {
        fake: Fake,
        view: Entity<VolumeView>,
    }

    /// The page, not searched yet.
    fn page(fake: Fake, cx: &mut TestAppContext) -> (Test, VisualTestContext) {
        let (view, mut cx) = open(&fake, cx);
        let t = Test { fake, view };
        t.go(Place::Duplicates, &mut cx);
        (t, cx)
    }

    fn searched(fake: Fake, cx: &mut TestAppContext) -> (Test, VisualTestContext) {
        let (t, mut cx) = page(fake, cx);
        t.click("copies-start", &mut cx);
        t.view
            .update_in(&mut cx, |v, window, cx| v.focus(window, cx));
        cx.run_until_parked();
        (t, cx)
    }

    fn shows(id: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(id).is_some()
    }

    /// A button acts when the key goes up.
    fn press_enter(cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
    }

    impl Test {
        fn go(&self, place: Place, cx: &mut VisualTestContext) {
            self.view
                .update_in(cx, |v, window, cx| v.set_place(place, window, cx));
            self.done(cx);
        }

        fn done(&self, cx: &mut VisualTestContext) {
            cx.run_until_parked();
            cx.executor().advance_clock(PAUSE);
            cx.run_until_parked();
            self.fake.run_jobs(cx);
            cx.run_until_parked();
        }

        fn click(&self, id: &'static str, cx: &mut VisualTestContext) {
            cx.run_until_parked();
            let bounds = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}"));
            cx.simulate_click(bounds.center(), Modifiers::default());
            self.done(cx);
        }

        fn keys(&self, keys: &str, cx: &mut VisualTestContext) {
            cx.simulate_keystrokes(keys);
            self.done(cx);
        }

        fn read<R>(&self, cx: &VisualTestContext, f: impl FnOnce(&DuplicatesView, &App) -> R) -> R {
            self.view
                .read_with(cx, |v, cx| f(v.duplicates().read(cx), cx))
        }

        /// As `*[x] name folder size`, with `*` for the selected one, `[-]`
        /// for a box that is off and nothing where there is no box.
        fn rows(&self, cx: &VisualTestContext) -> Vec<String> {
            self.read(cx, |v, cx| {
                let d = v.table.read(cx).delegate();
                let row = |&row: &Row| {
                    let star = if v.selected == Some(row) { "*" } else { "" };
                    let tick = match d.ticked(row, cx) {
                        Some((true, _)) => "[x] ",
                        Some((false, None)) => "[ ] ",
                        Some((false, Some(_))) => "[-] ",
                        None => "",
                    };
                    let cells = [Col::Name, Col::Folder, Col::CanGo];
                    let cells = cells.into_iter().filter_map(|c| d.cell(row, c));
                    format!("{star}{tick}{}", cells.collect::<Vec<_>>().join(" "))
                };
                d.rows.iter().map(row).collect()
            })
        }

        fn note(&self, at: usize, cx: &VisualTestContext) -> Option<String> {
            self.read(cx, |v, cx| {
                let d = v.table.read(cx).delegate();
                d.note(d.rows[at], cx)
            })
        }

        fn says(&self, at: usize, cx: &VisualTestContext) -> String {
            self.read(cx, |v, cx| {
                let d = v.table.read(cx).delegate();
                d.row_label(at, cx).unwrap().to_string()
            })
        }

        fn ticked(&self, cx: &VisualTestContext) -> usize {
            self.read(cx, |v, _| v.sums.ticked)
        }

        fn why_not(&self, cx: &VisualTestContext) -> &'static str {
            self.read(cx, |v, cx| match v.body(cx) {
                Body::Not(why) => why,
                Body::Before => "before",
                Body::Searching => "searching",
                Body::NothingFound => "nothing found",
                Body::NothingFits => "nothing fits",
                Body::List => "list",
            })
        }

        fn table_has_keyboard(&self, cx: &mut VisualTestContext) -> bool {
            let table = self.read(cx, |v, _| v.table.clone());
            cx.update(|window, cx| table.focus_handle(cx).is_focused(window))
        }
    }

    const FOUND: [&str; 7] = [
        "*a.jpg 10.0 MiB",
        "[ ] a.jpg C:\\photos 5.0 MiB",
        "[ ] a.jpg C:\\other 5.0 MiB",
        "[ ] a.jpg C:\\photos\\old 5.0 MiB",
        "b.jpg 3.0 MiB",
        "[ ] b.jpg C:\\photos 3.0 MiB",
        "[ ] b.jpg C:\\other 3.0 MiB",
    ];

    #[gpui::test]
    fn page_says_what_it_reads_before_it_does(cx: &mut TestAppContext) {
        let (t, mut cx) = page(fake(), cx);
        let cx = &mut cx;
        assert_eq!(t.why_not(cx), "before");
        assert!(shows("copies-before", cx) && shows("copies-much", cx));
        assert!(t.fake.compared().is_empty());
        // Enter starts it, and stops it again.
        let start = t.read(cx, |v, _| v.start.clone());
        assert!(cx.update(|window, _| start.is_focused(window)));
        press_enter(cx);
        assert!(shows("copies-progress", cx));
        press_enter(cx);
        assert!(!shows("copies-progress", cx));
        t.fake.run_jobs(cx);
        assert_eq!(t.why_not(cx), "before");
        press_enter(cx);
        t.done(cx);
        assert_eq!(t.why_not(cx), "list");
        // Its button is still what the keyboard is on.
        assert!(cx.update(|window, _| start.is_focused(window)));
    }

    #[gpui::test]
    fn nothing_is_ticked_after_a_search(cx: &mut TestAppContext) {
        let (t, cx) = searched(fake(), cx);
        assert_eq!(t.rows(&cx), FOUND);
        assert_eq!(t.ticked(&cx), 0);
    }

    #[gpui::test]
    fn last_copy_has_no_box_to_tick(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.click("copy-tick-5", cx);
        let rows = t.rows(cx);
        assert_eq!(rows[5], "*[x] b.jpg C:\\photos 3.0 MiB");
        assert_eq!(rows[6], "[-] b.jpg C:\\other 3.0 MiB");
        assert!(t.note(6, cx).unwrap().starts_with(strings::ONE_COPY_STAYS));
        // Neither the mouse nor the keyboard gets past that.
        t.click("copy-tick-6", cx);
        assert_eq!(t.ticked(cx), 1);
        t.read(cx, |v, _| v.table.clone())
            .update(cx, |t, cx| t.set_selected_row(6, cx));
        t.keys("space", cx);
        assert_eq!(t.ticked(cx), 1);
        let why = t.read(cx, |v, cx| v.why_refused(cx));
        assert_eq!(why.as_deref(), Some(strings::ONE_COPY_STAYS));
        // It is free again when the other one is.
        t.click("copy-tick-5", cx);
        assert_eq!(t.rows(cx)[6], "[ ] b.jpg C:\\other 3.0 MiB");
    }

    #[gpui::test]
    fn tick_all_acts_on_the_filtered_groups(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        let more = |cx: &VisualTestContext| t.read(cx, |v, _| (v.sums.more, v.sums.in_groups));
        assert_eq!(more(cx), (3, 2));
        t.click("copies-filter", cx);
        cx.simulate_input("B.JP");
        t.done(cx);
        assert_eq!((t.rows(cx).len(), more(cx)), (3, (1, 1)));
        t.click("tick-all-but", cx);
        assert_eq!((t.ticked(cx), more(cx)), (1, (0, 0)));
        // Said by the group as well, which may be closed.
        assert!(t.says(0, cx).starts_with("b.jpg, 2 copies · 1 ticked"));
        // A folder fits as well, and the whole group is shown.
        t.click("copies-filter", cx);
        t.keys("escape", cx);
        cx.simulate_input("photos\\old");
        t.done(cx);
        assert_eq!(t.rows(cx).len(), 4);
        t.keys("escape", cx);
        cx.simulate_input("nowhere");
        t.done(cx);
        assert_eq!(t.why_not(cx), "nothing fits");
        assert!(shows("copies-nothing-fits", cx) && shows("copies-filter", cx));
        t.keys("escape", cx);
        assert_eq!((t.rows(cx).len(), t.ticked(cx)), (7, 1));
        t.click("untick-all", cx);
        assert_eq!(t.ticked(cx), 0);
    }

    #[gpui::test]
    fn suggestion_shows_its_reason(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_tree(|root| {
            let files = [(r"photos\a.jpg", 5), (r"Downloads\a.jpg", 5)];
            tree_of_files(root, &files)
        });
        let (t, mut cx) = searched(fake, cx);
        let cx = &mut cx;
        let rows = t.rows(cx);
        let at = rows.iter().position(|r| r.contains("photos")).unwrap();
        assert_eq!(
            t.note(at, cx).unwrap(),
            strings::suggested(Why::NotInDownloads)
        );
        assert_eq!(t.note(3 - at, cx), None);
        t.click("tick-all-but", cx);
        assert!(t.rows(cx)[3 - at].starts_with("[x]"));
    }

    #[gpui::test]
    fn linked_copies_have_to_stay(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_tree(|root| {
            let files = [(r"x\a.jpg", 5), (r"y\a linked.jpg", 5)];
            tree_of_files(root, &files)
        });
        let (t, cx) = searched(fake, cx);
        let rows = t.rows(&cx);
        let at = rows
            .iter()
            .position(|r| r.contains("linked.jpg C:"))
            .unwrap();
        assert!(rows[at].starts_with("[-]"), "{rows:?}");
        let why = strings::stays(space_hunter_core::duplicates::Stays::HardLinked);
        assert_eq!(t.note(at, &cx).unwrap(), why);
    }

    #[gpui::test]
    fn show_in_files_selects_it(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.keys("right down down enter", cx);
        t.view.read_with(cx, |v, cx| {
            assert_eq!(v.place(), Place::Files);
            let node = v.selection().node.unwrap();
            let path = v.scanned().result.tree.path_utf16(node);
            assert_eq!(display_name(&path), r"C:\photos\old\a.jpg");
            assert!(!v.is_picked(node, cx));
        });
        assert!(files(&t.view, cx).iter().any(|r| r.contains("*a.jpg")));
    }

    #[gpui::test]
    fn copies_in_a_folder_are_ticked(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        let photos = find(&t.view, "photos", cx);
        let page = t.view.read_with(cx, |v, _| v.duplicates().clone());
        page.update(cx, |v, cx| v.tick_in_folder(photos, cx));
        t.done(cx);
        let rows = t.rows(cx);
        assert_eq!(t.ticked(cx), 3, "{rows:?}");
        assert!(rows[2].starts_with("[-]") && rows[6].starts_with("[-]"));
        // What the filter hides is left alone.
        t.click("untick-all", cx);
        t.click("copies-filter", cx);
        cx.simulate_input("b.jp");
        t.done(cx);
        page.update(cx, |v, cx| v.tick_in_folder(photos, cx));
        assert_eq!(t.ticked(cx), 1);
    }

    /// The list follows the filter a moment later.
    #[gpui::test]
    fn bulk_ticks_follow_what_was_just_typed(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.click("copies-filter", cx);
        cx.simulate_input("b.jp");
        assert_eq!(t.rows(cx).len(), 7, "not yet");
        t.view
            .read_with(cx, |v, _| v.duplicates().clone())
            .update(cx, |v, cx| v.tick_all_but_suggested(cx));
        assert_eq!((t.rows(cx).len(), t.ticked(cx)), (3, 1));
    }

    #[gpui::test]
    fn choice_made_by_hand_is_not_reversed(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        let suggested = (0..7).find(|&i| t.note(i, cx).is_some()).unwrap();
        t.view
            .read_with(cx, |v, _| v.duplicates().clone())
            .update(cx, |v, cx| {
                let row = v.table.read(cx).delegate().rows[suggested];
                v.tick(row, cx);
            });
        let before = t.ticked(cx);
        assert_eq!(before, 1);
        let more = t.read(cx, |v, _| v.sums.more);
        t.click("tick-all-but", cx);
        assert_eq!(t.ticked(cx), before + more);
        assert!(t.rows(cx)[suggested].starts_with("[x]"));
    }

    #[gpui::test]
    fn copies_are_one_row_in_clean_up(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.click("tick-all-but", cx);
        t.go(Place::Cleanup, cx);
        let cleanup = t.view.read_with(cx, |v, _| v.cleanup().clone());
        let row = cleanup.read_with(cx, |c, cx| c.row_with(strings::EXTRA_COPIES, cx));
        let (at, says) = row.expect("no row");
        for part in [
            "13.0 MiB",
            "3 copies",
            strings::RECYCLED,
            "Review",
            "ticked",
        ] {
            assert!(says.contains(part), "{says}");
        }
        // It can't be deleted for good instead (R137).
        cleanup.update(cx, |c, cx| c.select_row(at, cx));
        t.done(cx);
        assert!(!shows("switch", cx));
        t.keys("space", cx);
        let row = cleanup.read_with(cx, |c, cx| c.row_with(strings::EXTRA_COPIES, cx));
        assert!(row.is_none());
        t.go(Place::Duplicates, cx);
        assert_eq!(t.ticked(cx), 0);
    }

    fn review(t: &Test, cx: &mut VisualTestContext) {
        let session = t.view.read_with(cx, |v, _| v.session().clone());
        let scanned = t.view.read_with(cx, |v, _| v.scanned().clone());
        session.update(cx, |s, cx| s.review(&scanned, cx));
        t.done(cx);
        session.read_with(cx, |s, _| {
            assert!(matches!(s.stage(), Some(Stage::Review(_))))
        });
    }

    #[gpui::test]
    fn review_names_the_copy_that_stays(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.click("tick-all-but", cx);
        review(&t, cx);
        for line in ["review-copy-0", "review-copy-1", "review-copy-2"] {
            assert!(shows(line, cx), "{line}");
        }
        assert!(!shows("more-copies", cx) && !shows("review-held-back", cx));
    }

    #[gpui::test]
    fn a_long_review_grows_on_request(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_tree(|root| groups_of(root, 30));
        let (t, mut cx) = searched(fake, cx);
        let cx = &mut cx;
        t.click("tick-all-but", cx);
        assert_eq!(t.ticked(cx), 60);
        review(&t, cx);
        cx.simulate_resize(gpui::size(px(1360.), px(4000.)));
        assert!(shows("review-copy-19", cx) && !shows("review-copy-20", cx));
        t.click("more-copies", cx);
        assert!(shows("review-copy-59", cx) && !shows("more-copies", cx));
    }

    #[gpui::test]
    fn held_back_copies_are_explained(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.click("copy-tick-6", cx);
        let photos = find(&t.view, "photos", cx);
        t.view.update(cx, |v, cx| v.pick(photos, cx));
        t.go(Place::Cleanup, cx);
        let cleanup = t.view.read_with(cx, |v, _| v.cleanup().clone());
        let row = cleanup.read_with(cx, |c, cx| c.row_with(strings::EXTRA_COPIES, cx));
        let says = row.expect("no row").1;
        assert!(says.contains(&strings::held_back(1)), "{says}");
        review(&t, cx);
        assert!(shows("review-held-back", cx));
    }

    fn pick(t: &Test, folder: &str, cx: &mut VisualTestContext) {
        let node = find(&t.view, folder, cx);
        t.view.update(cx, |v, cx| v.pick(node, cx));
        t.done(cx);
    }

    /// The same set-up as above, seen on the page itself.
    #[gpui::test]
    fn page_says_that_a_ticked_copy_is_held_back(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.click("copy-tick-6", cx);
        assert!(t.says(4, cx).contains("1 stays, 1 goes"));
        pick(&t, "photos", cx);
        // The ticked one stays, and the one that isn't ticked goes.
        let says = t.says(4, cx);
        assert!(says.contains("2 copies · 1 ticked"), "{says}");
        assert!(says.contains("1 stays, 1 goes"), "{says}");
        let held = t.note(6, cx).unwrap();
        assert!(held.starts_with("Stays, although it is ticked"), "{held}");
        assert!(t.says(6, cx).contains(&held));
        let goes = t.note(5, cx).unwrap();
        assert!(goes.starts_with(r"Goes with C:\photos"), "{goes}");
        assert!(!goes.contains(strings::ONE_COPY_STAYS), "{goes}");
        assert!(t.says(5, cx).contains(&goes));
    }

    #[gpui::test]
    fn copies_in_a_picked_folder_go_with_it(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        assert!(t.says(0, cx).contains("3 copies, 3 stay"));
        pick(&t, "photos", cx);
        let says = t.says(0, cx);
        assert!(says.contains("3 copies · 2 go"), "{says}");
        assert!(says.contains("1 stays, 2 go"), "{says}");
        for (row, goes) in [(1, true), (2, false), (3, true)] {
            let note = t.note(row, cx).unwrap_or_default();
            assert_eq!(note.contains(r"Goes with C:\photos"), goes, "{note}");
        }
        assert_eq!(t.ticked(cx), 0);
    }

    /// Whatever is ticked and picked: the page says of each group what the
    /// plan takes of it, and on each copy whether it is one of them.
    #[gpui::test]
    fn page_says_what_the_plan_does(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        let mut seed = 7_u64;
        let mut below = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let page = t.view.read_with(cx, |v, _| v.duplicates().clone());
        let session = t.view.read_with(cx, |v, _| v.session().clone());
        let scanned = t.view.read_with(cx, |v, _| v.scanned().clone());
        let tree = &scanned.result.tree;
        let mut nodes: Vec<NodeId> = tree.children(tree.root()).collect();
        for at in 0..tree.len() - 1 {
            nodes.extend(tree.children(nodes[at]));
        }
        let (mut held, mut along) = (0, 0);
        for _ in 0..150 {
            match below(3) {
                0 => {
                    let node = nodes[below(nodes.len() as u64) as usize];
                    let on = below(2) == 0;
                    session.update(cx, |s, cx| s.set_picked(&scanned, node, on, cx));
                }
                _ => {
                    let copy = [1, 2, 3, 5, 6][below(5) as usize];
                    page.update(cx, |v, cx| {
                        let row = v.table.read(cx).delegate().rows[copy];
                        v.tick(row, cx);
                    });
                }
            }
            t.done(cx);
            t.read(cx, |v, cx| {
                assert_eq!(v.sums, v.table.read(cx).delegate().sums(cx))
            });
            let targets: Vec<Vec<u16>> = session.read_with(cx, |s, _| {
                let planned = s.cleanup(C).unwrap().planned.clone().unwrap();
                let items = planned.built.plan.items().iter();
                let paths = items.flat_map(|i| match &i.action {
                    PlanAction::Paths(targets) => &targets[..],
                    _ => &[],
                });
                paths.map(|t| t.path.clone()).collect()
            });
            let goes = |row: usize, cx: &VisualTestContext| {
                let node = t.read(cx, |v, cx| {
                    let d = v.table.read(cx).delegate();
                    d.copy(d.rows[row]).unwrap()
                });
                let path = String::from_utf16_lossy(&tree.path_utf16(node));
                targets.iter().any(|t| {
                    let t = String::from_utf16_lossy(t);
                    path == t || path.starts_with(&format!("{t}\\"))
                })
            };
            for (group, copies) in [(0, 1..4), (4, 5..7)] {
                let all = copies.len();
                let go = copies.clone().filter(|&c| goes(c, cx)).count();
                let says = t.says(group, cx);
                let claim = strings::copies_that_go(all, go);
                assert!(says.contains(&claim), "{says}, but {claim}");
                for copy in copies {
                    let says = t.says(copy, cx);
                    let goes = goes(copy, cx);
                    let ticked = says.contains(", ticked");
                    held += usize::from(ticked && !goes);
                    along += usize::from(!ticked && goes);
                    let held = says.contains("Stays, although it is ticked");
                    assert_eq!(held, ticked && !goes, "{says}");
                    assert!(ticked || says.contains("Goes") == goes, "{says}");
                    let stays = says.contains(strings::ONE_COPY_STAYS);
                    assert!(!(goes && stays), "{says}");
                }
            }
        }
        assert!(held > 10 && along > 10, "{held} {along}");
    }

    /// Until there is a plan of the choices as they are now.
    #[gpui::test]
    fn page_claims_nothing_without_a_plan(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        let page = t.view.read_with(cx, |v, _| v.duplicates().clone());
        page.update(cx, |v, cx| {
            let row = v.table.read(cx).delegate().rows[1];
            v.tick(row, cx);
        });
        let says = t.says(0, cx);
        assert!(says.contains("3 copies · 1 ticked"), "{says}");
        assert!(!says.contains(" stay") && !says.contains("goes"), "{says}");
        // Nor do the copies in it.
        let rows = |cx: &VisualTestContext| (0..7).map(|row| t.says(row, cx)).collect::<Vec<_>>();
        assert!(rows(cx).iter().all(|says| claims(says).is_none()));
        t.done(cx);
        assert!(t.says(0, cx).contains("2 stay, 1 goes"));
    }

    /// What it says of what stays and what goes.
    fn claims(says: &str) -> Option<&str> {
        let words = [" stay", "Stay", "goes", "Goes", " go,", "keeps"];
        words.iter().any(|w| says.contains(w)).then_some(says)
    }

    /// Two files that are there twice, and one of them with another path.
    fn with_link() -> Fake {
        let fake = fake();
        fake.set_tree(|root| {
            let files = [(r"photos\b.jpg", 5), (r"other\b.jpg", 5), ("alone", 1)];
            let more = [(r"other\c.jpg", 3), (r"other\c linked.jpg", 3)];
            tree_of_files(root, &[&files[..], &more[..]].concat())
        });
        fake
    }

    /// The row of the copy with that name and folder.
    fn row_of(t: &Test, is: &str, cx: &VisualTestContext) -> usize {
        let rows = t.rows(cx);
        let at = rows.iter().position(|r| r.contains(is));
        at.unwrap_or_else(|| panic!("no {is} in {rows:?}"))
    }

    /// All that the page says of its copies: the rows, the notes and tooltips
    /// of the boxes, and why the last tick did nothing.
    fn all_said(t: &Test, cx: &VisualTestContext) -> Vec<String> {
        t.read(cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let mut said: Vec<String> = v.why_refused(cx).into_iter().collect();
            for (at, &row) in d.rows.iter().enumerate() {
                said.extend(d.row_label(at, cx).map(String::from));
                said.extend(d.note(row, cx));
                if let (Some(node), Some((_, Some(why)))) = (d.copy(row), d.ticked(row, cx)) {
                    said.push(d.cannot_tick(node, why, cx));
                }
            }
            said
        })
    }

    /// What a screen reader is told of the last line of the list.
    fn is_told(t: &Test, says: &str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        let why = t.read(cx, |v, cx| v.why_refused(cx));
        let tree = cx.update(|window, _| window.debug_a11y_tree_json());
        why.as_deref() == Some(says) && tree.unwrap().contains(says)
    }

    #[gpui::test]
    fn copies_claim_nothing_without_a_plan(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(with_link(), cx);
        let cx = &mut cx;
        cx.simulate_accessibility_activation();
        t.click(
            format!("copy-tick-{}", row_of(&t, r"b.jpg C:\other", cx)).leak(),
            cx,
        );
        let last = row_of(&t, r"b.jpg C:\photos", cx);
        let linked = row_of(&t, "linked.jpg C:", cx);
        let session = t.view.read_with(cx, |v, _| v.session().clone());
        let scanned = t.view.read_with(cx, |v, _| v.scanned().clone());
        let picked = find(&t.view, "alone", cx);
        // It takes no copy along, but the plan is made again for it.
        let again = |on: bool, cx: &mut VisualTestContext| {
            session.update(cx, |s, cx| s.set_picked(&scanned, picked, on, cx));
            cx.run_until_parked();
        };
        let nothing_said = |what: &str, cx: &mut VisualTestContext| {
            for row in [last, linked] {
                select_row(&t, row, cx);
                cx.simulate_keystrokes("space");
                cx.run_until_parked();
                let all = all_said(&t, cx);
                let claims: Vec<_> = all.iter().filter_map(|says| claims(says)).collect();
                assert!(claims.is_empty(), "{what}: {claims:#?}");
                let why = all
                    .iter()
                    .filter(|says| says.starts_with("Can't be ticked: "));
                // The tooltips, and the last tick.
                assert!(why.count() >= 3, "{what}: {all:#?}");
            }
            assert!(is_told(
                &t,
                "Can't be ticked: it has another path (hard link)",
                cx
            ));
        };
        again(true, cx);
        nothing_said("being made", cx);
        t.fake.drop_jobs();
        nothing_said("broke off", cx);
        again(false, cx);
        t.done(cx);
        let said = all_said(&t, cx);
        for says in [
            strings::ONE_COPY_STAYS,
            "Stays: it has another path (hard link)",
        ] {
            assert!(said.iter().any(|s| s == says), "{said:#?}");
        }
        t.fake.fail("setup");
        session.update(cx, |s, cx| s.load_config(cx));
        t.done(cx);
        assert_eq!(t.why_not(cx), "list");
        nothing_said("the Findings are not known", cx);
    }

    /// The words follow the plan, also after the tick was refused.
    #[gpui::test]
    fn refused_tick_says_that_it_goes_already(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        cx.simulate_accessibility_activation();
        // Of b.jpg the one in the other folder.
        t.click("copy-tick-6", cx);
        pick(&t, "photos", cx);
        select_row(&t, 5, cx);
        cx.simulate_keystrokes("space");
        // At once, and not only after some job.
        assert!(is_told(&t, strings::GOES_ALREADY, cx));
        assert_eq!(t.fake.waiting_jobs(), 0, "the plan is made again");
        t.done(cx);
        assert!(is_told(&t, strings::GOES_ALREADY, cx));
        // While another one is made, and once that broke off.
        let node = find(&t.view, "c.jpg", cx);
        t.view.update(cx, |v, cx| v.pick(node, cx));
        cx.simulate_keystrokes("space");
        let neutral = "Can't be ticked: the other copies are ticked";
        assert!(is_told(&t, neutral, cx));
        t.fake.drop_jobs();
        cx.simulate_keystrokes("space");
        assert!(is_told(&t, neutral, cx));
        t.view.update(cx, |v, cx| v.pick(node, cx));
        t.done(cx);
        cx.simulate_keystrokes("space");
        assert!(is_told(&t, strings::GOES_ALREADY, cx));
        // It says nothing any more once that could be ticked.
        t.click("copy-tick-6", cx);
        assert_eq!(t.read(cx, |v, cx| v.why_refused(cx)), None);
        assert_eq!(t.ticked(cx), 0);
    }

    #[gpui::test]
    fn too_much_for_the_bin_is_said_early(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_bin(RecycleCapacity::Free(12 << 20));
        let (t, mut cx) = searched(fake, cx);
        let cx = &mut cx;
        t.click("copy-tick-1", cx);
        t.click("copy-tick-2", cx);
        assert!(!shows("copies-too-much", cx));
        t.click("copy-tick-5", cx);
        assert!(shows("copies-too-much", cx));
    }

    /// After a click on the button for all of them, which is at the top.
    #[gpui::test]
    fn too_much_for_the_bin_is_in_sight_at_once(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_bin(RecycleCapacity::Free(12 << 20));
        let (t, mut cx) = searched(fake, cx);
        let cx = &mut cx;
        let sizes = [
            (1000., 600.),
            (1000., 640.),
            (760., 560.),
            (760., 700.),
            (720., 480.),
        ];
        for size in sizes {
            cx.simulate_resize(gpui::size(px(size.0), px(size.1)));
            assert!(shows("copies-ticked", cx));
            t.click("tick-all-but", cx);
            assert_eq!(t.ticked(cx), 3);
            let low = cx.debug_bounds("plan-bar").unwrap().top();
            for id in ["copies-ticked", "copies-too-much"] {
                let there = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}"));
                assert!(there.bottom() <= low, "{id} in {size:?}: {there:?} {low:?}");
            }
            t.click("untick-all", cx);
        }
    }

    /// gpui drops one of two elements with the same name, or stops the app.
    #[gpui::test]
    fn a_screen_reader_gets_a_failure_beside_the_list(cx: &mut TestAppContext) {
        let fake = fake();
        let (t, mut cx) = searched(fake, cx);
        let cx = &mut cx;
        cx.simulate_accessibility_activation();
        t.fake.fail("compare");
        t.click("copies-start", cx);
        assert_eq!(t.why_not(cx), "list");
        t.read(cx, |v, cx| assert!(v.copies(cx).unwrap().failed.is_some()));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tree = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .unwrap();
        assert!(tree.contains("at least 13.0 MiB"), "{tree}");
        let why = t.read(cx, |v, cx| v.result(cx));
        assert!(tree.contains(&why), "{why} is not in {tree}");
    }

    #[gpui::test]
    fn each_empty_state_says_why(cx: &mut TestAppContext) {
        let (t, mut cx1) = page(fake(), cx);
        assert_eq!(t.why_not(&cx1), "before");
        let session = t.view.read_with(&cx1, |v, _| v.session().clone());
        t.click("copies-start", &mut cx1);
        t.click("copy-tick-5", &mut cx1);
        review(&t, &mut cx1);
        session.update(&mut cx1, |s, cx| s.run_reviewed(cx));
        t.done(&mut cx1);
        session.update(&mut cx1, |s, cx| s.leave_stage(cx));
        t.done(&mut cx1);
        assert_eq!(t.why_not(&cx1), strings::SCAN_FOR_COPIES);
        assert!(shows("copies-not", &mut cx1) && !shows("copies-start", &mut cx1));

        let network = fake_on(|v| v.kind = VolumeKind::Network);
        let (t, mut cx1) = page(network, cx);
        assert_eq!(t.why_not(&cx1), strings::NO_COPIES_ON_NETWORK);
        assert!(shows("copies-not", &mut cx1) && !shows("copies-start", &mut cx1));

        // The same size, but not the same.
        let different = fake();
        different.set_tree(|root| tree_of_files(root, &[("a", 5), ("b", 5)]));
        let (t, mut cx1) = searched(different, cx);
        assert_eq!(t.why_not(&cx1), "nothing found");
        // Where it didn't look is still there to read.
        assert!(shows("copies-before", &mut cx1) && shows("copies-start", &mut cx1));

        let broken = fake();
        broken.fail("compare");
        let (t, mut cx1) = searched(broken, cx);
        assert_eq!(t.why_not(&cx1), "before");
        t.read(&cx1, |v, cx| {
            assert!(v.copies(cx).unwrap().failed.is_some())
        });
        assert!(shows("copies-found", &mut cx1));
    }

    #[gpui::test]
    fn cloud_folders_are_named_before_the_search(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_tree(with_cloud);
        let (t, mut cx) = page(fake, cx);
        let cx = &mut cx;
        assert!(shows("copies-left-out-0", cx));
        t.read(cx, |v, cx| {
            let ahead = v.copies(cx).unwrap().ahead.clone().unwrap();
            assert!(ahead.left_out(LeftOut::Cloud).folders > 0);
        });
        assert_eq!(strings::left_out_place(LeftOut::Cloud).0, "Cloud folders");
    }

    #[gpui::test]
    fn no_bin_means_no_boxes(cx: &mut TestAppContext) {
        let fake = fake_on(|v| v.kind = VolumeKind::Removable);
        fake.set_bin(RecycleCapacity::Disabled);
        let (t, mut cx) = page(fake, cx);
        let cx = &mut cx;
        assert!(shows("copies-no-bin", cx));
        t.click("copies-start", cx);
        assert_eq!(t.why_not(cx), "list");
        assert!(shows("copies-no-bin", cx) && !shows("copies-ticked", cx));
        for id in ["copy-tick-1", "tick-all-but", "untick-all"] {
            assert!(!shows(id, cx), "{id}");
        }
        assert_eq!(t.rows(cx)[1], "a.jpg C:\\photos 5.0 MiB");
        t.view.update_in(cx, |v, window, cx| v.focus(window, cx));
        t.keys("down space", cx);
        assert_eq!(t.ticked(cx), 0);
    }

    #[gpui::test]
    fn reachable_by_keyboard(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        assert!(t.table_has_keyboard(cx));
        // Closes and opens a group, and ticks in it.
        t.keys("left", cx);
        assert_eq!(t.rows(cx).len(), 4);
        t.keys("enter", cx);
        assert_eq!(t.rows(cx).len(), 7);
        t.keys("right space", cx);
        assert_eq!(t.rows(cx)[1], "*[x] a.jpg C:\\photos 5.0 MiB");
        assert_eq!(
            t.says(1, cx),
            "a.jpg, copy 1 of 3, ticked, in C:\\photos, Can go: 5.0 MiB, Last modified: "
        );
        t.keys("left", cx);
        assert!(t.rows(cx)[0].starts_with('*'));
        // What is done with the entry in Files does nothing here.
        t.keys("delete backspace", cx);
        let session = t.view.read_with(cx, |v, _| v.session().clone());
        session.read_with(cx, |s, _| {
            assert!(s.cleanup(C).unwrap().basket.picked().is_empty());
        });
        // From the filter down into the list.
        t.click("copies-filter", cx);
        assert!(!t.table_has_keyboard(cx));
        t.keys("down", cx);
        assert!(t.table_has_keyboard(cx));
        // A small window has all of it.
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        assert!(shows("copies-ticked", cx) && shows("copy-tick-1", cx));
    }

    fn sizes(bytes: u64) -> Sizes {
        Sizes {
            allocated: bytes,
            logical: bytes,
        }
    }

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// `n` files, each in three folders.
    fn groups_of(root: &str, n: u64) -> Tree {
        let mut b = TreeBuilder::new(0, &utf16(root.trim_end_matches('\\')));
        for f in 1..=3 {
            b.push_dir(f, 0, &utf16(&format!("folder {f}")), 0, NodeFlags::empty());
            for g in 0..n {
                // By the size alone it is known which ones are the same.
                let (name, size) = (utf16(&format!("a {g}")), sizes((2 << 20) + (g << 12)));
                b.push_file(f, &name, size, 0, NodeFlags::empty(), None);
            }
        }
        b.build()
    }

    /// With many copies that takes a while, and the Session changes often.
    #[gpui::test]
    fn copies_are_counted_only_after_a_change(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        let (page, session) = t
            .view
            .read_with(cx, |v, _| (v.duplicates().clone(), v.session().clone()));
        page.update(cx, |v, _| v.sums.ticked = 99);
        session.update(cx, |_, cx| cx.notify());
        t.done(cx);
        assert_eq!(t.ticked(cx), 99, "counted again for nothing");
        t.click("copy-tick-1", cx);
        assert_eq!(t.ticked(cx), 1);
        // Ticks also go away on another page.
        let scanned = t.view.read_with(cx, |v, _| v.scanned().clone());
        let untick = |b: &mut Basket| b.remove(&ChoiceId::Duplicates);
        session.update(cx, |s, cx| s.choose(&scanned, untick, cx));
        cx.run_until_parked();
        assert_eq!(t.ticked(cx), 0);
    }

    #[gpui::test]
    fn ten_thousand_groups_scroll(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_tree(|root| groups_of(root, 10_000));
        let (t, mut cx) = searched(fake, cx);
        let cx = &mut cx;
        // Closed at first, or nobody could look through them.
        assert_eq!(t.rows(cx).len(), 10_000);
        t.keys("end", cx);
        t.keys("tab shift-tab", cx);
        let start = std::time::Instant::now();
        t.click("copies-filter", cx);
        cx.simulate_input("a 9999");
        t.done(cx);
        assert_eq!(t.rows(cx).len(), 1);
        t.keys("escape", cx);
        t.click("tick-all-but", cx);
        assert_eq!(t.ticked(cx), 20_000);
        // Generous, as this is a debug build beside other tests.
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    /// Whether all of the selected copy's tick box can be seen.
    fn selected_is_seen(t: &Test, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        let (at, low) = t.read(cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let at = d.rows.iter().position(|r| Some(*r) == v.selected);
            (at.expect("none selected"), v.scroll.bounds())
        });
        let selector: &'static str = format!("copy-tick-{at}").leak();
        let table = cx.debug_bounds("table").expect("no table");
        let mut seen = table.top() + HEAD_ROW..table.bottom();
        if t.read(cx, |v, _| v.scrolls) {
            seen = seen.start.max(low.top())..seen.end.min(low.bottom());
        }
        let tick = cx.debug_bounds(selector);
        tick.is_some_and(|t| t.top() >= seen.start && t.bottom() <= seen.end)
    }

    fn wheel(over: &'static str, by: f32, cx: &mut VisualTestContext) {
        let over = cx.debug_bounds(over).expect("nothing to scroll");
        cx.simulate_event(gpui::ScrollEvent {
            position: over.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(by))),
            ..Default::default()
        });
        cx.run_until_parked();
    }

    /// Ten groups, all open, with a copy selected and the keyboard on it.
    fn with_selected(at: usize, cx: &mut TestAppContext) -> (Test, VisualTestContext) {
        let fake = fake();
        fake.set_tree(|root| groups_of(root, 10));
        let (t, mut cx) = searched(fake, cx);
        cx.simulate_resize(gpui::size(px(1000.), px(700.)));
        select_row(&t, at, &mut cx);
        assert!(selected_is_seen(&t, &mut cx));
        (t, cx)
    }

    fn select_row(t: &Test, at: usize, cx: &mut VisualTestContext) {
        let page = t.view.read_with(cx, |v, _| v.duplicates().clone());
        page.update_in(cx, |v, window, cx| {
            let row = v.table.read(cx).delegate().rows[at];
            v.select(row, cx);
            v.focus(window, cx);
        });
        cx.run_until_parked();
    }

    /// The lowest copy that is in sight.
    fn last_in_sight(t: &Test, cx: &VisualTestContext) -> usize {
        t.read(cx, |v, cx| {
            let t = v.table.read(cx);
            let d = t.delegate();
            let mut rows = (0..d.rows.len()).rev();
            let last =
                rows.find(|&at| d.copy(d.rows[at]).is_some() && columns::is_in_sight(t, at, ROW));
            last.unwrap()
        })
    }

    /// Space only brings the row into sight. Then it is clear what it ticks.
    #[track_caller]
    fn first_shows_then_ticks(t: &Test, cx: &mut VisualTestContext) {
        assert!(!selected_is_seen(t, cx), "it is in sight");
        let before = t.ticked(cx);
        t.keys("space", cx);
        assert_eq!(t.ticked(cx), before);
        assert!(selected_is_seen(t, cx), "it stays out of sight");
        t.keys("space", cx);
        assert_eq!(t.ticked(cx), before + 1);
        // The Cleanup Plan below may have covered it by now.
        while t.ticked(cx) > before {
            t.keys("space", cx);
        }
    }

    #[gpui::test]
    fn space_ticks_nothing_that_was_scrolled_away(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        wheel("table", -5000., cx);
        first_shows_then_ticks(&t, cx);
        // A part of it is not enough.
        wheel("table", -60., cx);
        first_shows_then_ticks(&t, cx);
        // It stays in sight when the Cleanup Plan comes up below the list.
        let last = last_in_sight(&t, cx);
        select_row(&t, last, cx);
        t.keys("space", cx);
        assert!(t.ticked(cx) == 1 && selected_is_seen(&t, cx));
    }

    #[gpui::test]
    fn space_ticks_nothing_below_a_lower_window(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1000.), px(1100.)));
        cx.run_until_parked();
        let last = last_in_sight(&t, cx);
        select_row(&t, last, cx);
        assert!(selected_is_seen(&t, cx));
        cx.simulate_resize(gpui::size(px(1000.), px(640.)));
        first_shows_then_ticks(&t, cx);
        // Here the page scrolls, and the list in it.
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        let last = last_in_sight(&t, cx);
        select_row(&t, last, cx);
        while !selected_is_seen(&t, cx) {
            wheel("duplicates", -20., cx);
        }
        wheel("duplicates", 5000., cx);
        first_shows_then_ticks(&t, cx);
    }

    #[gpui::test]
    fn the_menu_key_first_shows_what_it_is_for(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        let last = last_in_sight(&t, cx);
        select_row(&t, last, cx);
        let selected = |cx: &VisualTestContext| t.read(cx, |v, _| v.selected);
        let was = selected(cx);
        // Only the page around the table is scrolled.
        wheel("duplicates", 5000., cx);
        assert!(!selected_is_seen(&t, cx), "it is in sight");
        t.keys("shift-f10", cx);
        assert!(selected_is_seen(&t, cx));
        // There is no menu that would take this key.
        t.keys("down", cx);
        assert_ne!(selected(cx), was);
        t.keys("up", cx);
        assert_eq!(selected(cx), was);
        if !selected_is_seen(&t, cx) {
            t.keys("shift-f10", cx);
        }
        t.keys("shift-f10 down", cx);
        assert_eq!(selected(cx), was, "the menu is not open");
        assert_eq!(t.ticked(cx), 0);
    }

    #[gpui::test]
    fn escape_lets_go_of_the_selected_copy(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        let before = t.rows(cx).len();
        t.keys("escape", cx);
        let none = |cx: &VisualTestContext| t.read(cx, |v, _| v.selected.is_none());
        assert!(none(cx));
        for key in ["space", "ctrl-c", "enter", "right", "left"] {
            t.keys(key, cx);
        }
        assert_eq!((t.ticked(cx), t.rows(cx).len()), (0, before));
        assert!(none(cx) && cx.read_from_clipboard().is_none());
        t.view
            .read_with(cx, |v, _| assert_eq!(v.place(), Place::Duplicates));
        t.keys("down down space", cx);
        assert!(!none(cx));
        assert_eq!(t.ticked(cx), 1);
    }

    #[gpui::test]
    fn space_ticks_nothing_that_a_group_has_moved_away(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        for _ in 0..2 {
            t.click("copies-arrow-0", cx);
        }
        // The copy was in the group, so that is what is selected now.
        t.keys("space", cx);
        assert_eq!(t.ticked(cx), 0);
        // The group above opens, and moves the copy down.
        t.click("copies-arrow-0", cx);
        let last = last_in_sight(&t, cx);
        select_row(&t, last, cx);
        assert!(selected_is_seen(&t, cx));
        t.click("copies-arrow-0", cx);
        first_shows_then_ticks(&t, cx);
    }

    /// The list is another one, and nobody has seen yet what is selected.
    #[gpui::test]
    fn space_waits_until_the_selection_is_drawn(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        let page = t.view.read_with(cx, |v, _| v.duplicates().clone());
        page.update(cx, |v, cx| {
            let row = v.table.read(cx).delegate().rows[2];
            v.select(row, cx);
            v.tick_selected(cx);
        });
        t.done(cx);
        assert_eq!(t.ticked(cx), 0);
        // A new search begins at the top, with a group.
        wheel("table", -5000., cx);
        t.click("copies-start", cx);
        t.view.update_in(cx, |v, window, cx| v.focus(window, cx));
        t.keys("space", cx);
        assert_eq!(t.ticked(cx), 0);
        assert!(t.rows(cx)[0].starts_with('*'));
    }

    /// A menu can stay open while the list changes.
    #[gpui::test]
    fn a_tick_is_for_the_file_and_not_for_its_row(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        let page = t.view.read_with(cx, |v, _| v.duplicates().clone());
        let node = page.read_with(cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            d.copy(d.rows[5]).unwrap()
        });
        page.update(cx, |v, cx| v.sort((Key::Name, true), cx));
        page.update(cx, |v, cx| v.set_tick(node, true, cx));
        page.update(cx, |v, cx| v.set_tick(node, true, cx));
        t.done(cx);
        let ticked: Vec<_> = t
            .rows(cx)
            .into_iter()
            .filter(|r| r.contains("[x]"))
            .collect();
        assert_eq!(ticked, ["[x] b.jpg C:\\photos 3.0 MiB"]);
    }

    fn nodes_ticked(t: &Test, cx: &VisualTestContext) -> Vec<NodeId> {
        t.read(cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let copies = d.rows.iter().filter_map(|&row| d.copy(row));
            let basket = d.basket(cx).unwrap();
            copies.filter(|&c| basket.has_copy(c)).collect()
        })
    }

    #[gpui::test]
    fn a_double_click_never_ticks_two_copies(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        // The only tick goes, and with it the Cleanup Plan below the list. At
        // its end the rows move into that room.
        wheel("table", -5000., cx);
        let at = last_in_sight(&t, cx) - 1;
        let id: &'static str = format!("copy-tick-{at}").leak();
        t.click(id, cx);
        wheel("table", -5000., cx);
        let was = nodes_ticked(&t, cx);
        assert_eq!(was.len(), 1);
        let place = cx.debug_bounds(id).unwrap().center();
        super::super::review::tests::double_click(place, &t.fake, cx);
        t.done(cx);
        let now = nodes_ticked(&t, cx);
        assert!(now.is_empty() || now == was, "{now:?}");
        // The first click was on something else.
        let place = cx.debug_bounds("copies-arrow-0").is_none();
        assert!(place);
        let at = last_in_sight(&t, cx);
        let id: &'static str = format!("copy-tick-{at}").leak();
        let before = nodes_ticked(&t, cx);
        let place = cx.debug_bounds(id).unwrap().center();
        cx.simulate_event(gpui::MouseDownEvent {
            position: place,
            button: gpui::MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: place,
            button: gpui::MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        t.done(cx);
        assert_eq!(nodes_ticked(&t, cx), before);
        // A single one still ticks.
        t.click(id, cx);
        assert_eq!(nodes_ticked(&t, cx).len(), before.len() + 1);
    }

    /// A second click that led to nothing is over when the button is let go.
    /// A screen reader presses a box without the mouse.
    #[gpui::test]
    fn a_press_without_the_mouse_always_counts(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let boxes = ["copy-tick-1", "copy-tick-2"].map(|id| cx.debug_bounds(id).unwrap().center());
        let beside = cx.debug_bounds("figure").unwrap().center();
        cx.simulate_event(gpui::MouseDownEvent {
            position: boxes[1],
            button: gpui::MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: beside,
            button: gpui::MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        t.done(cx);
        assert_eq!(t.ticked(cx), 0);
        let page = t.view.read_with(cx, |v, _| v.duplicates().clone());
        page.update(cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let node = d.copy(d.rows[1]).unwrap();
            v.click_box(node, true, cx);
        });
        t.done(cx);
        assert_eq!(t.ticked(cx), 1);
    }

    /// The Cleanup Plan goes with the last tick, and leaves its room.
    #[gpui::test]
    fn the_last_tick_moves_no_row_when_it_goes(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        for size in [(1000., 700.), (1000., 600.), (720., 480.)] {
            cx.simulate_resize(gpui::size(px(size.0), px(size.1)));
            cx.run_until_parked();
            let to_the_end = |cx: &mut VisualTestContext| {
                wheel("table", -5000., cx);
                wheel("duplicates", -5000., cx);
                wheel("duplicates", -5000., cx);
            };
            to_the_end(cx);
            let at = last_in_sight(&t, cx);
            let id: &'static str = format!("copy-tick-{at}").leak();
            t.click(id, cx);
            assert!(t.ticked(cx) == 1 && shows("plan-bar", cx), "{size:?}");
            to_the_end(cx);
            let before = cx.debug_bounds(id).unwrap();
            t.click(id, cx);
            assert!(t.ticked(cx) == 0 && !shows("plan-bar", cx), "{size:?}");
            assert_eq!(cx.debug_bounds(id), Some(before), "{size:?}");
            // Until the list is scrolled.
            let page = cx.debug_bounds("duplicates").unwrap();
            wheel("table", 60., cx);
            wheel("duplicates", 60., cx);
            let now = cx.debug_bounds("duplicates").unwrap();
            assert!(now.bottom() > page.bottom(), "{size:?} {now:?}");
        }
    }

    #[gpui::test]
    fn a_tick_moves_no_row(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_bin(RecycleCapacity::Free(1 << 20));
        let (t, mut cx) = searched(fake, cx);
        let cx = &mut cx;
        for size in [(1360., 860.), (720., 640.), (720., 480.)] {
            cx.simulate_resize(gpui::size(px(size.0), px(size.1)));
            cx.run_until_parked();
            if t.read(cx, |v, _| v.scrolls) {
                // Over the page and not over the list in it.
                let page = cx.debug_bounds("duplicates").unwrap();
                cx.simulate_event(gpui::ScrollEvent {
                    position: gpui::point(page.center().x, page.top() + px(4.)),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-110.))),
                    ..Default::default()
                });
                cx.run_until_parked();
            }
            let place = |cx: &mut VisualTestContext| cx.debug_bounds("copy-tick-1").unwrap();
            let before = place(cx);
            t.click("copy-tick-1", cx);
            assert!(t.ticked(cx) == 1 && shows("copies-too-much", cx));
            assert_eq!(place(cx), before, "{size:?}");
            t.click("copy-tick-1", cx);
            assert_eq!((t.ticked(cx), place(cx)), (0, before), "{size:?}");
        }
    }

    /// The Cleanup Plan comes up over the lowest rows. A row that it covers
    /// in part stays where it is, as the mouse is on its box.
    #[gpui::test]
    fn a_tick_on_the_lowest_row_moves_nothing(cx: &mut TestAppContext) {
        let (t, mut cx) = with_selected(1, cx);
        let cx = &mut cx;
        let mut moved = Vec::new();
        for height in [480., 560., 623., 640., 655., 700., 733., 780., 860., 1000.] {
            for width in [720., 1000., 1360.] {
                cx.simulate_resize(gpui::size(px(width), px(height)));
                cx.run_until_parked();
                wheel("duplicates", -5000., cx);
                wheel("table", 5000., cx);
                wheel("table", -90., cx);
                let last = last_in_sight(&t, cx);
                // Also one of which only a part is in sight.
                for at in [last - 1, last, last + 1] {
                    let id: &'static str = format!("copy-tick-{at}").leak();
                    let list = cx.debug_bounds("table").unwrap();
                    let page = t.read(cx, |v, _| v.scrolls.then(|| v.scroll.bounds()));
                    let page = page.unwrap_or(list);
                    let top = page.top().max(list.top() + HEAD_ROW);
                    let rows = top..page.bottom().min(list.bottom());
                    let tick = cx.debug_bounds(id).map(|b| b.center());
                    let Some(tick) = tick.filter(|at| rows.contains(&at.y)) else {
                        continue;
                    };
                    // One that is covered is not drawn, but has a place.
                    let place = |cx: &VisualTestContext| {
                        t.read(cx, |v, cx| columns::place_of(v.table.read(cx), at, ROW))
                    };
                    let before = place(cx);
                    t.click(id, cx);
                    assert!(t.ticked(cx) == 1 && shows("plan-bar", cx), "{id}");
                    if place(cx) != before {
                        moved.push(format!("{id} {width}x{height}: {before:?} {:?}", place(cx)));
                    }
                    // Nor does a click beside the box, while it can be hit.
                    let plan = cx.debug_bounds("plan-bar").unwrap();
                    if tick.y < plan.top() {
                        let beside = tick + gpui::point(px(200.), px(0.));
                        cx.simulate_click(beside, Modifiers::default());
                        t.done(cx);
                        if place(cx) != before {
                            moved.push(format!("beside {id} {width}x{height}"));
                        }
                    }
                    t.view
                        .read_with(cx, |v, _| v.duplicates().clone())
                        .update(cx, |v, cx| {
                            v.choose(|b, _, _| b.remove(&ChoiceId::Duplicates), cx)
                        });
                    t.done(cx);
                }
            }
        }
        assert!(moved.is_empty(), "{moved:#?}");
    }

    /// Beside the box a click only selects.
    #[gpui::test]
    fn only_the_box_ticks(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let tick = cx.debug_bounds("copy-tick-1").unwrap();
        for by in [-14., 30., 200.] {
            let at = gpui::point(tick.center().x + px(by), tick.center().y);
            cx.simulate_click(at, Modifiers::default());
            t.done(cx);
            assert_eq!(t.ticked(cx), 0);
            assert!(t.rows(cx)[1].starts_with('*'));
        }
    }

    /// Stop may come too late. Then the click must not tick or start anything.
    #[gpui::test]
    fn nothing_that_acts_comes_to_where_stop_was(cx: &mut TestAppContext) {
        let (t, mut cx) = page(fake(), cx);
        let cx = &mut cx;
        for size in [(720., 480.), (760., 640.), (1360., 860.), (2560., 1440.)] {
            cx.simulate_resize(gpui::size(px(size.0), px(size.1)));
            cx.run_until_parked();
            let start = cx.debug_bounds("copies-start").unwrap().center();
            cx.simulate_click(start, Modifiers::default());
            assert!(shows("copies-progress", cx));
            let stop = cx.debug_bounds("copies-start").unwrap();
            t.done(cx);
            assert_eq!(t.why_not(cx), "list");
            let mut ids = vec!["copies-start", "tick-all-but", "untick-all"];
            ids.extend(["copy-tick-1", "copy-tick-2", "copy-tick-3", "copy-tick-5"]);
            for id in ids {
                let there = cx.debug_bounds(id);
                assert!(!there.is_some_and(|b| b.intersects(&stop)), "{id} {size:?}");
            }
            cx.simulate_click(stop.center(), Modifiers::default());
            t.done(cx);
            assert_eq!((t.ticked(cx), t.why_not(cx)), (0, "list"), "{size:?}");
        }
    }

    /// The same in windows of many sizes, whatever the search comes to.
    #[gpui::test]
    fn nothing_acts_where_stop_was_at_any_size(cx: &mut TestAppContext) {
        let different = fake();
        different.set_tree(|root| tree_of_files(root, &[("a", 5), ("b", 5)]));
        let broken = fake();
        broken.fail("compare");
        let mut hits = Vec::new();
        for (fake, comes) in [
            (fake(), "list"),
            (different, "nothing found"),
            (broken, "before"),
        ] {
            let (t, mut cx) = page(fake, cx);
            let cx = &mut cx;
            for width in [
                720., 760., 830., 900., 1000., 1100., 1130., 1250., 1360., 2560.,
            ] {
                for height in [480., 520., 560., 610., 640., 700., 770., 860., 1440.] {
                    cx.simulate_resize(gpui::size(px(width), px(height)));
                    cx.run_until_parked();
                    t.read(cx, |v, _| v.session.clone()).update(cx, |s, cx| {
                        let VolumeState::Ready(scanned) = s.state(C) else {
                            panic!("no Scan");
                        };
                        s.search_duplicates(&scanned, cx);
                    });
                    assert!(shows("copies-progress", cx));
                    let stop = cx.debug_bounds("copies-start").unwrap();
                    assert!(stop.bottom() <= px(height) && stop.right() <= px(width));
                    t.done(cx);
                    assert_eq!(t.why_not(cx), comes);
                    let mut ids = vec!["copies-start", "copies-where", "copies-size"];
                    ids.extend(["copies-filter", "tick-all-but", "untick-all"]);
                    ids.extend(["copies-arrow-0", "copies-arrow-4", "why"]);
                    ids.extend(["copy-tick-1", "copy-tick-2", "copy-tick-3"]);
                    ids.extend(["copy-tick-5", "copy-tick-6"]);
                    ids.retain(|id| cx.debug_bounds(id).is_some_and(|b| b.intersects(&stop)));
                    if !ids.is_empty() {
                        hits.push(format!("{ids:?} {comes} {width}x{height}"));
                    }
                }
            }
        }
        assert!(hits.is_empty(), "{hits:#?}");
    }

    #[gpui::test]
    fn a_double_click_does_not_stop_the_search(cx: &mut TestAppContext) {
        let (t, mut cx) = page(fake(), cx);
        let cx = &mut cx;
        let start = cx.debug_bounds("copies-start").unwrap().center();
        for click_count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent {
                position: start,
                button: gpui::MouseButton::Left,
                click_count,
                ..Default::default()
            });
            cx.simulate_event(gpui::MouseUpEvent {
                position: start,
                button: gpui::MouseButton::Left,
                click_count,
                ..Default::default()
            });
            assert!(shows("copies-progress", cx), "{click_count}");
        }
        t.done(cx);
        assert_eq!((t.why_not(cx), t.ticked(cx)), ("list", 0));
    }

    /// Its columns can be reached with Tab, and there Space sorts.
    #[gpui::test]
    fn space_on_a_heading_ticks_nothing(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        t.keys("down", cx);
        assert!(t.rows(cx)[1].starts_with("*[ ]"));
        // From the table to its first heading.
        cx.update(|window, cx| window.focus_next(cx));
        assert!(!t.table_has_keyboard(cx), "still on the table");
        t.keys("space", cx);
        assert_eq!(t.ticked(cx), 0);
        assert_eq!(
            t.read(cx, |v, cx| v.table.read(cx).delegate().order).0,
            Key::Name
        );
    }

    #[gpui::test]
    fn a_group_says_how_many_copies_go(cx: &mut TestAppContext) {
        let (t, mut cx) = searched(fake(), cx);
        let cx = &mut cx;
        assert!(shows("copies-pages-0", cx));
        assert!(t.says(0, cx).contains("3 copies, 3 stay"));
        t.click("copy-tick-1", cx);
        t.click("copy-tick-2", cx);
        let says = t.says(0, cx);
        assert!(
            says.contains("3 copies · 2 ticked, 1 stays, 2 go"),
            "{says}"
        );
    }

    #[gpui::test]
    fn fits_in_every_window(cx: &mut TestAppContext) {
        let (t, mut cx) = page(fake(), cx);
        let cx = &mut cx;
        let sizes = [
            (720., 480.),
            (760., 560.),
            (1000., 640.),
            (1360., 860.),
            (2560., 1440.),
        ];
        for searched in [false, true] {
            if searched {
                t.click("copies-start", cx);
                t.click("copy-tick-1", cx);
            }
            for (width, height) in sizes {
                cx.simulate_resize(gpui::size(px(width), px(height)));
                cx.run_until_parked();
                let ids: &[&'static str] = match searched {
                    false => &["copies-before", "copies-start", "copies-much"],
                    true => &[
                        "copies-start",
                        "copies-filter",
                        "tick-all-but",
                        "untick-all",
                        "figure",
                        "copies-ticked",
                        "copies-line",
                        "table",
                    ],
                };
                for id in ids {
                    let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}"));
                    let fits = b.left() >= px(0.) && b.right() <= px(width);
                    assert!(fits && b.size.width > px(0.), "{id} in {width}: {b:?}");
                }
            }
        }
    }

    fn with_cloud(root: &str) -> Tree {
        let mut b = TreeBuilder::new(0, &utf16(root.trim_end_matches('\\')));
        b.push_dir(1, 0, &utf16("Synced"), 0, NodeFlags::CLOUD);
        for (parent, name) in [(1, "a.jpg"), (0, "a.jpg"), (0, "a (1).jpg")] {
            b.push_file(
                parent,
                &utf16(name),
                sizes(5 << 20),
                0,
                NodeFlags::empty(),
                None,
            );
        }
        b.build()
    }
}

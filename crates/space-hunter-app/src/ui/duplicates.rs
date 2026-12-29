//! Files that are on a Volume more than once, and which of them can go.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Pixels,
    ScrollHandle, ScrollStrategy, SharedString, Stateful, Task, WeakEntity, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputEvent, InputState, MoveDown};
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::{ActiveTheme, Disableable, FocusableExt, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{Basket, CannotTick, ChoiceId, RecycleCapacity};
use space_hunter_core::duplicates::{Duplicates, GroupId, Place as LeftOut, SearchOptions, Why};
use space_hunter_core::tree::{NodeId, Tree};
use space_hunter_core::view::format::{date, display_name, size};
use space_hunter_core::volume::VolumeKind;

use super::columns::{self, HasWidths, SCROLLBAR, Widths, fitted};
use super::entries::folder;
use super::find::places;
use super::parts::{
    InSight, button, choices, explained, field, notice, reveal, scrolling, subheading, text,
};
use super::theme::SMALL;
use super::tree_table::name;
use super::volume::{AddToPlan, Collapse, CopyPath, Expand, GoInto, GoUp, Tick, VolumeView};
use crate::session::{Big, Copies, Groups, Looking, Scanned, Session, UtcOffset, can_be_searched};
use crate::strings;

/// Room for two lines.
const ROW: Pixels = px(42.);
const HEAD_ROW: Pixels = px(32.);

/// In windows lower than this the page scrolls, and the list has this height.
const TALL_FROM: Pixels = px(620.);
const LEAST_LIST: Pixels = px(210.);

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
    (Col::Folder, strings::IN_FOLDER, 150.),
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
    more: usize,
    in_groups: usize,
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
        let found = &self.groups.as_ref()?.found;
        Some((false, basket.may_tick_copy(found, node).err()))
    }

    /// What there is to know about a copy: that it is the one to keep, and
    /// why it can't be ticked.
    fn note(&self, row: Row, cx: &App) -> Option<String> {
        let node = self.copy(row)?;
        let (_, groups) = self.of()?;
        let &(g, keep, why) = groups.keep.get(self.group(row))?;
        let copies = groups.found.copies(g);
        let stays = copies.iter().find(|c| c.node == node)?.stays;
        let last = matches!(self.ticked(row, cx), Some((_, Some(CannotTick::LastCopy))));
        let notes = [
            // First, as a long note is cut off at its end.
            last.then(|| strings::ONE_COPY_STAYS.to_string()),
            // That it has to stay says more than that it is suggested.
            (node == keep && why != Why::HasToStay).then(|| strings::suggested(why)),
            stays.map(|why| strings::stays(why).to_string()),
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

    /// Says what is ticked in it too, as the group may be closed.
    fn count_label(&self, group: usize, cx: &App) -> String {
        let ticked = self.of().zip(self.basket(cx)).map(|((_, groups), basket)| {
            let group = groups.keep.get(group);
            let copies = group.map_or(&[][..], |g| groups.found.copies(g.0));
            copies.iter().filter(|c| basket.has_copy(c.node)).count()
        });
        strings::copies_of_group(self.count(group), ticked.unwrap_or(0))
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
        for g in groups.found.groups() {
            let ticked = groups.found.copies(g).iter();
            for c in ticked.filter(|c| basket.has_copy(c.node)) {
                sums.ticked += 1;
                sums.bytes += c.allocated;
            }
        }
        for &(g, keep, _) in self.fit.iter().filter_map(|&g| groups.keep.get(g)) {
            // As `tick_all_but_suggested` does.
            if basket.has_copy(keep) {
                continue;
            }
            let copies = groups.found.copies(g).iter();
            let new = copies
                .filter(|c| c.node != keep && c.stays.is_none() && !basket.has_copy(c.node))
                .count();
            sums.more += new;
            sums.in_groups += usize::from(new > 0);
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
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(says);
            let count = div()
                .flex_none()
                .text_color(muted)
                .child(self.count_label(g, cx));
            return Some(
                line.child(arrow)
                    .child(title)
                    .child(count)
                    .into_any_element(),
            );
        }
        let tick = self.ticked(row, cx).map(|(on, why_not)| {
            let view = self.view.clone();
            let tick = Checkbox::new(("copy-tick", at))
                .checked(on)
                .disabled(why_not.is_some())
                // The space bar ticks the selected row.
                .tab_stop(false)
                .accessibility_label(says.clone())
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |v, cx| v.tick(row, cx));
                });
            div()
                .flex_none()
                .debug_selector(|| format!("copy-tick-{at}"))
                .child(tick)
        });
        let note = self.note(row, cx).map(|note| {
            div()
                .truncate()
                .text_size(SMALL)
                .text_color(muted)
                .child(note)
        });
        let label = div()
            .flex_1()
            .min_w_0()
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
        let column = match what {
            Col::CanGo => column.text_right(),
            Col::Name | Col::Folder | Col::Modified => column,
        };
        match what.sort_key() {
            None => column,
            Some(key) if key != self.order.0 => column.sortable(),
            Some(_) if self.order.1 => column.descending(),
            Some(_) => column.ascending(),
        }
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
        let selected = selected.is_some() && self.rows.get(row).copied() == selected;
        columns::row(row, selected, self.focus.as_ref(), window, cx)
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
        let is_group = matches!(of, Some(Row::Group(_)));
        let says = of.and_then(|row| self.cell(row, what));
        div()
            .size_full()
            .flex()
            .items_center()
            .when(what == Col::CanGo, |cell| cell.justify_end())
            .when(is_group, |cell| cell.font_weight(FontWeight::SEMIBOLD))
            .children(says.map(|says| div().min_w_0().truncate().child(says)))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let row = *self.rows.get(row)?;
        let (what, title, _) = COLUMNS[col];
        let says = self.cell(row, what)?;
        let label = match (what, row) {
            (Col::Name, Row::Group(g)) => format!("{says}, {}", self.count_label(g, cx)),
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
    NothingFound,
    NothingFits,
    List,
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
    selected: Option<Row>,
    /// What was selected when the page was last drawn, and in which row.
    drawn: Option<(Row, usize)>,
    table: Entity<TableState<CopiesDelegate>>,
    sums: Sums,
    /// Why the last tick did nothing.
    refused: Option<&'static str>,
    /// Has the keyboard where there is nothing to choose.
    nothing: FocusHandle,
    /// Of the button that starts and stops a search.
    start: FocusHandle,
    scroll: ScrollHandle,
    /// Whether the window is so low that the page scrolls, and not only the
    /// list.
    scrolls: bool,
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
            selected: None,
            drawn: None,
            table,
            sums: Sums::default(),
            refused: None,
            nothing: cx.focus_handle(),
            start: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            scrolls: false,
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
        let delegate = self.table.read(cx).delegate();
        match &delegate.groups {
            None => Body::Before,
            Some(groups) if groups.keep.is_empty() => Body::NothingFound,
            Some(_) if delegate.rows.is_empty() => Body::NothingFits,
            Some(_) => Body::List,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        // What is not drawn gets no keys, not even Tab.
        match self.body(cx) {
            Body::Not(_) => self.nothing.focus(window, cx),
            Body::List => self.table.focus_handle(cx).focus(window, cx),
            Body::Before | Body::NothingFound | Body::NothingFits => {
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
            _ => self.table.focus_handle(cx).is_focused(window),
        };
        if gone {
            self.focus(window, cx);
        }
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        self.sums = self.table.read(cx).delegate().sums(cx);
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
        let result = self
            .session
            .update(cx, |s, cx| s.choose_copies(&self.scanned, change, cx));
        self.refused = None;
        self.count(cx);
        cx.notify();
        result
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
        let result = self.choose(|b, d, _| b.tick_copy(d, node, on), cx);
        if let Some(Err(why)) = result {
            self.refused = Some(strings::cannot_tick(why));
        }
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
            TableEvent::DoubleClickedRow(row) => {
                if let Some(row) = get(*row, cx) {
                    self.enter(row, window, cx);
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

    /// Where to search, from which size, and the button for it.
    fn controls(&self, cx: &mut Context<Self>) -> Div {
        let copies = self.copies(cx);
        let running = copies.is_some_and(|c| c.running.is_some());
        let ready = copies.and_then(|c| c.ahead.as_ref());
        let ready = ready.is_some_and(|files| files.files() > 0);
        let searched = copies.is_some_and(|c| c.groups.is_some());
        let tree = &self.scanned.result.tree;
        let options = copies.and_then(|c| c.options);
        let menus = options.map(|now| {
            let mut folders = places(&self.page, tree, now.under, cx);
            let mut sizes: Vec<_> = SIZES.map(|s| (Some(s), strings::files_from(s))).into();
            if running {
                // With one choice there is nothing to choose.
                folders.retain(|f| f.0 == Some(now.under));
                sizes.retain(|s| s.0 == Some(now.min_size));
            }
            let (a, b) = (cx.weak_entity(), cx.weak_entity());
            [
                choices(
                    "copies-where",
                    strings::SEARCH_IN,
                    now.under,
                    folders,
                    move |under, cx| {
                        let _ = a.update(cx, |v, cx| {
                            v.set_options(SearchOptions { under, ..now }, cx)
                        });
                    },
                ),
                choices(
                    "copies-size",
                    strings::FILES_FROM,
                    now.min_size,
                    sizes,
                    move |min_size, cx| {
                        let _ = b.update(cx, |v, cx| {
                            v.set_options(SearchOptions { min_size, ..now }, cx)
                        });
                    },
                ),
            ]
        });
        let label = match (running, searched) {
            (true, _) => strings::STOP,
            (false, true) => strings::SEARCH_AGAIN,
            (false, false) => strings::FIND_COPIES,
        };
        // One button, so that the keyboard stays on it.
        let start = button("copies-start", label)
            .small()
            .track_focus(&self.start)
            .when(!running && !searched, |b| b.primary())
            .disabled(!running && !ready)
            .on_click(cx.listener(|this, _, _, cx| this.start_or_stop(cx)));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(menus.into_iter().flatten())
            .child(start)
    }

    /// What was found, or how far the search is.
    fn line(&self, cx: &mut Context<Self>) -> Div {
        let line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .min_h(px(24.));
        let Some(copies) = self.copies(cx) else {
            return line;
        };
        let muted = cx.theme().muted_foreground;
        if let Some(running) = &copies.running {
            let says = strings::search_progress(&running.progress.get());
            let seconds = running.started.elapsed().as_secs();
            return line.child(
                text("copies-progress", format!("{says}, {seconds} s"))
                    .debug_selector(|| "copies-progress".into())
                    .text_color(muted),
            );
        }
        let says = match (&copies.failed, &copies.groups) {
            (Some(why), _) => why.clone(),
            (None, Some(groups)) => {
                let gain = groups.keep.iter().map(|g| groups.found.gain(g.0)).sum();
                strings::found_copies(groups.keep.len(), gain)
            }
            (None, None) => String::new(),
        };
        let line = line.child(
            div()
                .debug_selector(|| "copies-found".into())
                .min_w_0()
                .child(LiveRegion::new("copies-found", says)),
        );
        let Some(groups) = &copies.groups else {
            return line;
        };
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
        let other = copies.options != Some(groups.options);
        line.child(about).children(other.then(|| {
            text("copies-other", strings::OTHER_CHOICES)
                .debug_selector(|| "copies-other".into())
                .text_color(muted)
        }))
    }

    fn shares_space(&self) -> bool {
        self.scanned.volume.file_system.eq_ignore_ascii_case("ReFS")
    }

    /// Ticks for many copies at once, and the filter.
    fn commands(&self, cx: &mut Context<Self>) -> Div {
        let Sums {
            ticked,
            more,
            in_groups,
            ..
        } = self.sums;
        let can_tick = self.table.read(cx).delegate().can_tick(cx);
        let buttons = can_tick.then(|| {
            let says = strings::tick_copies(more, in_groups);
            let all = Button::new("tick-all-but")
                .debug_selector(|| "tick-all-but".into())
                .small()
                .label(strings::tick_all_but(more))
                .disabled(more == 0)
                .accessibility_label(format!("{}. {says}", strings::TICK_ALL_BUT))
                .when(more > 0, |b| b.tooltip(says))
                .on_click(cx.listener(|this, _, _, cx| this.tick_all_but_suggested(cx)));
            let none = button("untick-all", strings::UNTICK_ALL)
                .small()
                .disabled(ticked == 0)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.choose(|b, _, _| b.remove(&ChoiceId::Duplicates), cx);
                }));
            [all, none]
        });
        let icon = Icon::new(IconName::Search)
            .small()
            .text_color(cx.theme().muted_foreground);
        let filter = field(&self.filter, cx)
            .small()
            .aria_label(strings::FILTER_COPIES)
            .prefix(icon)
            .cleanable(true);
        let filter = div()
            .debug_selector(|| "copies-filter".into())
            .w(px(240.))
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.go_to_list(window, cx)))
            .child(filter);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(buttons.into_iter().flatten())
            .child(div().flex_1())
            .child(filter)
    }

    /// What to know before anything is ticked, and whether it fits.
    fn notices(&self, cx: &App) -> Vec<AnyElement> {
        let volume = &self.scanned.volume;
        let bin = self.session.read(cx).bin(&volume.root);
        let warn = IconName::TriangleAlert;
        let mut all = Vec::new();
        match bin {
            Some(RecycleCapacity::Disabled) => {
                let why = match volume.kind {
                    VolumeKind::Removable => strings::NO_BIN,
                    _ => strings::BIN_IS_OFF,
                };
                all.push(notice("copies-no-bin", IconName::Info, why, cx).into_any_element());
            }
            Some(RecycleCapacity::Free(free)) if self.sums.bytes > free => {
                let says = strings::too_much_for_bin(self.sums.bytes, free);
                all.push(notice("copies-too-much", warn, says, cx).into_any_element());
            }
            _ => {}
        }
        all
    }

    /// What a search will do, before there was one.
    fn before(&self, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let page = div()
            .debug_selector(|| "copies-before".into())
            .max_w(px(860.))
            .flex()
            .flex_col()
            .gap_3()
            .child(text("copies-what", strings::ABOUT_SEARCH));
        let looking = self.session.read(cx).cleanup(&self.scanned.volume.root);
        if let Some(Looking::Failed(why)) = looking.map(|c| &c.looking) {
            return page.child(text("copies-failed", why.clone()));
        }
        let Some(files) = self.copies(cx).and_then(|c| c.ahead.clone()) else {
            return page.child(text("copies-counting", strings::COUNTING_FILES).text_color(muted));
        };
        let much = match files.files() {
            0 => strings::NOTHING_TO_READ.into(),
            n => strings::to_read(n, files.bytes()),
        };
        // Cloud folders first: they may hold all that the user cares about.
        let mut order = LeftOut::ALL;
        order.sort_by_key(|&place| place != LeftOut::Cloud);
        let places = order.into_iter().filter_map(|place| {
            let left = files.left_out(place);
            (left.folders > 0).then(|| {
                let (what, why) = strings::left_out_place(place);
                let much = strings::left_out_size(left.folders, left.allocated);
                (what, much, why)
            })
        });
        let places: Vec<_> = places
            .enumerate()
            .map(|(i, (what, much, why))| {
                div()
                    .debug_selector(|| format!("copies-left-out-{i}"))
                    .child(text(("left-out", i), format!("{what}: {much}")))
                    .child(
                        text(("left-out-why", i), why)
                            .text_size(SMALL)
                            .text_color(muted),
                    )
            })
            .collect();
        page.child(
            text("copies-much", much)
                .debug_selector(|| "copies-much".into())
                .font_weight(FontWeight::SEMIBOLD),
        )
        .when(self.shares_space(), |page| {
            page.child(text("copies-shared", strings::SHARED_SPACE))
        })
        .when(!places.is_empty(), |page| {
            page.child(subheading("copies-leaves-out", strings::LEAVES_OUT))
                .child(div().flex().flex_col().gap_2().children(places))
        })
    }

    /// What is ticked, and the path of the selected copy or why it can't be
    /// ticked.
    fn below(&self, cx: &App) -> Div {
        let notice = self.page.upgrade().and_then(|p| p.read(cx).notice());
        let notice = self.refused.map(SharedString::from).or(notice);
        let delegate = self.table.read(cx).delegate();
        let path = self.selected.and_then(|row| delegate.copy(row));
        let path = path.map(|node| display_name(&self.scanned.result.tree.path_utf16(node)));
        let muted = cx.theme().muted_foreground;
        let says = match notice {
            Some(notice) => LiveRegion::new("copies-notice", notice).into_any_element(),
            None => text("copies-path", path.unwrap_or_default())
                .text_color(muted)
                .truncate()
                .into_any_element(),
        };
        let bin = match self.session.read(cx).bin(&self.scanned.volume.root) {
            Some(RecycleCapacity::Free(free)) => Some(free),
            _ => None,
        };
        let ticked = delegate.can_tick(cx).then(|| {
            text(
                "copies-ticked",
                strings::ticked_copies(self.sums.ticked, self.sums.bytes, bin),
            )
            .debug_selector(|| "copies-ticked".into())
            .flex_none()
        });
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .gap_x_4()
            .children(ticked)
            .child(
                div()
                    .debug_selector(|| "copies-line".into())
                    .flex_1()
                    .min_w(px(160.))
                    .child(says),
            )
    }
}

impl Render for DuplicatesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.body(cx);
        self.drawn = self.selected_at(cx);
        self.scrolls = window.viewport_size().height < TALL_FROM;
        let page = div()
            .debug_selector(|| "duplicates".into())
            .size_full()
            .key_context("Duplicates")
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
        if let Body::Not(why) = body {
            return page
                .child(
                    text("copies-not", why)
                        .debug_selector(|| "copies-not".into())
                        .track_focus(&self.nothing),
                )
                .into_any_element();
        }
        let lists = matches!(body, Body::List | Body::NothingFits);
        let controls = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.controls(cx))
            .child(self.line(cx))
            .children(self.notices(cx))
            .when(lists, |controls| controls.child(self.commands(cx)));
        let body = match body {
            Body::Not(_) | Body::Before | Body::NothingFound => {
                // It says where it didn't look, too.
                let all = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .pr(SCROLLBAR)
                    .child(controls)
                    .child(self.before(cx));
                return page
                    .child(scrolling("copies-page", &self.scroll, all))
                    .into_any_element();
            }
            Body::NothingFits => div()
                .size_full()
                .child(
                    text("copies-nothing-fits", strings::NO_COPIES_FIT)
                        .debug_selector(|| "copies-nothing-fits".into()),
                )
                .into_any_element(),
            Body::List => fitted(
                &self.table,
                DataTable::new(&self.table)
                    .bordered(false)
                    .with_size(gpui_component::Size::Size(ROW))
                    .header_row_height(HEAD_ROW)
                    .focus_ring(false)
                    .accessibility_label(strings::COPIES_TABLE),
            )
            .into_any_element(),
        };
        let below = self.below(cx);
        if !self.scrolls {
            return page
                .gap_1()
                .child(controls)
                .child(div().flex_1().min_h_0().child(body))
                .child(below)
                .into_any_element();
        }
        let list = div()
            .h(LEAST_LIST)
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(body))
            .child(below);
        let all = div()
            .flex()
            .flex_col()
            .gap_1()
            // Beside the scroll bar, not below it.
            .pr(SCROLLBAR)
            .child(InSight::new("copies-controls", &self.scroll, controls))
            .child(InSight::new("copies-list", &self.scroll, list));
        page.child(scrolling("copies-page", &self.scroll, all))
            .into_any_element()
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
    use crate::session::Stage;
    use crate::session::testing::{Fake, copies, tree_of_files, volume};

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
        assert_eq!(t.read(cx, |v, _| v.refused), Some(strings::ONE_COPY_STAYS));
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
        let height = cx.update(|window, _| window.viewport_size().height);
        let table = cx.debug_bounds("table").expect("no table");
        let mut seen = table.top() + HEAD_ROW..table.bottom();
        if height < TALL_FROM {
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

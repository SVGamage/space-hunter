//! What grew on a Volume since an earlier Scan.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    SharedString, Stateful, WeakEntity, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, FocusableExt, Icon, IconName, Sizable};
use space_hunter_core::scan::{Part, PartKind};
use space_hunter_core::snapshot::{Change, ChangeState, Comparison, SnapshotInfo};
use space_hunter_core::tree::{NodeId, NodeKind};
use space_hunter_core::view::format::{change, date, display_name, size};
use space_hunter_core::view::rows::{ChangeKey, ChangeRow, Rows};

use super::columns::{self, HasWidths, Widths, fitted};
use super::export::export_button;
use super::parts::{explained, notice, opens, text};
use super::theme::PART;
use super::volume::{AddToPlan, Collapse, CopyPath, Expand, GoInto, GoUp, VolumeView};
use crate::session::{Compared, Growth, Saving, Scanned, Session, Subject, WhyNot};
use crate::strings;

/// Deeper folders are not indented any further, or no name would fit.
const MAX_INDENT: u16 = 20;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Col {
    Name,
    Change,
    Now,
    Before,
    Note,
}

const COLUMNS: [(Col, &str, f32); 5] = [
    (Col::Name, strings::NAME, 240.),
    (Col::Change, strings::CHANGE, 110.),
    (Col::Now, strings::NOW, 100.),
    (Col::Before, strings::BEFORE, 100.),
    (Col::Note, strings::NOTE, 230.),
];

impl Col {
    fn sort_key(self) -> Option<ChangeKey> {
        match self {
            Col::Name => Some(ChangeKey::Name),
            Col::Change => Some(ChangeKey::Change),
            Col::Now => Some(ChangeKey::Now),
            Col::Before => Some(ChangeKey::Before),
            Col::Note => None,
        }
    }
}

/// With its rows. `None` before the first one, and once the page is closed.
struct Shown {
    comparison: Arc<Comparison>,
    rows: Rows<ChangeRow, ChangeKey>,
}

struct GrowthDelegate {
    view: WeakEntity<GrowthView>,
    shown: Option<Shown>,
    order: (ChangeKey, bool),
    widths: Widths,
    /// Of the table.
    focus: Option<FocusHandle>,
}

impl GrowthDelegate {
    fn at(&self, row: usize) -> Option<ChangeRow> {
        Some(self.shown.as_ref()?.rows.get(row)?.node)
    }

    fn change(&self, row: ChangeRow) -> Option<Change> {
        match row {
            ChangeRow::Entry(id) => Some(self.shown.as_ref()?.comparison.get(id)),
            ChangeRow::Rest(_) => None,
        }
    }

    /// Where it is in the Files tab. `None` for what is gone, or only a sum.
    fn node(&self, row: ChangeRow) -> Option<NodeId> {
        self.change(row)?.node
    }

    fn has_rows(&self, row: ChangeRow) -> bool {
        match (row, &self.shown) {
            (ChangeRow::Entry(id), Some(s)) => s.comparison.children(id).len() > 0,
            _ => false,
        }
    }

    /// In a few words, and in a sentence.
    fn note(&self, row: ChangeRow) -> Option<(String, String)> {
        let c = self.change(row)?;
        let same = |note: &str| Some((note.to_string(), note.to_string()));
        let both = |(short, long): (&str, &str)| Some((short.to_string(), long.to_string()));
        match c.state {
            ChangeState::New => same(strings::NOTE_NEW),
            ChangeState::NewOrWasSmall => same(strings::NOTE_NEW_OR_SMALL),
            ChangeState::Gone => same(strings::NOTE_GONE),
            ChangeState::LinkMoved => both(strings::NOTE_LINK_MOVED),
            ChangeState::NotCompared => both(strings::NOTE_NOT_COMPARED),
            ChangeState::Changed if c.not_compared > 0 => {
                same(&strings::not_compared_part(c.not_compared))
            }
            ChangeState::Changed if c.kind == NodeKind::Dir && !self.has_rows(row) => {
                same(strings::NOTE_SMALL)
            }
            ChangeState::Changed => None,
        }
    }

    fn cell(&self, row: usize, col: usize) -> Option<String> {
        let (row, col) = (self.at(row)?, COLUMNS.get(col)?.0);
        let id = match row {
            ChangeRow::Entry(id) => id,
            ChangeRow::Rest(folder) => {
                let rest = self.shown.as_ref()?.comparison.rest(folder);
                return match col {
                    Col::Name => Some(strings::SMALLER_CHANGES.into()),
                    Col::Change => Some(change(rest)),
                    _ => None,
                };
            }
        };
        let c = self.change(row)?;
        // Nothing is said about a size that is not known.
        let (was, is) = match c.state {
            ChangeState::New | ChangeState::NewOrWasSmall => (false, true),
            ChangeState::Gone => (true, false),
            // Nobody could look into it then, or it was counted elsewhere.
            ChangeState::LinkMoved | ChangeState::NotCompared => (c.before > 0, c.now > 0),
            ChangeState::Changed => (true, true),
        };
        match col {
            Col::Name => Some(display_name(self.shown.as_ref()?.comparison.name(id))),
            Col::Change => (c.state != ChangeState::NotCompared).then(|| change(c.change)),
            Col::Now => is.then(|| size(c.now)),
            Col::Before => was.then(|| size(c.before)),
            Col::Note => self.note(row).map(|n| n.0),
        }
    }

    fn name_cell(&self, row: usize, cx: &App) -> Option<impl IntoElement + use<>> {
        let muted = cx.theme().muted_foreground;
        let r = self.shown.as_ref()?.rows.get(row)?;
        let node = r.node;
        let arrow = div().id(("growth-arrow", row)).w(px(16.)).flex_none();
        let arrow = arrow.when(self.has_rows(node), |arrow| {
            let view = self.view.clone();
            let icon = if r.expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            arrow
                .debug_selector(|| format!("growth-arrow-{row}"))
                .child(Icon::new(icon).small())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    // It fails when the page is closed.
                    let _ = view.update(cx, |v, cx| v.toggle(node, cx));
                })
        });
        let icon = self.change(node).map(|c| match c.kind {
            NodeKind::Dir => IconName::Folder,
            NodeKind::File => IconName::File,
        });
        let name = div()
            .min_w_0()
            .truncate()
            .when(icon.is_none(), |name| name.text_color(muted))
            .child(self.cell(row, 0).unwrap_or_default());
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .size_full()
                .pl(px(16. * f32::from(r.depth.min(MAX_INDENT))))
                .child(arrow)
                .children(icon.map(|icon| Icon::new(icon).small().text_color(muted)))
                .child(name),
        )
    }

    fn note_cell(&self, row: usize, cx: &App) -> Option<impl IntoElement + use<>> {
        let (short, long) = self.note(self.at(row)?)?;
        Some(
            div()
                .id(("note", row))
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(short)
                .tooltip(move |window, cx| Tooltip::new(long.clone()).build(window, cx)),
        )
    }
}

impl HasWidths for GrowthDelegate {
    fn widths(&mut self) -> &mut Widths {
        &mut self.widths
    }
}

impl TableDelegate for GrowthDelegate {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.shown.as_ref().map_or(0, |s| s.rows.len())
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let (what, title, _) = COLUMNS[col];
        let column = Column::new(title, title).width(self.widths.get(col));
        let column = match what {
            Col::Name | Col::Note => column,
            Col::Change | Col::Now | Col::Before => column.text_right(),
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
            (_, ColumnSort::Default) | (None, _) => (ChangeKey::Change, true),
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
        let selected = self.view.upgrade().and_then(|v| v.read(cx).selected);
        let selected = selected.is_some() && self.at(row) == selected;
        columns::row(row, selected, self.focus.as_ref(), window, cx)
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let cell = div().size_full();
        match COLUMNS[col].0 {
            Col::Name => cell.children(self.name_cell(row, cx)),
            Col::Note => cell.children(self.note_cell(row, cx)),
            Col::Change | Col::Now | Col::Before => div().children(self.cell(row, col)),
        }
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        let at = self.at(row)?;
        let label = match COLUMNS[col].0 {
            Col::Name => {
                let name = self.cell(row, col)?;
                let expanded = self.shown.as_ref()?.rows.get(row)?.expanded;
                match self.change(at).map(|c| c.kind) {
                    Some(NodeKind::Dir) if expanded => format!("{name}, {}", strings::FOLDER_OPEN),
                    Some(NodeKind::Dir) => format!("{name}, {}", strings::FOLDER),
                    _ => name,
                }
            }
            // Without the column's name nobody could tell them apart.
            Col::Change => strings::say_change(&self.cell(row, col)?),
            Col::Now => strings::say(strings::NOW, &self.cell(row, col)?),
            Col::Before => strings::say(strings::BEFORE, &self.cell(row, col)?),
            Col::Note => self.note(at)?.1,
        };
        Some(label.into())
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(row) = self.at(row) else {
            return menu;
        };
        let (node, view) = (self.node(row), self.view.clone());
        let item = PopupMenuItem::new(strings::SHOW_IN_FILES)
            .disabled(node.is_none())
            .on_click(move |_, window, cx| {
                if let Some(node) = node {
                    let _ = view.update(cx, |v, cx| v.show_in_files(node, window, cx));
                }
            });
        menu.item(item)
    }
}

pub struct GrowthView {
    page: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    selected: Option<ChangeRow>,
    table: Entity<TableState<GrowthDelegate>>,
    /// Has the keyboard while there is no table.
    focus: FocusHandle,
}

impl GrowthView {
    pub fn new(
        page: WeakEntity<VolumeView>,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = GrowthDelegate {
            view: cx.weak_entity(),
            shown: None,
            order: (ChangeKey::Change, true),
            widths: Widths::new(COLUMNS.map(|c| c.2)),
            focus: None,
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
        cx.subscribe(&table, Self::on_table_event).detach();
        cx.on_release(|this, cx| this.table.update(cx, |t, _| t.delegate_mut().shown = None))
            .detach();
        cx.observe_in(&session, window, |this, _, window, cx| {
            this.follow(window, cx);
        })
        .detach();
        GrowthView {
            page,
            session,
            scanned,
            selected: None,
            table,
            focus: cx.focus_handle(),
        }
    }

    fn growth(&self, cx: &App) -> Growth {
        let growth = self.session.read(cx).growth(&self.scanned.volume.root);
        growth.cloned().unwrap_or_default()
    }

    /// What there is a table of.
    fn compared(&self, cx: &App) -> Option<Arc<Comparison>> {
        match self.growth(cx).compared {
            Compared::Done(c) if !c.is_empty() => Some(c),
            _ => None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compared(cx).is_some() {
            self.table.focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }

    /// What can be saved as a file: all rows, open or not.
    pub fn subject(&self, cx: &App) -> Option<Subject> {
        let table = self.table.read(cx).delegate();
        Some(Subject::Growth {
            comparison: table.shown.as_ref()?.comparison.clone(),
            order: table.order,
            before: self.growth(cx).before()?.taken,
        })
    }

    /// Shows a new comparison as soon as there is one.
    pub fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let comparison = self.compared(cx);
        let same = {
            let shown = &self.table.read(cx).delegate().shown;
            let shown = shown.as_ref().map(|s| Arc::as_ptr(&s.comparison));
            shown == comparison.as_ref().map(Arc::as_ptr)
        };
        if same {
            return;
        }
        // The table comes or goes, and must not take the keyboard with it.
        let focused =
            self.focus.is_focused(window) || self.table.focus_handle(cx).is_focused(window);
        self.selected = None;
        let shown = comparison.map(|comparison| {
            let c = &*comparison;
            let mut rows = Rows::new(c, ChangeRow::Entry(c.root()));
            // The answer is in sight without a click.
            let way: Vec<ChangeRow> = c
                .main_growth()
                .into_iter()
                .skip(1)
                .map(ChangeRow::Entry)
                .collect();
            for pair in way.windows(2) {
                if let Some(row) = rows.position(pair[0]) {
                    rows.toggle(c, row);
                }
            }
            self.selected = way.last().copied().or(rows.get(0).map(|r| r.node));
            let order = self.table.read(cx).delegate().order;
            if rows.order() != order {
                rows.sort(c, order.0, order.1);
            }
            Shown { comparison, rows }
        });
        self.table.update(cx, |t, _| t.delegate_mut().shown = shown);
        self.rows_changed(true, cx);
        if focused {
            self.focus(window, cx);
        }
    }

    fn change_rows(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Rows<ChangeRow, ChangeKey>, &Comparison),
    ) {
        self.table.update(cx, |t, _| {
            if let Some(Shown { comparison, rows }) = &mut t.delegate_mut().shown {
                change(rows, comparison);
            }
        });
    }

    /// Selects the right row again after the rows have changed.
    fn rows_changed(&mut self, scroll: bool, cx: &mut Context<Self>) {
        let selected = self.selected;
        self.table.update(cx, |t, cx| {
            t.refresh(cx);
            let rows = t.delegate().shown.as_ref().map(|s| &s.rows);
            match rows.zip(selected).and_then(|(r, s)| r.position(s)) {
                Some(row) => {
                    t.set_selected_row(row, cx);
                    if scroll {
                        t.scroll_to_row(row, cx);
                    }
                }
                None => t.clear_selection(cx),
            }
        });
        cx.notify();
    }

    fn sort(&mut self, order: (ChangeKey, bool), cx: &mut Context<Self>) {
        self.table.update(cx, |t, _| t.delegate_mut().order = order);
        self.change_rows(cx, |rows, c| rows.sort(c, order.0, order.1));
        self.rows_changed(true, cx);
    }

    fn select(&mut self, row: ChangeRow, cx: &mut Context<Self>) {
        self.selected = Some(row);
        self.rows_changed(true, cx);
    }

    /// Opens or closes a folder.
    fn toggle(&mut self, folder: ChangeRow, cx: &mut Context<Self>) {
        self.change_rows(cx, |rows, c| {
            if let Some(row) = rows.position(folder) {
                rows.toggle(c, row);
            }
        });
        // What was selected inside it is gone from sight.
        let shown = &self.table.read(cx).delegate().shown;
        let in_sight = |s| {
            let rows = shown.as_ref().map(|s| &s.rows);
            rows.is_some_and(|rows| rows.position(s).is_some())
        };
        if !self.selected.is_some_and(in_sight) {
            self.selected = Some(folder);
        }
        self.rows_changed(false, cx);
    }

    fn on_table_event(
        &mut self,
        table: Entity<TableState<GrowthDelegate>>,
        event: &TableEvent,
        cx: &mut Context<Self>,
    ) {
        let get = |row: usize, cx: &App| table.read(cx).delegate().at(row);
        match event {
            TableEvent::SelectRow(row) => {
                self.selected = get(*row, cx).or(self.selected);
                cx.notify();
            }
            TableEvent::DoubleClickedRow(row) => {
                if let Some(row) = get(*row, cx) {
                    self.toggle(row, cx);
                }
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths.dragged(&widths));
            }
            _ => {}
        }
    }

    /// The place of the selected row, whether it is open, and the row after
    /// it and the folder it is in.
    fn around(&self, cx: &App) -> Option<(ChangeRow, bool, Option<ChangeRow>, Option<ChangeRow>)> {
        let rows = &self.table.read(cx).delegate().shown.as_ref()?.rows;
        let selected = self.selected?;
        let row = rows.position(selected)?;
        let at = |row: usize| rows.get(row).map(|r| r.node);
        let folder = rows.folder_of(row).and_then(at);
        Some((selected, rows.get(row)?.expanded, at(row + 1), folder))
    }

    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        match self.around(cx) {
            Some((_, true, Some(first), _)) => self.select(first, cx),
            Some((selected, false, ..)) => self.toggle(selected, cx),
            _ => {}
        }
    }

    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.around(cx) {
            Some((selected, true, ..)) => self.toggle(selected, cx),
            Some((.., Some(folder))) => self.select(folder, cx),
            _ => {}
        }
    }

    fn on_enter(&mut self, _: &GoInto, window: &mut Window, cx: &mut Context<Self>) {
        let delegate = self.table.read(cx).delegate();
        if let Some(node) = self.selected.and_then(|s| delegate.node(s)) {
            self.show_in_files(node, window, cx);
        }
    }

    fn show_in_files(&mut self, node: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.page.clone();
        // The page may be what is being updated right now.
        window.defer(cx, move |window, cx| {
            let _ = page.update(cx, |page, cx| page.show_in_files(node, window, cx));
        });
    }

    /// Which Snapshot it is compared with, and all others there are.
    fn choice(&self, growth: &Growth, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let offset = self.session.read(cx).utc_offset();
        let when = move |taken: i64| date(taken, offset(taken));
        let now = when(growth.before()?.taken);
        let earlier: Vec<String> = growth.earlier.iter().map(|s| when(s.info.taken)).collect();
        let (with, view) = (growth.with, cx.weak_entity());
        let button = Button::new("compare-with")
            .debug_selector(|| "compare-with".into())
            .small()
            .outline()
            .label(now.clone())
            .dropdown_caret(true)
            .accessibility_label(strings::say(strings::COMPARED_WITH, &now));
        let menu = opens(button).dropdown_menu(move |menu, _, _| {
            earlier.iter().enumerate().fold(menu, |menu, (i, when)| {
                let view = view.clone();
                let item = PopupMenuItem::new(when.clone())
                    .checked(with == Some(i))
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.session
                                .update(cx, |s, cx| s.compare_with(&v.scanned, i, cx));
                        });
                    });
                menu.item(item)
            })
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(strings::COMPARED_WITH)
                .child(menu),
        )
    }

    fn head(&self, growth: &Growth, cx: &mut Context<Self>) -> Div {
        let choice = self.choice(growth, cx).map(IntoElement::into_any_element);
        let total = growth.before().map(|before| {
            let used = grown(&self.scanned, before);
            let passed = strings::in_time(self.scanned.taken - before.taken);
            text("grown", format!("{} {passed}", change(used)))
                .debug_selector(|| "grown".into())
                .text_size(PART)
                .font_weight(FontWeight::SEMIBOLD)
        });
        let line = || div().flex().flex_wrap().items_center();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                line()
                    .justify_between()
                    .gap_x_4()
                    .gap_y_1()
                    .children(choice)
                    .children(total),
            )
            .child(
                line()
                    .gap_x_2()
                    .min_h(px(24.))
                    .text_color(cx.theme().muted_foreground)
                    .children(self.facts(growth))
                    .children(self.subject(cx).map(|_| {
                        let button = export_button("export-growth", self.page.clone(), false);
                        div().flex_1().flex().justify_end().child(button)
                    })),
            )
    }

    /// What the change is made of.
    fn facts(&self, growth: &Growth) -> Vec<AnyElement> {
        let (Compared::Done(c), Some(before)) = (&growth.compared, growth.before()) else {
            return Vec::new();
        };
        let result = &self.scanned.result;
        let root = c.get(c.root());
        let files = strings::files_changed(&change(root.change));
        // The two ways to scan leave different things out.
        let rest = if before.method == result.method {
            let by = difference(result.unaccounted, before.unaccounted);
            let says = strings::unaccounted_changed(&change(by));
            let now = (result.unaccounted, &result.breakdown.parts[..]);
            match changes_of_parts(now, (before.unaccounted, &before.parts)) {
                Some(changes) => {
                    let line = |(part, by): (_, Option<i64>)| {
                        strings::part_changed(part, by.map(change).as_deref())
                    };
                    let lines: Vec<String> = changes.into_iter().map(line).collect();
                    explained("which-parts", "parts-changed", says, move |_| lines.clone())
                        .into_any_element()
                }
                None => text("unaccounted-changed", says).into_any_element(),
            }
        } else {
            text("unaccounted-changed", strings::OTHER_METHOD).into_any_element()
        };
        let mut facts = vec![
            text("files-changed", files).into_any_element(),
            div().child("·").into_any_element(),
            rest,
        ];
        if root.not_compared > 0 {
            let says = strings::not_compared_part(root.not_compared);
            let lines = |_: &App| strings::about_not_compared();
            facts.push(div().child("·").into_any_element());
            facts.push(explained("why-not", "not-compared", says, lines).into_any_element());
        }
        facts
    }

    /// Why there is no table.
    pub(super) fn says(growth: &Growth) -> Option<String> {
        Some(match &growth.compared {
            Compared::Done(c) if c.is_empty() => strings::ONLY_SMALL_CHANGES.into(),
            Compared::Done(_) => return None,
            Compared::NotYet | Compared::Running => strings::COMPARING.into(),
            Compared::Failed(why) => why.clone(),
            Compared::First => match &growth.saving {
                Saving::Off(WhyNot::OtherKind) => strings::NO_SNAPSHOTS_HERE.into(),
                Saving::Off(WhyNot::NoSerial) => strings::NO_SERIAL.into(),
                Saving::Off(WhyNot::Settings) => strings::SAVING_IS_OFF.into(),
                Saving::Off(WhyNot::Deleted) => strings::SNAPSHOTS_DELETED.into(),
                // The strip above says why.
                Saving::Failed(_) => strings::NOTHING_TO_COMPARE.into(),
                Saving::Running | Saving::Done => strings::FIRST_SNAPSHOT.into(),
            },
        })
    }
}

/// How each part of Unaccounted Space changed, and last what isn't explained,
/// which has no [`PartKind`]. Both sides are its size and its parts. A part
/// that only one side has may have been there all along, so it is no change
/// (R60). `None` if a side has no parts, as in an old Snapshot.
fn changes_of_parts(
    now: (u64, &[Part]),
    before: (u64, &[Part]),
) -> Option<Vec<(Option<PartKind>, Option<i64>)>> {
    if now.1.is_empty() || before.1.is_empty() {
        return None;
    }
    let size_in = |parts: &[Part], kind| parts.iter().find(|p| p.kind == kind).map(|p| p.bytes);
    let gone = before.1.iter().map(|p| p.kind);
    let kinds =
        (now.1.iter().map(|p| p.kind)).chain(gone.filter(|&kind| size_in(now.1, kind).is_none()));
    let mut changes: Vec<_> = kinds
        .map(|kind| {
            let both = size_in(now.1, kind).zip(size_in(before.1, kind));
            (
                Some(kind),
                both.map(|(now, before)| difference(now, before)),
            )
        })
        .collect();
    let rest = |(total, parts): (u64, &[Part])| {
        let sum = parts.iter().fold(0u64, |sum, p| sum.wrapping_add(p.bytes));
        total.wrapping_sub(sum)
    };
    changes.push((None, Some(difference(rest(now), rest(before)))));
    Some(changes)
}

/// How much more is used than when `before` was made.
pub(super) fn grown(scanned: &Scanned, before: &SnapshotInfo) -> i64 {
    difference(scanned.volume.used_bytes(), before.used_bytes)
}

fn difference(now: u64, before: u64) -> i64 {
    now.wrapping_sub(before) as i64
}

impl Render for GrowthView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let growth = self.growth(cx);
        let failed = match &growth.saving {
            Saving::Failed(why) => Some(notice(
                "not-saved",
                IconName::TriangleAlert,
                why.clone(),
                cx,
            )),
            _ => None,
        };
        let body = match Self::says(&growth) {
            Some(says) => div()
                .size_full()
                .child(text("growth-says", says).debug_selector(|| "growth-says".into()))
                .into_any_element(),
            None => fitted(
                &self.table,
                DataTable::new(&self.table)
                    .bordered(false)
                    .focus_ring(false)
                    .accessibility_label(strings::GROWTH_TABLE),
            )
            .into_any_element(),
        };
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(Self::on_enter))
            // They are for the entry selected in the files table, which is
            // out of sight. Nothing gets into the Cleanup Plan from here.
            .on_action(|_: &AddToPlan, _, _| {})
            .on_action(|_: &CopyPath, _, _| {})
            .on_action(|_: &GoUp, _, _| {})
            .flex()
            .flex_col()
            .gap_2()
            .children(failed)
            .when(growth.with.is_some(), |page| {
                page.child(self.head(&growth, cx))
            })
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::scan::{ScanMethod, Sureness};
    use space_hunter_core::tree::{NodeFlags, Tree, TreeBuilder};
    use space_hunter_core::volume::{VolumeEntry, VolumeInfo, VolumeKind};

    use super::super::volume::Place;
    use super::super::volume::tests::{find, open, rows};
    use super::*;
    use crate::session::testing::{Fake, numbered, result, tree_of_files};

    const C: &str = "C:\\";
    const DAY: i64 = 24 * 60 * 60 * 10_000_000;

    fn before(root: &str) -> Tree {
        tree_of_files(
            root,
            &[
                (r"Users\me\Videos\a.mkv", 100),
                (r"Users\me\Docs\d.txt", 20),
                (r"Windows.old\x", 98),
                ("page", 50),
            ],
        )
    }

    fn now(root: &str) -> Tree {
        tree_of_files(
            root,
            &[
                (r"Users\me\Videos\a.mkv", 100),
                (r"Users\me\Videos\b.mkv", 125),
                (r"Users\me\Docs\d.txt", 30),
                (r"Users\me\Docs\e.txt", 4),
                ("page", 50),
            ],
        )
    }

    fn fake() -> Fake {
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(numbered(C)));
        fake.set_tree(now);
        fake
    }

    fn show(view: &Entity<VolumeView>, fake: &Fake, cx: &mut VisualTestContext) {
        view.update_in(cx, |v, window, cx| v.set_place(Place::Growth, window, cx));
        fake.run_jobs(cx);
    }

    /// As `*+name change/now/before/note`.
    fn growth(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        view.read_with(cx, |v, cx| {
            let t = v.growth().read(cx).table.read(cx);
            let d = t.delegate();
            let row = |i| {
                let r = d.shown.as_ref().unwrap().rows.get(i).unwrap();
                let star = if t.selected_row() == Some(i) { "*" } else { "" };
                let open = if r.expanded { "+" } else { "" };
                let cells: Vec<String> = (1..5).map(|c| d.cell(i, c).unwrap_or_default()).collect();
                let name = d.cell(i, 0).unwrap();
                let indent = " ".repeat(r.depth.into());
                format!("{indent}{star}{open}{name} {}", cells.join("/"))
            };
            (0..d.rows_count(cx)).map(row).collect()
        })
    }

    fn says(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Option<String> {
        view.read_with(cx, |v, cx| {
            GrowthView::says(&v.growth().read(cx).growth(cx))
        })
    }

    const AT_FIRST: [&str; 6] = [
        "+Users +139.0 MiB/259.0 MiB/120.0 MiB/",
        " +me +139.0 MiB/259.0 MiB/120.0 MiB/",
        "  +Videos +125.0 MiB/225.0 MiB/100.0 MiB/",
        "   *b.mkv +125.0 MiB/125.0 MiB//New, or was under 1 MiB",
        "  Docs +14.0 MiB/34.0 MiB/20.0 MiB/",
        "Windows.old \u{2212}98.0 MiB//98.0 MiB/Gone",
    ];

    #[gpui::test]
    fn growth_is_unfolded_at_first(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -DAY, before);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show(&view, &fake, cx);
        assert_eq!(growth(&view, cx), AT_FIRST);
        assert!(cx.debug_bounds("grown").is_some());
        assert!(cx.debug_bounds("treemap").is_none());
        // The keyboard is on it.
        cx.simulate_keystrokes("left");
        assert!(growth(&view, cx)[2].starts_with("  *+Videos"));
        cx.simulate_keystrokes("left");
        assert_eq!(growth(&view, cx).len(), 5);
        cx.simulate_keystrokes("right right");
        assert_eq!(growth(&view, cx), AT_FIRST);
        cx.simulate_keystrokes("left left left left");
        let closed = growth(&view, cx);
        assert_eq!(closed.len(), 3, "{closed:?}");
        assert!(closed[1].starts_with(" *me"));
        cx.simulate_keystrokes("left left");
        assert_eq!(growth(&view, cx).len(), 2);
    }

    #[gpui::test]
    fn what_grew_is_saved(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show(&view, &fake, cx);
        // There is nothing to compare with, so there are no rows.
        assert!(cx.debug_bounds("export-growth").is_none());
        cx.simulate_keystrokes("ctrl-s");
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Growth));

        fake.add_snapshot(C, -DAY, before);
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        let subject = |cx: &mut VisualTestContext| {
            session.read_with(cx, |s, _| {
                let export = s.export(C).expect("no export");
                assert_eq!(export.title, r"What grew on C:\");
                match &export.wish.subject {
                    Subject::Growth { order, .. } => (*order, export.rows),
                    _ => panic!("something else"),
                }
            })
        };
        let view = {
            // The page is a new one.
            drop(view);
            let shell = cx.window_handle().downcast::<crate::ui::Shell>().unwrap();
            shell
                .read_with(cx, |shell, _| shell.view().cloned().expect("not open"))
                .unwrap()
        };
        show(&view, &fake, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("export-growth").is_some());
        // As on screen, with the rows that are folded up as well.
        view.update(cx, |v, cx| {
            v.growth()
                .clone()
                .update(cx, |g, cx| g.sort((ChangeKey::Name, false), cx));
        });
        cx.simulate_keystrokes("left left left left left left ctrl-s");
        fake.run_jobs(cx);
        let (order, rows) = subject(cx);
        assert_eq!(order, (ChangeKey::Name, false));
        assert!(rows.unwrap() >= AT_FIRST.len() as u64);
        cx.run_until_parked();
        assert!(cx.debug_bounds("export-levels").is_none());
    }

    #[gpui::test]
    fn show_in_files_selects_it(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -DAY, before);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        // Another folder is shown there.
        let docs = find(&view, "Docs", cx);
        view.update(cx, |v, cx| v.enter(docs, cx));
        show(&view, &fake, cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let shown = rows(&view, cx);
        assert_eq!(shown[..4], ["+Users", " +me", "  +Videos", "   *b.mkv"]);
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Files));
        // The keyboard went along.
        cx.simulate_keystrokes("left");
        assert_eq!(rows(&view, cx)[2], "  *+Videos");
        // The details panel says that it grew.
        cx.simulate_resize(gpui::size(px(1360.), px(860.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("details-grew").is_some());
    }

    #[gpui::test]
    fn gone_entries_have_no_way_to_files(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -DAY, before);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show(&view, &fake, cx);
        let files = rows(&view, cx);
        // Neither has anything here a way into the Cleanup Plan.
        cx.simulate_keystrokes("delete ctrl-c backspace down down");
        assert!(growth(&view, cx)[5].starts_with("*Windows.old"));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            assert_eq!(v.place(), Place::Growth);
            assert_eq!(v.session().read(cx).chosen_count(C), 0);
        });
        assert_eq!(rows(&view, cx), files);
        assert!(cx.read_from_clipboard().is_none());
    }

    #[gpui::test]
    fn menu_offers_earlier_ones_only(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -DAY, before);
        fake.add_snapshot(C, -9 * DAY, now);
        fake.add_snapshot(C, DAY, before);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show(&view, &fake, cx);
        let g = view.read_with(cx, |v, cx| v.growth().read(cx).growth(cx));
        assert_eq!((g.earlier.len(), g.with), (2, Some(0)));
        // Enter chooses the second one.
        let button = cx.debug_bounds("compare-with").expect("no button");
        cx.simulate_click(button.center(), Modifiers::default());
        cx.run_until_parked();
        cx.simulate_keystrokes("down down enter");
        fake.run_jobs(cx);
        let g = view.read_with(cx, |v, cx| v.growth().read(cx).growth(cx));
        assert_eq!(g.with, Some(1));
        assert_eq!(says(&view, cx).unwrap(), strings::ONLY_SMALL_CHANGES);
        assert!(growth(&view, cx).is_empty());
        // The way back is still there.
        assert!(cx.debug_bounds("compare-with").is_some());
    }

    #[gpui::test]
    fn each_empty_state_says_why(cx: &mut TestAppContext) {
        let volume = |change: fn(&mut VolumeInfo)| {
            let fake = Fake::default();
            let mut volume = numbered(C);
            change(&mut volume);
            fake.add(VolumeEntry::Ready(volume));
            fake
        };
        let off = volume(|_| ());
        off.set_config("[snapshots]\nsave = false");
        let full = volume(|_| ());
        full.fail("save");
        let broken = volume(|_| ());
        broken.fail("list");
        for (fake, expected) in [
            (volume(|_| ()), strings::FIRST_SNAPSHOT),
            (
                volume(|v| v.kind = VolumeKind::Network),
                strings::NO_SNAPSHOTS_HERE,
            ),
            (volume(|v| v.serial = None), strings::NO_SERIAL),
            (off, strings::SAVING_IS_OFF),
            (full, strings::NOTHING_TO_COMPARE),
            (
                broken,
                "The Snapshot could not be read: the folder is a link",
            ),
        ] {
            let (view, mut cx) = open(&fake, cx);
            show(&view, &fake, &mut cx);
            assert_eq!(says(&view, &cx).unwrap(), expected);
            assert!(cx.debug_bounds("growth-says").is_some());
            let strip = cx.debug_bounds("not-saved").is_some();
            assert_eq!(strip, expected == strings::NOTHING_TO_COMPARE);
            assert!(cx.debug_bounds("compare-with").is_none());
        }
    }

    fn part(kind: PartKind, bytes: u64) -> Part {
        Part {
            kind,
            bytes,
            sureness: Sureness::Exact,
        }
    }

    #[test]
    fn changes_of_parts_add_up() {
        use PartKind::*;
        let now = [part(FileTable, 70), part(Journals, 20)];
        let before = [part(Journals, 25), part(FileTable, 40)];
        // Even where the parts are more than the total.
        for (total_now, total_before) in [(100, 90), (80, 90), (100, 10)] {
            let changes = changes_of_parts((total_now, &now), (total_before, &before)).unwrap();
            assert_eq!(changes[0], (Some(FileTable), Some(30)));
            assert_eq!(changes[1], (Some(Journals), Some(-5)));
            assert_eq!((changes.len(), changes[2].0), (3, None));
            let sum: i64 = changes.iter().map(|c| c.1.unwrap()).sum();
            assert_eq!(sum, total_now as i64 - total_before as i64);
        }
    }

    #[test]
    fn a_part_on_one_side_is_not_growth() {
        use PartKind::*;
        let now = [part(FileTable, 70), part(SetAside, 5)];
        let before = [part(FileTable, 70), part(ShadowCopies, 8)];
        assert_eq!(
            changes_of_parts((100, &now), (100, &before)).unwrap(),
            [
                (Some(FileTable), Some(0)),
                (Some(SetAside), None),
                (Some(ShadowCopies), None),
                (None, Some(3)),
            ]
        );
    }

    /// With this much in the file table, or no parts at all.
    fn with_table(tree: Tree, table: Option<u64>) -> space_hunter_core::scan::ScanResult {
        let mut scan = result(tree);
        let bytes = table.map(|mib| mib << 20);
        scan.breakdown.parts = bytes
            .map(|b| part(PartKind::FileTable, b))
            .into_iter()
            .collect();
        scan
    }

    #[gpui::test]
    fn an_old_snapshot_shows_the_sum_only(cx: &mut TestAppContext) {
        for (table, has_button) in [(None, false), (Some(20), true)] {
            let fake = fake();
            fake.set_result(|root| with_table(now(root), Some(30)));
            fake.add_snapshot_of(with_table(before(C), table), C, -DAY);
            let (view, mut cx) = open(&fake, cx);
            let cx = &mut cx;
            show(&view, &fake, cx);
            let button = cx.debug_bounds("which-parts");
            assert_eq!(button.is_some(), has_button);
            if let Some(button) = button {
                cx.simulate_click(button.center(), Modifiers::default());
                cx.run_until_parked();
                assert!(cx.debug_bounds("parts-changed").is_some());
            }
        }
    }

    #[gpui::test]
    fn not_compared_is_explained(cx: &mut TestAppContext) {
        fn denied(root: &str) -> Tree {
            let u = |s: &str| s.encode_utf16().collect::<Vec<_>>();
            let mut b = TreeBuilder::new(0, &u(root.trim_end_matches('\\')));
            b.push_dir(1, 0, &u("Users"), 0, NodeFlags::ACCESS_DENIED);
            b.build()
        }
        let fake = fake();
        let mut scan = result(denied(C));
        scan.method = ScanMethod::Mft;
        fake.add_snapshot_of(scan, C, -DAY);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show(&view, &fake, cx);
        assert_eq!(
            growth(&view, cx),
            [
                "*page +50.0 MiB/50.0 MiB//New, or was under 1 MiB",
                "Users /259.0 MiB//Not compared",
            ]
        );
        assert!(cx.debug_bounds("not-compared").is_none());
        let why = cx.debug_bounds("why-not").expect("no button");
        cx.simulate_click(why.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("not-compared").is_some());
        // It says nothing false about a screen reader's "Change".
        view.read_with(cx, |v, cx| {
            let d = v.growth().read(cx).table.read(cx).delegate();
            assert_eq!(d.cell_label(1, 1, cx), None);
            assert_eq!(d.cell_label(0, 1, cx).unwrap(), "Change: plus 50.0 MiB");
        });
    }

    #[gpui::test]
    fn reachable_by_keyboard(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -DAY, before);
        fake.add_snapshot(C, -9 * DAY, now);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show(&view, &fake, cx);
        let with = |cx: &VisualTestContext| {
            view.read_with(cx, |v, cx| v.growth().read(cx).growth(cx).with)
        };
        // From the table back to the button, and into its menu.
        // What Shift+Tab does; the frame that binds it is not in this test.
        // "Export…" is between them.
        cx.update(|window, cx| window.focus_prev(cx));
        cx.update(|window, cx| window.focus_prev(cx));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("down down enter");
        fake.run_jobs(cx);
        assert_eq!(with(cx), Some(1));
    }

    #[gpui::test]
    fn sorting_keeps_folders_open(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -DAY, before);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show(&view, &fake, cx);
        let sort = |order, cx: &mut VisualTestContext| {
            view.update(cx, |v, cx| {
                v.growth().clone().update(cx, |g, cx| g.sort(order, cx));
            });
        };
        sort((ChangeKey::Name, false), cx);
        let names: Vec<String> = growth(&view, cx)
            .iter()
            .map(|row| row.trim_start().split(' ').next().unwrap().to_string())
            .collect();
        let sorted = ["+Users", "+me", "Docs", "+Videos", "*b.mkv", "Windows.old"];
        assert_eq!(names, sorted);
        sort((ChangeKey::Change, true), cx);
        assert_eq!(growth(&view, cx), AT_FIRST);
    }
}

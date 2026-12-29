//! A list of files and folders from anywhere on a Volume. Who shows it
//! brings the rows and sorts them.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DefiniteLength, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, Pixels, ScrollHandle, SharedString, Stateful, StyledText,
    UnderlineStyle, WeakEntity, Window, div, px, relative,
};
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::{PopupMenu, ShowContextMenu};
use gpui_component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::{ActiveTheme, FocusableExt, Sizable, Size};
use space_hunter_core::search::{Text, What};
use space_hunter_core::tree::{NodeId, NodeKind, Tree};
use space_hunter_core::view::format::{date, display_marked, display_name, size};
use space_hunter_core::view::kinds::{FileKind, kind_of};
use space_hunter_core::view::rows::SortKey;

use super::columns::{self, HasWidths, Widths, fitted};
use super::parts::{amount, icon_tile, kind_bar, reveal, text};
use super::theme::{SMALL, current, soft_blue};
use super::tree_table::{entry_menu, mark_tags, name, say_name};
use super::volume::{
    AddToPlan, Collapse, CopyPath, Expand, GoInto, GoUp, HEAD_ROW, SEPARATOR, STACKED_FROM,
    VolumeView,
};
use crate::session::{Scanned, UtcOffset};
use crate::strings;

/// Of a row with two lines, and of its icon.
const ROW: (Pixels, Pixels) = (px(52.), px(34.));
/// In windows where there is little room for rows.
const LOW_ROW: (Pixels, Pixels) = (px(44.), px(28.));

/// Two of them fit into the lowest row.
const LINE: DefiniteLength = relative(1.3);

/// The most that the column with the bars takes, and what the figure takes
/// of it. In a narrower one than the last there is no bar.
const WIDE_BAR: f32 = 280.;
const FIGURE: Pixels = px(76.);
const BAR_FROM: Pixels = px(160.);

/// Each with the name and the width of its column. The first one has the
/// folder as well. The last one is left out where all sizes are 0.
const COLUMNS: [(SortKey, &str, f32); 3] = [
    (SortKey::Name, strings::NAME, 240.),
    (SortKey::Modified, strings::MODIFIED, 150.),
    (SortKey::Allocated, strings::ALLOCATED, 100.),
];

fn row_size(window: &Window) -> (Pixels, Pixels) {
    match window.viewport_size().height < STACKED_FROM {
        true => LOW_ROW,
        false => ROW,
    }
}

struct EntryDelegate {
    page: WeakEntity<VolumeView>,
    list: WeakEntity<EntryList>,
    /// `None` once the page is closed, as in the table of Files.
    scanned: Option<Arc<Scanned>>,
    rows: Vec<NodeId>,
    order: (SortKey, bool),
    /// What was looked for, to mark it in the names.
    text: Text,
    /// Of the largest of the rows. The bars are measured by it.
    largest: u64,
    /// With the sizes, and without.
    widths: [Widths; 2],
    no_sizes: bool,
    /// Only empty files or folders were looked for.
    empties: bool,
    /// Of the table.
    focus: Option<FocusHandle>,
    utc_offset: UtcOffset,
}

impl EntryDelegate {
    fn at(&self, row: usize) -> Option<(&Tree, NodeId)> {
        let scanned = self.scanned.as_ref()?;
        Some((&scanned.result.tree, *self.rows.get(row)?))
    }

    fn cell(&self, row: usize, col: usize) -> Option<String> {
        let (tree, node) = self.at(row)?;
        Some(match COLUMNS.get(col)?.0 {
            SortKey::Name => name(tree, node),
            SortKey::Allocated => size(tree.sizes(node).allocated),
            _ => {
                let time = tree.modified(node);
                date(time, (self.utc_offset)(time))
            }
        })
    }

    fn sort(&self, col: usize) -> ColumnSort {
        match self.order {
            (key, _) if key != COLUMNS[col].0 => ColumnSort::Default,
            (_, true) => ColumnSort::Descending,
            (_, false) => ColumnSort::Ascending,
        }
    }

    fn is_selected(&self, row: usize, cx: &App) -> bool {
        let selected = self.list.upgrade().and_then(|l| l.read(cx).selected);
        selected.is_some() && self.rows.get(row).copied() == selected
    }

    /// The icon, and the name above the folder.
    fn name_cell(&self, row: usize, window: &Window, cx: &App) -> Option<Div> {
        let (tree, node) = self.at(row)?;
        let folder = folder(tree, node);
        let first = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.marked_name(tree, node, self.is_selected(row, cx), cx)),
            )
            .children(mark_tags(tree, node, self.picked(node, cx), row, cx));
        let second = div()
            .debug_selector(|| format!("entry-{row}-folder"))
            .truncate()
            .text_size(SMALL)
            .text_color(cx.theme().muted_foreground)
            .child(folder);
        Some(
            div()
                .size_full()
                .flex()
                .items_center()
                .gap_3()
                .child(icon_tile(kind(tree, node), row_size(window).1, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(LINE)
                        .child(first)
                        .child(second),
                ),
        )
    }

    /// The name, with the part of it that was looked for in blue.
    fn marked_name(&self, tree: &Tree, node: NodeId, selected: bool, cx: &App) -> StyledText {
        let units = tree.name_utf16(node);
        let (shown, marks) = display_marked(units, &self.text.marks(units));
        let theme = cx.theme();
        let look = match current(cx).windows.contrast {
            Some(_) => HighlightStyle {
                underline: Some(UnderlineStyle {
                    thickness: px(2.),
                    ..Default::default()
                }),
                ..Default::default()
            },
            None => HighlightStyle {
                color: Some(theme.link),
                // The row has the same blue while it is selected.
                background_color: Some(match selected {
                    true => theme.background,
                    false => soft_blue(cx),
                }),
                ..Default::default()
            },
        };
        StyledText::new(shown).with_highlights(marks.into_iter().map(|m| (m, look)))
    }

    /// The figure, with a bar where there is room.
    fn size_cell(&self, row: usize, cx: &App) -> Option<Div> {
        let (tree, node) = self.at(row)?;
        let bytes = tree.sizes(node).allocated;
        let bar = (self.widths[0].get(2) >= BAR_FROM).then(|| {
            let share = bytes as f32 / self.largest.max(1) as f32;
            let colour = kind_bar(kind(tree, node), cx);
            amount(share, colour.into(), cx).flex_1()
        });
        let figure = div()
            .flex_none()
            .min_w(FIGURE)
            .text_right()
            .font_weight(FontWeight::SEMIBOLD)
            .child(size(bytes));
        let cell = div().size_full().flex().items_center().justify_end();
        Some(cell.gap_3().children(bar).child(figure))
    }

    fn picked(&self, node: NodeId, cx: &App) -> bool {
        let page = self.page.upgrade();
        page.is_some_and(|page| page.read(cx).is_picked(node, cx))
    }
}

/// `None` for a folder.
fn kind(tree: &Tree, node: NodeId) -> Option<FileKind> {
    (tree.kind(node) == NodeKind::File).then(|| kind_of(tree.name_utf16(node)))
}

/// The path of the folder it is in, safe to show.
pub(super) fn folder(tree: &Tree, node: NodeId) -> String {
    let folder = tree.parent(node).unwrap_or(tree.root());
    let path = display_name(&tree.path_utf16(folder));
    if folder == tree.root() {
        format!("{path}\\")
    } else {
        path
    }
}

impl HasWidths for EntryDelegate {
    fn widths(&mut self) -> &mut Widths {
        &mut self.widths[usize::from(self.no_sizes)]
    }
}

impl TableDelegate for EntryDelegate {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len() - usize::from(self.no_sizes)
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let (key, title, _) = COLUMNS[col];
        let widths = &self.widths[usize::from(self.no_sizes)];
        let column = Column::new(title, title).width(widths.get(col));
        match key {
            SortKey::Allocated => column.text_right(),
            _ => column,
        }
    }

    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (key, title, _) = COLUMNS[col];
        let sorting = columns::sorting(col, title, self.sort(col), cx);
        let right = key == SortKey::Allocated;
        let cell = div().flex_1().flex().when(right, |cell| cell.justify_end());
        cell.child(sorting)
    }

    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let order = match (COLUMNS[col].0, sort) {
            (key, ColumnSort::Ascending) => (key, false),
            (key, ColumnSort::Descending) => (key, true),
            // As at the start.
            (_, ColumnSort::Default) if self.empties => (SortKey::Name, false),
            (_, ColumnSort::Default) => (SortKey::Allocated, true),
        };
        let list = self.list.clone();
        // The table is being updated right now, and the list will want it.
        cx.defer(move |cx| {
            // It fails when the page is closed.
            let _ = list.update(cx, |list, cx| {
                // The arrow in the header changes at once, the rows when done.
                list.table.update(cx, |t, cx| {
                    t.delegate_mut().order = order;
                    t.refresh(cx);
                });
                cx.emit(SortBy(order));
            });
        });
    }

    fn render_tr(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let selected = self.is_selected(row, cx);
        columns::row(row, selected, self.focus.as_ref(), window, cx)
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let cell = match COLUMNS[col].0 {
            SortKey::Name => self.name_cell(row, window, cx),
            SortKey::Allocated => self.size_cell(row, cx),
            _ => Some(
                columns::text_cell(self.cell(row, col)).text_color(cx.theme().muted_foreground),
            ),
        };
        cell.unwrap_or_else(div)
            .debug_selector(|| format!("entry-{row}-{col}"))
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let (key, title, _) = COLUMNS[col];
        let label = if key == SortKey::Name {
            let (tree, node) = self.at(row)?;
            let name = say_name(tree, node, false, self.picked(node, cx));
            let folder = strings::say(strings::IN_FOLDER, &folder(tree, node));
            format!("{name}, {folder}")
        } else {
            // Without the column's name nobody could tell them apart.
            strings::say(title, &self.cell(row, col)?)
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
        match self.rows.get(row) {
            Some(&node) => entry_menu(menu, &self.page, node, self.picked(node, cx), true),
            None => menu,
        }
    }
}

/// The user wants another order: by this, and descending or not.
pub struct SortBy(pub (SortKey, bool));

/// What can be done with an entry acts on the row selected here, not on the
/// one in Files.
pub struct EntryList {
    page: WeakEntity<VolumeView>,
    scanned: Arc<Scanned>,
    selected: Option<NodeId>,
    /// Other rows came, and the selected entry took the place of the one that
    /// the user saw. The next key may still be meant for that one.
    replaced: bool,
    /// What the list is in, while that scrolls too.
    within: Option<ScrollHandle>,
    table: Entity<TableState<EntryDelegate>>,
    label: &'static str,
}

impl EventEmitter<SortBy> for EntryList {}

impl EntryList {
    pub fn new(
        page: WeakEntity<VolumeView>,
        scanned: Arc<Scanned>,
        utc_offset: UtcOffset,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = EntryDelegate {
            page: page.clone(),
            list: cx.weak_entity(),
            scanned: Some(scanned.clone()),
            rows: Vec::new(),
            order: (SortKey::Allocated, true),
            text: Text::new(""),
            largest: 0,
            widths: [
                Widths::new(COLUMNS.map(|c| c.2)).with_bar(2, 0.25, WIDE_BAR),
                Widths::new([COLUMNS[0].2, COLUMNS[1].2]),
            ],
            no_sizes: false,
            empties: false,
            focus: None,
            utc_offset,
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
        cx.on_release(|this, cx| {
            this.table
                .update(cx, |t, _| t.delegate_mut().scanned = None)
        })
        .detach();
        EntryList {
            page,
            scanned,
            selected: None,
            replaced: false,
            within: None,
            table,
            label,
        }
    }

    /// What the next rows are the result of.
    pub fn looked_for(&mut self, text: &str, what: What, cx: &mut Context<Self>) {
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            d.text = Text::new(text);
            d.empties = matches!(what, What::EmptyFiles | What::EmptyFolders);
        });
    }

    /// The part of the page that scrolls with the list in it, if one does.
    pub fn set_within(&mut self, scroll: Option<ScrollHandle>) {
        self.within = scroll;
    }

    /// The selected entry stays selected if it is still there.
    pub fn set_rows(&mut self, rows: Vec<NodeId>, order: (SortKey, bool), cx: &mut Context<Self>) {
        let kept = self
            .selected
            .and_then(|s| rows.iter().position(|&n| n == s));
        let row = kept.unwrap_or(0);
        self.replaced |= self.selected.is_some() && kept.is_none();
        self.selected = rows.get(row).copied();
        let some = self.selected.is_some();
        let tree = &self.scanned.result.tree;
        let largest = rows.iter().map(|&n| tree.sizes(n).allocated).max();
        self.table.update(cx, |t, cx| {
            let d = t.delegate_mut();
            (d.rows, d.order) = (rows, order);
            d.largest = largest.unwrap_or(0);
            // An empty file can still take space, with a stream beside it.
            d.no_sizes = d.empties && d.largest == 0;
            t.refresh(cx);
            if some {
                t.set_selected_row(row, cx);
                t.scroll_to_row(row, cx);
            } else {
                t.clear_selection(cx);
            }
        });
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.table.focus_handle(cx).focus(window, cx);
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.table.focus_handle(cx).contains_focused(window, cx)
    }

    fn on_table_event(
        &mut self,
        table: &Entity<TableState<EntryDelegate>>,
        event: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let node = |row: usize, cx: &App| table.read(cx).delegate().rows.get(row).copied();
        match event {
            TableEvent::SelectRow(row) => {
                let node = node(*row, cx);
                if node.is_some() && node != self.selected {
                    self.selected = node;
                    self.replaced = false;
                    // It was about another one.
                    let _ = self.page.update(cx, |page, cx| page.clear_notice(cx));
                    cx.notify();
                }
            }
            TableEvent::DoubleClickedRow(row) => {
                if let Some(node) = node(*row, cx) {
                    self.show_in_files(node, window, cx);
                }
            }
            TableEvent::ClearSelection => {
                if columns::was_let_go(table.read(cx), self.selected_row(cx)) {
                    self.selected = None;
                    cx.notify();
                }
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths().dragged(&widths));
            }
            _ => {}
        }
    }

    fn show_in_files(&self, node: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.page.clone();
        // The page may be what is being updated right now.
        window.defer(cx, move |window, cx| {
            let _ = page.update(cx, |page, cx| page.show_in_files(node, window, cx));
        });
    }

    fn selected_row(&self, cx: &App) -> Option<usize> {
        let rows = &self.table.read(cx).delegate().rows;
        self.selected
            .and_then(|s| rows.iter().position(|&n| n == s))
    }

    /// Whether the user can see which entry a key would be for.
    fn sees_selected(&self, window: &Window, cx: &App) -> bool {
        let Some(row) = self.selected_row(cx).filter(|_| !self.replaced) else {
            return false;
        };
        let (table, height) = (self.table.read(cx), row_size(window).0);
        let place = columns::place_of(table, row, height);
        // What was lost to rounding is no reason.
        let slack = px(1.);
        columns::is_in_sight(table, row, height)
            && self.within.as_ref().is_none_or(|page| {
                let seen = page.bounds();
                place.start >= seen.top() - slack && place.end <= seen.bottom() + slack
            })
    }

    /// The entry that a key is for. One that is out of sight only comes into
    /// sight, and the next press is for it.
    fn for_key(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<NodeId> {
        if self.sees_selected(window, cx) {
            return self.selected;
        }
        let row = self.selected_row(cx)?;
        self.replaced = false;
        let list = self.table.update(cx, |t, cx| {
            t.scroll_to_row(row, cx);
            t.vertical_scroll_handle.0.borrow().base_handle.bounds()
        });
        if let Some(page) = &self.within {
            reveal(page, list);
        }
        cx.notify();
        None
    }

    fn act(
        &mut self,
        act: fn(&mut VolumeView, NodeId, &mut Context<VolumeView>),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(node) = self.for_key(window, cx) {
            let _ = self.page.update(cx, |page, cx| act(page, node, cx));
        }
    }

    /// The whole path of the selected entry. It comes last, because a long
    /// one is cut off.
    fn says(&self) -> Option<String> {
        let (tree, node) = (&self.scanned.result.tree, self.selected?);
        let path = display_name(&tree.path_utf16(node));
        Some([size(tree.sizes(node).allocated), path].join(SEPARATOR))
    }
}

impl Render for EntryList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = row_size(window).0;
        let notice = self.page.upgrade().and_then(|p| p.read(cx).notice());
        let muted = cx.theme().muted_foreground;
        let line: AnyElement = match notice {
            Some(notice) => LiveRegion::new("entry-notice", notice).into_any_element(),
            None => text("entry-path", self.says().unwrap_or_default())
                .text_color(muted)
                .truncate()
                .into_any_element(),
        };
        div()
            .size_full()
            // Who clicks in the list looks at it.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.replaced = false))
            // The table would bring the row into sight and open its menu at
            // once, but knows nothing of the page around it.
            .capture_action(cx.listener(|this, _: &ShowContextMenu, window, cx| {
                if this.for_key(window, cx).is_none() {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &GoInto, window, cx| {
                if let Some(node) = this.for_key(window, cx) {
                    this.show_in_files(node, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &AddToPlan, window, cx| {
                this.act(VolumeView::pick, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyPath, window, cx| {
                this.act(VolumeView::copy_path, window, cx);
            }))
            // They are for the folders in Files, which are out of sight.
            .on_action(|_: &GoUp, _, _| {})
            .on_action(|_: &Expand, _, _| {})
            .on_action(|_: &Collapse, _, _| {})
            .flex()
            .flex_col()
            .child(
                div().flex_1().min_h_0().px_2().child(fitted(
                    &self.table,
                    DataTable::new(&self.table)
                        .bordered(false)
                        .with_size(Size::Size(row))
                        .header_row_height(HEAD_ROW)
                        .focus_ring(false)
                        .accessibility_label(self.label),
                )),
            )
            .child(
                div()
                    .debug_selector(|| "entry-line".into())
                    .flex_none()
                    .min_w_0()
                    .px_4()
                    .py_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(line),
            )
    }
}

#[cfg(test)]
impl EntryList {
    pub fn selected(&self) -> Option<NodeId> {
        self.selected
    }

    pub fn names(&self, cx: &App) -> Vec<String> {
        let d = self.table.read(cx).delegate();
        (0..d.rows.len()).filter_map(|row| d.cell(row, 0)).collect()
    }

    pub fn row_label(&self, row: usize, cx: &App) -> String {
        let d = self.table.read(cx).delegate();
        d.row_label(row, cx).unwrap_or_default().to_string()
    }

    pub fn order(&self, cx: &App) -> (SortKey, bool) {
        self.table.read(cx).delegate().order
    }

    pub fn selected_rows(&self, cx: &App) -> Vec<usize> {
        self.table.read(cx).selected_rows(cx)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::super::find::tests::{names, open_find};
    use super::super::volume::Place;
    use super::super::volume::tests::{find, rows};
    use super::*;
    use crate::session::testing::{Fake, cleanable, tree_of};

    const C: &str = "C:\\";

    /// Find with its list, which has the keyboard.
    fn list(
        fake: &Fake,
        cx: &mut TestAppContext,
    ) -> (Entity<VolumeView>, Entity<EntryList>, VisualTestContext) {
        fake.set_tree(cleanable);
        let (view, mut cx) = open_find(fake, cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let list = view.read_with(&cx, |v, cx| v.find().read(cx).list().clone());
        (view, list, cx)
    }

    #[gpui::test]
    fn delete_adds_the_selected_entry_here(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        assert_eq!(names(&view, cx)[..2], ["two", "one"]);
        cx.simulate_keystrokes("down delete");
        let one = find(&view, "one", cx);
        assert_eq!(list.read_with(cx, |l, _| l.selected()), Some(one));
        view.read_with(cx, |v, cx| {
            assert!(v.is_picked(one, cx));
            let other = v.selection().node.unwrap();
            assert!(other != one && !v.is_picked(other, cx));
        });
        // Twice takes it once, and nothing was done to the disk.
        cx.simulate_keystrokes("delete ctrl-c");
        view.read_with(cx, |v, cx| {
            assert_eq!(v.session().read(cx).chosen_count(C), 1);
        });
        assert_eq!(fake.waiting_jobs(), 0);
        let copied = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(copied, r"C:\stuff\mine\one");
        let label = list.read_with(cx, |l, cx| l.row_label(1, cx));
        assert!(label.contains(strings::MARK_PICKED.1), "{label}");
    }

    fn picked(view: &Entity<VolumeView>, cx: &VisualTestContext) -> usize {
        view.read_with(cx, |v, cx| v.session().read(cx).chosen_count(C))
    }

    fn sees(list: &Entity<EntryList>, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.update(|window, cx| list.read(cx).sees_selected(window, cx))
    }

    /// Turns the wheel over a part of the page.
    fn wheel(over: &'static str, by: f32, cx: &mut VisualTestContext) {
        let place = cx.debug_bounds(over).unwrap_or_else(|| panic!("no {over}"));
        cx.simulate_event(gpui::ScrollEvent {
            position: place.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(by))),
            ..Default::default()
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn keys_do_nothing_to_an_entry_out_of_sight(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(|root| tree_of(root, 500));
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("enter down");
        let list = view.read_with(cx, |v, cx| v.find().read(cx).list().clone());
        assert!(sees(&list, cx));
        let selected = list.read_with(cx, |l, _| l.selected());
        for (key, done) in [("delete", 1), ("ctrl-c", 1), ("enter", 1)] {
            wheel("table", -5000., cx);
            assert!(!sees(&list, cx), "{key}");
            cx.simulate_keystrokes(key);
            // It only came into sight.
            assert!(sees(&list, cx), "{key}");
            assert_eq!(picked(&view, cx), if key == "delete" { 0 } else { done });
            assert!(cx.read_from_clipboard().is_none() || key == "enter");
            view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Find));
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            assert_eq!(picked(&view, cx), done, "{key}");
        }
        assert_eq!(list.read_with(cx, |l, _| l.selected()), selected);
        assert!(cx.read_from_clipboard().is_some());
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Files));
    }

    #[gpui::test]
    fn nor_when_the_page_around_the_list_was_scrolled(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        // The plan takes room too, once it has something in it.
        cx.simulate_keystrokes("delete down down");
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("down");
        wheel("find", 5000., cx);
        assert!(!sees(&list, cx));
        cx.simulate_keystrokes("delete");
        assert_eq!(picked(&view, cx), 1);
        assert!(sees(&list, cx));
        cx.simulate_keystrokes("delete");
        assert_eq!(picked(&view, cx), 2);
    }

    #[gpui::test]
    fn nor_does_the_menu_key_then(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("down");
        wheel("find", 5000., cx);
        assert!(!sees(&list, cx));
        cx.simulate_keystrokes("shift-f10");
        assert!(sees(&list, cx));
        assert_eq!(picked(&view, cx), 0);
        cx.simulate_keystrokes("shift-f10 down enter");
        cx.run_until_parked();
        assert_eq!(picked(&view, cx), 1);
        // With the menu open the keys were its own.
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Find));
    }

    #[gpui::test]
    fn the_first_key_only_shows_what_took_the_place_of_the_selected_one(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        let (setup, two) = (find(&view, "setup.exe", cx), find(&view, "two", cx));
        let order = (SortKey::Allocated, true);
        for (i, (key, entry)) in [("delete", setup), ("shift-f10", two)]
            .into_iter()
            .enumerate()
        {
            list.update(cx, |l, cx| l.set_rows(vec![entry], order, cx));
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            assert_eq!(picked(&view, cx), i, "{key}");
            // There is no menu that would take this key.
            cx.simulate_keystrokes("delete");
            assert_eq!(picked(&view, cx), i + 1, "{key}");
        }
        list.update(cx, |l, cx| l.set_rows(vec![setup], order, cx));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Find));
        // An entry that stays selected is no other one.
        list.update(cx, |l, cx| l.set_rows(vec![setup, two], order, cx));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Files));
    }

    #[gpui::test]
    fn a_click_shows_that_it_was_seen(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        let setup = find(&view, "setup.exe", cx);
        list.update(cx, |l, cx| {
            l.set_rows(vec![setup], (SortKey::Allocated, true), cx);
        });
        cx.run_until_parked();
        let row = cx.debug_bounds("entry-0-1").expect("no row");
        cx.simulate_click(row.center(), gpui::Modifiers::default());
        cx.simulate_keystrokes("delete");
        assert_eq!(picked(&view, cx), 1);
    }

    #[gpui::test]
    fn the_menu_key_shows_the_entry_that_the_menu_is_for(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(|root| tree_of(root, 500));
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("enter down");
        let list = view.read_with(cx, |v, cx| v.find().read(cx).list().clone());
        let selected = list.read_with(cx, |l, _| l.selected()).unwrap();
        wheel("table", -5000., cx);
        assert!(!sees(&list, cx));
        cx.simulate_keystrokes("shift-f10");
        // It only came into sight; there is no menu to take these keys.
        assert!(sees(&list, cx));
        cx.simulate_keystrokes("down");
        assert_ne!(list.read_with(cx, |l, _| l.selected()), Some(selected));
        cx.simulate_keystrokes("up");
        assert_eq!(picked(&view, cx), 0);
        cx.simulate_keystrokes("shift-f10 down enter");
        cx.run_until_parked();
        assert_eq!(picked(&view, cx), 1);
        view.read_with(cx, |v, cx| assert!(v.is_picked(selected, cx)));
    }

    #[gpui::test]
    fn headings_sort_with_the_keyboard(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        // From the table to its first heading.
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        let place = cx.debug_bounds("sort-0").expect("no heading");
        assert!(place.size.width > px(0.));
        for order in [
            (SortKey::Name, true),
            (SortKey::Name, false),
            (SortKey::Allocated, true),
        ] {
            cx.simulate_keystrokes("enter");
            fake.run_jobs(cx);
            cx.run_until_parked();
            assert_eq!(list.read_with(cx, |l, cx| l.order(cx)), order);
        }
        // The keys for an entry are not for a heading.
        cx.simulate_keystrokes("delete ctrl-c");
        assert_eq!(picked(&view, cx), 0);
        assert!(cx.read_from_clipboard().is_none());
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Find));
    }

    #[gpui::test]
    fn ctrl_a_selects_nothing_more(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("ctrl-a shift-down shift-down ctrl-a");
        assert!(list.read_with(cx, |l, cx| l.selected_rows(cx).len()) <= 1);
        cx.simulate_keystrokes("delete");
        view.read_with(cx, |v, cx| {
            assert!(v.session().read(cx).chosen_count(C) <= 1);
        });
    }

    #[gpui::test]
    fn enter_shows_it_in_files(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, _, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        // These keys are for folders, and Files stays as it is.
        let before = rows(&view, cx);
        cx.simulate_keystrokes("right left backspace");
        assert_eq!(rows(&view, cx), before);
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Files));
        assert!(rows(&view, cx).contains(&"  *one".to_string()));
        // The way back is short.
        view.update_in(cx, |v, window, cx| v.set_place(Place::Find, window, cx));
        assert_eq!(names(&view, cx).len(), 9);
    }

    #[gpui::test]
    fn selection_follows_its_entry(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down");
        let one = find(&view, "one", cx);
        let two = find(&view, "two", cx);
        let page = view.read_with(cx, |v, _| v.find().clone());
        // The owner is asked to sort, and searches again.
        list.update(cx, |_, cx| cx.emit(SortBy((SortKey::Name, true))));
        cx.run_until_parked();
        assert_eq!(fake.waiting_jobs(), 1);
        assert_eq!(names(&view, cx)[1], "one", "not before it is done");
        fake.run_jobs(cx);
        cx.run_until_parked();
        assert_eq!(names(&view, cx)[..3], ["y.tmp", "x.tmp", "w"]);
        list.read_with(cx, |l, cx| {
            assert_eq!(l.selected(), Some(one));
            assert_eq!(l.order(cx), (SortKey::Name, true));
        });
        // If it is gone, the first one is selected.
        list.update(cx, |l, cx| {
            l.set_rows(vec![two], (SortKey::Name, true), cx);
        });
        cx.run_until_parked();
        assert_eq!(list.read_with(cx, |l, _| l.selected()), Some(two));
        list.update(cx, |l, cx| l.set_rows(vec![], (SortKey::Name, true), cx));
        cx.run_until_parked();
        assert_eq!(list.read_with(cx, |l, _| l.selected()), None);
        cx.simulate_keystrokes("delete enter ctrl-c");
        view.read_with(cx, |v, cx| {
            assert_eq!(v.session().read(cx).chosen_count(C), 0);
            assert_eq!(v.place(), Place::Find);
        });
        drop(page);
    }

    #[gpui::test]
    fn cells_are_read_with_their_column(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        let label = list.read_with(cx, |l, cx| l.row_label(0, cx));
        assert!(
            label.starts_with(r"two, Folder: C:\stuff\kept, Last modified: "),
            "{label}"
        );
        assert!(label.ends_with(", Allocated: 60.0 MiB"), "{label}");
        let users = find(&view, "Users", cx);
        view.read_with(cx, |v, _| {
            assert_eq!(folder(&v.scanned().result.tree, users), "C:\\");
        });
    }

    #[gpui::test]
    fn a_folder_and_a_file_in_it_are_one_item(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, _, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down delete");
        let stuff = find(&view, "stuff", cx);
        view.update(cx, |v, cx| v.pick(stuff, cx));
        view.update_in(cx, |v, window, cx| v.set_place(Place::Cleanup, window, cx));
        fake.run_jobs(cx);
        cx.run_until_parked();
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.read_with(cx, |s, _| {
            let planned = s.cleanup(C).and_then(|c| c.planned.clone());
            let items = planned.as_ref().expect("a plan").built.plan.items();
            assert_eq!(items.len(), 1, "one covers the other");
            assert_eq!(items[0].estimate, Some(110 << 20));
        });
    }

    #[gpui::test]
    fn escape_lets_go_of_the_selected_entry(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, list, mut cx) = list(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down escape");
        cx.run_until_parked();
        assert_eq!(list.read_with(cx, |l, _| l.selected()), None);
        cx.simulate_keystrokes("delete enter ctrl-c");
        cx.run_until_parked();
        assert_eq!(picked(&view, cx), 0);
        assert!(cx.read_from_clipboard().is_none());
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Find));
        cx.simulate_keystrokes("down delete");
        assert_eq!(picked(&view, cx), 1);
    }
}

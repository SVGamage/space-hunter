//! A list of files and folders from anywhere on a Volume. Who shows it
//! brings the rows and sorts them.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Stateful,
    WeakEntity, Window, div,
};
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::PopupMenu;
use gpui_component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::{ActiveTheme, FocusableExt};
use space_hunter_core::tree::{NodeId, Tree};
use space_hunter_core::view::format::{date, display_name, size};
use space_hunter_core::view::rows::SortKey;

use super::columns::{self, HasWidths, Widths, fitted};
use super::parts::text;
use super::tree_table::{entry_menu, name, name_parts, say_name};
use super::volume::{AddToPlan, Collapse, CopyPath, Expand, GoInto, GoUp, SEPARATOR, VolumeView};
use crate::session::{Scanned, UtcOffset};
use crate::strings;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Col {
    Name,
    Folder,
    Allocated,
    Modified,
}

/// The first three are always in sight.
const COLUMNS: [(Col, &str, f32); 4] = [
    (Col::Name, strings::NAME, 240.),
    (Col::Folder, strings::IN_FOLDER, 150.),
    (Col::Allocated, strings::ALLOCATED, 100.),
    (Col::Modified, strings::MODIFIED, 150.),
];

impl Col {
    fn sort_key(self) -> Option<SortKey> {
        match self {
            Col::Name => Some(SortKey::Name),
            Col::Folder => None,
            Col::Allocated => Some(SortKey::Allocated),
            Col::Modified => Some(SortKey::Modified),
        }
    }
}

struct EntryDelegate {
    page: WeakEntity<VolumeView>,
    list: WeakEntity<EntryList>,
    /// `None` once the page is closed, as in the table of Files.
    scanned: Option<Arc<Scanned>>,
    rows: Vec<NodeId>,
    order: (SortKey, bool),
    widths: Widths,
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
            Col::Name => name(tree, node),
            Col::Folder => folder(tree, node),
            Col::Allocated => size(tree.sizes(node).allocated),
            Col::Modified => {
                let time = tree.modified(node);
                date(time, (self.utc_offset)(time))
            }
        })
    }

    fn picked(&self, node: NodeId, cx: &App) -> bool {
        let page = self.page.upgrade();
        page.is_some_and(|page| page.read(cx).is_picked(node, cx))
    }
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
        &mut self.widths
    }
}

impl TableDelegate for EntryDelegate {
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
            Col::Allocated => column.text_right(),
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
            (_, ColumnSort::Default) | (None, _) => (SortKey::Allocated, true),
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
        let list = self.list.upgrade();
        let selected = list.and_then(|list| list.read(cx).selected);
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
        if COLUMNS[col].0 == Col::Name {
            let at = self.at(row);
            let parts = at.map(|(t, n)| name_parts(t, n, self.picked(n, cx), row, cx));
            return div()
                .flex()
                .items_center()
                .gap_1()
                .size_full()
                .children(parts.into_iter().flatten());
        }
        div()
            .debug_selector(|| format!("entry-{row}-{col}"))
            .truncate()
            .children(self.cell(row, col))
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let (what, title, _) = COLUMNS[col];
        let label = if what == Col::Name {
            let (tree, node) = self.at(row)?;
            say_name(tree, node, false, self.picked(node, cx))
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
            widths: Widths::new(COLUMNS.map(|c| c.2)).sharing(),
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
            table,
            label,
        }
    }

    /// The selected entry stays selected if it is still there.
    pub fn set_rows(&mut self, rows: Vec<NodeId>, order: (SortKey, bool), cx: &mut Context<Self>) {
        let kept = self
            .selected
            .and_then(|s| rows.iter().position(|&n| n == s));
        let row = kept.unwrap_or(0);
        self.selected = rows.get(row).copied();
        let some = self.selected.is_some();
        self.table.update(cx, |t, cx| {
            let d = t.delegate_mut();
            (d.rows, d.order) = (rows, order);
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
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths.dragged(&widths));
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

    fn act(
        &self,
        act: fn(&mut VolumeView, NodeId, &mut Context<VolumeView>),
        cx: &mut Context<Self>,
    ) {
        if let Some(node) = self.selected {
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notice = self.page.upgrade().and_then(|p| p.read(cx).notice());
        let muted = cx.theme().muted_foreground;
        let line = match notice {
            Some(notice) => LiveRegion::new("entry-notice", notice).into_any_element(),
            None => text("entry-path", self.says().unwrap_or_default())
                .text_color(muted)
                .truncate()
                .into_any_element(),
        };
        div()
            .size_full()
            .on_action(cx.listener(|this, _: &GoInto, window, cx| {
                if let Some(node) = this.selected {
                    this.show_in_files(node, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &AddToPlan, _, cx| this.act(VolumeView::pick, cx)))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| {
                this.act(VolumeView::copy_path, cx);
            }))
            // They are for the folders in Files, which are out of sight.
            .on_action(|_: &GoUp, _, _| {})
            .on_action(|_: &Expand, _, _| {})
            .on_action(|_: &Collapse, _, _| {})
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div().flex_1().min_h_0().child(fitted(
                    &self.table,
                    DataTable::new(&self.table)
                        .bordered(false)
                        .focus_ring(false)
                        .accessibility_label(self.label),
                )),
            )
            .child(
                div()
                    .debug_selector(|| "entry-line".into())
                    .flex_none()
                    .min_w_0()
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
    use crate::session::testing::{Fake, cleanable};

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
            label.starts_with(r"two, Folder: C:\stuff\kept, Allocated: 60.0 MiB, Last modified: "),
            "{label}"
        );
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
}

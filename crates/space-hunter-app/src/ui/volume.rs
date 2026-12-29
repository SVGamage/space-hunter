//! One Volume after its Scan.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, Focusable, KeyBinding, Pixels,
    SharedString, Window, actions, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_component::tab::{Tab as TabButton, TabBar};
use gpui_component::table::{DataTable, TableEvent, TableState};
use gpui_component::{ActiveTheme, FocusableExt, Icon, IconName, Sizable};
use space_hunter_core::export::Which;
use space_hunter_core::scan::{CancelToken, ScanMethod};
use space_hunter_core::tree::{NodeFlags, NodeId, NodeKind, Tree};
use space_hunter_core::tunable::TunableId;
use space_hunter_core::view::format::{count, display_name, size};
use space_hunter_core::view::kinds::kind_of;
use space_hunter_core::view::rows::{Rows, SortKey};
use space_hunter_core::view::treemap::CellKind;

use super::cleanup::{CleanupView, plan_bar};
use super::columns::fitted;
use super::details::{self, DetailsView};
use super::duplicates::DuplicatesView;
use super::export::{self, ExportView};
use super::find::FindView;
use super::growth::GrowthView;
use super::icons::Extra;
use super::overview::{OverviewView, WIDEST};
use super::parts::{heading, notice, text};
use super::start::volume_name;
use super::tree_table::{TreeDelegate, name};
use super::treemap::{TreemapView, legend};
use super::types::TypesView;
use super::unaccounted::UnaccountedView;
use super::{LEFT, RIGHT, Shell, in_a_card};
use crate::session::{Scanned, Session, Slot, Subject, VolumeState};
use crate::strings;

/// The least height of the table and of the treemap.
const MIN_PANEL: Pixels = px(100.);
/// Their least widths, side by side.
const MIN_TABLE: Pixels = px(400.);
const MIN_TREEMAP: Pixels = px(240.);
/// In windows narrower than this the treemap is under the table.
pub const BESIDE_FROM: Pixels = px(820.);
/// In windows lower than this, the table and the treemap don't both fit
/// below a notice, one above the other.
const STACKED_FROM: Pixels = px(620.);
/// More rows than this are sorted on another thread.
const SORT_HERE: usize = 50_000;

/// Between facts in one line.
pub const SEPARATOR: &str = "  ·  ";

const CONTEXT: &str = "VolumeView";

actions!(
    volume,
    [
        /// Opens the folder, or goes to its first entry.
        Expand,
        /// Closes the folder, or goes to the one it is in.
        Collapse,
        /// Shows only what is in the folder.
        GoInto,
        /// Shows the folder around the one that is shown.
        GoUp,
        CopyPath,
        AddToPlan,
        /// Hides or shows the panel with details.
        ToggleDetails,
        /// Ticks or unticks what is selected.
        Tick,
        /// Goes to the text to search for.
        Find,
        /// Opens the page that saves the rows on screen as a file.
        SaveRows,
    ]
);

pub fn init(cx: &mut App) {
    export::init(cx);
    // The table has the arrow keys too. For the same element, the binding
    // that was added last wins.
    let in_table = Some("VolumeView > DataTable");
    cx.bind_keys([
        KeyBinding::new("right", Expand, in_table),
        KeyBinding::new("left", Collapse, in_table),
    ]);
    cx.bind_keys([KeyBinding::new("ctrl-i", ToggleDetails, Some(CONTEXT))]);
    // A text field has Ctrl+F for itself.
    for place in [CONTEXT, "VolumeView > Input"] {
        cx.bind_keys([
            KeyBinding::new("ctrl-f", Find, Some(place)),
            KeyBinding::new("ctrl-s", SaveRows, Some(place)),
        ]);
    }
    for place in ["Cleanup > DataTable", "Duplicates > DataTable"] {
        cx.bind_keys([KeyBinding::new("space", Tick, Some(place))]);
    }
    for place in [in_table, Some("VolumeView > Treemap")] {
        cx.bind_keys([
            KeyBinding::new("enter", GoInto, place),
            KeyBinding::new("backspace", GoUp, place),
            KeyBinding::new("ctrl-c", CopyPath, place),
            KeyBinding::new("delete", AddToPlan, place),
        ]);
    }
}

/// Shared by everything that shows the Volume.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    pub node: Option<NodeId>,
    /// The folder that is shown.
    pub view_root: NodeId,
}

/// The pages of a Volume. The way to them is in the sidebar.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Place {
    Overview,
    Files,
    Find,
    Growth,
    Duplicates,
    Cleanup,
    /// What Unaccounted Space consists of. Not in the sidebar: the figure
    /// leads there, wherever it is.
    Unaccounted,
    /// Saves the rows of the page that it was opened from.
    Export,
}

impl Place {
    /// As in the sidebar, from top to bottom.
    pub const ALL: [Place; 6] = [
        Place::Overview,
        Place::Files,
        Place::Find,
        Place::Growth,
        Place::Duplicates,
        Place::Cleanup,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Place::Overview => strings::PLACE_OVERVIEW,
            Place::Files => strings::PLACE_FILES,
            Place::Find => strings::PLACE_FIND,
            Place::Growth => strings::PLACE_GROWTH,
            Place::Duplicates => strings::PLACE_DUPLICATES,
            Place::Cleanup => strings::PLACE_CLEANUP,
            Place::Unaccounted => strings::UNACCOUNTED_SPACE,
            Place::Export => strings::EXPORT,
        }
    }

    /// Whether it lies on the ground with cards of its own.
    fn has_cards(self) -> bool {
        matches!(self, Place::Overview | Place::Unaccounted | Place::Cleanup)
    }

    /// The next one, or the one before; after the last comes the first.
    pub fn beside(self, back: bool) -> Place {
        let step = if back { Self::ALL.len() - 1 } else { 1 };
        let at = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Self::ALL[(at + step) % Self::ALL.len()]
    }
}

pub struct VolumeView {
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    selection: Selection,
    table: Entity<TableState<TreeDelegate>>,
    treemap: Entity<TreemapView>,
    details: Entity<DetailsView>,
    /// What the user did with the details: where there is room for them, and
    /// where they take the place of the treemap.
    hid_details: bool,
    opened_details: bool,
    types: Entity<TypesView>,
    overview: Entity<OverviewView>,
    find: Entity<FindView>,
    growth: Entity<GrowthView>,
    duplicates: Entity<DuplicatesView>,
    cleanup: Entity<CleanupView>,
    unaccounted: Entity<UnaccountedView>,
    export: Entity<ExportView>,
    place: Place,
    /// Where the way back leads from a page that isn't in the sidebar.
    before: Place,
    /// Files shows the kinds of files, not the folders.
    by_kind: bool,
    /// How the user divided the page, side by side and one above the other.
    beside: Entity<ResizableState>,
    below: Entity<ResizableState>,
    /// Folders that the Scan could not open.
    denied: usize,
    /// What the mouse points at in the treemap.
    hover: Option<CellKind>,
    /// Changes with the rows, so that a finished sort knows if it is late.
    version: u64,
    /// Something could not be done.
    notice: Option<SharedString>,
}

impl VolumeView {
    pub fn new(
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tree = &scanned.result.tree;
        let view_root = tree.root();
        let delegate = TreeDelegate {
            view: cx.weak_entity(),
            rows: Rows::new(tree, view_root),
            order: (SortKey::Allocated, true),
            widths: TreeDelegate::default_widths(),
            focus: None,
            utc_offset: session.read(cx).utc_offset(),
            scanned: Some(scanned.clone()),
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
        cx.on_release(|this, cx| this.table.update(cx, |t, _| t.delegate_mut().let_go()))
            .detach();
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let (weak, s, t) = (cx.weak_entity(), session.clone(), scanned.clone());
        let types = cx.new(|cx| TypesView::new(s.clone(), t.clone(), window, cx));
        let overview = cx.new(|cx| OverviewView::new(weak.clone(), s.clone(), t.clone(), cx));
        let find = cx.new(|cx| FindView::new(weak.clone(), s.clone(), t.clone(), window, cx));
        let growth = cx.new(|cx| GrowthView::new(weak.clone(), s.clone(), t.clone(), window, cx));
        let duplicates =
            cx.new(|cx| DuplicatesView::new(weak.clone(), s.clone(), t.clone(), window, cx));
        let cleanup = cx.new(|cx| CleanupView::new(s.clone(), t.clone(), window, cx));
        let treemap = cx.new(|cx| TreemapView::new(weak.clone(), s.clone(), t.clone(), cx));
        let unaccounted = cx.new(|cx| UnaccountedView::new(weak.clone(), s.clone(), t.clone(), cx));
        let export = cx.new(|cx| ExportView::new(weak.clone(), s.clone(), t.clone(), window, cx));
        let details = cx.new(|cx| DetailsView::new(weak, s, t, cx));
        let first = tree.children(view_root).next();
        let mut view = VolumeView {
            session,
            selection: Selection {
                node: first,
                view_root,
            },
            table,
            treemap,
            details,
            hid_details: false,
            opened_details: false,
            types,
            overview,
            find,
            growth,
            duplicates,
            cleanup,
            unaccounted,
            export,
            place: Place::Overview,
            before: Place::Overview,
            by_kind: false,
            beside: cx.new(|_| ResizableState::default()),
            below: cx.new(|_| ResizableState::default()),
            denied: scanned.result.tree.count_with(NodeFlags::ACCESS_DENIED),
            scanned,
            hover: None,
            version: 0,
            notice: None,
        };
        view.rows_changed(false, cx);
        // A file may still be written from the Scan before.
        let exports = view.session.read(cx).export(view.root()).is_some();
        let place = match exports {
            true => Place::Export,
            false => Place::Overview,
        };
        view.set_place(place, window, cx);
        view
    }

    /// Another page is shown now.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.hover = None;
        self.treemap.update(cx, |t, cx| t.forget(cx));
        self.details.update(cx, |d, cx| d.stop(cx));
    }

    fn shows_details(&self, window: &Window) -> bool {
        self.place == Place::Files
            && if window.viewport_size().width >= details::EXTRA_FROM {
                !self.hid_details
            } else {
                self.opened_details
            }
    }

    pub(super) fn toggle_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.place != Place::Files {
            return;
        }
        // One of them goes, and must not take the keyboard with it.
        let panel = self.details.read(cx).focus.clone();
        if panel.contains_focused(window, cx) || self.treemap.read(cx).focus.is_focused(window) {
            self.focus(window, cx);
        }
        if window.viewport_size().width >= details::EXTRA_FROM {
            self.hid_details = !self.hid_details;
        } else {
            self.opened_details = !self.opened_details;
            self.hover = None;
        }
        cx.notify();
    }

    pub fn is_of(&self, scanned: &Arc<Scanned>) -> bool {
        Arc::ptr_eq(&self.scanned, scanned)
    }

    /// Gives the keyboard to the table.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.place {
            Place::Files if self.by_kind => self.types.update(cx, |t, cx| t.focus(window, cx)),
            Place::Files => self.table.focus_handle(cx).focus(window, cx),
            Place::Overview => self.overview.update(cx, |o, cx| o.focus(window, cx)),
            Place::Find => self.find.update(cx, |f, cx| f.focus(window, cx)),
            Place::Growth => self.growth.update(cx, |g, cx| g.focus(window, cx)),
            Place::Duplicates => self.duplicates.update(cx, |d, cx| d.focus(window, cx)),
            Place::Cleanup => self.cleanup.update(cx, |c, cx| c.focus(window, cx)),
            Place::Unaccounted => self.unaccounted.update(cx, |u, cx| u.focus(window, cx)),
            Place::Export => self.export.update(cx, |e, cx| e.focus(window, cx)),
        }
    }

    pub fn set_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if Place::ALL.contains(&self.place) {
            self.before = self.place;
        }
        let leaves_export = self.place == Place::Export && place != Place::Export;
        self.place = place;
        if leaves_export {
            // What is being written goes on.
            let root = self.scanned.volume.root.clone();
            self.session.update(cx, |s, cx| s.close_export(&root, cx));
        }
        self.follow(cx);
        match place {
            Place::Files => {}
            Place::Overview => {
                self.session
                    .update(cx, |s, cx| s.open_overview(&self.scanned, cx));
                self.overview.update(cx, |o, cx| o.follow(cx));
            }
            Place::Find => self.find.update(cx, |f, cx| f.open(cx)),
            Place::Growth => self
                .session
                .update(cx, |s, cx| s.open_growth(&self.scanned, cx)),
            Place::Duplicates => self
                .session
                .update(cx, |s, cx| s.open_duplicates(&self.scanned, cx)),
            Place::Cleanup => self
                .session
                .update(cx, |s, cx| s.open_cleanup(&self.scanned, cx)),
            Place::Unaccounted => self
                .session
                .update(cx, |s, cx| s.open_unaccounted(&self.scanned, cx)),
            Place::Export => {}
        }
        self.focus(window, cx);
        cx.notify();
    }

    /// From a page that isn't in the sidebar to the one it was opened from.
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_place(self.before, window, cx);
    }

    /// The rows on screen, if they can be saved as a file.
    fn rows_on_screen(&self, cx: &App) -> Option<Subject> {
        match self.place {
            Place::Files if self.by_kind => self.types.read(cx).subject(cx),
            Place::Files => Some(Subject::Folders {
                under: self.selection.view_root,
                which: Which::Folders,
                levels: Some(3),
            }),
            Place::Find => self.find.read(cx).subject(),
            Place::Growth => self.growth.read(cx).subject(cx),
            Place::Overview
            | Place::Duplicates
            | Place::Cleanup
            | Place::Unaccounted
            | Place::Export => None,
        }
    }

    pub fn open_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(subject) = self.rows_on_screen(cx) else {
            return;
        };
        self.session
            .update(cx, |s, cx| s.open_export(&self.scanned, subject, cx));
        if self.session.read(cx).export(self.root()).is_some() {
            self.set_place(Place::Export, window, cx);
        }
    }

    pub fn leave_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The user may be somewhere else already.
        if self.place == Place::Export {
            self.go_back(window, cx);
        }
    }

    /// Selects a setting in Clean up. Nothing gets ticked.
    pub fn show_setting(&mut self, id: &TunableId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_place(Place::Cleanup, window, cx);
        let id = id.clone();
        self.cleanup.update(cx, |c, cx| c.show_setting(id, cx));
    }

    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.set_place(Place::Find, window, cx);
        self.find.update(cx, |f, cx| f.select_text(window, cx));
    }

    /// Whether Files shows kinds or folders. The open folder stays.
    pub fn set_by_kind(&mut self, by_kind: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.by_kind = by_kind;
        self.follow(cx);
        self.focus(window, cx);
        cx.notify();
    }

    /// Selects an entry in Files, wherever it is.
    pub fn show_in_files(&mut self, node: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.selection.view_root;
        let tree = self.tree();
        let mut above = std::iter::successors(tree.parent(node), |&n| tree.parent(n));
        if !above.any(|folder| folder == shown) {
            self.show(tree.root(), node, cx);
        }
        self.select(node, cx);
        self.by_kind = false;
        self.set_place(Place::Files, window, cx);
    }

    /// Apps may have been closed and the Recycle Bin emptied meanwhile.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if matches!(self.place, Place::Cleanup | Place::Duplicates) {
            self.session
                .update(cx, |s, cx| s.refresh_context(&self.scanned, cx));
        }
    }

    /// The types are only counted for who looks at them.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.place == Place::Files && self.by_kind {
            let folder = self.selection.view_root;
            self.types.update(cx, |t, cx| t.follow(folder, cx));
        }
    }

    /// Whether a Scan as administrator would find more.
    pub(super) fn sees_more_elevated(&self, cx: &App) -> bool {
        let Scanned { volume, result, .. } = &*self.scanned;
        let elevated = self.session.read(cx).elevated();
        result.method == ScanMethod::Walk && volume.is_ntfs() && !elevated
    }

    /// Folders that the Scan could not open.
    pub fn denied(&self) -> usize {
        self.denied
    }

    /// Why something could not be done.
    pub fn notice(&self) -> Option<SharedString> {
        self.notice.clone()
    }

    pub fn clear_notice(&mut self, cx: &mut Context<Self>) {
        if self.notice.take().is_some() {
            cx.notify();
        }
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn set_hover(&mut self, hover: Option<CellKind>, cx: &mut Context<Self>) {
        if self.hover != hover {
            self.hover = hover;
            cx.notify();
        }
    }

    pub fn root(&self) -> &str {
        &self.scanned.volume.root
    }

    pub fn place(&self) -> Place {
        self.place
    }

    /// The page that the sidebar marks. One that isn't there belongs to the
    /// page that it was opened from.
    pub fn place_in_sidebar(&self) -> Place {
        match Place::ALL.contains(&self.place) {
            true => self.place,
            false => self.before,
        }
    }

    #[cfg(test)]
    pub fn by_kind(&self) -> bool {
        self.by_kind
    }

    #[cfg(test)]
    pub fn types(&self) -> &Entity<TypesView> {
        &self.types
    }

    #[cfg(test)]
    pub fn overview(&self) -> &Entity<OverviewView> {
        &self.overview
    }

    #[cfg(test)]
    pub fn find(&self) -> &Entity<FindView> {
        &self.find
    }

    #[cfg(test)]
    pub fn growth(&self) -> &Entity<GrowthView> {
        &self.growth
    }

    #[cfg(test)]
    pub fn duplicates(&self) -> &Entity<DuplicatesView> {
        &self.duplicates
    }

    #[cfg(test)]
    pub fn cleanup(&self) -> &Entity<CleanupView> {
        &self.cleanup
    }

    #[cfg(test)]
    pub fn unaccounted(&self) -> &Entity<UnaccountedView> {
        &self.unaccounted
    }

    #[cfg(test)]
    pub fn export(&self) -> &Entity<ExportView> {
        &self.export
    }

    #[cfg(test)]
    pub fn session(&self) -> &Entity<Session> {
        &self.session
    }

    #[cfg(test)]
    pub fn scanned(&self) -> &Arc<Scanned> {
        &self.scanned
    }

    #[cfg(test)]
    pub fn details(&self) -> &Entity<DetailsView> {
        &self.details
    }

    #[cfg(test)]
    pub fn treemap(&self) -> &Entity<TreemapView> {
        &self.treemap
    }

    fn tree(&self) -> &Tree {
        &self.scanned.result.tree
    }

    fn on_table_event(
        &mut self,
        table: Entity<TableState<TreeDelegate>>,
        event: &TableEvent,
        cx: &mut Context<Self>,
    ) {
        let node = |row: usize, cx: &App| table.read(cx).delegate().rows.get(row).map(|r| r.node);
        match event {
            TableEvent::SelectRow(row) => {
                let node = node(*row, cx);
                if node.is_some() && node != self.selection.node {
                    self.selection.node = node;
                    self.notice = None;
                    cx.notify();
                }
            }
            TableEvent::DoubleClickedRow(row) => {
                if let Some(node) = node(*row, cx) {
                    self.enter(node, cx);
                }
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths.dragged(&widths));
            }
            _ => {}
        }
    }

    fn change_rows(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Rows, &Tree)) {
        let scanned = self.scanned.clone();
        self.table.update(cx, |t, _| {
            change(&mut t.delegate_mut().rows, &scanned.result.tree);
        });
        self.version += 1;
    }

    /// Selects the right row again after the rows have changed.
    fn rows_changed(&mut self, scroll: bool, cx: &mut Context<Self>) {
        let node = self.selection.node;
        self.table.update(cx, |t, cx| {
            t.refresh(cx);
            match node.and_then(|n| t.delegate().rows.position(n)) {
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

    /// Selects an entry anywhere in the shown folder, and shows its row.
    pub fn select(&mut self, node: NodeId, cx: &mut Context<Self>) {
        self.selection.node = Some(node);
        self.notice = None;
        self.change_rows(cx, |rows, tree| {
            rows.reveal(tree, node);
        });
        self.rows_changed(true, cx);
    }

    /// Opens or closes a folder in the table.
    pub fn toggle(&mut self, node: NodeId, cx: &mut Context<Self>) {
        self.change_rows(cx, |rows, tree| {
            if let Some(row) = rows.position(node) {
                rows.toggle(tree, row);
            }
        });
        // What was selected inside it is gone from sight.
        let rows = &self.table.read(cx).delegate().rows;
        if self
            .selection
            .node
            .is_some_and(|n| rows.position(n).is_none())
        {
            self.selection.node = Some(node);
        }
        self.rows_changed(false, cx);
    }

    /// Shows only what is in this folder. A file is not opened (R38).
    pub fn enter(&mut self, folder: NodeId, cx: &mut Context<Self>) {
        let first = self.tree().children(folder).next();
        if let Some(first) = first {
            self.show(folder, first, cx);
        }
    }

    /// Selects what a cell of the treemap stands for.
    pub fn select_cell(&mut self, cell: CellKind, cx: &mut Context<Self>) {
        let (CellKind::File(node)
        | CellKind::Rest { folder: node, .. }
        | CellKind::Heading(node)
        | CellKind::EmptyFolderSpace(node)) = cell;
        // The open folder has no row of its own.
        if node != self.selection.view_root {
            self.select(node, cx);
        }
    }

    /// Shows the folder that a cell of the treemap is in.
    pub fn enter_around(&mut self, cell: CellKind, cx: &mut Context<Self>) {
        let (folder, select) = match cell {
            CellKind::File(node) => (self.tree().parent(node), Some(node)),
            CellKind::Rest { folder, .. } => (Some(folder), self.tree().children(folder).next()),
            CellKind::Heading(folder) => (Some(folder), self.tree().children(folder).next()),
            CellKind::EmptyFolderSpace(_) => return,
        };
        if let (Some(folder), Some(select)) = (folder, select)
            && folder != self.selection.view_root
        {
            self.show(folder, select, cx);
        }
    }

    pub fn go_up(&mut self, cx: &mut Context<Self>) {
        let from = self.selection.view_root;
        if let Some(parent) = self.tree().parent(from) {
            self.show(parent, from, cx);
        }
    }

    fn show(&mut self, folder: NodeId, select: NodeId, cx: &mut Context<Self>) {
        self.selection = Selection {
            node: Some(select),
            view_root: folder,
        };
        self.notice = None;
        self.hover = None;
        self.change_rows(cx, |rows, tree| *rows = Rows::new(tree, folder));
        let order = self.table.read(cx).delegate().order;
        self.sort(order, cx);
        self.follow(cx);
    }

    /// Sorts by a column, descending or not.
    pub fn sort(&mut self, order: (SortKey, bool), cx: &mut Context<Self>) {
        let rows = self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            d.order = order;
            (d.rows.order() != order && d.rows.len() > SORT_HERE).then(|| d.rows.clone())
        });
        let Some(mut rows) = rows else {
            self.change_rows(cx, |rows, tree| {
                if rows.order() != order {
                    rows.sort(tree, order.0, order.1);
                }
            });
            self.rows_changed(true, cx);
            return;
        };
        // The arrow in the header changes at once, the rows when done.
        self.rows_changed(false, cx);
        let (version, scanned, view) = (self.version, self.scanned.clone(), cx.weak_entity());
        let work = move |_: &CancelToken| {
            rows.sort(&scanned.result.tree, order.0, order.1);
            rows
        };
        let done = move |sorted: Rows, cx: &mut App| {
            // It fails when the page is closed.
            let _ = view.update(cx, |view, cx| {
                if view.version == version {
                    view.change_rows(cx, |rows, _| *rows = sorted);
                    view.rows_changed(true, cx);
                } else {
                    // The user has opened or closed a folder meanwhile.
                    let order = view.table.read(cx).delegate().order;
                    view.sort(order, cx);
                }
            });
        };
        let slot = Slot::Sort(self.root().into());
        self.session
            .update(cx, |s, cx| s.work(slot, work, done, cx));
    }

    pub fn is_picked(&self, node: NodeId, cx: &App) -> bool {
        self.session.read(cx).is_picked(self.root(), node)
    }

    /// Adds it to the Cleanup Plan. Nothing is deleted.
    pub fn pick(&mut self, node: NodeId, cx: &mut Context<Self>) {
        if self.session.read(cx).is_out_of_date(self.root()) {
            self.notice = Some(strings::SCAN_TO_CLEAN_MORE.into());
            cx.notify();
            return;
        }
        self.session
            .update(cx, |s, cx| s.set_picked(&self.scanned, node, true, cx));
    }

    pub fn unpick(&mut self, node: NodeId, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.set_picked(&self.scanned, node, false, cx));
    }

    pub fn show_in_explorer(&mut self, node: NodeId, cx: &mut Context<Self>) {
        self.notice = None;
        let path = self.tree().path_utf16(node);
        let view = cx.weak_entity();
        let done = move |result: std::io::Result<()>, cx: &mut App| {
            if let Err(e) = result {
                let _ = view.update(cx, |view, cx| {
                    view.notice = Some(strings::explorer_failed(&e).into());
                    cx.notify();
                });
            }
        };
        self.session
            .update(cx, |s, cx| s.show_in_explorer(path, done, cx));
    }

    pub fn copy_path(&mut self, node: NodeId, cx: &mut Context<Self>) {
        // The real name, not the one made safe to show.
        self.notice = match String::from_utf16(&self.tree().path_utf16(node)) {
            Ok(path) => {
                cx.write_to_clipboard(ClipboardItem::new_string(path));
                None
            }
            Err(_) => Some(strings::CANNOT_COPY.into()),
        };
        cx.notify();
    }

    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.selection.node else {
            return;
        };
        let rows = &self.table.read(cx).delegate().rows;
        let Some(row) = rows.position(node) else {
            return;
        };
        if !rows.get(row).is_some_and(|r| r.expanded) {
            self.toggle(node, cx);
        } else if let Some(first) = rows.get(row + 1) {
            self.select(first.node, cx);
        }
    }

    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.selection.node else {
            return;
        };
        let rows = &self.table.read(cx).delegate().rows;
        let row = rows.position(node).and_then(|row| rows.get(row));
        if row.is_some_and(|r| r.expanded) {
            self.toggle(node, cx);
        } else if let Some(parent) = self.tree().parent(node)
            && parent != self.selection.view_root
        {
            self.select(parent, cx);
        }
    }

    /// The folders down to the shown one; each leads there.
    fn breadcrumbs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tree = self.tree();
        let shown = self.selection.view_root;
        let mut path: Vec<NodeId> =
            std::iter::successors(Some(shown), |&n| tree.parent(n)).collect();
        path.reverse();
        // The first and the last few say enough.
        let skipped = path.len().saturating_sub(6);
        let mut crumbs: Vec<AnyElement> = Vec::new();
        for (i, &node) in path.iter().enumerate() {
            if i > 0 && i <= skipped {
                if i == 1 {
                    crumbs.push(div().child("› …").into_any_element());
                }
                continue;
            }
            if i > 0 {
                crumbs.push(div().child("›").into_any_element());
            }
            let below = path.get(i + 1).copied();
            let go = cx.listener(move |this, _, _, cx| {
                if let Some(below) = below {
                    this.show(node, below, cx);
                }
            });
            let crumb = Button::new(("crumb", i))
                .debug_selector(|| format!("crumb-{i}"))
                .ghost()
                .small()
                .label(name(tree, node))
                .on_click(go);
            crumbs.push(
                div()
                    .max_w(px(220.))
                    .truncate()
                    .child(crumb)
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden()
            .children(crumbs)
    }

    /// The status, unless the details panel says the same.
    fn says(&self, shows_details: bool) -> Option<String> {
        let more = self.notice.is_some() || self.hover.is_some();
        let says = (more || !shows_details).then(|| self.status())?;
        (!says.is_empty()).then_some(says)
    }

    pub fn status(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.to_string();
        }
        let tree = self.tree();
        let path = |node| display_name(&tree.path_utf16(node));
        match self.hover {
            Some(CellKind::File(node) | CellKind::Heading(node)) => {
                let mut parts = vec![size(tree.sizes(node).allocated)];
                if tree.kind(node) == NodeKind::File {
                    parts.push(strings::kind(kind_of(tree.name_utf16(node))).into());
                }
                parts.push(path(node));
                return parts.join(SEPARATOR);
            }
            Some(CellKind::Rest { folder, items }) => {
                return strings::smaller_items(&count(items.into()), &path(folder));
            }
            Some(CellKind::EmptyFolderSpace(folder)) => {
                return strings::takes_nothing(&path(folder));
            }
            None => {}
        }
        // The path comes last, because a long one is cut off.
        self.selection.node.map_or_else(String::new, |node| {
            [size(tree.sizes(node).allocated), path(node)].join(SEPARATOR)
        })
    }
}

impl VolumeView {
    /// The same files, by folder or by kind.
    fn kind_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let side = |icon: Icon, name: &'static str, id: &'static str| {
            TabButton::new()
                .prefix(div().pl_2().child(icon.small()))
                .label(name)
                .debug_selector(|| id.into())
        };
        let switch = TabBar::new("kind-switch")
            .segmented()
            .selected_index(self.by_kind.into())
            .on_click(cx.listener(|this, i: &usize, window, cx| {
                this.set_by_kind(*i == 1, window, cx);
            }))
            .child(side(
                Extra::FolderTree.into(),
                strings::BY_FOLDER,
                "by-folder",
            ))
            .child(side(IconName::ChartPie.into(), strings::BY_KIND, "by-kind"));
        div()
            .debug_selector(|| "kind-switch".into())
            .flex_none()
            .child(switch)
    }

    fn details_button(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (icon, what) = if self.shows_details(window) {
            (IconName::PanelRightClose, strings::HIDE_DETAILS)
        } else {
            (IconName::PanelRightOpen, strings::SHOW_DETAILS)
        };
        Button::new("details-toggle")
            .debug_selector(|| "details-toggle".into())
            .ghost()
            .small()
            .icon(icon)
            .tooltip(what)
            .accessibility_label(what)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_details(window, cx)))
    }

    /// The table and the treemap, next to each other if there is room. In a
    /// narrow window the details can take the place of the treemap.
    fn panels(&self, window: &Window, cx: &App) -> AnyElement {
        let table = if self.by_kind {
            self.types.clone().into_any_element()
        } else {
            fitted(
                &self.table,
                DataTable::new(&self.table)
                    .bordered(false)
                    .focus_ring(false)
                    .accessibility_label(strings::TREE_TABLE),
            )
            .into_any_element()
        };
        if self.is_crowded(window, cx) {
            let details = self.shows_details(window);
            let details = details.then(|| self.details.clone().into_any_element());
            return div()
                .size_full()
                .child(details.unwrap_or(table))
                .into_any_element();
        }
        let line = cx.theme().border;
        let width = window.viewport_size().width;
        let treemap = div().size_full();
        let treemap = if width < details::EXTRA_FROM && self.shows_details(window) {
            treemap.child(self.details.clone())
        } else {
            treemap.child(self.treemap.clone())
        };
        if width >= BESIDE_FROM {
            // The sizes say how to share, not how much there is.
            return h_resizable("beside")
                .with_state(&self.beside)
                .child(
                    resizable_panel()
                        .size(px(550.))
                        .size_range(MIN_TABLE..Pixels::MAX)
                        .child(div().size_full().pr_2().child(table)),
                )
                .child(
                    resizable_panel()
                        .size(px(450.))
                        .size_range(MIN_TREEMAP..Pixels::MAX)
                        .child(treemap.pl_2()),
                )
                .into_any_element();
        }
        v_resizable("below")
            .with_state(&self.below)
            .child(
                resizable_panel().size_range(MIN_PANEL..Pixels::MAX).child(
                    div()
                        .size_full()
                        .border_b_1()
                        .border_color(line)
                        .child(table),
                ),
            )
            .child(
                resizable_panel()
                    .size_range(MIN_PANEL..Pixels::MAX)
                    .child(treemap.pt_2()),
            )
            .into_any_element()
    }

    /// Whether there is only room for one of the table, the treemap and the
    /// details.
    fn is_crowded(&self, window: &Window, cx: &App) -> bool {
        let size = window.viewport_size();
        let session = self.session.read(cx);
        let notice = session.is_out_of_date(self.root())
            || session.restart_error().is_some()
            || self.scanned.result.fallback.is_some();
        notice && size.width < BESIDE_FROM && size.height < STACKED_FROM
    }
}

impl Render for VolumeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = |act: fn(&mut Self, NodeId, &mut Context<Self>)| {
            move |this: &mut Self, cx: &mut Context<Self>| {
                if let Some(node) = this.selection.node {
                    act(this, node, cx);
                }
            }
        };
        let (enter, copy, pick) = (
            selected(Self::enter),
            selected(Self::copy_path),
            selected(Self::pick),
        );
        let theme = cx.theme();
        let (muted, line) = (theme.muted_foreground, theme.border);
        let page = div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(|this, _: &SaveRows, window, cx| this.open_export(window, cx)))
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(move |this, _: &GoInto, _, cx| enter(this, cx)))
            .on_action(cx.listener(|this, _: &GoUp, _, cx| this.go_up(cx)))
            .on_action(cx.listener(|this, _: &ToggleDetails, window, cx| {
                this.toggle_details(window, cx);
            }))
            .on_action(cx.listener(move |this, _: &CopyPath, _, cx| copy(this, cx)))
            .on_action(cx.listener(move |this, _: &AddToPlan, _, cx| pick(this, cx)))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2();
        let shows_details = self.shows_details(window);
        if !shows_details {
            self.details.update(cx, |d, cx| d.stop(cx));
        }
        let bar = (self.place != Place::Cleanup).then(|| {
            let view = cx.entity().downgrade();
            let open = move |window: &mut Window, cx: &mut App| {
                // It fails when the page is closed.
                let _ = view.update(cx, |v, cx| v.set_place(Place::Cleanup, window, cx));
            };
            plan_bar(&self.session, &self.scanned, open, cx)
        });
        let bar = bar.flatten();
        let whole = match self.place {
            Place::Files => None,
            Place::Overview => Some(self.overview.clone().into_any_element()),
            Place::Find => Some(self.find.clone().into_any_element()),
            Place::Growth => Some(self.growth.clone().into_any_element()),
            Place::Duplicates => Some(self.duplicates.clone().into_any_element()),
            Place::Cleanup => Some(self.cleanup.clone().into_any_element()),
            Place::Unaccounted => Some(self.unaccounted.clone().into_any_element()),
            Place::Export => Some(self.export.clone().into_any_element()),
        };
        if let Some(whole) = whole {
            let bar = bar.map(|bar| match self.place.has_cards() {
                true => div().flex_none().pl(LEFT).pr(RIGHT).pb_4().child(bar),
                // The page is in a card, which leaves room around it.
                false => bar,
            });
            return page
                .child(div().flex_1().min_h_0().child(whole))
                .children(bar);
        }
        // The treemap is not there.
        let instead = shows_details && window.viewport_size().width < details::EXTRA_FROM;
        let no_treemap = instead || self.is_crowded(window, cx);
        let above = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(self.kind_switch(cx))
                    .child(div().flex_1().min_w_0().child(self.breadcrumbs(cx)))
                    .children(self.says(shows_details).map(|says| {
                        text("status", says)
                            .debug_selector(|| "status".into())
                            .flex_1()
                            .min_w_0()
                            .text_color(muted)
                            .truncate()
                    }))
                    .child(export::export_button(
                        "export-files",
                        cx.weak_entity(),
                        window.viewport_size().width < details::EXTRA_FROM,
                    ))
                    .child(self.details_button(window, cx)),
            )
            .when(!no_treemap, |above| above.child(legend(cx)));
        let panels = div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.panels(window, cx)),
            )
            .when(shows_details && !instead, |panels| {
                panels.child(
                    div()
                        .flex_none()
                        .w(details::WIDTH)
                        .h_full()
                        .ml_4()
                        .pl_4()
                        .border_l_1()
                        .border_color(line)
                        .child(self.details.clone()),
                )
            });
        page.child(above).child(panels).children(bar)
    }
}

/// How much is unaccounted for. Pressed, it leads to what that is.
pub(super) fn why(says: String, go: impl Fn(&mut Window, &mut App) + 'static) -> Button {
    Button::new("why")
        .debug_selector(|| "why".into())
        .ghost()
        .small()
        .icon(IconName::Info)
        .tooltip(strings::WHAT_IT_CONSISTS_OF)
        .accessibility_label(format!("{says}. {}", strings::WHAT_IT_CONSISTS_OF))
        .label(says)
        .on_click(move |_, window, cx| go(window, cx))
}

/// What a scanned Volume holds, in one line, with a way to what the space is
/// that is unaccounted for. The Overview has a list for the rest.
fn facts(scanned: &Scanned, view: Option<&Entity<VolumeView>>, cx: &App) -> Div {
    let (volume, r) = (&scanned.volume, &scanned.result);
    let tree = &r.tree;
    let [used, files, scan] = strings::volume_facts(
        (volume.used_bytes(), volume.total_bytes),
        (
            tree.sizes(tree.root()).allocated,
            tree.file_count(tree.root()),
        ),
        (r.method, r.elapsed),
    );
    let dot = || div().child("·");
    let line = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_2()
        .text_color(cx.theme().muted_foreground);
    if view.is_some_and(|view| view.read(cx).place() == Place::Overview) {
        return line
            .child(text("files", files))
            .child(dot())
            .child(text("scan", scan));
    }
    let unaccounted = strings::unaccounted(r.unaccounted);
    let last = match view {
        Some(view) => {
            let view = view.clone();
            let go = move |window: &mut Window, cx: &mut App| {
                view.update(cx, |v, cx| v.set_place(Place::Unaccounted, window, cx));
            };
            why(unaccounted, go).into_any_element()
        }
        None => text("unaccounted-size", unaccounted).into_any_element(),
    };
    line.child(text("used", used))
        .child(dot())
        .child(text("files", files))
        .child(dot())
        .child(text("scan", scan))
        .child(dot())
        .child(last)
}

impl Shell {
    pub(super) fn volume_page(
        &self,
        root: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.session.read(cx);
        let label = session.volume(root).map_or("", |v| &v.label);
        let volume = volume_name(root, label);
        let state = session.state(root);
        let out_of_date = session.is_out_of_date(root);
        // Started with this Volume, which is not listed yet.
        let looking = session.scan_first() == Some(root);
        let line = match &state {
            _ if looking => text("looking", strings::LOOKING_FOR_VOLUMES).into_any_element(),
            VolumeState::Ready(scanned) => facts(scanned, self.view(), cx).into_any_element(),
            _ => return in_a_card(self.scan_page(root, window, cx), cx),
        };
        let place = self.view().map(|view| view.read(cx).place());
        let title = heading(volume).flex_1().min_w_0().truncate();
        let line = div().min_h(px(24.)).flex().items_center().child(line);
        // The buttons are only beside the title, so that the facts have the
        // whole width.
        let head = |buttons: Option<AnyElement>| {
            let title = div().flex().items_center().gap_4().child(title);
            let head = div().flex_none().flex().flex_col();
            head.child(title.children(buttons)).child(line)
        };
        let page = div().size_full().flex().flex_col().gap_2();
        let in_card = |page: Div, cx: &App| in_a_card(page.py_4().px_3(), cx);
        if looking {
            return in_card(page.child(head(None)), cx);
        }
        // The page about Unaccounted Space has a title of its own, and its way
        // back leads to where a Scan can be started.
        let own_title = place == Some(Place::Unaccounted);
        let old = out_of_date.then(|| {
            let old = notice("old", IconName::TriangleAlert, strings::SCAN_IS_OLD, cx);
            old.children(own_title.then(|| self.scan_buttons(root, false, cx)))
        });
        let fallback = match &state {
            VolumeState::Ready(scanned) => scanned.result.fallback.as_ref(),
            _ => None,
        };
        let fallback =
            fallback.map(|why| notice("fallback", IconName::Info, strings::fell_back(why), cx));
        let head = (!own_title).then(|| head(Some(self.scan_buttons(root, false, cx))));
        let view = self.view().cloned();
        if !place.is_some_and(Place::has_cards) {
            return in_card(
                page.children(head)
                    .children(old)
                    .children(fallback)
                    .children(view),
                cx,
            );
        }
        let above = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .pl(LEFT)
            .pr(RIGHT)
            .max_w(WIDEST + LEFT + RIGHT)
            .children(head.map(|head| head.px_1().py_1()))
            .children(old)
            .children(fallback);
        page.child(above).children(view).into_any_element()
    }
}

#[cfg(test)]
pub mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::session::testing::{Fake, tree_of};

    type Table = Entity<TableState<TreeDelegate>>;

    /// Files of a scanned `C:` with the test tree.
    pub fn open(fake: &Fake, cx: &mut TestAppContext) -> (Entity<VolumeView>, VisualTestContext) {
        let (view, mut cx) = first(fake, cx);
        view.update_in(&mut cx, |v, window, cx| {
            v.set_place(Place::Files, window, cx)
        });
        fake.run_jobs(&mut cx);
        (view, cx)
    }

    /// The page that a scanned `C:` opens with.
    pub fn first(fake: &Fake, cx: &mut TestAppContext) -> (Entity<VolumeView>, VisualTestContext) {
        cx.update(gpui_component::init);
        cx.update(super::init);
        let session = cx.update(|cx| fake.session_for(Some("C:\\"), cx));
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(session, window, cx));
        fake.run_jobs(cx);
        let view = shell.read_with(cx, |s, _| s.view().cloned().expect("not open"));
        (view, cx.clone())
    }

    fn table(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Table {
        view.read_with(cx, |v, _| v.table.clone())
    }

    /// The rows as `name`, indented, with `+` for open ones, and `*` for the
    /// selected one.
    pub fn rows(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        table(view, cx).read_with(cx, |t, _| {
            let d = t.delegate();
            let row = |i| {
                let r = d.rows.get(i).unwrap();
                let star = if t.selected_row() == Some(i) { "*" } else { "" };
                let open = if r.expanded { "+" } else { "" };
                let name = name(&d.scanned.as_ref().unwrap().result.tree, r.node);
                format!("{}{star}{open}{name}", " ".repeat(r.depth.into()))
            };
            (0..d.rows.len()).map(row).collect()
        })
    }

    pub fn find(view: &Entity<VolumeView>, name: &str, cx: &VisualTestContext) -> NodeId {
        view.read_with(cx, |v, _| {
            let tree = v.tree();
            let mut todo = vec![tree.root()];
            while let Some(n) = todo.pop() {
                if tree.name_lossy(n) == name {
                    return n;
                }
                todo.extend(tree.children(n));
            }
            panic!("no {name}")
        })
    }

    #[gpui::test]
    fn right_and_left_expand_and_collapse(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let closed = ["*docs", "a", "exe␦txt.b"];
        assert_eq!(rows(&view, cx), closed);
        cx.simulate_keystrokes("right");
        let opened = ["*+docs", " big.bin", " old", "a", "exe␦txt.b"];
        assert_eq!(rows(&view, cx), opened);
        // On to the first entry, down to the folder, and open that too.
        cx.simulate_keystrokes("right down right");
        assert_eq!(rows(&view, cx)[2..4], [" *+old", "  note.txt"]);
        // A file has nothing to open.
        cx.simulate_keystrokes("down right");
        assert_eq!(rows(&view, cx)[3], "  *note.txt");
        cx.simulate_keystrokes("left");
        assert_eq!(rows(&view, cx)[2], " *+old");
        cx.simulate_keystrokes("left left left");
        assert_eq!(rows(&view, cx), closed);
        cx.simulate_keystrokes("left");
        assert_eq!(rows(&view, cx), closed);
    }

    #[gpui::test]
    fn arrow_opens_a_folder_without_losing_the_selection(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down");
        let arrow = |cx: &mut VisualTestContext| {
            let bounds = cx.debug_bounds("arrow-0").expect("no arrow");
            cx.simulate_click(bounds.center(), Modifiers::default());
            cx.run_until_parked();
        };
        arrow(cx);
        assert_eq!(rows(&view, cx)[3], "*a");
        // Closing a folder over the selected entry selects the folder.
        let note = find(&view, "note.txt", cx);
        view.update(cx, |v, cx| v.select(note, cx));
        arrow(cx);
        assert_eq!(rows(&view, cx)[0], "*docs");
    }

    #[gpui::test]
    fn enter_and_backspace_change_the_folder(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("enter");
        assert_eq!(rows(&view, cx), ["*big.bin", "old"]);
        // A file is not opened.
        cx.simulate_keystrokes("enter");
        assert_eq!(rows(&view, cx), ["*big.bin", "old"]);
        cx.simulate_keystrokes("down enter");
        assert_eq!(rows(&view, cx), ["*note.txt"]);
        cx.simulate_keystrokes("backspace");
        assert_eq!(rows(&view, cx), ["big.bin", "*old"]);
        cx.simulate_keystrokes("backspace backspace backspace");
        assert_eq!(rows(&view, cx)[0], "*docs");
        cx.simulate_keystrokes("enter down enter");
        let bounds = cx.debug_bounds("crumb-0").expect("no crumb");
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(rows(&view, cx)[0], "*docs");
    }

    #[gpui::test]
    fn selection_from_the_treemap_scrolls_the_table(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| tree_of(root, 2000));
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let visible = |cx: &VisualTestContext| {
            table(&view, cx).read_with(cx, |t, _| t.visible_range().rows().clone())
        };
        let note = find(&view, "note.txt", cx);
        // `docs` comes last here, far below the first rows.
        view.update(cx, |v, cx| v.select(note, cx));
        cx.run_until_parked();
        let all = rows(&view, cx);
        let row = all.iter().position(|r| r == "  *note.txt").unwrap();
        assert!(
            row > 1000 && visible(cx).contains(&row),
            "{:?}",
            visible(cx)
        );
    }

    #[gpui::test]
    fn sort_keeps_the_selection(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("right right");
        view.update(cx, |v, cx| v.sort((SortKey::Name, false), cx));
        let by_name = ["a", "+docs", " *big.bin", " old", "exe␦txt.b"];
        assert_eq!(rows(&view, cx), by_name);
        // Another folder is in the same order.
        cx.simulate_keystrokes("left enter");
        view.update(cx, |v, cx| v.sort((SortKey::Name, true), cx));
        assert_eq!(rows(&view, cx), ["old", "*big.bin"]);
        cx.simulate_keystrokes("backspace");
        assert_eq!(rows(&view, cx), ["exe␦txt.b", "*docs", "a"]);
    }

    #[gpui::test]
    fn many_rows_are_sorted_in_a_job(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| tree_of(root, SORT_HERE + 1));
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let first = rows(&view, cx)[0].clone();
        view.update(cx, |v, cx| v.sort((SortKey::Name, true), cx));
        cx.run_until_parked();
        assert_eq!(fake.waiting_jobs(), 1);
        assert_eq!(rows(&view, cx)[0], first, "not before it is done");
        // A folder opened meanwhile stays open.
        let docs = find(&view, "docs", cx);
        view.update(cx, |v, cx| v.toggle(docs, cx));
        fake.run_jobs(cx);
        let sorted = rows(&view, cx);
        let at = sorted.iter().position(|r| r == "+docs").unwrap();
        assert_eq!(sorted[at + 1..at + 3], [" old", " big.bin"]);
        // The page may be gone by the time a sort ends.
        view.update(cx, |v, cx| v.sort((SortKey::Files, true), cx));
        fake.run_jobs(cx);
    }

    #[gpui::test]
    fn delete_key_only_adds_to_the_plan(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let docs = find(&view, "docs", cx);
        cx.simulate_keystrokes("delete delete");
        view.read_with(cx, |v, cx| {
            assert!(v.is_picked(docs, cx));
            assert_eq!(v.session.read(cx).chosen_count("C:\\"), 1);
        });
        // No job was started, so nothing was done to the disk.
        assert_eq!(fake.waiting_jobs(), 0);
        view.update(cx, |v, cx| v.unpick(docs, cx));
        view.read_with(cx, |v, cx| assert!(!v.is_picked(docs, cx)));
        // Entries are only known by this Scan.
        view.update(cx, |v, cx| v.pick(docs, cx));
        let session = view.read_with(cx, |v, _| v.session.clone());
        session.update(cx, |s, cx| {
            s.scan("C:\\", cx);
            assert_eq!(s.chosen_count("C:\\"), 0);
        });
        view.update(cx, |v, cx| v.pick(docs, cx));
        session.read_with(cx, |s, _| assert_eq!(s.chosen_count("C:\\"), 0));
    }

    #[gpui::test]
    fn rows_have_labels(cx: &mut TestAppContext) {
        use gpui_component::table::TableDelegate;
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("right delete");
        table(&view, cx).read_with(cx, |t, cx| {
            let label = |row| t.delegate().row_label(row, cx).unwrap();
            assert_eq!(
                label(0),
                "docs, open folder, In the Cleanup Plan, 71.4%, 500.0 MiB, 500.0 MiB, 2, \
                 2026-12-23 15:05"
            );
            assert_eq!(
                label(1),
                "big.bin, 80.0%, 400.0 MiB, 400.0 MiB, 2026-12-23 15:05"
            );
            assert!(
                label(4).starts_with("exe␦txt.b, Compressed"),
                "{}",
                label(4)
            );
        });
    }

    #[gpui::test]
    fn size_column_is_in_sight_at_every_width(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down");
        for width in [720., 819., 820., 959., 960., 1240., 1360., 1920., 2560.] {
            cx.simulate_resize(gpui::size(px(width), px(860.)));
            cx.run_until_parked();
            let table = cx.debug_bounds("table").expect("no table");
            let size = cx.debug_bounds("cell-0-2").expect("no size");
            assert!(size.right() <= table.right(), "{width}: {size:?} {table:?}");
            let treemap = cx.debug_bounds("treemap").expect("no treemap");
            if width >= 820. {
                assert!(treemap.left() >= table.right(), "{width}");
                assert!(table.size.width >= MIN_TABLE - px(8.), "{width}: {table:?}");
            } else {
                assert!(treemap.top() >= table.bottom(), "{width}");
            }
        }
        // The columns were made anew, but not the selection.
        assert_eq!(rows(&view, cx)[1], "*a");
    }

    #[gpui::test]
    fn extra_link_has_no_bar(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| {
            use space_hunter_core::tree::{Sizes, TreeBuilder};
            let name = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
            let mut b = TreeBuilder::new(0, &name(root.trim_end_matches('\\')));
            let sizes = Sizes {
                logical: 1 << 30,
                allocated: 1 << 30,
            };
            let none = NodeFlags::empty();
            // Two names of the same file.
            b.push_file(0, &name("a"), sizes, 0, none, Some(7));
            b.push_file(0, &name("b"), sizes, 0, none, Some(7));
            b.build()
        });
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let all = rows(&view, cx);
        let row = |name: &str| all.iter().position(|r| r.ends_with(name)).unwrap();
        let mut bar = |row: usize| {
            let id: &'static str = ["share-0", "share-1"][row];
            cx.debug_bounds(id).is_some()
        };
        assert!(bar(row("a")));
        assert!(!bar(row("b")));
    }

    #[gpui::test]
    fn switch_shows_kinds_and_back_keeps_the_folder(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("enter");
        let place = view.read_with(cx, |v, _| v.selection());
        for (side, by_kind) in [("by-kind", true), ("by-folder", false)] {
            let bounds = cx.debug_bounds(side).expect(side);
            cx.simulate_click(bounds.center(), Modifiers::default());
            fake.run_jobs(cx);
            view.read_with(cx, |v, _| {
                assert_eq!(v.by_kind(), by_kind);
                assert_eq!(v.selection(), place);
            });
        }
        // The keyboard is in the table again.
        cx.simulate_keystrokes("down");
        view.read_with(cx, |v, _| assert_ne!(v.selection(), place));
    }

    #[test]
    fn heading_says_all_that_the_old_one_did() {
        let (gib, elapsed) = (1 << 30, std::time::Duration::from_millis(1900));
        let facts = strings::volume_facts(
            (304 * gib, 475 * gib),
            (292 * gib, 18_767),
            (ScanMethod::Mft, elapsed),
        );
        assert_eq!(
            facts,
            [
                "304.0 GiB of 475.0 GiB used",
                "292.0 GiB in 18,767 files",
                "MFT Scan, 1.9 s"
            ]
        );
        assert_eq!(strings::unaccounted(gib), "1.0 GiB unaccounted");
    }

    #[test]
    fn the_way_to_clean_up_shows_the_number_of_picked_items() {
        assert_eq!(strings::place_cleanup(0), "Clean up");
        assert_eq!(strings::place_cleanup(3), "Clean up (3)");
    }

    #[gpui::test]
    fn notices_keep_their_buttons(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        // Read as a normal user, and an administrator would be faster. The
        // title bar says so.
        assert!(cx.debug_bounds("faster").is_none());
        let chip = cx.debug_bounds("rights").expect("no chip");
        cx.simulate_click(chip.center(), Modifiers::default());
        cx.run_until_parked();
        let why = cx.debug_bounds("faster").expect("no reason");
        let restart = cx.debug_bounds("restart").expect("no button");
        assert!(why.bottom() <= restart.top());
        assert!(cx.debug_bounds("again-C:\\").is_some());
    }

    #[gpui::test]
    fn copy_path_copies_the_real_name(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down down ctrl-c");
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some("C:\\exe\u{202E}txt.b"));
    }

    #[gpui::test]
    fn explorer_gets_the_path_and_may_fail(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let big = find(&view, "big.bin", cx);
        view.update(cx, |v, cx| v.show_in_explorer(big, cx));
        fake.run_jobs(cx);
        assert_eq!(fake.shown(), ["C:\\docs\\big.bin"]);
        view.read_with(cx, |v, _| assert!(!v.status().contains("gone")));
        fake.fail("explorer");
        view.update(cx, |v, cx| v.show_in_explorer(big, cx));
        fake.run_jobs(cx);
        view.read_with(cx, |v, _| assert!(v.status().contains("gone")));
    }

    /// There was a line at the bottom for it.
    #[gpui::test]
    fn status_is_beside_the_breadcrumbs(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let big = find(&view, "big.bin", cx);
        for (width, height) in [(720., 480.), (960., 700.), (1360., 860.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            view.update(cx, |v, cx| v.set_hover(None, cx));
            cx.run_until_parked();
            for what in ["kind-switch", "crumb-0", "details-toggle"] {
                assert!(cx.debug_bounds(what).is_some(), "{what} at {width}");
            }
            let selected = cx.debug_bounds("status").or(cx.debug_bounds("details"));
            assert!(selected.is_some(), "{width}");
            view.update(cx, |v, cx| v.set_hover(Some(CellKind::File(big)), cx));
            cx.run_until_parked();
            let says = cx.debug_bounds("status").expect("nothing about the mouse");
            let button = cx.debug_bounds("details-toggle").unwrap();
            assert!(says.size.width > px(100.) && says.right() <= button.left());
        }
    }
}

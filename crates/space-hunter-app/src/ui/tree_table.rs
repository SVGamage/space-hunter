//! The table of files and folders. For a screen reader it also stands in
//! for the treemap.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, FocusHandle, IntoElement, SharedString, Stateful, WeakEntity,
    Window, div, px,
};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::tree::{NodeFlags, NodeId, NodeKind, Tree};
use space_hunter_core::view::format::{count, date, display_name, percent, size};
use space_hunter_core::view::rows::{Rows, SortKey};

use super::columns::{self, HasWidths, Widths, share_cell};
use super::theme::{SMALL, TICK_CORNER};
use super::volume::VolumeView;
use crate::session::{Scanned, UtcOffset};
use crate::strings;

/// Deeper folders are not indented any further, or no name would fit.
const MAX_INDENT: u16 = 20;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Col {
    Name,
    Share,
    Allocated,
    Logical,
    Files,
    Modified,
}

const COLUMNS: [(Col, &str, f32); 6] = [
    (Col::Name, strings::NAME, 240.),
    (Col::Share, strings::SHARE, 118.),
    (Col::Allocated, strings::ALLOCATED, 100.),
    (Col::Logical, strings::LOGICAL, 100.),
    (Col::Files, strings::FILES, 90.),
    (Col::Modified, strings::MODIFIED, 150.),
];

impl Col {
    fn sort_key(self) -> Option<SortKey> {
        match self {
            Col::Name => Some(SortKey::Name),
            Col::Allocated => Some(SortKey::Allocated),
            Col::Logical => Some(SortKey::Logical),
            Col::Files => Some(SortKey::Files),
            Col::Modified => Some(SortKey::Modified),
            // Within a folder that is the order of the Allocated Size.
            Col::Share => None,
        }
    }
}

pub struct TreeDelegate {
    pub view: WeakEntity<VolumeView>,
    /// `None` once the page is closed: something in gpui-component keeps the
    /// table alive after that, and must not keep the Tree with it.
    pub scanned: Option<Arc<Scanned>>,
    pub rows: Rows,
    /// What the user asked for; `rows` may still be on the way there.
    pub order: (SortKey, bool),
    pub widths: Widths,
    /// Of the table.
    pub focus: Option<FocusHandle>,
    pub utc_offset: UtcOffset,
}

impl TreeDelegate {
    pub fn default_widths() -> Widths {
        Widths::new(COLUMNS.map(|c| c.2))
    }

    fn tree(&self) -> Option<&Tree> {
        self.scanned.as_ref().map(|s| &s.result.tree)
    }

    /// For when the page is closed.
    pub fn let_go(&mut self) {
        self.scanned = None;
    }

    /// What a cell says, apart from the marks on a name.
    fn cell(&self, row: usize, col: usize) -> String {
        let (Some(row), Some(&(col, ..))) = (self.rows.get(row), COLUMNS.get(col)) else {
            return String::new();
        };
        let Some(tree) = self.tree() else {
            return String::new();
        };
        let node = row.node;
        match col {
            Col::Name => name(tree, node),
            Col::Allocated => size(tree.sizes(node).allocated),
            Col::Logical => size(tree.sizes(node).logical),
            Col::Files => match tree.kind(node) {
                NodeKind::Dir => count(tree.file_count(node)),
                NodeKind::File => String::new(),
            },
            Col::Share => match share(tree, node) {
                Some((part, of)) => percent(part, of),
                None => String::new(),
            },
            Col::Modified => {
                let time = tree.modified(node);
                date(time, (self.utc_offset)(time))
            }
        }
    }

    fn share_cell(&self, row: usize, cx: &App) -> Option<impl IntoElement + use<>> {
        let (part, of) = share(self.tree()?, self.rows.get(row)?.node)?;
        let says = percent(part, of);
        let cell = share_cell(part as f32 / of.max(1) as f32, says, cx);
        Some(cell.debug_selector(|| format!("share-{row}")))
    }

    fn picked(&self, node: NodeId, cx: &App) -> bool {
        let view = self.view.upgrade();
        view.is_some_and(|v| v.read(cx).is_picked(node, cx))
    }

    fn name_cell(
        &self,
        row: usize,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<impl IntoElement + use<>> {
        let r = self.rows.get(row)?;
        let (tree, node) = (self.tree()?, r.node);
        let arrow = div().id(("arrow", row)).w(px(16.)).flex_none().when(
            tree.children(node).len() > 0,
            |arrow| {
                let view = self.view.clone();
                let icon = if r.expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                arrow
                    .debug_selector(|| format!("arrow-{row}"))
                    .child(Icon::new(icon).small())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        // It fails when the page is closed.
                        let _ = view.update(cx, |v, cx| v.toggle(node, cx));
                    })
            },
        );
        let cell = div()
            .flex()
            .items_center()
            .gap_1()
            .size_full()
            .pl(px(16. * f32::from(r.depth.min(MAX_INDENT))))
            .child(arrow)
            .children(name_parts(tree, node, self.picked(node, cx), row, cx));
        Some(cell)
    }
}

/// An entry's icon, its name and its marks.
pub fn name_parts(
    tree: &Tree,
    node: NodeId,
    picked: bool,
    row: usize,
    cx: &App,
) -> Vec<AnyElement> {
    let muted = cx.theme().muted_foreground;
    let icon = match tree.kind(node) {
        NodeKind::Dir => IconName::Folder,
        NodeKind::File => IconName::File,
    };
    let mut parts = vec![
        Icon::new(icon).small().text_color(muted).into_any_element(),
        div()
            .min_w_0()
            .truncate()
            .child(name(tree, node))
            .into_any_element(),
    ];
    parts.extend(mark_tags(tree, node, picked, row, cx));
    parts
}

/// What is special about an entry, behind its name.
pub fn mark_tags(tree: &Tree, node: NodeId, picked: bool, row: usize, cx: &App) -> Vec<AnyElement> {
    let muted = cx.theme().muted_foreground;
    let picked = picked.then_some(strings::MARK_PICKED);
    let marks = picked.into_iter().chain(marks(tree.flags(node)));
    let marks = marks.enumerate().map(|(i, (short, long))| {
        div()
            .id(("mark", row * 16 + i))
            .flex_none()
            .px_1()
            .rounded(TICK_CORNER)
            .border_1()
            .border_color(cx.theme().border)
            .text_size(SMALL)
            .text_color(muted)
            .child(short)
            .tooltip(move |window, cx| Tooltip::new(long).build(window, cx))
            .into_any_element()
    });
    marks.collect()
}

/// The same for a screen reader.
pub fn say_name(tree: &Tree, node: NodeId, expanded: bool, picked: bool) -> String {
    let mut says = name(tree, node);
    if tree.kind(node) == NodeKind::Dir {
        let state = if expanded {
            strings::FOLDER_OPEN
        } else {
            strings::FOLDER
        };
        says = format!("{says}, {state}");
    }
    let picked = picked.then_some(strings::MARK_PICKED);
    for (_, long) in picked.into_iter().chain(marks(tree.flags(node))) {
        says = format!("{says}, {long}");
    }
    says
}

/// How much of its folder's space it takes, and how much that is. A further
/// hard link takes none.
pub fn share(tree: &Tree, node: NodeId) -> Option<(u64, u64)> {
    if tree.flags(node).contains(NodeFlags::EXTRA_LINK) {
        return None;
    }
    let folder = tree.parent(node).unwrap_or(tree.root());
    Some((tree.sizes(node).allocated, tree.sizes(folder).allocated))
}

/// Its name, safe to show.
pub fn name(tree: &Tree, node: NodeId) -> String {
    display_name(tree.name_utf16(node))
}

/// What is special about an entry: in a word, and in a sentence.
pub fn marks(flags: NodeFlags) -> Vec<(&'static str, &'static str)> {
    [
        (NodeFlags::ACCESS_DENIED, strings::MARK_NO_ACCESS),
        (NodeFlags::REPARSE, strings::MARK_LINK),
        (NodeFlags::EXTRA_LINK, strings::MARK_HARD_LINK),
        (NodeFlags::CLOUD, strings::MARK_CLOUD),
        (NodeFlags::COMPRESSED, strings::MARK_COMPRESSED),
    ]
    .into_iter()
    .filter(|m| flags.contains(m.0))
    .map(|m| m.1)
    .collect()
}

impl HasWidths for TreeDelegate {
    fn widths(&mut self) -> &mut Widths {
        &mut self.widths
    }
}

impl TableDelegate for TreeDelegate {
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
            Col::Name | Col::Share | Col::Modified => column,
            Col::Allocated | Col::Logical | Col::Files => column.text_right(),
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
        let node = self.rows.get(row).map(|r| r.node);
        let view = self.view.upgrade();
        let selected = view.and_then(|v| v.read(cx).selection().node);
        let selected = node.is_some() && node == selected;
        columns::row(row, selected, self.focus.as_ref(), window, cx)
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        match COLUMNS[col].0 {
            Col::Name => div()
                .size_full()
                .children(self.name_cell(row, cx))
                .into_any_element(),
            Col::Share => div()
                .size_full()
                .children(self.share_cell(row, cx))
                .into_any_element(),
            _ => columns::text_cell(Some(self.cell(row, col)))
                .debug_selector(|| format!("cell-{row}-{col}"))
                .into_any_element(),
        }
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let mut label = self.cell(row, col);
        let r = self.rows.get(row)?;
        if COLUMNS[col].0 == Col::Name {
            label = say_name(self.tree()?, r.node, r.expanded, self.picked(r.node, cx));
        }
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
            Some(row) => entry_menu(menu, &self.view, row.node, self.picked(row.node, cx), false),
            None => menu,
        }
    }
}

/// The menu of what is selected.
pub fn menu_for(menu: PopupMenu, view: &WeakEntity<VolumeView>, cx: &App) -> PopupMenu {
    let Some(v) = view.upgrade() else { return menu };
    let v = v.read(cx);
    match v.selection().node {
        Some(node) => entry_menu(menu, view, node, v.is_picked(node, cx), false),
        None => menu,
    }
}

/// `elsewhere` than in Files.
pub fn entry_menu(
    menu: PopupMenu,
    view: &WeakEntity<VolumeView>,
    node: NodeId,
    picked: bool,
    elsewhere: bool,
) -> PopupMenu {
    let item = |label, act: fn(&mut VolumeView, NodeId, &mut Context<VolumeView>)| {
        let view = view.clone();
        PopupMenuItem::new(label).on_click(move |_, _, cx| {
            let _ = view.update(cx, |v, cx| act(v, node, cx));
        })
    };
    let pick = if picked {
        item(strings::REMOVE_FROM_PLAN, VolumeView::unpick)
    } else {
        item(strings::ADD_TO_PLAN, VolumeView::pick)
    };
    let view = view.clone();
    let files = PopupMenuItem::new(strings::SHOW_IN_FILES).on_click(move |_, window, cx| {
        let _ = view.update(cx, |v, cx| v.show_in_files(node, window, cx));
    });
    menu.item(pick)
        .separator()
        .when(elsewhere, |menu| menu.item(files))
        .item(item(
            strings::SHOW_IN_EXPLORER,
            VolumeView::show_in_explorer,
        ))
        .item(item(strings::COPY_PATH, VolumeView::copy_path))
}

//! What kinds of files take up the space. The colours are those of the
//! treemap, so this is its legend too.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, IntoElement, SharedString, Stateful,
    WeakEntity, Window, div, px,
};
use gpui_component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::{ActiveTheme, FocusableExt, Icon, IconName, Sizable};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::tree::NodeId;
use space_hunter_core::view::format::{count, display_name, percent, size};
use space_hunter_core::view::kinds::{FileKind, KindTotal, by_kind};

use super::columns::{self, HasWidths, Widths, fitted, share_cell};
use super::theme::{colour, palette};
use super::volume::{AddToPlan, Collapse, CopyPath, Expand, GoInto};
use crate::session::{Scanned, Session, Slot};
use crate::strings;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Col {
    Name,
    Share,
    Allocated,
    Files,
}

const COLUMNS: [(Col, &str, f32); 4] = [
    (Col::Name, strings::KIND, 240.),
    (Col::Share, strings::SHARE, 118.),
    (Col::Allocated, strings::ALLOCATED, 100.),
    (Col::Files, strings::FILES, 90.),
];

/// A kind, or one of its extensions by its place in the list.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct Row {
    kind: FileKind,
    extension: Option<usize>,
}

struct TypesDelegate {
    view: WeakEntity<TypesView>,
    kinds: Vec<KindTotal>,
    /// Of the folder they are in.
    total: u64,
    /// Kinds with their extensions shown.
    open: Vec<FileKind>,
    rows: Vec<Row>,
    widths: Widths,
    /// Of the table.
    focus: Option<FocusHandle>,
    loading: bool,
}

impl TypesDelegate {
    fn kind(&self, kind: FileKind) -> Option<&KindTotal> {
        self.kinds.iter().find(|k| k.kind == kind)
    }

    fn list_rows(&mut self) {
        self.rows.clear();
        for k in &self.kinds {
            let kind = k.kind;
            self.rows.push(Row {
                kind,
                extension: None,
            });
            if self.open.contains(&kind) {
                let extensions = 0..k.extensions.len();
                self.rows.extend(extensions.map(|i| Row {
                    kind,
                    extension: Some(i),
                }));
            }
        }
    }

    fn cell(&self, row: usize, col: usize) -> Option<String> {
        let row = self.rows.get(row)?;
        let kind = self.kind(row.kind)?;
        let (name, sizes, files) = match row.extension {
            None => (strings::kind(row.kind).into(), kind.sizes, kind.files),
            Some(i) => {
                let e = kind.extensions.get(i)?;
                let name = if e.ext.is_empty() {
                    strings::NO_EXTENSION.into()
                } else {
                    let ext: Vec<u16> = e.ext.encode_utf16().collect();
                    format!(".{}", display_name(&ext))
                };
                (name, e.sizes, e.files)
            }
        };
        Some(match COLUMNS.get(col)?.0 {
            Col::Name => name,
            Col::Allocated => size(sizes.allocated),
            Col::Files => count(files),
            Col::Share => percent(sizes.allocated, self.total),
        })
    }

    fn share_cell(&self, row: usize, col: usize, cx: &App) -> Option<impl IntoElement + use<>> {
        let Row { kind, extension } = *self.rows.get(row)?;
        let kind = self.kind(kind)?;
        let sizes = match extension {
            None => kind.sizes,
            Some(i) => kind.extensions.get(i)?.sizes,
        };
        let share = sizes.allocated as f32 / self.total.max(1) as f32;
        Some(share_cell(share, self.cell(row, col)?, cx))
    }

    fn name_cell(&self, row: usize, cx: &App) -> Option<impl IntoElement + use<>> {
        let Row { kind, extension } = *self.rows.get(row)?;
        let cell = div().flex().items_center().gap_2().size_full();
        let name = div()
            .min_w_0()
            .truncate()
            .child(self.cell(row, 0).unwrap_or_default());
        if extension.is_some() {
            return Some(cell.pl(px(48.)).child(name));
        }
        let view = self.view.clone();
        let icon = if self.open.contains(&kind) {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let arrow = div()
            .id(("type-arrow", row))
            .debug_selector(|| format!("type-arrow-{row}"))
            .w(px(16.))
            .flex_none()
            .child(Icon::new(icon).small())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                // It fails when the page is closed.
                let _ = view.update(cx, |v, cx| v.toggle(kind, cx));
            });
        let square = div()
            .size(px(12.))
            .flex_none()
            .rounded(px(2.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(colour(palette(cx.theme().is_dark())[kind as usize]));
        Some(cell.child(arrow).child(square).child(name))
    }
}

impl HasWidths for TypesDelegate {
    fn widths(&mut self) -> &mut Widths {
        &mut self.widths
    }
}

impl TableDelegate for TypesDelegate {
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
            Col::Name | Col::Share => column,
            Col::Allocated | Col::Files => column.text_right(),
        }
    }

    fn render_tr(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let this = self.rows.get(row);
        let view = self.view.upgrade();
        let selected = view.and_then(|v| v.read(cx).selected);
        let selected = this.is_some() && this == selected.as_ref();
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
            let cell = div().size_full().children(self.name_cell(row, cx));
            return cell.into_any_element();
        }
        if COLUMNS[col].0 == Col::Share {
            let cell = div().size_full().children(self.share_cell(row, col, cx));
            return cell.into_any_element();
        }
        div().children(self.cell(row, col)).into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        let label = self.cell(row, col)?;
        let Row { kind, extension } = *self.rows.get(row)?;
        if COLUMNS[col].0 != Col::Name || extension.is_some() {
            return Some(label.into());
        }
        let state = if self.open.contains(&kind) {
            strings::KIND_OPEN
        } else {
            strings::KIND_CLOSED
        };
        Some(format!("{label}, {state}").into())
    }

    fn loading(&self, _: &App) -> bool {
        self.loading
    }
}

pub struct TypesView {
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    folder: Option<NodeId>,
    selected: Option<Row>,
    table: Entity<TableState<TypesDelegate>>,
}

impl TypesView {
    pub fn new(
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = TypesDelegate {
            view: cx.weak_entity(),
            kinds: Vec::new(),
            total: 0,
            open: Vec::new(),
            rows: Vec::new(),
            widths: Widths::new(COLUMNS.map(|c| c.2)),
            focus: None,
            loading: true,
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
        cx.on_release(|this, cx| {
            let slot = this.slot();
            this.session.update(cx, |s, _| s.cancel(&slot));
        })
        .detach();
        TypesView {
            session,
            scanned,
            folder: None,
            selected: None,
            table,
        }
    }

    fn slot(&self) -> Slot {
        Slot::Types(self.scanned.volume.root.clone())
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.table.focus_handle(cx).focus(window, cx);
    }

    /// Shows what is in this folder. Until that is known, the last one
    /// stays.
    pub fn follow(&mut self, folder: NodeId, cx: &mut Context<Self>) {
        if self.folder == Some(folder) {
            return;
        }
        self.folder = Some(folder);
        let (scanned, this) = (self.scanned.clone(), cx.weak_entity());
        let work = move |_: &CancelToken| by_kind(&scanned.result.tree, folder);
        let done = move |kinds, cx: &mut App| {
            // It fails when the page is closed.
            let _ = this.update(cx, |this, cx| this.set(folder, kinds, cx));
        };
        let slot = self.slot();
        self.session
            .update(cx, |s, cx| s.work(slot, work, done, cx));
    }

    fn set(&mut self, folder: NodeId, kinds: Vec<KindTotal>, cx: &mut Context<Self>) {
        let total = self.scanned.result.tree.sizes(folder).allocated;
        // Extensions have other places in the new list.
        let kind = self.selected.map(|row| row.kind);
        let kind = kind.filter(|kind| kinds.iter().any(|k| k.kind == *kind));
        let kind = kind.or(kinds.first().map(|k| k.kind));
        self.selected = kind.map(|kind| Row {
            kind,
            extension: None,
        });
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            (d.kinds, d.total, d.loading) = (kinds, total, false);
        });
        self.rows_changed(cx);
    }

    fn rows_changed(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected;
        self.table.update(cx, |t, cx| {
            t.delegate_mut().list_rows();
            t.refresh(cx);
            let rows = &t.delegate().rows;
            match rows.iter().position(|r| Some(*r) == selected) {
                Some(row) => t.set_selected_row(row, cx),
                None => t.clear_selection(cx),
            }
        });
        cx.notify();
    }

    fn on_table_event(
        &mut self,
        table: Entity<TableState<TypesDelegate>>,
        event: &TableEvent,
        cx: &mut Context<Self>,
    ) {
        let get = |row: usize, cx: &App| table.read(cx).delegate().rows.get(row).copied();
        match event {
            TableEvent::SelectRow(row) => self.selected = get(*row, cx).or(self.selected),
            TableEvent::DoubleClickedRow(row) => {
                if let Some(Row {
                    kind,
                    extension: None,
                }) = get(*row, cx)
                {
                    self.toggle(kind, cx);
                }
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths.dragged(&widths));
            }
            _ => {}
        }
    }

    fn is_open(&self, kind: FileKind, cx: &App) -> bool {
        self.table.read(cx).delegate().open.contains(&kind)
    }

    fn toggle(&mut self, kind: FileKind, cx: &mut Context<Self>) {
        let closed = self.is_open(kind, cx);
        self.table.update(cx, |t, _| {
            let open = &mut t.delegate_mut().open;
            if closed {
                open.retain(|k| *k != kind);
            } else {
                open.push(kind);
            }
        });
        if let Some(row) = &mut self.selected
            && closed
            && row.kind == kind
        {
            // Its row is gone.
            row.extension = None;
        }
        self.rows_changed(cx);
    }

    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Row {
            kind,
            extension: None,
        }) = self.selected
        {
            if self.is_open(kind, cx) {
                self.select(kind, Some(0), cx);
            } else {
                self.toggle(kind, cx);
            }
        }
    }

    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row {
                kind,
                extension: Some(_),
            }) => self.select(kind, None, cx),
            Some(Row { kind, .. }) if self.is_open(kind, cx) => self.toggle(kind, cx),
            _ => {}
        }
    }

    fn select(&mut self, kind: FileKind, extension: Option<usize>, cx: &mut Context<Self>) {
        let row = Row { kind, extension };
        self.selected = Some(row);
        self.table.update(cx, |t, cx| {
            if let Some(i) = t.delegate().rows.iter().position(|r| *r == row) {
                t.set_selected_row(i, cx);
                t.scroll_to_row(i, cx);
            }
        });
    }

    fn on_enter(&mut self, _: &GoInto, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Row {
            kind,
            extension: None,
        }) = self.selected
        {
            self.toggle(kind, cx);
        }
    }
}

impl Render for TypesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(Self::on_enter))
            // They are for the entry selected in the other table, which is
            // out of sight.
            .on_action(|_: &AddToPlan, _, _| {})
            .on_action(|_: &CopyPath, _, _| {})
            .child(fitted(
                &self.table,
                DataTable::new(&self.table)
                    .bordered(false)
                    .focus_ring(false)
                    .accessibility_label(strings::TYPES_TABLE),
            ))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::tree::{NodeFlags, Tree, TreeBuilder};

    use super::super::volume::tests::{find, open, rows};
    use super::super::volume::{Tab, VolumeView};
    use super::*;
    use crate::session::testing::Fake;

    fn show_types(view: &Entity<VolumeView>, fake: &Fake, cx: &mut VisualTestContext) {
        view.update_in(cx, |v, window, cx| v.set_tab(Tab::Types, window, cx));
        fake.run_jobs(cx);
    }

    /// As `*+name size files share`.
    fn types(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        view.read_with(cx, |v, cx| {
            let t = v.types().read(cx).table.read(cx);
            let d = t.delegate();
            let row = |i| {
                let star = if t.selected_row() == Some(i) { "*" } else { "" };
                let Row { kind, extension } = d.rows[i];
                let open = match extension {
                    Some(_) => " ",
                    None if d.open.contains(&kind) => "+",
                    None => "",
                };
                let cells: Vec<String> = (0..4).map(|c| d.cell(i, c).unwrap()).collect();
                format!("{star}{open}{}", cells.join(" "))
            };
            (0..d.rows.len()).map(row).collect()
        })
    }

    #[gpui::test]
    fn types_follow_the_viewed_folder(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show_types(&view, &fake, cx);
        let all = ["*Other 85.7% 600.0 MiB 3", "Documents 14.2% 100.0 MiB 1"];
        assert_eq!(types(&view, cx), all);
        let docs = find(&view, "docs", cx);
        view.update(cx, |v, cx| v.enter(docs, cx));
        fake.run_jobs(cx);
        let below = ["*Other 80.0% 400.0 MiB 1", "Documents 20.0% 100.0 MiB 1"];
        assert_eq!(types(&view, cx), below);
        // Also when the folder changes while the other tab is shown.
        view.update_in(cx, |v, window, cx| v.set_tab(Tab::Files, window, cx));
        cx.simulate_keystrokes("backspace");
        fake.run_jobs(cx);
        show_types(&view, &fake, cx);
        assert_eq!(types(&view, cx), all);
        cx.simulate_keystrokes("backspace");
        assert_eq!(types(&view, cx), all);
    }

    #[gpui::test]
    fn kinds_open_into_extensions(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show_types(&view, &fake, cx);
        cx.simulate_keystrokes("right");
        let opened = [
            "*+Other 85.7% 600.0 MiB 3",
            " .bin 57.1% 400.0 MiB 1",
            " No extension 21.4% 150.0 MiB 1",
            " .b 7.1% 50.0 MiB 1",
            "Documents 14.2% 100.0 MiB 1",
        ];
        assert_eq!(types(&view, cx), opened);
        cx.simulate_keystrokes("right down");
        assert!(types(&view, cx)[2].starts_with("* No extension"));
        cx.simulate_keystrokes("left");
        assert_eq!(types(&view, cx), opened);
        cx.simulate_keystrokes("right");
        // The row that is selected goes away.
        let arrow = cx.debug_bounds("type-arrow-0").expect("no arrow");
        cx.simulate_click(arrow.center(), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(types(&view, cx).len(), 2);
        assert!(types(&view, cx)[0].starts_with("*Other"));
        cx.simulate_keystrokes("enter");
        assert_eq!(types(&view, cx), opened);
    }

    #[gpui::test]
    fn keys_do_not_reach_the_hidden_table(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let before = rows(&view, cx);
        show_types(&view, &fake, cx);
        cx.simulate_keystrokes("delete ctrl-c right enter left");
        assert_eq!(rows(&view, cx), before);
        assert!(cx.read_from_clipboard().is_none());
        let docs = find(&view, "docs", cx);
        view.read_with(cx, |v, cx| assert!(!v.is_picked(docs, cx)));
    }

    #[gpui::test]
    fn kinds_have_labels(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        show_types(&view, &fake, cx);
        view.read_with(cx, |v, cx| {
            let d = v.types().read(cx).table.read(cx).delegate();
            let label = d.row_label(0, cx).unwrap();
            assert_eq!(label, "Other, kind, 85.7%, 600.0 MiB, 3");
        });
    }

    #[gpui::test]
    fn unaccounted_space_is_explained(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        // Every used byte is of some kind or unaccounted for.
        view.read_with(cx, |v, _| {
            let Scanned { volume, result } = &**v.scanned();
            let kinds = by_kind(&result.tree, result.tree.root());
            let sum: u64 = kinds.iter().map(|k| k.sizes.allocated).sum();
            assert_eq!(sum + result.unaccounted, volume.used_bytes());
        });
        assert!(cx.debug_bounds("unaccounted").is_none());
        let why = cx.debug_bounds("why").expect("no button");
        cx.simulate_click(why.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("unaccounted").is_some());
        let lines = view.read_with(cx, |v, cx| v.about_unaccounted(cx));
        assert!(lines.last().unwrap().contains("administrator"), "{lines:?}");
    }

    #[gpui::test]
    fn administrators_are_not_told_to_restart(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.run_as(true, true);
        let (view, cx) = open(&fake, cx);
        let lines = view.read_with(&cx, |v, cx| v.about_unaccounted(cx));
        assert!(!lines.concat().contains("administrator"), "{lines:?}");
    }

    #[gpui::test]
    fn denied_folders_are_counted(cx: &mut TestAppContext) {
        fn tree(root: &str) -> Tree {
            let utf16 = |s: &str| s.encode_utf16().collect::<Vec<_>>();
            let mut b = TreeBuilder::new(0, &utf16(root.trim_end_matches('\\')));
            b.push_dir(1, 0, &utf16("open"), 0, NodeFlags::empty());
            b.push_dir(2, 1, &utf16("one"), 0, NodeFlags::ACCESS_DENIED);
            b.push_dir(3, 0, &utf16("two"), 0, NodeFlags::ACCESS_DENIED);
            b.build()
        }
        let fake = Fake::with(&["C:\\"]);
        let (view, cx) = open(&fake, cx);
        let lines = view.read_with(&cx, |v, cx| v.about_unaccounted(cx));
        assert!(!lines.concat().contains("opened"), "{lines:?}");
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(tree);
        let mut cx = cx.cx.clone();
        let (view, cx) = open(&fake, &mut cx);
        let lines = view.read_with(&cx, |v, cx| v.about_unaccounted(cx));
        assert!(lines.concat().contains("2 folders"), "{lines:?}");
    }
}

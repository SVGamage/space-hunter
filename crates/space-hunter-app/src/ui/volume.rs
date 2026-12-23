//! One Volume after its Scan.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, KeyBinding, Role, SharedString,
    Window, actions, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::table::{DataTable, TableEvent, TableState};
use gpui_component::{ActiveTheme, Sizable};
use space_hunter_core::scan::ScanMethod;
use space_hunter_core::tree::{NodeId, Tree};
use space_hunter_core::view::format::{count, display_name, size};
use space_hunter_core::view::rows::{Rows, SortKey};

use super::start::volume_name;
use super::tree_table::{TreeDelegate, name};
use super::{Shell, heading, text};
use crate::session::{Scanned, Session, VolumeState};
use crate::strings;

/// More rows than this are sorted on another thread.
const SORT_HERE: usize = 50_000;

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
    ]
);

pub fn init(cx: &mut App) {
    // The table has the arrow keys too. For the same element, the binding
    // that was added last wins.
    let in_table = Some("VolumeView > DataTable");
    cx.bind_keys([
        KeyBinding::new("right", Expand, in_table),
        KeyBinding::new("left", Collapse, in_table),
        KeyBinding::new("enter", GoInto, in_table),
        KeyBinding::new("backspace", GoUp, in_table),
        KeyBinding::new("ctrl-c", CopyPath, in_table),
        KeyBinding::new("delete", AddToPlan, in_table),
    ]);
}

/// Shared by everything that shows the Volume.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    pub node: Option<NodeId>,
    /// The folder that is shown.
    pub view_root: NodeId,
}

pub struct VolumeView {
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    selection: Selection,
    table: Entity<TableState<TreeDelegate>>,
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
            utc_offset: session.read(cx).utc_offset(),
            scanned: scanned.clone(),
        };
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
        });
        cx.subscribe(&table, Self::on_table_event).detach();
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let first = tree.children(view_root).next();
        let mut view = VolumeView {
            session,
            scanned,
            selection: Selection {
                node: first,
                view_root,
            },
            table,
            version: 0,
            notice: None,
        };
        view.rows_changed(false, cx);
        view.focus(window, cx);
        view
    }

    pub fn is_of(&self, scanned: &Arc<Scanned>) -> bool {
        Arc::ptr_eq(&self.scanned, scanned)
    }

    /// Gives the keyboard to the table.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.table.focus_handle(cx).focus(window, cx);
    }

    pub fn root(&self) -> &str {
        &self.scanned.volume.root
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
                table.update(cx, |t, _| t.delegate_mut().widths = widths);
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
        self.change_rows(cx, |rows, tree| *rows = Rows::new(tree, folder));
        let order = self.table.read(cx).delegate().order;
        self.sort(order, cx);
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
        let work = move || {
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
        self.session.update(cx, |s, cx| s.sort(work, done, cx));
    }

    pub fn is_picked(&self, node: NodeId, cx: &App) -> bool {
        self.session.read(cx).is_picked(self.root(), node)
    }

    /// Adds it to the Cleanup Plan. Nothing is deleted.
    pub fn pick(&mut self, node: NodeId, cx: &mut Context<Self>) {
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

    fn status(&self, cx: &App) -> String {
        if let Some(notice) = &self.notice {
            return notice.to_string();
        }
        let mut parts = Vec::new();
        if let Some(node) = self.selection.node {
            let tree = self.tree();
            parts.push(display_name(&tree.path_utf16(node)));
            parts.push(size(tree.sizes(node).allocated));
        }
        let picked = self.session.read(cx).picked_count(self.root());
        if picked > 0 {
            parts.push(strings::picked(picked));
        }
        parts.join("  ·  ")
    }
}

impl Render for VolumeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let muted = cx.theme().muted_foreground;
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(move |this, _: &GoInto, _, cx| enter(this, cx)))
            .on_action(cx.listener(|this, _: &GoUp, _, cx| this.go_up(cx)))
            .on_action(cx.listener(move |this, _: &CopyPath, _, cx| copy(this, cx)))
            .on_action(cx.listener(move |this, _: &AddToPlan, _, cx| pick(this, cx)))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.breadcrumbs(cx))
            .child(
                div().flex_1().min_h_0().child(
                    DataTable::new(&self.table)
                        .small()
                        .accessibility_label(strings::TREE_TABLE),
                ),
            )
            .child(
                text("status", self.status(cx))
                    .flex_none()
                    .truncate()
                    .text_color(muted),
            )
    }
}

impl Shell {
    pub(super) fn volume_page(&self, root: &str, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let elevated = session.elevated();
        let label = session.volume(root).map_or("", |v| &v.label);
        let volume = volume_name(root, label);
        let state = session.state(root);
        let looking = session.scan_first() == Some(root);
        let muted = cx.theme().muted_foreground;
        let back = cx.listener(|this, _, _, cx| {
            this.open = None;
            cx.notify();
        });
        let mut head = div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                Button::new("back")
                    .debug_selector(|| "back".into())
                    .ghost()
                    .label(strings::BACK_TO_VOLUMES)
                    .on_click(back),
            )
            .child(heading(volume));
        if let VolumeState::Ready(scanned) = &state {
            let r = &scanned.result;
            let tree = &r.tree;
            let facts = [
                (strings::ALLOCATED, size(tree.sizes(tree.root()).allocated)),
                (strings::FILES, count(tree.file_count(tree.root()))),
                (strings::UNACCOUNTED, size(r.unaccounted)),
            ];
            let facts = facts.map(|(what, value)| {
                div()
                    .id(what)
                    .role(Role::Label)
                    .aria_value(format!("{what}: {value}"))
                    .child(div().text_size(px(12.)).text_color(muted).child(what))
                    .child(value)
            });
            head = head.children(facts);
        }
        let mut page = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(head);
        if looking {
            // Started with this Volume, which is not listed yet.
            let looking = text("looking", strings::LOOKING_FOR_VOLUMES);
            return page.child(looking).into_any_element();
        }
        if matches!(state, VolumeState::Idle) {
            page = page.child(text("not-scanned", strings::NOT_SCANNED));
        }
        page = page.child(self.scan_state(root, cx));
        if let VolumeState::Ready(scanned) = &state {
            let (volume, r) = (&scanned.volume, &scanned.result);
            if let Some(why) = &r.fallback {
                page = page.child(text("fallback", strings::fell_back(why)));
            } else if r.method == ScanMethod::Walk && volume.is_ntfs() && !elevated {
                page = page.child(self.restart(Some(root), cx));
            }
        }
        page.children(self.view.clone()).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::session::testing::{Fake, tree_of};

    type Table = Entity<TableState<TreeDelegate>>;

    /// The open page of a scanned `C:` with the test tree.
    fn open(fake: &Fake, cx: &mut TestAppContext) -> (Entity<VolumeView>, VisualTestContext) {
        cx.update(gpui_component::init);
        cx.update(super::init);
        let session = cx.update(|cx| fake.session_for(Some("C:\\"), cx));
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(session, window, cx));
        fake.run_jobs(cx);
        let view = shell.read_with(cx, |s, _| s.view.clone().expect("not open"));
        (view, cx.clone())
    }

    fn table(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Table {
        view.read_with(cx, |v, _| v.table.clone())
    }

    /// The rows as `name`, indented, with `+` for open ones, and `*` for the
    /// selected one.
    fn rows(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        table(view, cx).read_with(cx, |t, _| {
            let d = t.delegate();
            let row = |i| {
                let r = d.rows.get(i).unwrap();
                let star = if t.selected_row() == Some(i) { "*" } else { "" };
                let open = if r.expanded { "+" } else { "" };
                let name = name(&d.scanned.result.tree, r.node);
                format!("{}{star}{open}{name}", " ".repeat(r.depth.into()))
            };
            (0..d.rows.len()).map(row).collect()
        })
    }

    fn find(view: &Entity<VolumeView>, name: &str, cx: &VisualTestContext) -> NodeId {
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
        assert_eq!(fake.waiting_jobs(), 0);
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
            assert_eq!(v.session.read(cx).picked_count("C:\\"), 1);
            assert!(v.status(cx).contains("1 "), "{}", v.status(cx));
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
            assert_eq!(s.picked_count("C:\\"), 0);
        });
        view.update(cx, |v, cx| v.pick(docs, cx));
        session.read_with(cx, |s, _| assert_eq!(s.picked_count("C:\\"), 0));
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
                "docs, open folder, In the Cleanup Plan, 500.0 MiB, 500.0 MiB, 2, 71.4%, \
                 2026-12-23 15:05"
            );
            assert_eq!(
                label(1),
                "big.bin, 400.0 MiB, 400.0 MiB, 80.0%, 2026-12-23 15:05"
            );
            assert!(
                label(4).starts_with("exe␦txt.b, Compressed"),
                "{}",
                label(4)
            );
        });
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
        view.read_with(cx, |v, cx| assert!(!v.status(cx).contains("gone")));
        fake.fail("explorer");
        view.update(cx, |v, cx| v.show_in_explorer(big, cx));
        fake.run_jobs(cx);
        view.read_with(cx, |v, cx| assert!(v.status(cx).contains("gone")));
    }
}

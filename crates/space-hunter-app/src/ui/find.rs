//! Finding files and folders of a scanned Volume by name, size, age and
//! kind.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, Pixels, ScrollHandle, Task, WeakEntity,
    Window, div, px,
};
use gpui_component::input::{InputEvent, InputState, MoveDown};
use gpui_component::live_region::LiveRegion;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable, StyledExt};
use space_hunter_core::search::What;
use space_hunter_core::tree::{NodeId, Tree};
use space_hunter_core::view::kinds::FileKind;
use space_hunter_core::view::rows::SortKey;

use super::entries::{EntryList, SortBy};
use super::export::export_button;
use super::overview::WIDEST;
use super::parts::{
    InSight, button, card, explained, field, filter, keys, preset, scrolling, text,
};
use super::theme::{BODY, PART};
use super::tree_table::name;
use super::volume::{STACKED_FROM, VolumeView};
use super::{LEFT, RIGHT};
use crate::session::{Age, Results, Scanned, Searched, Session, Subject, View, Wanted};
use crate::strings;

/// Of the list in low windows, where the page scrolls: three rows and what
/// is above and below them.
const LEAST_LIST: Pixels = px(204.);

const BETWEEN: Pixels = px(10.);

/// After the last key, before a search starts.
const PAUSE: Duration = Duration::from_millis(150);

const WHATS: [What; 5] = [
    What::FilesAndFolders,
    What::Files,
    What::Folders,
    What::EmptyFiles,
    What::EmptyFolders,
];

const SIZES: [u64; 5] = [0, 1 << 20, 10 << 20, 100 << 20, 1 << 30];

const AGES: [Age; 7] = [
    Age::Any,
    Age::Within { days: 1 },
    Age::Within { days: 7 },
    Age::Within { days: 30 },
    Age::NotFor { days: 180 },
    Age::NotFor { days: 365 },
    Age::NotFor { days: 730 },
];

fn is_empty_kind(what: What) -> bool {
    matches!(what, What::EmptyFiles | What::EmptyFolders)
}

/// The whole Volume, the folder that is chosen and the one shown in Files.
pub(super) fn places(
    page: &WeakEntity<VolumeView>,
    tree: &Tree,
    chosen: NodeId,
    cx: &App,
) -> Vec<(Option<NodeId>, String)> {
    let root = tree.root();
    let shown = page.upgrade();
    let shown = shown.map_or(root, |page| page.read(cx).selection().view_root);
    let mut places = vec![(Some(root), strings::WHOLE_VOLUME.to_string())];
    let mut folders = vec![chosen, shown];
    folders.dedup();
    folders.retain(|&folder| folder != root);
    places.extend(folders.into_iter().map(|f| (Some(f), name(tree, f))));
    if shown == root {
        places.push((None, strings::HOW_TO_CHOOSE_FOLDER.into()));
    }
    places
}

pub struct FindView {
    page: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    input: Entity<InputState>,
    list: Entity<EntryList>,
    /// What the controls say. The text is taken from the field when a
    /// search starts.
    wanted: Wanted,
    under: NodeId,
    asked: Option<(Wanted, NodeId)>,
    /// What the list has the rows of.
    shown: Option<Arc<Results>>,
    /// Until the user stops typing.
    waiting: Option<Task<()>>,
    /// The keyboard goes to the list as soon as this search is done.
    to_list: bool,
    scroll: ScrollHandle,
}

impl FindView {
    pub fn new(
        page: WeakEntity<VolumeView>,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // What was looked for in the Scan before this one (R97).
        let last = session.read(cx).searched(&scanned.volume.root);
        let wanted = last.map_or_else(|| View::Largest.wanted(), |s| s.wanted.clone());
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(strings::SEARCH_FOR)
                .default_value(wanted.text.clone())
                .clean_on_escape()
        });
        cx.subscribe_in(&input, window, Self::on_input).detach();
        let utc_offset = session.read(cx).utc_offset();
        let (p, s) = (page.clone(), scanned.clone());
        let list = cx.new(|cx| EntryList::new(p, s, utc_offset, strings::FOUND_TABLE, window, cx));
        cx.subscribe(&list, |this, _, SortBy(order), cx| {
            this.wanted.order = *order;
            this.ask(cx);
        })
        .detach();
        cx.observe_in(&session, window, |this, _, window, cx| {
            this.follow(window, cx);
        })
        .detach();
        FindView {
            page,
            session,
            under: scanned.result.tree.root(),
            scanned,
            input,
            list,
            wanted,
            asked: None,
            shown: None,
            waiting: None,
            to_list: false,
            scroll: ScrollHandle::new(),
        }
    }

    /// The page is never empty: something is looked for from the start.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if self.asked.is_none() {
            self.ask(cx);
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.focus_handle(cx).focus(window, cx);
    }

    /// So that typing replaces the text.
    pub fn select_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.select_all(window, cx));
    }

    fn searched<'a>(&self, cx: &'a App) -> Option<&'a Searched> {
        let session = self.session.read(cx);
        session.searched(&self.scanned.volume.root)
    }

    /// Searches for what the controls say now, unless that is what was
    /// searched for last.
    fn ask(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        self.wanted.text = self.input.read(cx).value().to_string();
        cx.notify();
        let ask = (self.wanted.clone(), self.under);
        let failed = self.searched(cx).is_some_and(|s| s.failed.is_some());
        if self.asked.as_ref() == Some(&ask) && !failed {
            return;
        }
        self.asked = Some(ask.clone());
        self.session
            .update(cx, |s, cx| s.search(&self.scanned, ask.0, ask.1, cx));
    }

    fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // Delete at the end of the text says so too.
            InputEvent::Change if *self.input.read(cx).value() == *self.wanted.text => {
                self.waiting = None;
            }
            InputEvent::Change => {
                self.to_list = false;
                self.waiting = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PAUSE).await;
                    // It fails when the page is closed.
                    let _ = this.update(cx, |this, cx| {
                        // Half a word; there is another change at its end.
                        if !this.input.read(cx).is_composing() {
                            this.ask(cx);
                        }
                    });
                }));
            }
            InputEvent::PressEnter { .. } => self.go_to_list(window, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    /// Not to the rows of an earlier search, which are about to go.
    fn go_to_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(cx);
        self.to_list = true;
        self.arrive(window, cx);
    }

    fn arrive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.to_list && !self.searched(cx).is_some_and(|s| s.running) {
            self.to_list = false;
            let typing = self.input.focus_handle(cx).is_focused(window);
            if typing && self.has_rows() {
                self.list.update(cx, |list, cx| list.focus(window, cx));
            }
        }
    }

    fn has_rows(&self) -> bool {
        let shown = self.shown.as_ref();
        shown.is_some_and(|results| !results.found.rows.is_empty())
    }

    /// Shows new results as soon as there are any.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let results = self.searched(cx).and_then(|s| s.results.clone());
        if results.as_ref().map(Arc::as_ptr) != self.shown.as_ref().map(Arc::as_ptr) {
            let (rows, order) = match &results {
                Some(r) => (r.found.rows.clone(), r.found.order),
                None => (Vec::new(), self.wanted.order),
            };
            self.list.update(cx, |list, cx| {
                if let Some(r) = &results {
                    list.looked_for(&r.wanted.text, r.wanted.what, cx);
                }
                list.set_rows(rows, order, cx);
            });
            self.shown = results;
            // The list goes, and must not take the keyboard with it.
            if !self.has_rows() && self.list.read(cx).is_focused(window, cx) {
                self.focus(window, cx);
            }
        }
        self.arrive(window, cx);
    }

    fn choose(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.wanted = view.wanted();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.ask(cx);
    }

    /// Everything but the text as if nothing was chosen.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wanted = Self::unfiltered();
        self.under = self.scanned.result.tree.root();
        self.ask(cx);
        // The button goes.
        self.focus(window, cx);
    }

    fn unfiltered() -> Wanted {
        Wanted {
            what: What::FilesAndFolders,
            ..View::Largest.wanted()
        }
    }

    fn is_filtered(&self, results: &Results) -> bool {
        let plain = Wanted {
            text: results.wanted.text.clone(),
            order: results.wanted.order,
            ..Self::unfiltered()
        };
        results.wanted != plain || results.under != self.scanned.result.tree.root()
    }

    fn set_what(&mut self, what: What) {
        let wanted = &mut self.wanted;
        if is_empty_kind(what) != is_empty_kind(wanted.what) {
            // All empty ones are of the same size.
            wanted.order = if is_empty_kind(what) {
                (SortKey::Name, false)
            } else {
                (SortKey::Allocated, true)
            };
        }
        if is_empty_kind(what) {
            wanted.at_least = 0;
        }
        if what != What::Files {
            wanted.kind = None;
        }
        wanted.what = what;
    }

    fn set_kind(&mut self, kind: Option<FileKind>) {
        self.wanted.kind = kind;
        if kind.is_some() {
            // Folders have none.
            self.wanted.what = What::Files;
        }
    }

    /// The controls say what this view sets.
    fn active(&self) -> Option<View> {
        View::ALL.into_iter().find(|v| v.wanted() == self.wanted)
    }

    fn views(&self, cx: &mut Context<Self>) -> Div {
        let active = self.active();
        let views = View::ALL.map(|view| {
            let (id, name) = strings::view(view);
            let on = active == Some(view);
            preset(id, name, on, cx)
                .on_click(cx.listener(move |this, _, window, cx| this.choose(view, window, cx)))
        });
        div().flex().flex_wrap().gap_2().children(views)
    }

    fn menu<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        name: &'static str,
        (now, any): (T, T),
        all: Vec<(Option<T>, String)>,
        set: fn(&mut Self, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.weak_entity();
        let choose = move |chosen, cx: &mut App| {
            // It fails when the page is closed.
            let _ = view.update(cx, |v, cx| {
                set(v, chosen);
                v.ask(cx);
            });
        };
        let is_set = now != any;
        filter(id, name, now, is_set, all, choose, cx)
    }

    fn menus(&self, cx: &mut Context<Self>) -> Div {
        let Wanted {
            what,
            kind,
            at_least,
            changed,
            ..
        } = self.wanted;
        let whats = WHATS.map(|w| (Some(w), strings::what(w).to_string()));
        // With one choice there is nothing to choose.
        let mut kinds = vec![(Some(None), strings::ANY.to_string())];
        if matches!(what, What::Files | What::FilesAndFolders) {
            let all = FileKind::ALL.into_iter();
            kinds.extend(all.map(|k| (Some(Some(k)), strings::kind(k).to_string())));
        }
        let sizes = if is_empty_kind(what) {
            &SIZES[..1]
        } else {
            &SIZES
        };
        let sizes = sizes.iter().map(|&s| (Some(s), strings::at_least(s)));
        let ages = AGES.map(|a| (Some(a), strings::age(a)));
        let menus = [
            self.menu(
                "find-what",
                strings::WHAT,
                (what, What::FilesAndFolders),
                whats.into(),
                Self::set_what,
                cx,
            ),
            self.menu(
                "find-kind",
                strings::KIND,
                (kind, None),
                kinds,
                Self::set_kind,
                cx,
            ),
            self.menu(
                "find-size",
                strings::SIZE,
                (at_least, 0),
                sizes.collect(),
                |v, size| v.wanted.at_least = size,
                cx,
            ),
            self.menu(
                "find-changed",
                strings::CHANGED,
                (changed, Age::Any),
                ages.into(),
                |v, age| v.wanted.changed = age,
                cx,
            ),
            self.menu(
                "find-where",
                strings::WHERE,
                (self.under, self.scanned.result.tree.root()),
                places(&self.page, &self.scanned.result.tree, self.under, cx),
                |v, folder| v.under = folder,
                cx,
            ),
        ];
        div().flex().flex_wrap().gap_2().children(menus)
    }

    /// What was found, and what to know about it.
    fn line(&self, cx: &mut Context<Self>) -> Div {
        let searched = self.searched(cx);
        let running = searched.is_none_or(|s| s.running);
        let failed = searched.and_then(|s| s.failed.clone());
        // It changes only with results, so that typing isn't talked over.
        let says = match (&self.shown, failed) {
            (_, Some(why)) => why,
            (Some(r), None) => {
                let listed = r.found.rows.len() as u64;
                strings::found(r.wanted.what, r.found.order, listed, &r.found)
            }
            (None, None) => String::new(),
        };
        let about = self.shown.clone().map(|results| {
            let page = self.page.clone();
            explained(
                "find-about",
                "find-about-text",
                strings::ABOUT_FOUND.into(),
                move |cx| {
                    let page = page.upgrade();
                    let denied = page.map_or(0, |page| page.read(cx).denied());
                    let r = &results.wanted;
                    strings::about_found(r.what, r.changed, denied, results.found.left_out)
                },
            )
        });
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .items_center()
            .flex_none()
            .gap_3()
            .px_4()
            .py_2()
            .child(
                div()
                    .debug_selector(|| "find-count".into())
                    .min_w_0()
                    .text_size(PART)
                    .font_semibold()
                    .child(LiveRegion::new("find-count", says)),
            )
            .children(running.then(|| {
                div()
                    .debug_selector(|| "find-running".into())
                    .flex_none()
                    .text_color(muted)
                    .child(strings::SEARCHING)
            }))
            .child(div().flex_1())
            .children(
                self.has_rows()
                    .then(|| export_button("export-find", self.page.clone(), false)),
            )
            .children(about)
    }

    /// What can be saved as a file.
    pub fn subject(&self) -> Option<Subject> {
        let shown = self.shown.clone().filter(|_| self.has_rows());
        shown.map(Subject::Found)
    }

    /// Why there is no list.
    fn instead(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = div()
            .size_full()
            .px_4()
            .py_2()
            .flex()
            .flex_col()
            .items_start()
            .gap_2();
        if self.searched(cx).is_some_and(|s| s.failed.is_some()) {
            // The line above says why.
            let again = button("find-again", strings::TRY_AGAIN);
            let again = again.on_click(cx.listener(|this, _, window, cx| {
                this.ask(cx);
                // The button goes.
                this.focus(window, cx);
            }));
            return Some(page.child(again).into_any_element());
        }
        let Some(results) = &self.shown else {
            return Some(page.into_any_element());
        };
        if self.has_rows() {
            return None;
        }
        let filtered = self.is_filtered(results);
        let lines = strings::why_nothing(results.wanted.what, &results.wanted.text, filtered);
        let lines = lines.into_iter().enumerate();
        let reset = filtered.then(|| {
            button("find-reset", strings::RESET)
                .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx)))
        });
        Some(
            page.child(
                div()
                    .debug_selector(|| "find-nothing".into())
                    .children(lines.map(|(i, line)| text(("find-nothing", i), line))),
            )
            .children(reset)
            .into_any_element(),
        )
    }
}

impl Render for FindView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        // Later there is a button here that takes the text away.
        let empty = self.input.read(cx).value().is_empty();
        let field = field(&self.input, cx)
            .aria_label(strings::SEARCH_NAMES)
            .large()
            .px_4()
            .rounded(cx.theme().radius_lg)
            .text_size(BODY)
            .prefix(Icon::new(IconName::Search).small().text_color(muted))
            .when(empty, |field| field.suffix(keys(strings::CTRL_F, cx)))
            .cleanable(true);
        let field = div()
            .debug_selector(|| "find-text".into())
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.go_to_list(window, cx)))
            .child(field);
        let body = match self.instead(cx) {
            Some(instead) => instead,
            None => self.list.clone().into_any_element(),
        };
        let controls = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(BETWEEN)
            .child(field)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(self.views(cx))
                    .child(self.menus(cx)),
            );
        let found = card(cx)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.line(cx));
        let page = div()
            .debug_selector(|| "find".into())
            .size_full()
            .flex()
            .flex_col();
        let tall = window.viewport_size().height >= STACKED_FROM;
        let within = (!tall).then(|| self.scroll.clone());
        self.list.update(cx, |list, _| list.set_within(within));
        let all = div()
            .flex()
            .flex_col()
            .gap(BETWEEN)
            .max_w(WIDEST + LEFT + RIGHT)
            .pl(LEFT)
            .pr(RIGHT)
            .pb_4();
        if tall {
            let body = div().flex_1().min_h_0().child(body);
            return page.child(
                all.size_full()
                    .child(controls)
                    .child(found.flex_1().min_h_0().child(body)),
            );
        }
        let list = found.child(div().h(LEAST_LIST).child(body));
        let all = all
            .child(InSight::new("find-controls", &self.scroll, controls))
            .child(InSight::new("find-list", &self.scroll, list));
        page.child(scrolling("find-page", &self.scroll, all))
    }
}

#[cfg(test)]
impl FindView {
    pub fn list(&self) -> &Entity<EntryList> {
        &self.list
    }
}

#[cfg(test)]
pub mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

    use super::super::volume::Place;
    use super::super::volume::tests::{find, open, rows};
    use super::*;
    use crate::session::testing::{Fake, NOW, cleanable, tree_of};

    const C: &str = "C:\\";
    const DAY: i64 = 24 * 60 * 60 * 10_000_000;

    /// The page "Find" of a scanned `C:`, with Files open before it.
    pub fn open_find(
        fake: &Fake,
        cx: &mut TestAppContext,
    ) -> (Entity<VolumeView>, VisualTestContext) {
        let (view, mut cx) = open(fake, cx);
        go(&view, Place::Find, fake, &mut cx);
        (view, cx)
    }

    fn go(view: &Entity<VolumeView>, place: Place, fake: &Fake, cx: &mut VisualTestContext) {
        view.update_in(cx, |v, window, cx| v.set_place(place, window, cx));
        done(fake, cx);
    }

    /// The pause is over, and so is the search.
    fn done(fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn typed(text: &str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.simulate_input(text);
        done(fake, cx);
    }

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        done(fake, cx);
    }

    fn page<T>(
        view: &Entity<VolumeView>,
        cx: &VisualTestContext,
        read: impl FnOnce(&FindView, &App) -> T,
    ) -> T {
        view.read_with(cx, |v, cx| read(v.find().read(cx), cx))
    }

    pub fn names(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        page(view, cx, |f, cx| f.list.read(cx).names(cx))
    }

    fn wanted(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Wanted {
        page(view, cx, |f, _| f.wanted.clone())
    }

    fn set(
        view: &Entity<VolumeView>,
        fake: &Fake,
        cx: &mut VisualTestContext,
        change: impl FnOnce(&mut FindView),
    ) {
        let page = view.read_with(cx, |v, _| v.find().clone());
        page.update(cx, |f, cx| {
            change(f);
            f.ask(cx);
        });
        done(fake, cx);
    }

    fn typing(view: &Entity<VolumeView>, cx: &mut VisualTestContext) -> bool {
        let input = page(view, cx, |f, _| f.input.clone());
        cx.update(|window, cx| input.focus_handle(cx).is_focused(window))
    }

    fn in_list(view: &Entity<VolumeView>, cx: &mut VisualTestContext) -> bool {
        let list = page(view, cx, |f, _| f.list.clone());
        cx.update(|window, cx| list.read(cx).is_focused(window, cx))
    }

    fn cleanable_fake() -> Fake {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        fake
    }

    #[gpui::test]
    fn opens_with_the_largest_files(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        let all = names(&view, cx);
        assert_eq!(all[..4], ["two", "one", "setup.exe", "f"]);
        assert_eq!(all.len(), 9);
        assert_eq!(page(&view, cx, |f, _| f.active()), Some(View::Largest));
        assert!(typing(&view, cx));
        // Looking again searches for nothing.
        go(&view, Place::Files, &fake, cx);
        view.update_in(cx, |v, window, cx| v.set_place(Place::Find, window, cx));
        assert_eq!(fake.waiting_jobs(), 0);
    }

    #[gpui::test]
    fn typing_searches_once_after_a_pause(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        for key in ["t", "m"] {
            cx.simulate_input(key);
            cx.executor().advance_clock(PAUSE / 2);
            cx.run_until_parked();
            assert_eq!(fake.waiting_jobs(), 0);
        }
        cx.simulate_input("p");
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
        assert_eq!(fake.waiting_jobs(), 1);
        // The old rows stay, and the page says that there will be others.
        assert_eq!(names(&view, cx).len(), 9);
        assert!(cx.debug_bounds("find-running").is_some());
        done(&fake, cx);
        assert_eq!(names(&view, cx), ["x.tmp", "y.tmp"]);
        assert!(cx.debug_bounds("find-running").is_none());
        // Escape takes the text back.
        cx.simulate_keystrokes("escape");
        done(&fake, cx);
        assert_eq!(names(&view, cx).len(), 9);
    }

    #[gpui::test]
    fn each_view_sets_the_controls(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        let stuff = find(&view, "stuff", cx);
        set(&view, &fake, cx, |f| f.under = stuff);
        for each in View::ALL.into_iter().rev() {
            typed("x", &fake, cx);
            assert_eq!(page(&view, cx, |f, _| f.active()), None);
            click(strings::view(each).0, &fake, cx);
            assert_eq!(wanted(&view, cx), each.wanted());
            assert_eq!(page(&view, cx, |f, _| f.active()), Some(each));
            page(&view, cx, |f, cx| {
                assert_eq!(f.input.read(cx).value(), "");
                assert_eq!(f.under, stuff, "Where stays");
                let shown = f.shown.as_ref().expect("results");
                assert!(shown.wanted == each.wanted() && shown.under == stuff);
            });
            cx.simulate_keystrokes("ctrl-f");
        }
        assert_eq!(names(&view, cx), ["two", "one"]);
    }

    #[gpui::test]
    fn changing_a_control_leaves_the_view(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        // The second kind in the menu.
        click("find-kind", &fake, cx);
        cx.simulate_keystrokes("down down down enter");
        done(&fake, cx);
        assert!(wanted(&view, cx).kind.is_some());
        assert_eq!(page(&view, cx, |f, _| f.active()), None);
        // What has no kind or size loses them.
        set(&view, &fake, cx, |f| {
            f.wanted.at_least = 1 << 20;
            f.set_what(What::EmptyFolders);
        });
        assert_eq!(wanted(&view, cx), View::EmptyFolders.wanted());
        set(&view, &fake, cx, |f| f.set_kind(Some(FileKind::App)));
        assert_eq!(wanted(&view, cx).what, What::Files);
        assert_eq!(names(&view, cx), ["setup.exe"]);
    }

    #[gpui::test]
    fn keys_in_the_field_stay_there(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        let before = view.read_with(cx, |v, _| v.selection());
        let table = rows(&view, cx);
        typed("tmp", &fake, cx);
        cx.simulate_keystrokes("delete backspace space left right home end up ctrl-i ctrl-a");
        done(&fake, cx);
        assert!(typing(&view, cx));
        // Enter only leads to the list.
        cx.simulate_keystrokes("delete enter");
        done(&fake, cx);
        assert!(in_list(&view, cx));
        view.read_with(cx, |v, cx| {
            assert_eq!(v.place(), Place::Find);
            assert_eq!(v.selection(), before);
            assert_eq!(v.session().read(cx).chosen_count(C), 0);
        });
        assert_eq!(rows(&view, cx), table);
        assert!(cx.read_from_clipboard().is_none());
    }

    #[gpui::test]
    fn enter_waits_for_the_new_rows(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        cx.simulate_input("tmp");
        cx.simulate_keystrokes("enter");
        // Without a pause, but the rows of before are not acted on.
        assert_eq!(fake.waiting_jobs(), 1);
        cx.simulate_keystrokes("delete");
        assert!(typing(&view, cx));
        done(&fake, cx);
        assert!(in_list(&view, cx));
        cx.simulate_keystrokes("ctrl-f");
        assert!(typing(&view, cx));
        cx.simulate_keystrokes("down");
        done(&fake, cx);
        assert!(in_list(&view, cx));
        // Without rows it stays in the field.
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("nothing");
        cx.simulate_keystrokes("enter");
        done(&fake, cx);
        assert!(names(&view, cx).is_empty() && typing(&view, cx));
    }

    #[gpui::test]
    fn ctrl_f_from_everywhere(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        for place in Place::ALL {
            typed("tmp", &fake, cx);
            go(&view, place, &fake, cx);
            cx.simulate_keystrokes("ctrl-f");
            done(&fake, cx);
            assert_eq!(view.read_with(cx, |v, _| v.place()), Place::Find);
            assert!(typing(&view, cx), "{place:?}");
            // The text is selected, so this takes its place.
            typed("exe", &fake, cx);
            assert_eq!(names(&view, cx), ["setup.exe"], "{place:?}");
            cx.simulate_keystrokes("ctrl-f");
        }
        go(&view, Place::Files, &fake, cx);
        let treemap = view.read_with(cx, |v, cx| v.treemap().read(cx).focus.clone());
        cx.update(|window, cx| treemap.focus(window, cx));
        cx.simulate_keystrokes("ctrl-f");
        assert!(typing(&view, cx));
    }

    #[gpui::test]
    fn the_count_says_when_there_is_more(cx: &mut TestAppContext) {
        let found = |count| Found {
            rows: Vec::new(),
            order: (SortKey::Allocated, true),
            count,
            allocated: 3 << 30,
            left_out: 0,
        };
        use space_hunter_core::search::Found;
        let largest = (SortKey::Allocated, true);
        for (what, order, listed, all, says) in [
            (
                What::Files,
                largest,
                10_000,
                1_371_204,
                "Largest 10,000 of 1,371,204 files · 3.0 GiB in all",
            ),
            (What::Files, largest, 1, 1, "1 file · 3.0 GiB in all"),
            (
                What::Folders,
                (SortKey::Modified, false),
                2,
                3,
                "Oldest 2 of 3 folders · 3.0 GiB in all",
            ),
            (
                What::EmptyFolders,
                (SortKey::Name, false),
                2,
                3,
                "First 2 of 3 empty folders",
            ),
            (What::Files, largest, 0, 0, "Nothing found"),
        ] {
            assert_eq!(strings::found(what, order, listed, &found(all)), says);
        }
        let fake = Fake::with(&[C]);
        fake.set_tree(|root| tree_of(root, 10_001));
        let (view, cx) = open_find(&fake, cx);
        assert_eq!(names(&view, &cx).len(), 10_000);
    }

    #[gpui::test]
    fn old_never_says_unused(_: &mut TestAppContext) {
        let mut all: Vec<String> = Vec::new();
        for what in WHATS {
            all.push(strings::what(what).into());
            for age in AGES {
                all.push(strings::age(age));
                all.extend(strings::about_found(what, age, 2, 2));
            }
            all.extend(strings::why_nothing(what, "a\\b", true));
        }
        all.extend(View::ALL.map(|v| strings::view(v).1.to_string()));
        for text in &all {
            let text = text.to_lowercase();
            for word in [
                "unused",
                "not used",
                "useless",
                "junk",
                "safe to",
                "no longer",
            ] {
                assert!(!text.contains(word), "{text}");
            }
        }
        // It is said wherever an age is chosen.
        let about = strings::about_found(What::Files, Age::NotFor { days: 365 }, 0, 0);
        assert!(about.iter().any(|l| l.contains("whether you still use it")));
        let about = strings::about_found(What::EmptyFiles, Age::Any, 0, 0);
        assert!(about.iter().any(|l| l.contains("almost no space")));
    }

    fn with_empty_ones(root: &str) -> Tree {
        let name = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let mut b = TreeBuilder::new(0, &name(root.trim_end_matches('\\')));
        for (key, parent, folder) in [(1, 0, "Windows"), (2, 1, "kept"), (3, 0, "free")] {
            b.push_dir(key, parent, &name(folder), NOW, NodeFlags::empty());
        }
        let none = Sizes {
            allocated: 0,
            logical: 0,
        };
        b.push_file(
            0,
            &name("nothing"),
            none,
            NOW - DAY,
            NodeFlags::empty(),
            None,
        );
        b.build()
    }

    #[gpui::test]
    fn empty_folders_say_what_was_left_out(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(with_empty_ones);
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        click("view-empty-folders", &fake, cx);
        assert_eq!(names(&view, cx), ["free"]);
        let left_out = page(&view, cx, |f, _| f.shown.as_ref().unwrap().found.left_out);
        let about = strings::about_found(What::EmptyFolders, Age::Any, 0, left_out);
        assert_eq!(
            about.last().unwrap(),
            "2 more are Protected Paths, and are left out."
        );
        click("find-about", &fake, cx);
        assert!(cx.debug_bounds("find-about-text").is_some());
        cx.simulate_keystrokes("escape");
        click("view-empty-files", &fake, cx);
        assert_eq!(names(&view, cx), ["nothing"]);
    }

    #[gpui::test]
    fn empty_files_can_take_space(cx: &mut TestAppContext) {
        fn with_streams(root: &str) -> Tree {
            let name = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
            let mut b = TreeBuilder::new(0, &name(root.trim_end_matches('\\')));
            for (file, allocated) in [("nothing", 0), ("streams", 5 << 30)] {
                let sizes = Sizes {
                    allocated,
                    logical: 0,
                };
                b.push_file(0, &name(file), sizes, NOW, NodeFlags::empty(), None);
            }
            b.build()
        }
        for (tree, has_sizes) in [
            (with_streams as fn(&str) -> Tree, true),
            (with_empty_ones, false),
        ] {
            let fake = Fake::with(&[C]);
            fake.set_tree(tree);
            let (view, mut cx) = open_find(&fake, cx);
            let cx = &mut cx;
            click("view-empty-files", &fake, cx);
            assert_eq!(names(&view, cx)[0], "nothing");
            assert_eq!(cx.debug_bounds("entry-0-2").is_some(), has_sizes);
        }
    }

    #[gpui::test]
    fn without_protection_no_folder_is_listed(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(with_empty_ones);
        fake.fail("setup");
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        click("view-empty-folders", &fake, cx);
        assert!(names(&view, cx).is_empty());
        click("find-again", &fake, cx);
        assert!(typing(&view, cx));
    }

    #[gpui::test]
    fn nothing_found_says_why(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        typed("stuff", &fake, cx);
        assert!(names(&view, cx).is_empty());
        assert!(cx.debug_bounds("find-nothing").is_some());
        // It is a folder, and only files were looked at.
        click("find-reset", &fake, cx);
        assert_eq!(names(&view, cx), ["stuff"]);
        assert!(typing(&view, cx));
        cx.simulate_keystrokes("ctrl-f");
        typed(r"stuff\mine", &fake, cx);
        assert!(names(&view, cx).is_empty());
        assert!(cx.debug_bounds("find-reset").is_none());
        let why = strings::why_nothing(What::FilesAndFolders, r"stuff\mine", false);
        assert_eq!(why.len(), 2);
        assert!(why[1].contains("Only names"));
    }

    #[gpui::test]
    fn where_is_the_folder_shown_in_files(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        let places = |cx: &VisualTestContext| {
            let places = page(&view, cx, |f, cx| {
                places(&f.page, &f.scanned.result.tree, f.under, cx)
            });
            places.into_iter().map(|p| p.1).collect::<Vec<_>>()
        };
        assert_eq!(
            places(cx),
            [strings::WHOLE_VOLUME, strings::HOW_TO_CHOOSE_FOLDER]
        );
        let stuff = find(&view, "stuff", cx);
        view.update(cx, |v, cx| v.enter(stuff, cx));
        assert_eq!(places(cx), [strings::WHOLE_VOLUME, "stuff"]);
        click("find-where", &fake, cx);
        cx.simulate_keystrokes("down down enter");
        done(&fake, cx);
        assert_eq!(names(&view, cx), ["two", "one"]);
        // Another folder there changes nothing here, but can be chosen.
        let users = find(&view, "Users", cx);
        view.update(cx, |v, cx| v.enter(users, cx));
        assert_eq!(places(cx), [strings::WHOLE_VOLUME, "stuff", "Users"]);
        assert_eq!(names(&view, cx), ["two", "one"]);
    }

    #[gpui::test]
    fn scan_again_repeats_the_search(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        typed("one", &fake, cx);
        let session = view.read_with(cx, |v, _| v.session().clone());
        let old = view.read_with(cx, |v, _| Arc::downgrade(v.scanned()));
        drop(view);
        session.update(cx, |s, cx| s.scan(C, cx));
        done(&fake, cx);
        cx.run_until_parked();
        assert!(old.upgrade().is_none());
        cx.simulate_keystrokes("ctrl-f");
        done(&fake, cx);
        session.read_with(cx, |s, _| {
            let searched = s.searched(C).expect("a search");
            assert_eq!(
                searched.wanted,
                Wanted {
                    text: "one".into(),
                    ..View::Largest.wanted()
                }
            );
            assert_eq!(searched.results.as_ref().expect("results").found.count, 1);
        });
    }

    #[gpui::test]
    fn after_a_cleanup_nothing_can_be_added(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.update(cx, |s, cx| s.make_out_of_date(C, cx));
        cx.simulate_keystrokes("enter");
        done(&fake, cx);
        assert_eq!(names(&view, cx).len(), 9);
        cx.simulate_keystrokes("delete");
        view.read_with(cx, |v, cx| {
            assert_eq!(v.session().read(cx).chosen_count(C), 0);
            assert_eq!(v.notice().unwrap(), strings::SCAN_TO_CLEAN_MORE);
        });
        // It was about that entry.
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert!(v.notice().is_none()));
    }

    #[gpui::test]
    fn reachable_by_keyboard(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        // From the field over five lists, five menus and two buttons.
        let mut steps = 0;
        while !in_list(&view, cx) {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            steps += 1;
            assert!(steps < 17, "never in the list");
        }
        assert!(steps >= 11, "{steps}");
        while !typing(&view, cx) {
            cx.update(|window, cx| window.focus_prev(cx));
            cx.run_until_parked();
            steps -= 1;
            assert!(steps > -3, "never back");
        }
        // The lists come after the field.
        for _ in 0..5 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
        }
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        done(&fake, cx);
        assert_eq!(page(&view, cx, |f, _| f.active()), Some(View::EmptyFolders));
    }

    #[gpui::test]
    fn fits_in_the_smallest_window(cx: &mut TestAppContext) {
        let fake = cleanable_fake();
        let (view, mut cx) = open_find(&fake, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("enter delete");
        for (width, height) in [(720., 480.), (960., 600.), (1360., 860.), (2560., 1400.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.run_until_parked();
            cx.run_until_parked();
            let table = cx.debug_bounds("table").expect("no table");
            // The heading and at least three rows.
            let page = cx.debug_bounds("find").expect("no page");
            assert!(table.size.height >= px(120.), "{width}: {table:?}");
            if height >= 620. {
                let line = cx.debug_bounds("entry-line").expect("no line");
                assert!(line.bottom() <= page.bottom() + px(1.), "{width}: {line:?}");
            }
            let folder = cx.debug_bounds("entry-0-folder").expect("no folder");
            let row = cx.debug_bounds("entry-0-0").expect("no name");
            assert!(
                folder.bottom() <= row.bottom(),
                "{width}: {folder:?} {row:?}"
            );
            let size = cx.debug_bounds("entry-0-2").expect("no size");
            assert!(size.right() <= table.right(), "{width}: {size:?} {table:?}");
            let date = cx.debug_bounds("entry-0-1").expect("no date");
            assert!(date.right() <= table.right(), "{width}: {date:?} {table:?}");
            for part in ["find-text", "find-where", "view-empty-folders"] {
                let part = cx.debug_bounds(part).expect(part);
                assert!(part.right() <= px(width) && part.bottom() <= px(height));
            }
        }
        // The page follows the keyboard, both ways.
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        for (keys, part) in [("ctrl-f", "find-text"), ("enter", "entry-line")] {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let page = cx.debug_bounds("find").expect("no page");
            let part = cx.debug_bounds(part).expect(part);
            assert!(part.top() >= page.top() - px(1.), "{part:?} {page:?}");
            assert!(part.bottom() <= page.bottom() + px(1.), "{part:?} {page:?}");
        }
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Find));
    }
}

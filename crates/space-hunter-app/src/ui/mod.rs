//! What is drawn. No file access and no Windows calls in here.

mod cleanup;
mod columns;
mod details;
mod duplicates;
mod entries;
mod export;
mod find;
mod growth;
pub mod icons;
mod overview;
mod palette;
mod parts;
mod revert;
mod review;
mod ring;
mod run;
mod settings;
mod sidebar;
mod start;
pub mod theme;
mod tree_table;
mod treemap;
mod types;
mod unaccounted;
mod update;
mod volume;

use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, FontWeight, MouseButton, Pixels, Role,
    ScrollHandle, SharedString, Window, div, img, px,
};
use gpui_component::live_region::LiveRegion;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable, TitleBar};

use crate::session::{Session, SessionEvent, VolumeState};
use crate::strings;
use volume::{Place, VolumeView};

use export::ExportView;
use parts::{button, card, keys, notice, text};
use review::RunView;
use settings::SettingsView;
use sidebar::{Goal, Page};

/// The keys. Call it after `gpui_component::init`.
pub fn init(cx: &mut App) {
    volume::init(cx);
    palette::init(cx);
}

/// How high the title bar is.
const BAR: Pixels = px(52.);
/// What is free beside a page, to the left and to the right.
const LEFT: Pixels = px(4.);
const RIGHT: Pixels = px(16.);

/// How much of the width of the window is not for the page.
fn beside_page(window: &Window) -> Pixels {
    sidebar::width(window) + LEFT + RIGHT
}

/// Everything in the window.
pub struct Shell {
    session: Entity<Session>,
    page: Page,
    /// The pages before this one, the last one at the end.
    before: Vec<Page>,
    /// The page of each scanned Volume that was opened, by its root. It
    /// keeps its place as long as the Scan is kept.
    views: HashMap<String, Entity<VolumeView>>,
    /// Has the keyboard when nothing on the page does.
    focus: FocusHandle,
    /// Of the lines of the sidebar.
    side: Vec<(Goal, FocusHandle)>,
    side_scroll: ScrollHandle,
    /// In place of the page while the session has a stage.
    run: Entity<RunView>,
    on_stage: bool,
    /// Of the page with all Volumes.
    scroll: ScrollHandle,
    /// As long as its page is open.
    settings: Option<Entity<SettingsView>>,
    /// The Volumes that were being scanned a moment ago.
    scanning: Vec<String>,
    /// What a screen reader says when a Scan has ended.
    announced: SharedString,
    /// What it said last about an update.
    update_said: SharedString,
    /// The Volume whose Scan was started on the page with all Volumes.
    scan_from_list: Option<String>,
    /// The list behind Ctrl+K, while it is open.
    palette: Option<palette::Open>,
}

impl Shell {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_in(&session, window, |this, session, window, cx| {
            this.announce_scans(cx);
            this.announce_update(cx);
            // Its drive is gone.
            let session = session.read(cx);
            let gone = |page: &Page| match page {
                Page::Volume(root) => {
                    session.volume(root).is_none() && session.scan_first() != Some(root.as_str())
                }
                Page::Volumes | Page::Settings => false,
            };
            this.before.retain(|page| !gone(page));
            if gone(&this.page) {
                this.page = Page::Volumes;
                // What had the keyboard is gone too, and no key would work.
                match &mut this.palette {
                    Some(palette) => palette.forget_focus(),
                    None => this.focus.focus(window, cx),
                }
            }
            this.update_views(window, cx);
            if this.dialog(cx).is_some() && this.palette.take().is_some() {
                // One of them is enough.
                this.focus_page(window, cx);
            }
            let on_stage = this.session.read(cx).stage().is_some();
            if this.on_stage
                && !on_stage
                && let Some(view) = this.view()
            {
                view.update(cx, |v, cx| v.focus(window, cx));
            }
            this.on_stage = on_stage;
            if on_stage {
                this.close_palette(window, cx);
            }
            cx.notify();
        })
        .detach();
        let closing = session.clone();
        window.on_window_should_close(cx, move |_, cx| closing.update(cx, |s, cx| s.may_close(cx)));
        cx.subscribe_in(&session, window, |_, _, event, window, cx| match event {
            SessionEvent::Restarted | SessionEvent::Close => cx.quit(),
            SessionEvent::Theme(setting) => {
                let look = theme::current(cx);
                if look.setting != *setting {
                    let setting = *setting;
                    theme::apply(theme::Look { setting, ..look }, window.appearance(), cx);
                }
            }
        })
        .detach();
        // What had the keyboard is not drawn any more, and no key would work.
        cx.on_focus_lost(window, Self::focus_page).detach();
        // A stick may have been plugged in while the user was elsewhere.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                // Windows says nothing about a new contrast theme, but nobody
                // can choose one in this window.
                let (look, windows) = (theme::current(cx), this.session.read(cx).appearance());
                if look.windows != windows {
                    theme::apply(theme::Look { windows, ..look }, window.appearance(), cx);
                }
                this.session.update(cx, |s, cx| s.list_volumes(cx));
                if let Some(view) = this.view() {
                    view.update(cx, |v, cx| v.refresh(cx));
                }
            }
        })
        .detach();
        let page = match session.read(cx).scan_first() {
            Some(root) => Page::Volume(root.into()),
            None => Page::Volumes,
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let run = cx.new(|cx| RunView::new(session.clone(), window, cx));
        Shell {
            session,
            page,
            before: Vec::new(),
            views: HashMap::new(),
            focus,
            side: Vec::new(),
            side_scroll: ScrollHandle::new(),
            run,
            on_stage: false,
            scroll: ScrollHandle::new(),
            settings: None,
            scanning: Vec::new(),
            announced: SharedString::default(),
            update_said: SharedString::default(),
            scan_from_list: None,
            palette: None,
        }
    }

    /// The root of the Volume that is shown.
    fn shown(&self) -> Option<&str> {
        match &self.page {
            Page::Volume(root) => Some(root),
            Page::Volumes | Page::Settings => None,
        }
    }

    /// The Volume that is shown, once it is scanned.
    fn view(&self) -> Option<&Entity<VolumeView>> {
        self.views.get(self.shown()?)
    }

    /// The dialog that lies over the page and takes all keys and clicks. Not
    /// while something is being cleaned.
    fn dialog(&self, cx: &App) -> Option<Entity<ExportView>> {
        let view = self.view()?.read(cx);
        let open = view.place() == Place::Export && self.session.read(cx).stage().is_none();
        open.then(|| view.export().clone())
    }

    /// The page has the keyboard, with its own keys. While something is being
    /// cleaned it isn't there.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_stage = self.session.read(cx).stage().is_some();
        match self.view().filter(|_| !on_stage).cloned() {
            Some(view) => view.update(cx, |v, cx| v.focus(window, cx)),
            None => self.focus.focus(window, cx),
        }
    }

    /// Keeps `views` in step with the Scans.
    fn update_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        // They hold the Tree, which a new Scan needs the memory of.
        self.views.retain(|root, view| {
            matches!(session.state(root), VolumeState::Ready(s) if view.read(cx).is_of(&s))
        });
        let Some(root) = self.shown() else { return };
        if self.views.contains_key(root) {
            return;
        }
        if let VolumeState::Ready(scanned) = session.state(root) {
            let (root, session) = (root.to_string(), self.session.clone());
            let view = cx.new(|cx| VolumeView::new(session, scanned, window, cx));
            self.views.insert(root, view);
        }
    }

    /// Asks before a restart that would lose what is chosen.
    fn restart_question(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.session.read(cx).restart_question()?;
        let answer = |yes| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                this.session.update(cx, |s, cx| s.answer_restart(yes, cx));
            })
        };
        let (yes, no) = (answer(true), answer(false));
        Some(
            card(cx)
                .flex_none()
                .flex()
                .items_center()
                .gap_3()
                .mx(RIGHT)
                .mb_3()
                .px_4()
                .py_2()
                .child(text("restart-question", strings::RESTART_LOSES_PLAN).flex_1())
                .child(button("restart-no", strings::STAY).on_click(no))
                .child(button("restart-yes", strings::RESTART_ANYWAY).on_click(yes)),
        )
    }

    /// Why the restart didn't work. It can be asked for from every page, so it
    /// stays until it is closed. Nothing gets in the way of a cleanup: there it
    /// waits.
    fn restart_error(&self, cx: &mut Context<Self>) -> Option<Div> {
        let session = self.session.read(cx);
        if session.stage().is_some() {
            return None;
        }
        let why = session.restart_error()?.to_string();
        let close = cx.listener(|this, _, window, cx| {
            this.session.update(cx, |s, cx| s.close_restart_error(cx));
            this.focus_page(window, cx);
        });
        let error = notice("restart-error", IconName::TriangleAlert, why, cx);
        let close = button("restart-error-close", strings::CLOSE)
            .small()
            .on_click(close);
        Some(error.child(close).mx(RIGHT).mb_3())
    }

    /// Has the way to everything, but not while something is being cleaned.
    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> TitleBar {
        let narrow = sidebar::is_narrow(window);
        let icon = img(icons::APP_ICON).size(px(26.)).flex_none();
        let brand = div()
            .flex_none()
            .w(sidebar::width(window) + LEFT)
            .flex()
            .items_center()
            .gap_3()
            .pl(px(if narrow { 19. } else { 24. }))
            .text_size(theme::PART)
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon)
            .when(!narrow, |brand| brand.child(strings::APP_NAME));
        let on_stage = self.session.read(cx).stage().is_some();
        let rights = self.rights(cx).filter(|_| !on_stage);
        // Behind a dialog there is nothing to press, but the window can still
        // be moved and closed.
        let covered = self.dialog(cx).is_some();
        let cover = || covered.then(|| div().absolute().inset_0().occlude());
        let field = (!on_stage).then(|| self.go_to_field(narrow, cx));
        let field = field.map(|field| div().relative().child(field).children(cover()));
        let bar = div()
            .flex()
            .items_center()
            .child(brand)
            .children(field)
            .children(rights.map(|chip| {
                let chip = div().relative().occlude().ml_3().child(chip);
                chip.children(cover())
            }));
        // Its own background would be a shade of grey over ours.
        TitleBar::new()
            .bg(gpui::transparent_black())
            .h(BAR)
            .pl_0()
            .child(bar)
    }

    /// The window is still moved by all that is around it.
    fn go_to_field(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, ring) = (theme.muted_foreground, theme.ring);
        let hovered = theme::tint(theme.foreground, 0.05, cx);
        div()
            .id("go-to")
            .debug_selector(|| "go-to".into())
            .role(Role::Button)
            .aria_label(strings::GO_TO)
            .aria_description(strings::GO_TO_KEYS)
            .occlude()
            .tab_index(0)
            .w(px(if narrow { 262. } else { 300. }))
            .h(px(34.))
            .pl_3()
            .pr_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.input)
            .bg(theme.background)
            .text_size(theme::NOTE)
            .text_color(muted)
            .hover(|s| s.bg(hovered))
            .focus_visible(|s| s.border_color(ring))
            .child(Icon::new(IconName::Search).small())
            .child(div().flex_1().min_w_0().truncate().child(strings::GO_TO))
            .child(keys(strings::GO_TO_KEYS, cx))
            // The title bar would take the press for the start of a move.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)))
    }

    /// Shows another page.
    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        let old = self.page.clone();
        self.show(page, window, cx);
        self.before.retain(|page| *page != old);
        self.before.push(old);
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It has a way back of its own, inside the Volume.
        if let Some(view) = self.view().cloned()
            && !Place::ALL.contains(&view.read(cx).place())
        {
            view.update(cx, |v, cx| v.go_back(window, cx));
            return;
        }
        if let Some(page) = self.before.pop() {
            self.show(page, window, cx);
        }
    }

    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.view() {
            view.update(cx, |v, cx| v.hide(cx));
        }
        self.settings = (page == Page::Settings).then(|| {
            let session = self.session.clone();
            cx.new(|cx| SettingsView::new(session, cx))
        });
        self.page = page;
        self.update_views(window, cx);
        match self.view() {
            Some(view) => view.clone().update(cx, |v, cx| {
                v.focus(window, cx);
                v.refresh(cx);
            }),
            None => self.focus.focus(window, cx),
        }
        if let Some(settings) = self.settings.clone()
            && self.session.read(cx).has_update()
        {
            // It is what the mark in the sidebar is about.
            settings.update(cx, |v, cx| v.show_updates(window, cx));
        }
        cx.notify();
    }
}

/// For a page that is one card, or has none of its own yet. Others lie on the
/// ground, and keep `LEFT` and `RIGHT` themselves.
fn in_a_card(page: impl IntoElement, cx: &App) -> AnyElement {
    let card = card(cx).size_full().flex().flex_col().overflow_hidden();
    div()
        .size_full()
        .pl(LEFT)
        .pr(RIGHT)
        .pb_4()
        .child(card.child(page))
        .into_any_element()
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match (self.session.read(cx).stage(), &self.page, &self.settings) {
            (Some(_), ..) => self.run.clone().into_any_element(),
            (None, Page::Volume(root), _) => self.volume_page(&root.clone(), window, cx),
            (None, Page::Settings, Some(settings)) => settings.clone().into_any_element(),
            (None, Page::Volumes | Page::Settings, _) => self.start_page(window, cx),
        };
        let sidebar = self.sidebar(window, cx);
        let palette = self.palette(cx).map(|palette| {
            // The buttons of the title bar still work: what darkens them
            // takes no clicks.
            let dark = theme::tint(gpui::black(), 0.4, cx);
            div()
                .absolute()
                .inset_0()
                .pt(BAR)
                .bg(dark)
                .child(div().relative().size_full().child(palette))
        });
        let dialog = self.dialog(cx).map(|dialog| {
            div()
                .absolute()
                .inset_0()
                .bg(theme::tint(gpui::black(), 0.4, cx))
                .pt(BAR)
                .child(dialog)
        });
        div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::shell_key))
            .flex()
            .flex_col()
            .bg(theme::ground(cx))
            .text_color(cx.theme().foreground)
            .text_size(theme::BODY)
            .child(self.title_bar(window, cx))
            .children(self.restart_question(cx))
            .children(self.restart_error(cx))
            .child(
                LiveRegion::new("announced", self.announced.clone())
                    .absolute()
                    .size_0()
                    .overflow_hidden(),
            )
            .child(
                div().flex_1().min_h_0().flex().child(sidebar).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(page),
                ),
            )
            .children(dialog)
            .children(palette)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use space_hunter_core::system::Relaunch;

    use super::volume::Place;
    use super::*;
    use crate::session::VolumeState;
    use crate::session::testing::{Fake, is_queued, is_ready, is_scanning, no_answer};

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn restart_names_the_open_volume(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let fake = Fake::with(&["C:\\"]);
        fake.answer_restart(Ok(Relaunch::Declined));
        let session = cx.update(|cx| fake.session_for(Some("C:\\"), cx));
        let s = session.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
        cx.run_until_parked();
        // Open from the start, before its drive is even listed.
        shell.read_with(cx, |s, _| assert_eq!(s.shown(), Some("C:\\")));
        fake.run_jobs(cx);
        shell.read_with(cx, |s, _| assert_eq!(s.shown(), Some("C:\\")));
        click("rights", cx);
        click("restart", cx);
        fake.run_jobs(cx);
        click("all-volumes", cx);
        click("restart", cx);
        fake.run_jobs(cx);
        assert_eq!(fake.restarts(), [vec!["--scan", "C:\\"], vec![]]);
    }

    /// All of it is inside the window; or at least between its sides, where
    /// the page scrolls.
    fn fits(what: &[&'static str], scrolls: bool, cx: &mut VisualTestContext) {
        for width in [720., 820., 960., 1240., 1920.] {
            cx.simulate_resize(gpui::size(px(width), px(480.)));
            cx.run_until_parked();
            for what in what {
                let b = cx.debug_bounds(what);
                let b = b.unwrap_or_else(|| panic!("no {what} at {width}"));
                assert!(
                    b.left() >= px(0.) && b.right() <= px(width),
                    "{what} at {width}: {b:?}"
                );
                let inside = b.top() >= px(0.) && b.bottom() <= px(480.);
                assert!(scrolls || inside, "{what} at {width}: {b:?}");
                assert!(
                    b.size.width > px(0.) && b.size.height > px(0.),
                    "{what} at {width}"
                );
            }
        }
    }

    #[gpui::test]
    fn each_page_fits_from_720_by_480(cx: &mut TestAppContext) {
        use super::review::tests::{INSTALLERS, NPM, c, stand};
        let fake = c();
        fake.add(crate::session::testing::no_answer("Z:\\"));
        let (s, cx) = stand(fake, &[INSTALLERS, NPM], cx);
        fits(
            &["select-safe", "table", "figure", "review", "again-C:\\"],
            false,
            cx,
        );
        s.session.update(cx, |session, cx| {
            let gone = &space_hunter_core::cleanup::Source::Category(INSTALLERS.into());
            session.choose(&s.scanned, |b| b.set_finding(gone, true), cx);
        });
        s.fake.run_jobs(cx);
        s.click("review", cx);
        fits(&["figure", "review-cancel", "run"], false, cx);
        fits(&["review-take-out-0", "review-take-out-1"], true, cx);
        s.start(cx);
        fits(&["run-stop"], false, cx);
        s.fake.run_jobs(cx);
        fits(
            &[
                "figure",
                "report-all",
                "report-close",
                "report-scan",
                "open-log",
            ],
            false,
            cx,
        );
        s.click("report-close", cx);
        let view = s.shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        view.update_in(cx, |v, window, cx| {
            v.set_place(volume::Place::Overview, window, cx);
        });
        fits(&["place-overview", "freeable", "again-C:\\"], false, cx);
        let lists = ["bar-0", "place-0", "grew", "all-files", "all-changes"];
        fits(&lists, true, cx);
        view.update_in(cx, |v, window, cx| {
            v.set_place(volume::Place::Files, window, cx);
        });
        for by_kind in [false, true] {
            view.update_in(cx, |v, window, cx| v.set_by_kind(by_kind, window, cx));
            s.fake.run_jobs(cx);
            fits(&["details-toggle", "kind-switch", "again-C:\\"], false, cx);
            for (width, height, there) in
                [(720., 480., false), (720., 620., true), (820., 480., true)]
            {
                cx.simulate_resize(gpui::size(px(width), px(height)));
                cx.run_until_parked();
                let map = cx.debug_bounds("treemap");
                assert_eq!(map.is_some(), there, "{width}");
                assert!(
                    map.is_none_or(|b| b.bottom() <= px(height)),
                    "{width}: {map:?}"
                );
            }
        }
        // In the place of the treemap, if it is narrow.
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        click("details-toggle", cx);
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        for what in ["details", "details-toggle"] {
            let b = cx.debug_bounds(what).expect(what);
            assert!(
                b.right() <= px(720.) && b.bottom() <= px(480.),
                "{what}: {b:?}"
            );
        }
        click("all-volumes", cx);
        fits(&["all-volumes", "settings"], false, cx);
        fits(&["open-C:\\", "again-C:\\", "restart"], true, cx);
        s.click("settings", cx);
        let parts = [
            "part-general",
            "part-protection",
            "part-snapshots",
            "part-updates",
            "part-about",
        ];
        fits(&parts, false, cx);
        fits(&["config-load", "copy-log", "copy-reverts"], true, cx);
        for (part, all) in [
            ("part-protection", &["protected", "config-load"][..]),
            (
                "part-snapshots",
                &["copy-snapshot-folder", "delete-snapshots"],
            ),
            ("part-updates", &["update-check"]),
            ("part-about", &["copy-releases", "licenses"]),
        ] {
            s.click(part, cx);
            fits(all, true, cx);
        }
    }

    #[gpui::test]
    fn change_is_seen_when_the_window_comes_back(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let fake = Fake::with(&["C:\\"]);
        let session = fake.session(cx);
        let (_, cx) = cx.add_window_view(|window, cx| Shell::new(session, window, cx));
        cx.run_until_parked();
        cx.deactivate_window();
        let contrast = space_hunter_core::system::SystemColours {
            window_text: [255; 3],
            ..Default::default()
        };
        fake.set_appearance(space_hunter_core::system::Appearance {
            contrast: Some(contrast),
            still: true,
        });
        cx.update(|_, cx| assert_eq!(theme::current(cx).windows.contrast, None));
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(theme::current(cx).windows.contrast, Some(contrast));
            assert_eq!(cx.theme().background, theme::colour([0; 3]));
            assert!(cx.reduce_motion());
        });
    }

    #[gpui::test]
    fn no_restart_when_elevated(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let fake = Fake::with(&["C:\\"]);
        fake.run_as(true, false);
        let session = fake.session(cx);
        let (_, cx) = cx.add_window_view(|window, cx| Shell::new(session, window, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("restart").is_none());
        assert!(cx.debug_bounds("rights").is_none());
        assert!(cx.debug_bounds("other-account").is_some());
    }

    #[gpui::test]
    fn buttons_do_what_they_say(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        fake.add(no_answer("Z:\\"));
        fake.fail("E:\\");
        let session = fake.session(cx);
        let s = session.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
        fake.run_jobs(cx);

        click("scan-C:\\", cx);
        session.read_with(cx, |s, _| assert!(is_scanning(s, "C:\\")));
        // The Scan's own page came up.
        click("all-volumes", cx);
        click("scan-all", cx);
        session.read_with(cx, |s, _| assert!(is_queued(s, "D:\\")));
        click("cancel-D:\\", cx);
        session.read_with(cx, |s, _| assert!(!is_queued(s, "D:\\")));
        click("cancel-all", cx);
        session.read_with(cx, |s, _| assert_eq!(s.busy_count(), 0));
        click("scan-all", cx);
        fake.run_jobs(cx);
        session.read_with(cx, |s, _| {
            assert!(is_ready(s, "C:\\") && is_ready(s, "D:\\"));
            assert!(matches!(s.state("E:\\"), VolumeState::Failed(_)));
        });

        click("open-D:\\", cx);
        shell.read_with(cx, |s, _| assert_eq!(s.shown(), Some("D:\\")));
        click("again-D:\\", cx);
        fake.run_jobs(cx);
        click("all-volumes", cx);
        shell.read_with(cx, |s, _| assert_eq!(s.page, Page::Volumes));

        // The drive goes away while it is open.
        click("open-D:\\", cx);
        fake.remove("D:\\");
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        shell.read_with(cx, |s, _| assert_eq!(s.page, Page::Volumes));
    }

    fn shell<'a>(
        fake: &Fake,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Session>, Entity<Shell>, &'a mut VisualTestContext) {
        cx.update(gpui_component::init);
        cx.update(super::init);
        let session = fake.session(cx);
        let s = session.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
        fake.run_jobs(cx);
        (session, shell, cx)
    }

    fn page(shell: &Entity<Shell>, cx: &VisualTestContext) -> Page {
        shell.read_with(cx, |s, _| s.page.clone())
    }

    fn at(root: &str) -> Page {
        Page::Volume(root.into())
    }

    #[gpui::test]
    fn sidebar_opens_but_does_not_scan(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        fake.add(no_answer("Z:\\"));
        let (session, shell, cx) = shell(&fake, cx);
        click("side-D:\\", cx);
        assert_eq!(page(&shell, cx), at("D:\\"));
        session.read_with(cx, |s, _| {
            assert_eq!(s.busy_count(), 0);
            assert!(matches!(s.state("D:\\"), VolumeState::Idle));
        });
        // It has nothing to show.
        click("side-Z:\\", cx);
        assert_eq!(page(&shell, cx), at("D:\\"));
        click("settings", cx);
        assert_eq!(page(&shell, cx), Page::Settings);
        click("all-volumes", cx);
        assert_eq!(page(&shell, cx), Page::Volumes);
    }

    #[gpui::test]
    fn volume_keeps_its_place(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, shell, cx) = shell(&fake, cx);
        click("scan-all", cx);
        fake.run_jobs(cx);
        let view = |shell: &Entity<Shell>, cx: &VisualTestContext| {
            shell.read_with(cx, |s, _| s.view().cloned().expect("no page"))
        };
        click("side-C:\\", cx);
        let first = view(&shell, cx);
        click("place-files", cx);
        // Into the folder, and down to its second entry.
        cx.simulate_keystrokes("enter down");
        let place = first.read_with(cx, |v, _| v.selection());
        first.update_in(cx, |v, window, cx| {
            v.set_by_kind(true, window, cx);
        });
        click("side-D:\\", cx);
        // This is for the Volume that is shown, and only for that one.
        cx.simulate_keystrokes("down");
        assert_eq!(
            view(&shell, cx).read_with(cx, |v, _| v.root().to_string()),
            "D:\\"
        );
        assert_eq!(first.read_with(cx, |v, _| v.selection()), place);
        click("side-C:\\", cx);
        assert_eq!(view(&shell, cx), first);
        first.read_with(cx, |v, _| {
            assert_eq!(v.selection(), place);
            assert!(v.by_kind());
        });
    }

    #[gpui::test]
    fn actions_go_to_the_volume_that_is_shown(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, _, cx) = shell(&fake, cx);
        click("scan-all", cx);
        fake.run_jobs(cx);
        for root in ["side-C:\\", "side-D:\\"] {
            click(root, cx);
            click("place-files", cx);
        }
        cx.simulate_keystrokes("delete");
        fake.run_jobs(cx);
        let count = |root: &str| session.read_with(&*cx, |s, _| s.chosen_count(root));
        assert_eq!((count("C:\\"), count("D:\\")), (0, 1));
    }

    #[gpui::test]
    fn a_new_scan_lets_go_of_the_kept_page(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, shell, cx) = shell(&fake, cx);
        // In sight or not, and with everything drawn that holds the Tree.
        for leave in [false, true] {
            session.update(cx, |s, cx| s.scan_all(cx));
            fake.run_jobs(cx);
            click("side-C:\\", cx);
            let view = shell.read_with(cx, |s, _| s.view().cloned().unwrap());
            view.update_in(cx, |v, window, cx| v.set_by_kind(true, window, cx));
            fake.run_jobs(cx);
            for place in volume::Place::ALL.into_iter().rev() {
                view.update_in(cx, |v, window, cx| v.set_place(place, window, cx));
                fake.run_jobs(cx);
            }
            view.update_in(cx, |v, window, cx| v.set_by_kind(false, window, cx));
            fake.run_jobs(cx);
            let old = view.read_with(cx, |v, _| std::sync::Arc::downgrade(v.scanned()));
            drop(view);
            if leave {
                click("side-D:\\", cx);
                fake.run_jobs(cx);
            }
            session.update(cx, |s, cx| s.scan("C:\\", cx));
            cx.run_until_parked();
            assert!(old.upgrade().is_none(), "leave: {leave}");
            fake.run_jobs(cx);
            click("all-volumes", cx);
        }
    }

    #[gpui::test]
    fn sidebar_works_with_the_keyboard(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, shell, cx) = shell(&fake, cx);
        cx.simulate_keystrokes("ctrl-3");
        assert_eq!(page(&shell, cx), at("D:\\"));
        cx.simulate_keystrokes("ctrl-2");
        assert_eq!(page(&shell, cx), at("C:\\"));
        cx.simulate_keystrokes("ctrl-9");
        assert_eq!(page(&shell, cx), at("C:\\"));
        cx.simulate_keystrokes("alt-left");
        assert_eq!(page(&shell, cx), at("D:\\"));
        cx.simulate_keystrokes("alt-left alt-left");
        assert_eq!(page(&shell, cx), Page::Volumes);

        let focus = |page: &Page, cx: &mut VisualTestContext| {
            shell.update_in(cx, |s, window, cx| {
                let goal = Goal::Page(page.clone());
                let handle = s.side.iter().find(|(g, _)| *g == goal).unwrap().1.clone();
                handle.focus(window, cx);
            });
        };
        let focused = |cx: &mut VisualTestContext| {
            shell.update_in(cx, |s, window, _| {
                let line = s.side.iter().find(|(_, h)| h.is_focused(window));
                line.map(|(goal, _)| goal.clone())
            })
        };
        focus(&Page::Volumes, cx);
        cx.simulate_keystrokes("up down down");
        assert_eq!(focused(cx), Some(Goal::Page(at("D:\\"))));
        cx.simulate_keystrokes("down down");
        assert_eq!(focused(cx), Some(Goal::Page(Page::Settings)));
    }

    fn place(shell: &Entity<Shell>, cx: &VisualTestContext) -> Place {
        shell.read_with(cx, |s, cx| s.view().expect("no page").read(cx).place())
    }

    #[gpui::test]
    fn destinations_belong_to_the_open_volume(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, shell, cx) = shell(&fake, cx);
        click("scan-all", cx);
        fake.run_jobs(cx);
        assert!(cx.debug_bounds("place-files").is_none());
        click("side-C:\\", cx);
        click("place-cleanup", cx);
        fake.run_jobs(cx);
        assert_eq!(
            (page(&shell, cx), place(&shell, cx)),
            (at("C:\\"), Place::Cleanup)
        );
        // They are below their Volume, and above the next one.
        let top = |id, cx: &mut VisualTestContext| cx.debug_bounds(id).expect(id).top();
        let order = [
            "side-C:\\",
            "place-overview",
            "place-files",
            "place-find",
            "place-growth",
            "place-duplicates",
            "place-cleanup",
            "side-D:\\",
        ];
        let tops: Vec<_> = order.map(|id| top(id, cx)).into();
        assert!(tops.is_sorted(), "{tops:?}");
        click("side-D:\\", cx);
        assert!(top("place-files", cx) > top("side-D:\\", cx));
        click("place-files", cx);
        cx.simulate_keystrokes("delete");
        fake.run_jobs(cx);
        let count = |root: &str| session.read_with(&*cx, |s, _| s.chosen_count(root));
        assert_eq!((count("C:\\"), count("D:\\")), (0, 1));
    }

    #[gpui::test]
    fn every_volume_keeps_its_destination(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, shell, cx) = shell(&fake, cx);
        click("scan-all", cx);
        fake.run_jobs(cx);
        click("side-C:\\", cx);
        click("place-growth", cx);
        click("side-D:\\", cx);
        assert_eq!(place(&shell, cx), Place::Overview);
        click("side-C:\\", cx);
        assert_eq!(place(&shell, cx), Place::Growth);
    }

    #[gpui::test]
    fn only_a_scanned_volume_unfolds(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (session, _, cx) = shell(&fake, cx);
        click("side-C:\\", cx);
        assert!(cx.debug_bounds("place-files").is_none());
        session.update(cx, |s, cx| s.scan("C:\\", cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("place-files").is_none());
        fake.run_jobs(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("place-files").is_some());
        click("settings", cx);
        assert!(cx.debug_bounds("place-files").is_none());
    }

    #[gpui::test]
    fn ctrl_tab_goes_round(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, shell, cx) = shell(&fake, cx);
        cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(page(&shell, cx), Page::Volumes);
        click("scan-all", cx);
        fake.run_jobs(cx);
        click("side-C:\\", cx);
        for expected in [
            Place::Files,
            Place::Find,
            Place::Growth,
            Place::Duplicates,
            Place::Cleanup,
            Place::Overview,
        ] {
            cx.simulate_keystrokes("ctrl-tab");
            fake.run_jobs(cx);
            assert_eq!(place(&shell, cx), expected);
        }
        cx.simulate_keystrokes("ctrl-shift-tab");
        assert_eq!(place(&shell, cx), Place::Cleanup);
        // The numbers are for Volumes, not for what is between them.
        cx.simulate_keystrokes("ctrl-3");
        assert_eq!(page(&shell, cx), at("D:\\"));
        // Up and down go through everything.
        shell.update_in(cx, |s, window, cx| {
            let goal = Goal::Page(at("D:\\"));
            let handle = s.side.iter().find(|(g, _)| *g == goal).unwrap().1.clone();
            handle.focus(window, cx);
        });
        cx.simulate_keystrokes("down");
        shell.update_in(cx, |s, window, _| {
            let line = s.side.iter().find(|(_, h)| h.is_focused(window)).unwrap();
            assert_eq!(line.0, Goal::Place(Place::Overview));
        });
    }

    #[gpui::test]
    fn twelve_volumes_leave_settings_in_sight(cx: &mut TestAppContext) {
        let roots = [
            "C:\\", "D:\\", "E:\\", "F:\\", "G:\\", "H:\\", "I:\\", "J:\\", "K:\\", "L:\\", "M:\\",
            "N:\\",
        ];
        let fake = Fake::with(&roots);
        let (_, _, cx) = shell(&fake, cx);
        for width in [720., 1360.] {
            cx.simulate_resize(gpui::size(px(width), px(480.)));
            cx.run_until_parked();
            let settings = cx.debug_bounds("settings").expect("no settings");
            assert!(settings.bottom() <= px(480.), "{width}: {settings:?}");
        }
    }

    #[gpui::test]
    fn twenty_volumes_can_all_be_reached(cx: &mut TestAppContext) {
        let roots: Vec<String> = ('C'..='V').map(|letter| format!("{letter}:\\")).collect();
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        let fake = Fake::with(&roots);
        let (_, shell, cx) = shell(&fake, cx);
        for width in [720., 1360.] {
            cx.simulate_resize(gpui::size(px(width), px(480.)));
            click("all-volumes", cx);
            click("side-C:\\", cx);
            let settings = cx.debug_bounds("settings").expect("no settings");
            assert!(settings.bottom() <= px(480.), "{width}: {settings:?}");
            // The last one comes into sight with the focus.
            shell.update_in(cx, |s, window, cx| {
                let goal = Goal::Page(at("V:\\"));
                let line = s.side.iter().find(|(g, _)| *g == goal).unwrap();
                line.1.focus(window, cx);
            });
            cx.simulate_keystrokes("up down");
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let last = cx.debug_bounds("side-V:\\").expect("no line");
            assert!(last.bottom() <= settings.top(), "{width}: {last:?}");
        }
    }

    #[gpui::test]
    fn the_open_volume_has_a_menu_with_all(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        fake.add(no_answer("Z:\\"));
        let (session, shell, cx) = shell(&fake, cx);
        for width in [720., 1360.] {
            cx.simulate_resize(gpui::size(px(width), px(700.)));
            click("all-volumes", cx);
            click("side-C:\\", cx);
            // With the mouse it opens, and Escape closes it.
            click("side-C:\\", cx);
            cx.simulate_keystrokes("escape");
            assert_eq!(page(&shell, cx), at("C:\\"));
            // And with the keyboard alone.
            shell.update_in(cx, |s, window, cx| {
                let goal = Goal::Page(at("C:\\"));
                let card = s.side.iter().find(|(g, _)| *g == goal).unwrap();
                card.1.focus(window, cx);
            });
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            cx.simulate_keystrokes("down down enter");
            cx.run_until_parked();
            assert_eq!(page(&shell, cx), at("D:\\"));
        }
        session.read_with(cx, |s, _| assert_eq!(s.busy_count(), 0));
    }

    #[gpui::test]
    fn a_narrow_sidebar_tells_almost_full_by_a_sign(cx: &mut TestAppContext) {
        let fake = Fake::with(&["D:\\"]);
        let mut full = crate::session::testing::volume("C:\\");
        full.free_bytes = full.total_bytes / 50;
        fake.add(space_hunter_core::volume::VolumeEntry::Ready(full));
        let (_, _, cx) = shell(&fake, cx);
        cx.simulate_resize(gpui::size(px(720.), px(600.)));
        cx.run_until_parked();
        let sign = cx.debug_bounds("almost-full").expect("no sign");
        let line = cx.debug_bounds("side-C:\\").expect("no line");
        assert!(line.contains(&sign.center()), "{sign:?} {line:?}");
    }

    #[gpui::test]
    fn tab_reaches_the_sidebar_and_the_bar(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, shell, cx) = shell(&fake, cx);
        shell.update_in(cx, |s, window, cx| s.start_scan("C:\\", window, cx));
        fake.run_jobs(cx);
        cx.run_until_parked();
        let mut left: Vec<Goal> = shell.read_with(cx, |s, _| {
            let lines = s.side.iter().map(|(goal, _)| goal.clone());
            lines.collect()
        });
        // Two pages, six places of the open one, and two Volumes.
        assert_eq!(left.len(), 10);
        let mut in_page = 0;
        for _ in 0..60 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            shell.update_in(cx, |s, window, cx| {
                left.retain(|goal| {
                    let line = s.side.iter().find(|(g, _)| g == goal).unwrap();
                    !line.1.is_focused(window)
                });
                in_page += usize::from(
                    s.view()
                        .unwrap()
                        .read(cx)
                        .overview()
                        .read(cx)
                        .bar_is_focused(window),
                );
            });
        }
        assert!(left.is_empty(), "{left:?}");
        assert!(in_page > 0, "never on the bar");
    }

    /// The keys only work while something that is drawn has the focus.
    #[gpui::test]
    fn keys_work_when_what_had_the_focus_is_gone(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, shell, cx) = shell(&fake, cx);
        cx.run_until_parked();
        // Its drive is unplugged.
        shell.update_in(cx, |s, window, cx| {
            let goal = Goal::Page(at("D:\\"));
            let line = s.side.iter().find(|(g, _)| *g == goal).unwrap().1.clone();
            line.focus(window, cx);
        });
        cx.run_until_parked();
        fake.remove("D:\\");
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-2");
        assert_eq!(page(&shell, cx), at("C:\\"));
    }

    /// "Scan all" goes away once it is pressed.
    #[gpui::test]
    fn keys_work_when_what_was_pressed_is_gone(cx: &mut TestAppContext) {
        // Somewhere on the way through the window Tab comes to it.
        for steps in 1..40 {
            let fake = Fake::with(&["C:\\", "D:\\"]);
            let (session, shell, cx) = shell(&fake, cx);
            for _ in 0..steps {
                cx.update(|window, cx| window.focus_next(cx));
                cx.run_until_parked();
            }
            press_enter(cx);
            cx.run_until_parked();
            if session.read_with(cx, |s, _| s.busy_count()) < 2 {
                continue;
            }
            assert!(cx.debug_bounds("scan-all").is_none());
            cx.simulate_keystrokes("ctrl-2");
            assert_eq!(page(&shell, cx), at("C:\\"));
            return;
        }
        panic!("never on the button");
    }

    fn press_enter(cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("enter");
        // A button is pressed when the key goes up again.
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
    }

    /// "Try again" on the Overview goes away once it is pressed.
    #[gpui::test]
    fn keys_of_a_page_work_when_its_button_is_gone(cx: &mut TestAppContext) {
        for steps in 1..60 {
            let fake = Fake::with(&["C:\\"]);
            fake.fail("setup");
            let (_, shell, cx) = shell(&fake, cx);
            click("scan-C:\\", cx);
            fake.run_jobs(cx);
            cx.run_until_parked();
            assert!(cx.debug_bounds("find-again").is_some());
            for _ in 0..steps {
                cx.update(|window, cx| window.focus_next(cx));
                cx.run_until_parked();
            }
            press_enter(cx);
            cx.run_until_parked();
            let view = shell.read_with(cx, |s, _| s.view().cloned());
            let Some(view) = view else { continue };
            let on_overview = view.read_with(cx, |v, _| v.place()) == Place::Overview;
            if !on_overview || cx.debug_bounds("find-again").is_some() {
                continue;
            }
            cx.simulate_keystrokes("ctrl-f");
            view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Find));
            return;
        }
        panic!("never on the button");
    }

    /// The table has the keyboard again.
    #[gpui::test]
    fn closing_the_restart_error_leads_back_to_the_page(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.answer_restart(Err("no"));
        let (session, shell, cx) = shell(&fake, cx);
        click("scan-C:\\", cx);
        fake.run_jobs(cx);
        click("place-files", cx);
        session.update(cx, |s, cx| s.restart_as_admin(None, cx));
        fake.run_jobs(cx);
        click("restart-error-close", cx);
        let view = shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        let before = view.read_with(cx, |v, _| v.selection());
        cx.simulate_keystrokes("down");
        view.read_with(cx, |v, _| assert_ne!(v.selection(), before));
    }

    /// Nothing is known about a Scan that has just begun.
    #[gpui::test]
    fn an_unknown_share_is_no_percentage_in_the_sidebar(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, shell, cx) = shell(&fake, cx);
        shell.update_in(cx, |s, window, cx| s.go(at("C:\\"), window, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("share-side-D:\\").is_some());
        session.update(cx, |s, cx| s.scan("D:\\", cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("side-D:\\").is_some());
        assert!(cx.debug_bounds("share-side-D:\\").is_none());
        fake.run_jobs(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("share-side-D:\\").is_some());
    }

    #[gpui::test]
    fn others_keep_their_order_and_their_keys(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\", "F:\\"]);
        let (_, shell, cx) = shell(&fake, cx);
        for open in ["C:\\", "E:\\", "F:\\"] {
            shell.update_in(cx, |s, window, cx| s.go(at(open), window, cx));
            cx.run_until_parked();
            let order = shell.read_with(cx, |s, cx| s.volumes_in_sidebar(cx));
            let mut expected = vec!["C:\\", "D:\\", "E:\\", "F:\\"];
            expected.retain(|root| *root != open);
            expected.insert(0, open);
            assert_eq!(order, expected);
            cx.simulate_keystrokes("ctrl-3");
            assert_eq!(page(&shell, cx), at("D:\\"));
        }
    }

    #[gpui::test]
    fn a_normal_user_can_restart_with_the_keyboard(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.answer_restart(Err("no"));
        let (_, _, cx) = shell(&fake, cx);
        click("settings", cx);
        assert!(cx.debug_bounds("restart").is_none());
        click("rights", cx);
        assert!(cx.debug_bounds("faster").is_some());
        cx.run_until_parked();
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        fake.run_jobs(cx);
        cx.run_until_parked();
        assert_eq!(fake.restarts().len(), 1);
        // On whatever page it was.
        assert!(cx.debug_bounds("restart-error").is_some());
    }

    #[gpui::test]
    fn gone_drive_leads_to_all_volumes(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, shell, cx) = shell(&fake, cx);
        click("scan-all", cx);
        fake.run_jobs(cx);
        click("side-D:\\", cx);
        click("settings", cx);
        click("side-D:\\", cx);
        fake.remove("D:\\");
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        assert_eq!(page(&shell, cx), Page::Volumes);
        assert!(cx.debug_bounds("side-D:\\").is_none());
        shell.read_with(cx, |s, _| {
            assert!(!s.before.contains(&at("D:\\")));
            assert!(!s.views.contains_key("D:\\"));
        });
    }

    fn remove(root: &str, fake: &Fake, session: &Entity<Session>, cx: &mut VisualTestContext) {
        fake.remove(root);
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_menu_never_opens_a_drive_that_is_gone(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, shell, cx) = shell(&fake, cx);
        for there in [true, false] {
            click("all-volumes", cx);
            click("side-C:\\", cx);
            shell.update_in(cx, |s, window, cx| {
                let goal = Goal::Page(at("C:\\"));
                let card = s.side.iter().find(|(g, _)| *g == goal).unwrap();
                card.1.focus(window, cx);
            });
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            if !there {
                remove("D:\\", &fake, &session, cx);
            }
            cx.simulate_keystrokes("down down enter");
            cx.run_until_parked();
            let expected = if there { "D:\\" } else { "C:\\" };
            assert_eq!(page(&shell, cx), at(expected));
        }
    }

    #[gpui::test]
    fn keys_work_after_the_open_drive_is_gone(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        let (session, shell, cx) = shell(&fake, cx);
        for (root, palette) in [("E:\\", false), ("D:\\", true)] {
            shell.update_in(cx, |s, window, cx| s.go(at(root), window, cx));
            cx.run_until_parked();
            shell.update_in(cx, |s, window, cx| {
                let goal = Goal::Page(at(root));
                let card = s.side.iter().find(|(g, _)| *g == goal).unwrap();
                card.1.focus(window, cx);
            });
            if palette {
                cx.simulate_keystrokes("ctrl-k");
            }
            remove(root, &fake, &session, cx);
            if palette {
                cx.simulate_keystrokes("escape");
            }
            assert_eq!(page(&shell, cx), Page::Volumes);
            cx.simulate_keystrokes("ctrl-2");
            assert_eq!(page(&shell, cx), at("C:\\"));
            cx.simulate_keystrokes("ctrl-1");
            assert_eq!(page(&shell, cx), Page::Volumes);
        }
    }

    #[gpui::test]
    fn a_failed_restart_can_be_put_away(cx: &mut TestAppContext) {
        use super::review::tests::{NPM, c, stand};
        let fake = c();
        fake.answer_restart(Err("no"));
        let (s, cx) = stand(fake, &[NPM], cx);
        s.session.update(cx, |session, cx| {
            session.restart_as_admin(None, cx);
            session.answer_restart(true, cx);
        });
        s.fake.run_jobs(cx);
        // It stays when the page changes.
        s.click("settings", cx);
        assert!(cx.debug_bounds("restart-error").is_some());
        s.click("side-C:\\", cx);
        assert!(cx.debug_bounds("restart-error").is_some());
        // The map gives way, so the table keeps its head and a row even with
        // the bar of the plan below it.
        let view = s.shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        view.update_in(cx, |v, window, cx| {
            v.set_place(Place::Files, window, cx);
        });
        let size = cx.update(|window, _| window.viewport_size());
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        let table = cx.debug_bounds("table").expect("no table");
        assert!(table.bottom() <= px(480.), "{table:?}");
        assert!(table.size.height >= px(64.), "{table:?}");
        cx.simulate_resize(size);
        view.update_in(cx, |v, window, cx| {
            v.set_place(Place::Cleanup, window, cx);
        });
        s.fake.run_jobs(cx);
        // Nothing is above the last look, the run and what came of it.
        s.click("review", cx);
        assert!(cx.debug_bounds("restart-error").is_none());
        s.start(cx);
        assert!(cx.debug_bounds("restart-error").is_none());
        s.fake.run_jobs(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("restart-error").is_none());
        s.click("report-close", cx);
        assert!(cx.debug_bounds("restart-error").is_some());
        // The pages still fit below it.
        let view = s.shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        for place in Place::ALL {
            view.update_in(cx, |v, window, cx| v.set_place(place, window, cx));
            s.fake.run_jobs(cx);
            fits(&["restart-error", "restart-error-close"], false, cx);
        }
        s.click("restart-error-close", cx);
        assert!(cx.debug_bounds("restart-error").is_none());
        // The keyboard is not left on a button that is gone.
        cx.simulate_keystrokes("ctrl-1");
        s.shell
            .read_with(cx, |s, _| assert_eq!(s.page, Page::Volumes));
    }

    #[gpui::test]
    fn narrow_sidebar_leaves_room(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, shell, cx) = shell(&fake, cx);
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        let line = cx.debug_bounds("side-C:\\").expect("no line");
        assert!(line.right() <= px(64.), "{line:?}");
        click("side-C:\\", cx);
        assert_eq!(page(&shell, cx), at("C:\\"));
    }
}

//! The part of the settings page that updates the app, and what a screen
//! reader says about it on any page.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent, Pixels, Role,
    ScrollHandle, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::progress::Progress;
use gpui_component::scroll::ScrollableElement;
use gpui_component::{ActiveTheme, Disableable, Icon, IconName, Sizable};

use super::Shell;
use super::icons::Extra;
use super::parts::{
    InSight, blue_card, button, card, figure_in, on_blue_card, quiet_on_blue_card, text,
};
use super::settings::{Part, SettingsView, list, section};
use super::theme::{CELL_CORNER, FIGURE, LOW_FIGURE, NOTE, on_blue};
use crate::session::{Offer, Session, Update};
use crate::strings;

/// The most of the box with what is new. Longer texts scroll.
const NOTES_HEIGHT: Pixels = px(200.);
const LINE: Pixels = px(20.);
/// The number of the version is smaller in a window below this size.
const ROOM: (Pixels, Pixels) = (px(960.), px(620.));
const INSTALLED: &str = env!("CARGO_PKG_VERSION");

/// What the settings page keeps for this part.
pub(super) struct UpdatePart {
    /// Of the whole part. It is no stop for Tab, but where the keyboard is
    /// while the button it was on is gone.
    focus: FocusHandle,
    notes_focus: FocusHandle,
    notes_scroll: ScrollHandle,
    /// The step that was drawn last.
    step: u8,
}

impl UpdatePart {
    pub(super) fn new(session: &Entity<Session>, cx: &mut Context<SettingsView>) -> Self {
        UpdatePart {
            focus: cx.focus_handle().tab_index(0).tab_stop(false),
            notes_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            notes_scroll: ScrollHandle::new(),
            step: step(session.read(cx).update()),
        }
    }
}

/// Each has other buttons.
fn step(update: &Update) -> u8 {
    match update {
        Update::NotAsked => 0,
        Update::Checking => 1,
        Update::Newest(_) => 2,
        Update::Available(_) => 3,
        Update::Loading(_) => 4,
        Update::Ready { asks: false, .. } => 5,
        Update::Ready { asks: true, .. } => 6,
        Update::Changing => 7,
        Update::Changed => 8,
        Update::Failed { .. } => 9,
    }
}

/// What the part says first.
fn headline(session: &Session) -> String {
    match session.update() {
        _ if session.elevated() => strings::NO_UPDATE_AS_ADMIN.into(),
        Update::NotAsked => strings::version(INSTALLED),
        Update::Checking => strings::ASKING_GITHUB.into(),
        Update::Newest(date) => strings::newest(date),
        Update::Available(offer) => strings::available(&offer.version, &offer.file),
        Update::Loading(l) if l.is_stopping() => strings::STOPPING_DOWNLOAD.into(),
        Update::Loading(l) => strings::downloading(&l.offer.version, l.done(), &l.offer.file),
        Update::Ready { asks: true, .. } => strings::UPDATE_LOSES.into(),
        Update::Ready { offer, .. } => strings::update_ready(&offer.version),
        Update::Changing => strings::CHANGING_VERSION.into(),
        Update::Changed => strings::VERSION_CHANGED.into(),
        Update::Failed { why, .. } => why.clone(),
    }
}

/// What stands on the card: a version with what it is about it, and the rest
/// of the headline.
struct Face {
    version: Option<(&'static str, String)>,
    says: Option<String>,
    /// A new version can be had, so this is what to do next.
    blue: bool,
}

fn face(session: &Session) -> Face {
    let mine = Some((strings::INSTALLED, INSTALLED.to_string()));
    let says = Some(headline(session));
    let of = |what, offer: &Offer| Some((what, offer.version.to_string()));
    let (version, says, blue) = match session.update() {
        _ if session.elevated() => (mine, says, false),
        Update::NotAsked => (mine, None, false),
        Update::Checking | Update::Newest(_) => (mine, says, false),
        Update::Available(o) => {
            let size = strings::size_and_installed(&o.file, INSTALLED);
            let new = of(strings::NEW_VERSION, o);
            (new, Some(size), o.cannot.is_none())
        }
        Update::Loading(l) => {
            let says = match l.is_stopping() {
                true => says,
                false => Some(strings::part_done(l.done(), &l.offer.file)),
            };
            (of(strings::DOWNLOADING, &l.offer), says, true)
        }
        Update::Ready { offer, asks, .. } => {
            let says = match asks {
                true => says,
                false => Some(strings::SIGNATURE_RIGHT.into()),
            };
            (of(strings::READY_TO_INSTALL, offer), says, true)
        }
        Update::Changing | Update::Changed | Update::Failed { .. } => (None, says, false),
    };
    Face {
        version,
        says,
        blue,
    }
}

/// The card at the top of the part.
struct VersionCard {
    face: Face,
    detail: Option<String>,
    /// How much of the download is there.
    done: Option<f32>,
    failed: bool,
    /// Whether the buttons are below the texts, not at the right.
    below: bool,
    buttons: Vec<AnyElement>,
}

impl VersionCard {
    fn draw(self, size: Pixels, cx: &App) -> Div {
        let Face {
            version,
            says,
            blue,
        } = self.face;
        let theme = cx.theme();
        let (danger, quiet) = match blue {
            true => (on_blue(cx), on_blue(cx)),
            false => (theme.danger, theme.muted_foreground),
        };
        // Before a check, the detail is what that means.
        let about_checking = says.is_none();
        let version = version.map(|(what, version)| figure_in(size, what, version, quiet));
        let says = says.map(|says| {
            text("update-line", says).when(self.failed, |says| says.text_color(danger))
        });
        let detail = self.detail.map(|detail| {
            let icon =
                about_checking.then(|| Icon::new(IconName::Globe).small().flex_none().mt(px(2.)));
            let detail = text("update-detail", detail)
                .debug_selector(|| "update-detail".into())
                .flex_1()
                .min_w_0();
            div()
                .flex()
                .items_start()
                .gap_2()
                .text_size(NOTE)
                .text_color(quiet)
                .children(icon)
                .child(detail)
        });
        let buttons = (!self.buttons.is_empty())
            .then(|| div().flex_none().flex().gap_2().children(self.buttons));
        let (beside, under) = match self.below {
            true => (None, buttons),
            false => (buttons, None),
        };
        let says = div()
            .debug_selector(|| "update-says".into())
            .flex_1()
            .min_w_0()
            .children(version)
            .children(says);
        let bar = self.done.map(|done| {
            let bar = Progress::new("update-progress")
                .accessibility_label(strings::UPDATES)
                .value(done * 100.)
                .when(blue, |bar| bar.color(on_blue(cx)));
            div().debug_selector(|| "update-bar".into()).child(bar)
        });
        let card = if blue { blue_card(cx) } else { card(cx) };
        card.p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_4()
                    .child(says)
                    .children(beside),
            )
            .children(bar)
            .children(under)
            .children(detail)
    }
}

impl Shell {
    /// Says each step once, whatever page is open.
    pub(super) fn announce_update(&mut self, cx: &gpui::App) {
        let session = self.session.read(cx);
        let says = match session.update() {
            Update::NotAsked => String::new(),
            // Not every megabyte.
            Update::Loading(l) if !l.is_stopping() => strings::downloading_now(&l.offer.version),
            Update::Available(offer) => match &offer.cannot {
                Some(why) => format!("{}. {why}", headline(session)),
                None => headline(session),
            },
            _ => headline(session),
        };
        if self.update_said != says {
            self.update_said = says.into();
            self.announced = self.update_said.clone();
        }
    }
}

type Act = fn(&mut Session, &mut Context<Session>);

impl SettingsView {
    /// Where "Check for updates" leads from elsewhere.
    pub(super) fn show_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose(Part::Updates, cx);
        self.update.focus.focus(window, cx);
    }

    fn act(
        &self,
        id: &'static str,
        label: &'static str,
        act: Act,
        cx: &mut Context<Self>,
    ) -> Button {
        button(id, label).on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
            // The second click of two would press what has come in its place.
            if click.click_count() < 2 {
                this.session.update(cx, act);
            }
        }))
    }

    pub(super) fn updates(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let session = self.session.read(cx);
        let now = step(session.update());
        if std::mem::replace(&mut self.update.step, now) != now {
            // The page sees one frame later that the keyboard is here.
            window.on_next_frame(|window, _| window.refresh());
            if self.update.focus.contains_focused(window, cx) {
                // The button that had the keyboard may be gone.
                let focus = self.update.focus.clone();
                cx.defer_in(window, move |_, window, cx| focus.focus(window, cx));
            }
        }
        let session = self.session.read(cx);
        let face = face(session);
        let mut by_hand = session.elevated();
        let mut detail = None;
        let mut buttons = Vec::new();
        let mut offer = None;
        let mut done = None;
        let mut failed = false;
        let mut below = !face.blue;
        match session.update() {
            _ if session.elevated() => {}
            Update::NotAsked => {
                detail = Some(strings::WHAT_CHECKING_DOES.to_string());
                let check: Act = |s, cx| s.check_for_updates(cx);
                buttons.push(("update-check", strings::CHECK_FOR_UPDATES, check));
            }
            Update::Checking => {
                buttons.push(("update-stop", strings::STOP, |s, cx| s.stop_update(cx)));
            }
            Update::Newest(_) => {
                let check: Act = |s, cx| s.check_for_updates(cx);
                buttons.push(("update-check", strings::CHECK_AGAIN, check));
            }
            Update::Available(o) => {
                offer = Some(o.clone());
                match &o.cannot {
                    Some(why) => {
                        detail = Some(why.clone());
                        by_hand = true;
                    }
                    None => {
                        let load: Act = |s, cx| s.download_update(cx);
                        buttons.push(("update-download", strings::DOWNLOAD, load));
                    }
                }
            }
            Update::Loading(l) => {
                offer = Some(l.offer.clone());
                done = Some(l.done() as f32 / l.offer.file.size.max(1) as f32);
                if !l.is_stopping() {
                    buttons.push(("update-stop", strings::STOP, |s, cx| s.stop_update(cx)));
                }
            }
            Update::Ready { offer: o, asks, .. } => {
                detail = session.why_no_update_now().map(str::to_string);
                if *asks {
                    let sure: Act = |s, cx| s.install_update(true, cx);
                    buttons.push(("update-sure", strings::RESTART_AND_UPDATE, sure));
                    let no: Act = |s, cx| s.keep_version(cx);
                    buttons.push(("update-not-now", strings::NOT_NOW, no));
                } else {
                    // Stop was where the others are, and a click on it may
                    // come too late.
                    below = true;
                    detail.get_or_insert(strings::CLOSES_AND_STARTS.into());
                    offer = Some(o.clone());
                    let install: Act = |s, cx| s.install_update(false, cx);
                    buttons.push(("update-install", strings::RESTART_AND_UPDATE, install));
                }
            }
            Update::Changing | Update::Changed => {}
            Update::Failed { why, again } => {
                failed = true;
                // What isn't genuine shouldn't be fetched by hand either.
                by_hand = why != strings::NOT_GENUINE;
                if *again {
                    let check: Act = |s, cx| s.check_for_updates(cx);
                    buttons.push(("update-check", strings::TRY_AGAIN, check));
                }
            }
        }
        let waits = session.why_no_update_now().is_some();
        let first = matches!(session.update(), Update::NotAsked);
        let buttons = buttons.into_iter().map(|(id, label, act)| {
            let button = self.act(id, label, act, cx).flex_none();
            let button = match id {
                "update-download" => button.icon(Extra::Download),
                "update-check" => button.icon(IconName::RefreshCw),
                "update-install" | "update-sure" => {
                    button.icon(IconName::RefreshCw).disabled(waits)
                }
                _ => button,
            };
            match id {
                "update-not-now" => quiet_on_blue_card(button, cx),
                "update-check" if first => button.primary(),
                _ if face.blue => on_blue_card(button, cx),
                _ => button,
            }
            .into_any_element()
        });
        let buttons: Vec<AnyElement> = buttons.collect();
        let room = window.viewport_size();
        let size = match room.width < ROOM.0 || room.height < ROOM.1 {
            true => LOW_FIGURE,
            false => FIGURE,
        };
        let top = VersionCard {
            face,
            detail,
            done,
            failed,
            below,
            buttons,
        };
        let top = top.draw(size, cx);
        let notes = offer.filter(|o| !o.notes.is_empty());
        let notes = notes.map(|o| self.what_is_new(&o, cx));
        let by_hand = by_hand.then(|| card(cx).child(self.releases(true, cx)));
        let part = div()
            .debug_selector(|| "updates".into())
            .track_focus(&self.update.focus)
            .flex()
            .flex_col()
            .gap_3()
            .child(top)
            .children(by_hand)
            .children(notes);
        // Each step has its own, so that the page follows when the part grows.
        InSight::new(("updates-part", usize::from(now)), &self.page_scroll, part)
    }

    fn what_is_new(&self, offer: &Offer, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let scroll = &self.update.notes_scroll;
        let lines = div()
            .id("update-lines")
            .debug_selector(|| "update-lines".into())
            .max_h(NOTES_HEIGHT)
            .overflow_y_scroll()
            .track_scroll(scroll)
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .children(list("note", offer.notes.iter().cloned()).map(|line| line.flex_none()));
        let notes = div()
            .id("update-notes")
            .debug_selector(|| "update-notes".into())
            .role(Role::Document)
            .aria_label(strings::WHAT_IS_NEW)
            .track_focus(&self.update.notes_focus)
            .on_key_down(cx.listener(Self::notes_key))
            .relative()
            .rounded(CELL_CORNER)
            .border_1()
            .border_color(theme.border)
            .focus(|s| s.border_color(theme.ring))
            .bg(theme.background)
            .child(lines)
            .vertical_scrollbar(scroll);
        section("what-is-new", strings::WHAT_IS_NEW, cx).child(div().px_4().pb_4().child(notes))
    }

    fn notes_key(&mut self, key: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let scroll = &self.update.notes_scroll;
        let (mut at, end) = (scroll.offset(), scroll.max_offset().y);
        let page = NOTES_HEIGHT - LINE;
        let top = match key.keystroke.key.as_str() {
            "up" => -at.y - LINE,
            "down" => -at.y + LINE,
            "pageup" => -at.y - page,
            "pagedown" => -at.y + page,
            "home" => px(0.),
            "end" => end,
            _ => return,
        };
        at.y = -top.clamp(px(0.), end);
        scroll.set_offset(at);
        cx.stop_propagation();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::update::web::WebError;
    use space_hunter_core::update::{PrepareError, SwapError};

    use super::*;
    use crate::session::CheckError;
    use crate::session::testing::Fake;

    struct Stand {
        fake: Fake,
        session: Entity<Session>,
        shell: Entity<Shell>,
        cx: VisualTestContext,
    }

    impl Stand {
        fn new(fake: Fake, cx: &mut TestAppContext) -> Self {
            cx.update(|cx| {
                gpui_component::init(cx);
                super::super::init(cx);
            });
            let session = fake.session(cx);
            let s = session.clone();
            let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
            let mut stand = Stand {
                fake,
                session,
                shell,
                cx: cx.clone(),
            };
            stand.cx.simulate_resize(gpui::size(px(1000.), px(1500.)));
            stand.run();
            stand.press("settings");
            stand.run();
            stand.press("part-updates");
            stand
        }

        fn with(version: &str, cx: &mut TestAppContext) -> Self {
            let fake = Fake::with(&["C:\\"]);
            fake.release(version);
            Self::new(fake, cx)
        }

        fn run(&mut self) {
            self.fake.run_jobs(&mut self.cx);
            self.cx.run_until_parked();
        }

        /// A click; the job it starts waits.
        fn press(&mut self, what: &'static str) {
            let bounds = self.cx.debug_bounds(what);
            let bounds = bounds.unwrap_or_else(|| panic!("no {what}"));
            self.cx
                .simulate_click(bounds.center(), Modifiers::default());
            self.cx.run_until_parked();
        }

        fn click(&mut self, what: &'static str) {
            self.press(what);
            self.run();
        }

        /// The frames that the app asks for, which a test has to draw.
        fn draw(&mut self) {
            for _ in 0..3 {
                self.cx.update(|window, _| window.refresh());
                self.cx.run_until_parked();
            }
        }

        fn shows(&mut self, what: &'static str) -> bool {
            self.cx.debug_bounds(what).is_some()
        }

        /// The only buttons of the part.
        fn has(&mut self, wanted: &[&'static str]) {
            for id in [
                "update-check",
                "update-stop",
                "update-download",
                "update-install",
                "update-sure",
                "update-not-now",
            ] {
                assert_eq!(self.shows(id), wanted.contains(&id), "{id}");
            }
        }

        fn said(&self) -> String {
            self.shell
                .read_with(&self.cx, |s, _| s.announced.to_string())
        }
    }

    #[gpui::test]
    fn two_clicks_after_the_check_change_the_app(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.has(&["update-check"]);
        assert!(s.shows("update-detail") && !s.shows("update-notes"));
        assert!(s.fake.update_steps().is_empty());
        s.press("update-check");
        s.has(&["update-stop"]);
        s.run();
        s.has(&["update-download"]);
        assert!(s.shows("update-notes"));
        s.press("update-download");
        s.has(&["update-stop"]);
        assert!(s.shows("update-bar"));
        s.run();
        s.has(&["update-install"]);
        assert!(!s.shows("update-bar"));
        s.press("update-install");
        s.has(&[]);
        assert_eq!(s.fake.update_steps(), ["check", "download 99.0.0"]);
        s.run();
        assert_eq!(s.fake.update_steps().last().unwrap(), "replace");
    }

    #[gpui::test]
    fn the_newest_can_be_checked_again(cx: &mut TestAppContext) {
        let mut s = Stand::with("0.0.1", cx);
        s.click("update-check");
        s.has(&["update-check"]);
        assert!(!s.shows("update-notes"));
        s.click("update-check");
        assert_eq!(s.fake.update_steps(), ["check", "check"]);
    }

    #[gpui::test]
    fn no_button_where_it_cannot_be_replaced(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.fake.fail("possible");
        s.click("update-check");
        s.has(&[]);
        assert!(s.shows("update-detail") && s.shows("update-notes"));
        assert!(s.said().contains(r"C:\Program Files"));
        // The address for doing it by hand.
        assert!(s.shows("copy-releases"));
    }

    #[gpui::test]
    fn as_administrator_there_is_no_button(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.release("99.0.0");
        fake.run_as(true, true);
        let mut s = Stand::new(fake, cx);
        s.has(&[]);
        assert!(s.shows("update-says"));
    }

    #[gpui::test]
    fn stop_goes_back(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.press("update-check");
        s.press("update-stop");
        s.has(&["update-check"]);
        s.run();
        s.click("update-check");
        s.press("update-download");
        s.press("update-stop");
        // It stops once the file is gone.
        s.has(&[]);
        s.run();
        s.has(&["update-download"]);
    }

    #[gpui::test]
    fn asks_when_a_scan_would_be_lost(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.click("update-check");
        s.click("update-download");
        let session = s.session.clone();
        session.update(&mut s.cx, |s, cx| s.scan("C:\\", cx));
        s.run();
        s.press("update-install");
        s.has(&["update-sure", "update-not-now"]);
        assert!(s.said() == strings::UPDATE_LOSES);
        s.press("update-not-now");
        s.has(&["update-install"]);
        s.press("update-install");
        s.click("update-sure");
        assert_eq!(s.fake.update_steps().last().unwrap(), "replace");
    }

    #[gpui::test]
    fn no_restart_during_a_cleanup(cx: &mut TestAppContext) {
        use super::super::review::tests::{NPM, c, stand};
        let fake = c();
        fake.release("99.0.0");
        let (s, cx) = stand(fake, &[NPM], cx);
        for load in [false, true] {
            s.session.update(cx, |s, cx| match load {
                false => s.check_for_updates(cx),
                true => s.download_update(cx),
            });
            s.fake.run_jobs(cx);
        }
        s.click("review", cx);
        s.start(cx);
        s.session.update(cx, |s, cx| {
            assert!(s.is_cleaning());
            assert_eq!(
                s.why_no_update_now(),
                Some(strings::UPDATE_WAITS_FOR_CLEANUP)
            );
            s.install_update(true, cx);
            assert!(s.has_update());
        });
        s.fake.run_jobs(cx);
        assert_eq!(s.fake.runs().len(), 1);
        s.session.update(cx, |s, cx| s.install_update(true, cx));
        s.fake.run_jobs(cx);
        assert_eq!(s.fake.update_steps().last().unwrap(), "replace");
    }

    #[gpui::test]
    fn only_what_may_pass_can_be_tried_again(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.fake.fail_check(CheckError::Web(WebError::NoConnection));
        s.click("update-check");
        s.has(&["update-check"]);
        s.click("update-check");
        s.click("update-download");
        s.fake.fail_swap(SwapError::Changed);
        s.click("update-install");
        s.has(&["update-check"]);
        s.click("update-check");
        s.fake.fail_update(PrepareError::NotGenuine);
        s.click("update-download");
        s.has(&[]);
        assert_eq!(s.said(), strings::NOT_GENUINE);
        assert!(!s.shows("copy-releases"));
    }

    /// Tab and Enter are enough, and the place on the page isn't lost when a
    /// button goes.
    #[gpui::test]
    fn works_with_the_keyboard(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.cx.simulate_keystrokes("ctrl-k");
        s.cx.simulate_input("check for upd");
        s.cx.simulate_keystrokes("enter");
        s.run();
        for step in ["check", "download 99.0.0"] {
            assert_eq!(s.fake.update_steps().last().unwrap(), step);
            s.cx.update(|window, cx| window.focus_next(cx));
            s.cx.run_until_parked();
            s.cx.simulate_keystrokes("enter");
            // Buttons act when the key is let go.
            let keystroke = gpui::Keystroke::parse("enter").unwrap();
            s.cx.simulate_event(gpui::KeyUpEvent { keystroke });
            s.run();
        }
        assert_eq!(s.fake.update_steps().last().unwrap(), "replace");
    }

    #[gpui::test]
    fn ctrl_k_finds_it(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.click("all-volumes");
        s.cx.simulate_resize(gpui::size(px(720.), px(480.)));
        s.cx.simulate_keystrokes("ctrl-k");
        s.cx.simulate_input("check for upd");
        s.cx.simulate_keystrokes("enter");
        s.run();
        assert_eq!(s.fake.update_steps(), ["check"]);
        s.draw();
        // What is new came later, and is in sight as well.
        for what in ["update-download", "update-notes"] {
            let b = s.cx.debug_bounds(what).expect("not open");
            assert!(b.top() >= px(0.) && b.bottom() <= px(480.), "{what}: {b:?}");
        }
    }

    #[gpui::test]
    fn a_screen_reader_hears_each_state(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        assert_eq!(s.said(), "");
        s.press("update-check");
        assert_eq!(s.said(), strings::ASKING_GITHUB);
        // Also on another page.
        s.press("all-volumes");
        s.run();
        assert!(s.said().starts_with("Version 99.0.0 is available"));
        s.click("settings");
        s.press("update-download");
        assert_eq!(s.said(), "Downloading version 99.0.0");
        s.run();
        assert!(s.said().contains("is downloaded"));
        s.press("update-install");
        assert_eq!(s.said(), strings::CHANGING_VERSION);
    }

    #[gpui::test]
    fn sidebar_has_a_mark_while_it_waits(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.click("update-check");
        assert!(!s.shows("settings-mark"));
        s.click("update-download");
        for width in [720., 1400.] {
            s.cx.simulate_resize(gpui::size(px(width), px(900.)));
            s.cx.run_until_parked();
            let (mark, line) = (
                s.cx.debug_bounds("settings-mark").expect("no mark"),
                s.cx.debug_bounds("settings").unwrap(),
            );
            assert!(mark.left() >= line.left() && mark.right() <= line.right());
        }
        // It leads to what it is about, also in a small window.
        s.cx.simulate_resize(gpui::size(px(720.), px(480.)));
        s.click("all-volumes");
        s.click("settings");
        s.draw();
        let button = s.cx.debug_bounds("update-install").unwrap();
        assert!(button.top() >= px(0.) && button.bottom() <= px(480.));
    }

    #[gpui::test]
    fn fits_a_small_window(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        let inside = |s: &mut Stand, what: &[&'static str]| {
            for width in [720., 960., 1920.] {
                s.cx.simulate_resize(gpui::size(px(width), px(480.)));
                s.cx.run_until_parked();
                for what in what {
                    let b = s.cx.debug_bounds(what).expect(what);
                    assert!(b.left() >= px(0.) && b.right() <= px(width), "{what}");
                    assert!(b.size.width > px(20.) && b.size.height > px(0.), "{what}");
                }
            }
            s.cx.simulate_resize(gpui::size(px(1000.), px(1500.)));
            s.cx.run_until_parked();
        };
        inside(&mut s, &["update-check", "update-says", "update-detail"]);
        s.click("update-check");
        inside(&mut s, &["update-download", "update-notes", "note-0"]);
        s.press("update-download");
        inside(&mut s, &["update-stop", "update-bar"]);
        s.run();
        let session = s.session.clone();
        session.update(&mut s.cx, |s, cx| s.scan("C:\\", cx));
        s.run();
        s.press("update-install");
        inside(&mut s, &["update-sure", "update-not-now", "update-says"]);
    }

    #[gpui::test]
    fn long_notes_scroll(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.click("update-check");
        let place = |s: &mut Stand| {
            s.cx.run_until_parked();
            let all = s.cx.debug_bounds("update-lines").unwrap();
            assert!(all.size.height <= NOTES_HEIGHT);
            let last = s.cx.debug_bounds("note-39").expect("not all lines");
            last.bottom() <= all.bottom()
        };
        assert!(!place(&mut s));
        s.press("note-0");
        s.cx.simulate_keystrokes("end");
        assert!(place(&mut s));
        s.cx.simulate_keystrokes("home");
        assert!(!place(&mut s));
    }

    /// The second click of a double click, or one on Stop that comes too late,
    /// must not press what has come in its place.
    #[gpui::test]
    fn no_button_turns_into_the_next_step(cx: &mut TestAppContext) {
        for width in [720., 1000., 1920.] {
            let mut s = Stand::with("99.0.0", cx);
            s.cx.simulate_resize(gpui::size(px(width), px(900.)));
            s.cx.run_until_parked();
            let place = |s: &mut Stand, what| s.cx.debug_bounds(what).expect(what);
            s.click("update-check");
            let load = place(&mut s, "update-download");
            s.press("update-download");
            let stop = place(&mut s, "update-stop");
            s.run();
            let install = place(&mut s, "update-install");
            assert!(!install.intersects(&load) && !install.intersects(&stop));
            let session = s.session.clone();
            session.update(&mut s.cx, |s, cx| s.scan("C:\\", cx));
            s.run();
            s.press("update-install");
            let sure = place(&mut s, "update-sure");
            assert!(!sure.intersects(&install), "{width}: {sure:?} {install:?}");
        }
    }

    #[gpui::test]
    fn second_clicks_do_nothing(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        for (button, steps) in [("update-check", 0), ("update-download", 1)] {
            let position = s.cx.debug_bounds(button).unwrap().center();
            for click_count in [2, 3] {
                s.cx.simulate_event(gpui::MouseDownEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count,
                    ..Default::default()
                });
                s.cx.simulate_event(gpui::MouseUpEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count,
                    ..Default::default()
                });
                s.run();
            }
            s.has(&[button]);
            assert_eq!(s.fake.update_steps().len(), steps);
            s.click(button);
        }
        s.has(&["update-install"]);
    }

    /// Also the warning that a download isn't genuine must be found again.
    #[gpui::test]
    fn a_failure_is_not_lost(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        for sign in ["settings-trouble", "part-updates-sign"] {
            assert!(!s.shows(sign), "{sign}");
        }
        s.click("update-check");
        s.fake.fail_update(PrepareError::NotGenuine);
        s.click("update-download");
        s.click("all-volumes");
        for width in [720., 1400.] {
            s.cx.simulate_resize(gpui::size(px(width), px(900.)));
            s.cx.run_until_parked();
            assert!(s.shows("settings-trouble") && !s.shows("settings-mark"));
        }
        s.click("settings");
        assert!(s.shows("update-says") && s.shows("part-updates-sign"));
        assert!(!s.shows("part-general-sign"));
        assert_eq!(s.said(), strings::NOT_GENUINE);
    }

    /// It goes with the next check.
    #[gpui::test]
    fn the_sign_goes_when_it_works_again(cx: &mut TestAppContext) {
        let mut s = Stand::with("99.0.0", cx);
        s.fake.fail_check(CheckError::Web(WebError::NoConnection));
        s.click("update-check");
        assert!(s.shows("settings-trouble") && s.shows("part-updates-sign"));
        s.click("update-check");
        s.has(&["update-download"]);
        assert!(!s.shows("settings-trouble") && !s.shows("part-updates-sign"));
    }
}

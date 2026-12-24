//! What is drawn. No file access and no Windows calls in here.

mod cleanup;
mod revert;
mod review;
mod run;
mod settings;
mod start;
pub mod theme;
mod tree_table;
mod treemap;
mod types;
mod volume;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Div, ElementId, Entity, Role, SharedString, Stateful, Window, div, px,
};
use gpui_component::button::ButtonVariants;
use gpui_component::{ActiveTheme, TitleBar};

use crate::session::{Session, SessionEvent, VolumeState};
use crate::strings;
use volume::VolumeView;

use review::RunView;
use settings::SettingsView;
use start::button;
/// The keys. Call it after `gpui_component::init`.
pub use volume::init;

/// Text that a screen reader finds as well; it skips plain elements.
fn text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(text.clone())
        .child(text)
}

fn heading(title: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    div()
        .id("title")
        .role(Role::Heading)
        .aria_label(title.clone())
        .text_size(px(20.))
        .child(title)
}

/// Of a part of a page.
fn subheading(id: &'static str, title: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Heading)
        .aria_label(title)
        .text_size(px(16.))
        .child(title)
}

/// Everything in the window.
pub struct Shell {
    session: Entity<Session>,
    /// The root of the Volume that is shown; `None` for the list.
    open: Option<String>,
    /// The Volume that was opened last, as long as its Scan is kept.
    view: Option<Entity<VolumeView>>,
    /// In place of the page while the session has a stage.
    run: Entity<RunView>,
    on_stage: bool,
    /// Shown in place of the Volume list.
    settings: Option<Entity<SettingsView>>,
}

impl Shell {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_in(&session, window, |this, session, window, cx| {
            // Its drive is gone.
            let session = session.read(cx);
            if let Some(root) = &this.open
                && session.volume(root).is_none()
                && session.scan_first() != Some(root.as_str())
            {
                this.open = None;
            }
            this.update_view(window, cx);
            let on_stage = this.session.read(cx).stage().is_some();
            if this.on_stage
                && !on_stage
                && let Some(view) = &this.view
            {
                view.update(cx, |v, cx| v.focus(window, cx));
            }
            this.on_stage = on_stage;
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
        // A stick may have been plugged in while the user was elsewhere.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.session.update(cx, |s, cx| s.list_volumes(cx));
                if let Some(view) = &this.view {
                    view.update(cx, |v, cx| v.refresh(cx));
                }
            }
        })
        .detach();
        let open = session.read(cx).scan_first().map(str::to_string);
        let run = cx.new(|cx| RunView::new(session.clone(), window, cx));
        Shell {
            session,
            open,
            view: None,
            run,
            on_stage: false,
            settings: None,
        }
    }

    /// Keeps `view` in step with the Scan of the Volume that is open.
    fn update_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        if let Some(view) = &self.view {
            let view = view.read(cx);
            // It holds the Tree, which a new Scan needs the memory of.
            let kept =
                matches!(session.state(view.root()), VolumeState::Ready(s) if view.is_of(&s));
            if !kept {
                self.view = None;
            }
        }
        let Some(root) = &self.open else { return };
        if let VolumeState::Ready(scanned) = session.state(root) {
            match &self.view {
                Some(view) if view.read(cx).is_of(&scanned) => {}
                _ => {
                    let session = self.session.clone();
                    let view = cx.new(|cx| VolumeView::new(session, scanned, window, cx));
                    self.view = Some(view);
                }
            }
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
        let theme = cx.theme();
        Some(
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .bg(theme.muted)
                .border_b_1()
                .border_color(theme.border)
                .child(text("restart-question", strings::RESTART_LOSES_PLAN).flex_1())
                .child(button("restart-no", strings::STAY).on_click(no))
                .child(button("restart-yes", strings::RESTART_ANYWAY).on_click(yes)),
        )
    }

    fn settings_page(&self, page: Entity<SettingsView>, cx: &mut Context<Self>) -> AnyElement {
        let leave = cx.listener(|this, _, _, cx| {
            this.settings = None;
            cx.notify();
        });
        let back = button("settings-back", strings::BACK_TO_VOLUMES).ghost();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex().px_4().pt_4().child(back.on_click(leave)))
            .child(page)
            .into_any_element()
    }

    /// Shows a scanned Volume.
    fn open(&mut self, root: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open = Some(root.into());
        self.update_view(window, cx);
        if let Some(view) = self.view.clone() {
            view.update(cx, |v, cx| v.focus(window, cx));
        }
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.open.clone() {
            _ if self.session.read(cx).stage().is_some() => self.run.clone().into_any_element(),
            Some(root) => self.volume_page(&root, cx),
            None => match self.settings.clone() {
                Some(settings) => self.settings_page(settings, cx),
                None => self.start_page(cx),
            },
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().child(strings::APP_NAME))
            .children(self.restart_question(cx))
            .child(page)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use space_hunter_core::system::Relaunch;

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
        shell.read_with(cx, |s, _| assert_eq!(s.open.as_deref(), Some("C:\\")));
        fake.run_jobs(cx);
        shell.read_with(cx, |s, _| assert_eq!(s.open.as_deref(), Some("C:\\")));
        click("restart", cx);
        fake.run_jobs(cx);
        click("back", cx);
        click("restart", cx);
        fake.run_jobs(cx);
        assert_eq!(fake.restarts(), [vec!["--scan", "C:\\"], vec![]]);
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
        shell.read_with(cx, |s, _| assert_eq!(s.open.as_deref(), Some("D:\\")));
        click("again-D:\\", cx);
        fake.run_jobs(cx);
        click("back", cx);
        shell.read_with(cx, |s, _| assert_eq!(s.open, None));

        // The drive goes away while it is open.
        click("open-D:\\", cx);
        fake.remove("D:\\");
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        shell.read_with(cx, |s, _| assert_eq!(s.open, None));
    }
}

//! What is drawn. No file access and no Windows calls in here.

mod start;
pub mod theme;
mod volume;

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, Entity, Role, SharedString, Stateful, Window, div, px};
use gpui_component::{ActiveTheme, TitleBar};

use crate::session::Session;
use crate::strings;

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

/// Everything in the window.
pub struct Shell {
    session: Entity<Session>,
    /// The root of the Volume that is shown; `None` for the list.
    open: Option<String>,
}

impl Shell {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |this, session, cx| {
            // Its drive is gone.
            let session = session.read(cx);
            if let Some(root) = &this.open
                && session.volume(root).is_none()
            {
                this.open = None;
            }
            cx.notify();
        })
        .detach();
        // A stick may have been plugged in while the user was elsewhere.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.session.update(cx, |s, cx| s.list_volumes(cx));
            }
        })
        .detach();
        Shell {
            session,
            open: None,
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.open.clone() {
            Some(root) => self.volume_page(&root, cx),
            None => self.start_page(cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().child(strings::APP_NAME))
            .child(page)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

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

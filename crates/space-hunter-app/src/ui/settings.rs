//! The settings file, what was loaded from it, and what this app is.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, KeyDownEvent, Pixels, Role,
    ScrollHandle, UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_component::ActiveTheme;
use gpui_component::scroll::ScrollableElement;
use space_hunter_core::view::format::display_name;

use super::start::button;
use super::{heading, text};
use crate::session::{ConfigFile, Session};
use crate::strings;

/// "name version: licence" of all that is built in, then the licence texts
/// (R50). `cargo xtask licenses` writes it, and the audit checks that it is
/// up to date.
const LICENSES: &str = include_str!("../licenses.txt");
/// What is shown of each list; the rest is counted.
const SHOWN: usize = 200;
/// Of the list of licences, which scrolls by itself.
const LINE: Pixels = px(18.);
const LINES_SHOWN: usize = 20;

pub struct SettingsView {
    session: Entity<Session>,
    page_scroll: ScrollHandle,
    licenses: bool,
    lines: Rc<[&'static str]>,
    lines_focus: FocusHandle,
    lines_scroll: UniformListScrollHandle,
    /// Why a program could not be opened.
    notice: Option<String>,
}

impl SettingsView {
    pub fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        session.update(cx, |s, cx| s.load_config(cx));
        SettingsView {
            session,
            page_scroll: ScrollHandle::new(),
            licenses: false,
            lines: LICENSES.lines().collect(),
            lines_focus: cx.focus_handle().tab_stop(true),
            lines_scroll: UniformListScrollHandle::new(),
            notice: None,
        }
    }

    /// For the end of opening something: says why, if it failed.
    fn told(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl FnOnce(std::io::Result<()>, &mut App) + use<> {
        self.notice = None;
        cx.notify();
        let view = cx.weak_entity();
        move |result, cx| {
            if let Err(e) = result {
                // It fails when the page is closed.
                let _ = view.update(cx, |v, cx| {
                    v.notice = Some(strings::open_failed(&e));
                    cx.notify();
                });
            }
        }
    }

    fn file(&self, file: &ConfigFile, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let mut part = div().flex().flex_col().gap_2();
        part = part.child(text("path", file.path.display().to_string()));
        if !file.exists {
            return part
                .child(text("no-file", strings::NO_SETTINGS_FILE).text_color(muted))
                .into_any_element();
        }
        let c = &file.config;
        let problems = list("problem", c.problems.iter().map(strings::config_problem));
        part = part.children(problems.map(|p| p.text_color(danger)));
        part = part.child(text("theme", strings::theme(c.theme)));
        part = part.child(text("rules", strings::custom_rules(c.rules.len())));
        let rules = c.rules.iter().map(|r| strings::rule(&r.name, r.risk));
        part = part.children(list("rule", rules).map(|r| r.pl_4().text_color(muted)));
        part = part.child(text("protected", strings::protected_paths(c.protect.len())));
        let paths = c.protect.iter().map(|p| display_name(p));
        part.children(list("protect", paths).map(|p| p.pl_4().text_color(muted)))
            .into_any_element()
    }

    fn buttons(
        &self,
        file: Option<&ConfigFile>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let busy = self.session.read(cx).is_loading_config();
        let mut row = div().flex().flex_wrap().items_center().gap_2();
        if let Some(file) = file {
            let path = file.path.clone();
            if file.exists {
                let (edit, show) = (path.clone(), path);
                let edit = cx.listener(move |this, _, _, cx| {
                    let done = this.told(cx);
                    this.session
                        .update(cx, |s, cx| s.open_text(&edit, done, cx));
                });
                let show = cx.listener(move |this, _, _, cx| {
                    let done = this.told(cx);
                    this.session
                        .update(cx, |s, cx| s.show_file(&show, done, cx));
                });
                row = row
                    .child(button("config-edit", strings::OPEN_IN_NOTEPAD).on_click(edit))
                    .child(button("config-show", strings::SHOW_IN_FOLDER).on_click(show));
            } else {
                let create = cx.listener(|this, _, _, cx| {
                    this.session.update(cx, |s, cx| s.create_config(cx));
                });
                row = row.child(button("config-create", strings::CREATE_FILE).on_click(create));
            }
        }
        let load = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.load_config(cx));
        });
        row.child(button("config-load", strings::LOAD_AGAIN).on_click(load))
            .children(busy.then(|| text("config-loading", strings::LOADING_SETTINGS)))
    }

    fn about(&self, file: Option<&ConfigFile>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let mut part = div().flex().flex_col().gap_2();
        part = part.child(text("version", strings::version(env!("CARGO_PKG_VERSION"))));
        part = part.child(text("offline", strings::NO_NETWORK));
        // No link: the app opens no browser (R52).
        let copy = button("copy-releases", strings::COPY_ADDRESS).on_click(|_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(strings::RELEASES.into()))
        });
        let address = text("releases", strings::RELEASES);
        part = part
            .child(text("new-versions", strings::NEW_VERSIONS))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(address)
                    .child(copy),
            );
        if let Some(file) = file {
            let (log, reverts) = (file.log.display(), file.reverts.display());
            part = part
                .child(text("log", strings::log_is(&log)).text_color(muted))
                .child(text("reverts", strings::reverts_are(&reverts)).text_color(muted));
        }
        part = part.child(text("built-with", strings::BUILT_WITH));
        let toggle = cx.listener(|this, _, _, cx| {
            this.licenses = !this.licenses;
            if this.licenses {
                // The list is the last on the page, and its end would be
                // out of sight in a small window.
                this.page_scroll.scroll_to_bottom();
            }
            cx.notify();
        });
        let label = if self.licenses {
            strings::HIDE_LICENSES
        } else {
            strings::SHOW_LICENSES
        };
        part = part.child(
            div()
                .flex()
                .child(button("licenses", label).on_click(toggle)),
        );
        if self.licenses {
            part = part.child(self.license_lines(cx));
        }
        part
    }

    /// Thousands of lines, so only those in sight are drawn.
    fn license_lines(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lines = self.lines.clone();
        let list = uniform_list("license-lines", lines.len(), move |range, _, _| {
            let line = |i: usize| {
                text(("license", i), lines[i])
                    .h(LINE)
                    .whitespace_nowrap()
                    .debug_selector(move || format!("license-{i}"))
            };
            range.map(line).collect::<Vec<_>>()
        });
        let theme = cx.theme();
        div()
            .id("license-box")
            .debug_selector(|| "license-box".into())
            .role(Role::Document)
            .aria_label(strings::LICENSE_TEXTS)
            .track_focus(&self.lines_focus)
            .on_key_down(cx.listener(Self::license_key))
            .h(LINE * LINES_SHOWN as f32)
            .px_2()
            .border_1()
            .border_color(theme.border)
            .focus(|s| s.border_color(theme.ring))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(list.track_scroll(&self.lines_scroll).size_full())
            .vertical_scrollbar(&self.lines_scroll)
    }

    fn license_key(&mut self, key: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let page = LINE * (LINES_SHOWN - 1) as f32;
        let handle = self.lines_scroll.0.borrow().base_handle.clone();
        let (mut at, end) = (handle.offset(), handle.max_offset().y);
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
        handle.set_offset(at);
        cx.stop_propagation();
        cx.notify();
    }
}

/// The first lines of a list, and how many more there are.
fn list(
    id: &'static str,
    lines: impl ExactSizeIterator<Item = String>,
) -> impl Iterator<Item = gpui::Stateful<gpui::Div>> {
    let more = lines.len().saturating_sub(SHOWN);
    let more = (more > 0).then(|| strings::more_problems(more));
    let lines = lines.take(SHOWN).chain(more).enumerate();
    lines.map(move |(i, line)| text((id, i), line).debug_selector(move || format!("{id}-{i}")))
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let read = self.session.read(cx).config_file().cloned();
        let file = read.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        let error = read.and_then(Result::err);
        let page = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .max_w(px(760.))
            .child(heading(strings::SETTINGS))
            .children(error.map(|e| text("config-error", e).text_color(danger)))
            .children(file.as_ref().map(|f| self.file(f, cx)))
            .child(self.buttons(file.as_deref(), cx))
            .children(
                self.notice
                    .clone()
                    .map(|n| text("notice", n).text_color(danger)),
            )
            .child(
                div()
                    .pt_4()
                    .child(super::subheading("about-title", strings::ABOUT)),
            )
            .child(self.about(file.as_deref(), cx));
        div()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("settings-page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.page_scroll)
                    .child(page),
            )
            .vertical_scrollbar(&self.page_scroll)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use gpui_component::Theme;

    use super::super::Shell;
    use super::*;
    use crate::session::testing::Fake;
    use crate::strings::config_problem;

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn open(fake: &Fake, cx: &mut TestAppContext) -> (Entity<Session>, VisualTestContext) {
        cx.update(gpui_component::init);
        let session = fake.session(cx);
        let s = session.clone();
        let (_, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
        fake.run_jobs(cx);
        click("settings", fake, cx);
        (session, cx.clone())
    }

    #[gpui::test]
    fn problems_show_their_line(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_config("[ui]\ntheme = 'blue'\n[protect]\npaths = ['C:\\a', 'x']\n");
        let (session, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        assert!(cx.debug_bounds("problem-1").is_some() && cx.debug_bounds("problem-2").is_none());
        assert!(cx.debug_bounds("protect-0").is_some());
        let lines: Vec<String> = session.read_with(cx, |s, _| {
            let Some(Ok(file)) = s.config_file() else {
                panic!("not read")
            };
            file.config.problems.iter().map(config_problem).collect()
        });
        assert!(
            lines[0].starts_with("space-hunter.toml, line 2: "),
            "{lines:?}"
        );
        assert!(
            lines[1].starts_with("space-hunter.toml, line 4: "),
            "{lines:?}"
        );
    }

    #[gpui::test]
    fn a_file_is_only_made_when_there_is_none(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        assert!(cx.debug_bounds("config-edit").is_none());
        // It appears just before the click.
        fake.set_config("# mine\n");
        click("config-create", &fake, cx);
        assert_eq!(fake.config(), "# mine\n");
        assert!(cx.debug_bounds("config-create").is_none());
        click("config-edit", &fake, cx);
        click("config-show", &fake, cx);
        assert_eq!(fake.logs().len(), 1);
        assert!(fake.shown()[0].ends_with("space-hunter.toml"));
    }

    #[gpui::test]
    fn loading_again_changes_the_theme(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for (theme, dark) in [("dark", true), ("light", false), ("dark", true)] {
            fake.set_config(&format!("[ui]\ntheme = '{theme}'\n"));
            click("config-load", &fake, cx);
            assert_eq!(cx.read(|cx| Theme::global(cx).is_dark()), dark);
        }
    }

    #[gpui::test]
    fn leads_there_and_back(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.fail("setup");
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        assert!(cx.debug_bounds("config-load").is_some());
        click("licenses", &fake, cx);
        click("settings-back", &fake, cx);
        assert!(cx.debug_bounds("config-load").is_none());
        assert!(cx.debug_bounds("scan-C:\\").is_some());
    }

    #[gpui::test]
    fn address_of_the_releases_is_copied(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        click("copy-releases", &fake, cx);
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some(strings::RELEASES));
    }

    #[test]
    fn licenses_are_listed() {
        assert!(LICENSES.lines().any(|l| l.starts_with("gpui 0.3.0: ")));
        // What the licences ask for is there, and not only their names.
        for text in [
            "Permission is hereby granted, free of charge",
            "Mozilla Public License Version 2.0",
            "http://www.apache.org/licenses/",
            "https://crates.io/crates/option-ext/",
        ] {
            assert!(LICENSES.contains(text), "{text}");
        }
        // Written on a developer's PC.
        assert!(!LICENSES.contains(":\\"));
    }

    #[gpui::test]
    fn licences_scroll_to_the_end_by_keyboard(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        click("licenses", &fake, cx);
        let drawn = |i: usize, cx: &mut VisualTestContext| {
            cx.debug_bounds(Box::leak(format!("license-{i}").into_boxed_str()))
                .is_some()
        };
        let last = LICENSES.lines().count() - 1;
        assert!(drawn(0, cx) && !drawn(last, cx));
        // All of the box is in the window.
        let window = cx.update(|window, _| window.viewport_size().height);
        assert!(cx.debug_bounds("license-box").unwrap().bottom() <= window);
        // Tab has to get there: the page has no other way in without a mouse.
        for _ in 0..20 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.simulate_keystrokes("end");
            cx.run_until_parked();
        }
        assert!(drawn(last, cx));
        for _ in 0..20 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.simulate_keystrokes("home");
            cx.run_until_parked();
        }
        click("license-0", &fake, cx);
        for (key, line) in [
            ("down", 1),
            ("pagedown", LINES_SHOWN),
            ("end", last),
            ("home", 0),
        ] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            assert!(drawn(line, cx), "{key}");
            assert_eq!(drawn(0, cx), key == "home", "{key}");
        }
    }
}

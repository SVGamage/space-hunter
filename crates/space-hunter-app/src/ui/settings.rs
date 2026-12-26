//! The settings file, what was loaded from it, and what this app is.

use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, KeyDownEvent, Pixels, Role,
    ScrollHandle, UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{ActiveTheme, Disableable, Icon, IconName, Sizable};
use space_hunter_core::view::format::display_name;

use super::parts::{InSight, button, heading, raised, risk_tag, scrolling, subheading, text};
use super::theme::{SMALL, edge, tint};
use super::update::UpdatePart;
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
    pub(super) session: Entity<Session>,
    pub(super) page_scroll: ScrollHandle,
    pub(super) update: UpdatePart,
    licenses: bool,
    lines: Rc<[&'static str]>,
    lines_focus: FocusHandle,
    lines_scroll: UniformListScrollHandle,
    /// Something could not be opened or deleted.
    notice: Option<String>,
    /// The user is asked whether to delete all Snapshots.
    asks: bool,
}

impl SettingsView {
    pub fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        session.update(cx, |s, cx| {
            s.load_config(cx);
            s.count_snapshots(cx);
        });
        let update = UpdatePart::new(&session, cx);
        SettingsView {
            update,
            session,
            page_scroll: ScrollHandle::new(),
            licenses: false,
            lines: LICENSES.lines().collect(),
            lines_focus: cx.focus_handle().tab_stop(true),
            lines_scroll: UniformListScrollHandle::new(),
            notice: None,
            asks: false,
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

    /// What is wrong in the file comes before all that it says.
    fn problems(&self, file: &ConfigFile, cx: &App) -> Option<impl IntoElement + use<>> {
        let problems = &file.config.problems;
        if problems.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let icon = Icon::new(IconName::TriangleAlert).small().flex_none();
        let lines = list("problem", problems.iter().map(strings::config_problem));
        let title = text("problems", strings::PROBLEMS_IN_FILE).font_weight(FontWeight::SEMIBOLD);
        Some(
            div()
                .flex()
                .gap_3()
                .px_3()
                .py_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(edge(theme.danger, cx))
                .bg(tint(theme.danger, 0.1, cx))
                .child(icon.mt_1().text_color(theme.danger))
                .child(div().flex_1().min_w_0().child(title).children(lines)),
        )
    }

    fn appearance(&self, file: &ConfigFile, cx: &App) -> Div {
        let theme = strings::theme(file.config.theme);
        section("appearance", strings::APPEARANCE, cx).child(
            row(cx)
                .child(name(strings::THEME))
                .child(text("theme", theme).debug_selector(|| "theme".into())),
        )
    }

    fn paths_and_rules(&self, file: &ConfigFile, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let (rules, protect) = (&file.config.rules, &file.config.protect);
        let many = |id, what, n: String| row(cx).child(name(what)).child(text(id, n));
        let paths = list("protect", protect.iter().map(|p| display_name(p)));
        let paths = paths.map(|p| p.font_family(cx.theme().mono_font_family.clone()));
        let more = rules.len().saturating_sub(SHOWN);
        let more = (more > 0).then(|| text("more-rules", strings::more_problems(more)));
        let rules_shown = rules.iter().take(SHOWN).enumerate().map(|(i, r)| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    text(("rule", i), r.name.clone())
                        .debug_selector(move || format!("rule-{i}"))
                        .min_w_0(),
                )
                .child(risk_tag(r.risk, cx).flex_none())
        });
        let below = || div().px_4().pb_3().flex().flex_col().gap_1();
        section("paths-and-rules", strings::PATHS_AND_RULES, cx)
            .child(many(
                "protected",
                strings::OWN_PROTECTED_PATHS,
                strings::protected_paths(protect.len()),
            ))
            .when(!protect.is_empty(), |part| {
                part.child(below().text_color(muted).children(paths))
            })
            .child(many(
                "rules",
                strings::CUSTOM_RULES_ROW,
                strings::custom_rules(rules.len()),
            ))
            .when(!rules.is_empty(), |part| {
                part.child(below().children(rules_shown).children(more))
            })
    }

    fn files(&self, file: Option<&ConfigFile>, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let part = section("files", strings::FILES_PART, cx);
        let part = match file {
            Some(file) => part
                .child(self.path("config-path", strings::SETTINGS_FILE, &file.path, cx))
                .child(self.path("log", strings::LOG_OF_CLEANUPS, &file.log, cx)),
            None => part,
        };
        let says = match file {
            Some(file) if !file.exists => text("no-file", strings::NO_SETTINGS_FILE),
            _ => text("how-to-change", strings::HOW_TO_CHANGE),
        };
        let row = row(cx)
            .flex_col()
            .items_start()
            .child(says.text_color(muted))
            .child(self.buttons(file, cx));
        part.child(InSight::new("file-buttons", &self.page_scroll, row))
    }

    /// Where something is kept, and a button that copies it.
    fn path(&self, id: &'static str, what: &'static str, path: &Path, cx: &App) -> InSight {
        let shown = path.display().to_string();
        let copied = shown.clone();
        let copy = Button::new((id, 0usize))
            .debug_selector(move || format!("copy-{id}"))
            .label(strings::COPY)
            .accessibility_label(strings::copy_of(what))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            });
        let place = text(id, shown)
            .aria_label(what)
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(cx.theme().muted_foreground);
        let row = row(cx)
            .child(div().flex_1().min_w_0().child(what).child(place))
            .child(copy.flex_none());
        InSight::new((id, 1usize), &self.page_scroll, row)
    }

    fn snapshots(&self, file: &ConfigFile, cx: &mut Context<Self>) -> Div {
        let session = self.session.read(cx);
        let (count, kept) = match session.kept_snapshots() {
            None => (0, strings::COUNTING.into()),
            Some(Ok(k)) => (k.count, strings::snapshots_kept(k.count, k.bytes)),
            // There may be some still.
            Some(Err(why)) => (0, why.clone()),
        };
        let busy = session.uses_snapshots();
        let saved = if file.config.save_snapshots {
            strings::YES
        } else {
            strings::NO_SAVING
        };
        let about = text("about-snapshots", strings::ABOUT_SNAPSHOTS);
        let ask = cx.listener(|this, _, _, cx| {
            this.asks = true;
            cx.notify();
        });
        let delete = button("delete-snapshots", strings::DELETE_SNAPSHOTS)
            .disabled(busy || count == 0)
            .on_click(ask);
        let about = row(cx)
            .flex_col()
            .items_start()
            .child(about.text_color(cx.theme().muted_foreground))
            .child(delete);
        section("snapshots", strings::SNAPSHOTS, cx)
            .child(
                row(cx)
                    .child(name(strings::SAVED_BY_ITSELF))
                    .child(text("save-snapshots", saved)),
            )
            .child(
                row(cx)
                    .child(name(strings::KEPT_NOW))
                    .child(text("kept-snapshots", kept).debug_selector(|| "kept-snapshots".into())),
            )
            .child(self.path(
                "snapshot-folder",
                strings::SNAPSHOT_FOLDER,
                &file.snapshots,
                cx,
            ))
            .child(InSight::new("snapshots-row", &self.page_scroll, about))
            .when(self.asks && count > 0, |part| {
                let question = self.question(count, busy, cx);
                part.child(InSight::new("snapshots-ask", &self.page_scroll, question))
            })
    }

    fn question(&self, count: usize, busy: bool, cx: &mut Context<Self>) -> Div {
        let no = cx.listener(|this, _, _, cx| {
            this.asks = false;
            cx.notify();
        });
        let yes = cx.listener(|this, _, _, cx| {
            this.asks = false;
            this.notice = None;
            let view = cx.weak_entity();
            let done = move |problem, cx: &mut App| {
                // It fails when the page is closed.
                let _ = view.update(cx, |v, cx| {
                    v.notice = problem;
                    cx.notify();
                });
            };
            this.session
                .update(cx, |s, cx| s.delete_snapshots(done, cx));
            cx.notify();
        });
        row(cx)
            .flex_wrap()
            .child(
                text("ask-delete", strings::ask_delete_snapshots(count))
                    .debug_selector(|| "ask-delete".into())
                    .flex_1()
                    .min_w(px(260.)),
            )
            .child(
                button("delete-yes", strings::DELETE_FOR_GOOD)
                    .danger()
                    .disabled(busy)
                    .on_click(yes),
            )
            .child(button("delete-no", strings::CANCEL).on_click(no))
    }

    fn changed_settings(&self, file: &ConfigFile, cx: &App) -> Div {
        let how = text("how-to-put-back", strings::HOW_TO_PUT_BACK);
        section("changed-settings", strings::CHANGED_SETTINGS, cx)
            .child(row(cx).child(how.text_color(cx.theme().muted_foreground)))
            .child(self.path("reverts", strings::REVERT_FILE, &file.reverts, cx))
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

    fn about(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        // No link: the app opens no browser (R52).
        let copy = button("copy-releases", strings::COPY_ADDRESS).on_click(|_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(strings::RELEASES.into()))
        });
        let releases = row(cx)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(text("new-versions", strings::NEW_VERSIONS))
                    .child(
                        text("releases", strings::RELEASES)
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(muted),
                    ),
            )
            .child(copy.flex_none());
        let mut part = section("about", strings::ABOUT, cx)
            .child(
                row(cx)
                    .child(name(strings::VERSION))
                    .child(text("version", strings::version(env!("CARGO_PKG_VERSION")))),
            )
            .child(row(cx).child(text("offline", strings::WHEN_IT_CONNECTS)))
            .child(InSight::new("releases-row", &self.page_scroll, releases));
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
        let built_with = row(cx)
            .child(text("built-with", strings::BUILT_WITH).flex_1().min_w_0())
            .child(button("licenses", label).flex_none().on_click(toggle));
        part = part.child(InSight::new("licenses-row", &self.page_scroll, built_with));
        if self.licenses {
            let lines = div().px_4().pb_4().child(self.license_lines(cx));
            part = part.child(InSight::new("license-lines-row", &self.page_scroll, lines));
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
            .text_size(SMALL)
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

/// A part of the page: its title, and what is put on one raised panel.
pub(super) fn section(id: &'static str, title: &'static str, cx: &App) -> Div {
    raised(cx)
        .debug_selector(|| id.into())
        .child(div().px_4().pt_3().pb_2().child(subheading(id, title)))
}

/// A line of a panel: a name, and a value or a button at the right.
pub(super) fn row(cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(cx.theme().border)
}

fn name(what: &'static str) -> Div {
    div().flex_1().min_w_0().child(what)
}

/// The first lines of a list, and how many more there are.
pub(super) fn list(
    id: &'static str,
    lines: impl ExactSizeIterator<Item = String>,
) -> impl Iterator<Item = gpui::Stateful<gpui::Div>> {
    let more = lines.len().saturating_sub(SHOWN);
    let more = (more > 0).then(|| strings::more_problems(more));
    let lines = lines.take(SHOWN).chain(more).enumerate();
    lines.map(move |(i, line)| text((id, i), line).debug_selector(move || format!("{id}-{i}")))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let updates = self.updates(window, cx);
        let danger = cx.theme().danger;
        let read = self.session.read(cx).config_file().cloned();
        let file = read.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        let error = read.and_then(Result::err);
        let page = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .max_w(px(860.))
            .child(heading(strings::SETTINGS))
            .children(error.map(|e| text("config-error", e).text_color(danger)))
            .children(file.as_ref().and_then(|f| self.problems(f, cx)))
            .children(self.notice.clone().map(|n| {
                text("notice", n)
                    .debug_selector(|| "notice".into())
                    .text_color(danger)
            }))
            .children(file.as_ref().map(|f| self.appearance(f, cx)))
            .child(self.files(file.as_deref(), cx))
            .children(file.as_ref().map(|f| self.paths_and_rules(f, cx)))
            .children(file.as_ref().map(|f| self.snapshots(f, cx)))
            .children(file.as_ref().map(|f| self.changed_settings(f, cx)))
            .child(updates)
            .child(self.about(cx));
        scrolling("settings-page", &self.page_scroll, page)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use gpui_component::Theme;
    use space_hunter_core::volume::VolumeEntry;

    use super::super::Shell;
    use super::*;
    use crate::session::testing::{Fake, numbered, tree_of};
    use crate::session::{Compared, Saving, VolumeState, WhyNot};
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
    fn problems_come_first(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_config("[ui]\ntheme = 'blue'\n[protect]\npaths = ['x']\n");
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let mut place = |what: &'static str| cx.debug_bounds(what).expect(what);
        let last = place("problem-1");
        for part in ["appearance", "files", "paths-and-rules", "about"] {
            assert!(last.bottom() <= place(part).top(), "{part}");
        }
    }

    /// The file says it all (R42): nothing may look as if it could be
    /// changed here.
    #[gpui::test]
    fn nothing_here_looks_editable(cx: &mut TestAppContext) {
        let code = include_str!("settings.rs")
            .split("mod tests")
            .next()
            .unwrap();
        for control in ["Switch", "Checkbox", "Input", "Select", "Radio", "Slider"] {
            for made in ["::new(", "State"] {
                assert!(!code.contains(&format!("{control}{made}")), "{control}");
            }
        }
        let fake = Fake::with(&["C:\\"]);
        let config = "[ui]\ntheme = 'dark'\n[protect]\npaths = ['C:\\a']\n";
        fake.set_config(config);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for value in ["theme", "protect-0"] {
            click(value, &fake, cx);
            cx.simulate_keystrokes("space l i g h t enter");
            fake.run_jobs(cx);
        }
        assert_eq!(fake.config(), config);
        assert!(cx.read(|cx| Theme::global(cx).is_dark()));
        assert!(cx.debug_bounds("config-load").is_some());
    }

    /// With Tab or a screen reader, one is never on a button out of sight.
    #[gpui::test]
    fn page_follows_the_focus(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        let in_sight = |what, cx: &mut VisualTestContext| {
            let b = cx.debug_bounds(what).expect("not there");
            b.top() >= px(0.) && b.bottom() <= px(480.)
        };
        assert!(!in_sight("licenses", cx));
        let mut seen = false;
        for _ in 0..20 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            seen |= in_sight("licenses", cx);
        }
        assert!(seen);
    }

    #[gpui::test]
    fn paths_are_copied(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for (what, end) in [
            ("copy-config-path", "space-hunter.toml"),
            ("copy-log", "space-hunter.log"),
        ] {
            click(what, &fake, cx);
            let copied = cx.read_from_clipboard().and_then(|c| c.text());
            assert!(copied.is_some_and(|c| c.ends_with(end)), "{what}");
        }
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

    const HOUR: i64 = 60 * 60 * 10_000_000;

    fn kept(session: &Entity<Session>, cx: &VisualTestContext) -> (usize, bool) {
        session.read_with(cx, |s, _| {
            let kept = s.kept_snapshots().unwrap().as_ref().unwrap();
            (kept.count, kept.bytes > 0)
        })
    }

    #[gpui::test]
    fn page_shows_count_and_size(cx: &mut TestAppContext) {
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(numbered("C:\\")));
        fake.add_snapshot("D:\\", -HOUR, |root| tree_of(root, 0));
        let (session, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        assert_eq!(kept(&session, cx), (1, true));
        // One more is saved while the page is open.
        session.update(cx, |s, cx| s.scan("C:\\", cx));
        fake.run_jobs(cx);
        assert_eq!(kept(&session, cx), (2, true));
        click("copy-snapshot-folder", &fake, cx);
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.unwrap(), r"C:\data\Snapshots");
    }

    #[gpui::test]
    fn deleting_asks_first(cx: &mut TestAppContext) {
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(numbered("C:\\")));
        fake.add_snapshot("C:\\", -HOUR, |root| tree_of(root, 0));
        let (session, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        session.update(cx, |s, cx| s.scan("C:\\", cx));
        fake.run_jobs(cx);
        let scanned = session.read_with(cx, |s, _| match s.state("C:\\") {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        });
        session.update(cx, |s, cx| s.open_growth(&scanned, cx));
        fake.run_jobs(cx);
        cx.simulate_resize(gpui::size(px(1000.), px(1600.)));
        assert!(cx.debug_bounds("ask-delete").is_none());
        click("delete-snapshots", &fake, cx);
        assert!(cx.debug_bounds("ask-delete").is_some());
        assert_eq!(fake.snapshots().len(), 2);
        click("delete-no", &fake, cx);
        assert!(cx.debug_bounds("ask-delete").is_none());
        assert_eq!(fake.snapshots().len(), 2);
        click("delete-snapshots", &fake, cx);
        click("delete-yes", &fake, cx);
        assert!(fake.snapshots().is_empty());
        assert_eq!(kept(&session, cx), (0, false));
        assert!(cx.debug_bounds("ask-delete").is_none());
        // Nothing is said about growth since one that is gone.
        session.read_with(cx, |s, _| {
            let growth = s.growth("C:\\").unwrap();
            assert!(matches!(growth.compared, Compared::First));
            assert_eq!(growth.saving, Saving::Off(WhyNot::Deleted));
            assert!(growth.earlier.is_empty() && growth.with.is_none());
        });
        // There is nothing left to ask about.
        click("delete-snapshots", &fake, cx);
        assert!(cx.debug_bounds("ask-delete").is_none());
    }

    #[gpui::test]
    fn what_could_not_be_deleted_is_told(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.add_snapshot("C:\\", -HOUR, |root| tree_of(root, 0));
        fake.fail("delete");
        let (session, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1000.), px(1600.)));
        click("delete-snapshots", &fake, cx);
        click("delete-yes", &fake, cx);
        assert_eq!(kept(&session, cx), (1, true));
        assert!(cx.debug_bounds("notice").is_some());
    }

    #[gpui::test]
    fn delete_is_off_while_comparing(cx: &mut TestAppContext) {
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(numbered("C:\\")));
        fake.add_snapshot("C:\\", -HOUR, |root| tree_of(root, 0));
        let (session, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1000.), px(1600.)));
        click("delete-snapshots", &fake, cx);
        session.update(cx, |s, cx| s.scan("C:\\", cx));
        // The Scan has ended, and its Snapshot is being saved.
        fake.run_one(cx);
        assert!(session.read_with(cx, |s, _| s.uses_snapshots()));
        let yes = cx.debug_bounds("delete-yes").expect("not asked");
        cx.simulate_click(yes.center(), Modifiers::default());
        fake.run_jobs(cx);
        assert_eq!(fake.snapshots().len(), 2);
        // Also if somebody asks for it in another way.
        let scanned = session.read_with(cx, |s, _| match s.state("C:\\") {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        });
        session.update(cx, |s, cx| {
            s.open_growth(&scanned, cx);
            s.delete_snapshots(|_, _| panic!("done"), cx);
        });
        fake.run_jobs(cx);
        assert_eq!(fake.snapshots().len(), 2);
    }

    #[gpui::test]
    fn leads_there_and_back(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.fail("setup");
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        assert!(cx.debug_bounds("config-load").is_some());
        click("licenses", &fake, cx);
        click("all-volumes", &fake, cx);
        assert!(cx.debug_bounds("config-load").is_none());
        assert!(cx.debug_bounds("scan-C:\\").is_some());
    }

    #[gpui::test]
    fn address_of_the_releases_is_copied(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1000.), px(1500.)));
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
        cx.simulate_resize(gpui::size(px(1000.), px(1800.)));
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

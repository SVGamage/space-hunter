//! The settings file, what was loaded from it, and what this app is.

use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight,
    KeyDownEvent, Pixels, Role, ScrollHandle, SharedString, UniformListScrollHandle, Window, div,
    img, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{ActiveTheme, Disableable, Icon, IconName, Sizable};
use space_hunter_core::config::{ConfigProblem, ThemeSetting};
use space_hunter_core::view::format::display_name;

use super::icons::{APP_ICON, Extra};
use super::parts::{InSight, button, card, heading, risk_tag, scrolling, subheading, tag, text};
use super::theme::{
    BOX_CORNER, CARD_CORNER, CELL_CORNER, HEADLINE, NOTE, PART_CORNER, SMALL, card_shadow, edge,
    soft_blue, tint, window_picture,
};
use super::update::UpdatePart;
use super::{LEFT, RIGHT};
use crate::session::{ConfigFile, Session, Update};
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
/// The list of parts stands beside them from this width of the window on, and
/// above them in a narrower one.
const BESIDE_FROM: Pixels = px(960.);
const LIST: Pixels = px(208.);
const WIDEST: Pixels = px(820.);
/// Behind the icon of a line.
const TILE: Pixels = px(36.);

/// One of the short pages that the settings are made of.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(super) enum Part {
    General,
    Protection,
    Snapshots,
    Updates,
    About,
}

impl Part {
    const ALL: [Part; 5] = [
        Part::General,
        Part::Protection,
        Part::Snapshots,
        Part::Updates,
        Part::About,
    ];

    fn look(self) -> (&'static str, Icon, &'static str) {
        match self {
            Part::General => ("part-general", Extra::Sliders.into(), strings::GENERAL),
            Part::Protection => ("part-protection", Extra::Shield.into(), strings::PROTECTION),
            Part::Snapshots => ("part-snapshots", Extra::Camera.into(), strings::SNAPSHOTS),
            Part::Updates => ("part-updates", Extra::Download.into(), strings::UPDATES),
            Part::About => ("part-about", IconName::Info.into(), strings::ABOUT),
        }
    }
}

pub struct SettingsView {
    pub(super) session: Entity<Session>,
    pub(super) page_scroll: ScrollHandle,
    pub(super) part: Part,
    pub(super) update: UpdatePart,
    licenses: bool,
    lines: Rc<[&'static str]>,
    lines_focus: FocusHandle,
    lines_scroll: UniformListScrollHandle,
    /// Something could not be opened or deleted.
    notice: Option<String>,
    /// The user is asked whether to delete all Snapshots.
    asks: bool,
    /// Of the button that asks, and of the one that leaves them.
    delete_focus: FocusHandle,
    keep_focus: FocusHandle,
}

impl SettingsView {
    pub fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        session.update(cx, |s, cx| {
            s.load_config(cx);
            s.count_snapshots(cx);
        });
        let update = UpdatePart::new(&session, cx);
        // An update that was begun goes on where it was, and one that failed
        // says why.
        let part = match session.read(cx).update() {
            Update::NotAsked | Update::Newest(_) => Part::General,
            _ => Part::Updates,
        };
        SettingsView {
            update,
            session,
            part,
            page_scroll: ScrollHandle::new(),
            licenses: false,
            lines: LICENSES.lines().collect(),
            lines_focus: cx.focus_handle().tab_stop(true),
            lines_scroll: UniformListScrollHandle::new(),
            notice: None,
            asks: false,
            delete_focus: cx.focus_handle().tab_stop(true),
            keep_focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub(super) fn choose(&mut self, part: Part, cx: &mut Context<Self>) {
        self.part = part;
        self.asks = false;
        self.page_scroll.set_offset(Default::default());
        cx.notify();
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

    /// The five parts, with a sign where something is wrong or waits.
    fn parts(&self, beside: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let session = self.session.read(cx);
        let (trouble, waits) = (session.has_config_problem(), session.has_update());
        let failed = session.has_update_failed();
        let theme = cx.theme();
        let (danger, blue) = (theme.danger, theme.primary);
        let (ink, muted) = (theme.foreground, theme.muted_foreground);
        let (back, line, shadow) = (theme.background, theme.ring, card_shadow(cx));
        let contrast = super::theme::current(cx).windows.contrast.is_some();
        let all = Part::ALL.map(|part| {
            let (id, icon, name) = part.look();
            let on = part == self.part;
            let sign = match part {
                Part::General if trouble => Some((strings::SETTINGS_MISTAKE, true)),
                Part::Updates if failed => Some((strings::UPDATE_FAILED, true)),
                Part::Updates if waits => Some((strings::UPDATE_WAITS, false)),
                _ => None,
            };
            let says = match sign {
                Some((what, _)) => format!("{name}. {what}"),
                None => name.into(),
            };
            let sign = sign.map(|(_, wrong)| {
                let sign = div()
                    .debug_selector(move || format!("{id}-sign"))
                    .flex_none();
                match wrong {
                    true => sign
                        .text_color(danger)
                        .child(Icon::new(IconName::TriangleAlert).small()),
                    false => sign.size(px(8.)).rounded(px(4.)).bg(blue),
                }
            });
            let inside = div()
                .w_full()
                .flex()
                .items_center()
                .gap_3()
                .child(icon.small().flex_none())
                .child(div().flex_1().text_left().child(name))
                .children(sign);
            Button::new(id)
                .debug_selector(move || id.into())
                .ghost()
                .toggled(on)
                .accessibility_label(says)
                .when(beside, |button| button.w_full())
                .h(px(40.))
                .px_3()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { ink } else { muted })
                .when(on, |button| button.bg(back).shadow(shadow.clone()))
                .when(on && contrast, |button| {
                    button.border_1().border_color(line)
                })
                .child(inside)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(part, cx)))
        });
        div()
            .id("settings-parts")
            .role(Role::Group)
            .aria_label(strings::SETTINGS)
            .flex_none()
            .flex()
            .gap_1()
            .when(beside, |list| list.w(LIST).flex_col())
            .when(!beside, |list| list.flex_wrap())
            .children(all)
    }

    /// What is wrong in the file comes before all that it says.
    fn problems(&self, file: &ConfigFile, cx: &mut Context<Self>) -> Option<InSight> {
        let problems = &file.config.problems;
        if problems.is_empty() {
            return None;
        }
        let buttons = self.buttons(Some(file), cx);
        let theme = cx.theme();
        let danger = theme.danger;
        let line = |(i, problem): (usize, &ConfigProblem)| {
            let at = problem.line.map(|line| {
                tag(cx)
                    .border_color(edge(danger, cx))
                    .text_color(danger)
                    .child(strings::line(line))
            });
            div()
                .id(("problem", i))
                .debug_selector(move || format!("problem-{i}"))
                .role(Role::Label)
                .aria_value(strings::config_problem(problem))
                .flex()
                .items_start()
                .gap_3()
                .px_3()
                .py_2()
                .rounded(BOX_CORNER)
                .bg(theme.table_hover)
                .children(at)
                .child(div().flex_1().min_w_0().child(problem.message.clone()))
        };
        let lines = problems.iter().take(SHOWN).enumerate().map(line);
        let more = problems.len().saturating_sub(SHOWN);
        let more = (more > 0).then(|| text("more-problems", strings::more_problems(more)));
        let title = text("problems", strings::PROBLEMS_IN_FILE).font_weight(FontWeight::SEMIBOLD);
        let path = place("problems-path", file.path.display().to_string(), cx);
        let head = div()
            .flex()
            .gap_4()
            .child(
                tile(IconName::TriangleAlert, cx)
                    .bg(tint(danger, 0.1, cx))
                    .text_color(danger),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title)
                    .child(path)
                    .child(div().pt_2().child(buttons)),
            );
        let card = card(cx)
            .debug_selector(|| "problems".into())
            .border_color(danger)
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(head)
            .children(lines)
            .children(more);
        Some(InSight::new("problems-card", &self.page_scroll, card))
    }

    /// Pictures of the themes. They can't be chosen here, and must not look
    /// like it: only the file says it (R178).
    fn theme(&self, file: &ConfigFile, cx: &mut Context<Self>) -> InSight {
        let set = file.config.theme;
        // Without a file, the way to make one is right below.
        let change = file.exists.then(|| Self::edit("theme-change", file, cx));
        let line = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let all = [
            ThemeSetting::System,
            ThemeSetting::Light,
            ThemeSetting::Dark,
        ];
        let pictures = all.map(|theme| {
            let on = theme == set;
            let picture = div()
                .h(px(84.))
                .rounded(BOX_CORNER)
                .border_1()
                .border_color(line)
                .child(theme_picture(theme));
            let name = div()
                .flex()
                .items_center()
                .gap_2()
                .when(!on, |name| name.text_color(muted))
                .child(strings::theme(theme))
                .children(on.then(|| {
                    tag(cx)
                        .debug_selector(|| "theme-in-use".into())
                        .child(strings::IN_USE)
                }));
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(picture)
                .child(name)
        });
        let pictures = div()
            .id("theme")
            .debug_selector(|| "theme".into())
            .role(Role::Label)
            .aria_value(strings::say(strings::THEME, strings::theme(set)))
            .px_4()
            .pb_4()
            .flex()
            .gap_3()
            .children(pictures);
        let in_file = text("theme-in-file", strings::THEME_IN_FILE)
            .debug_selector(|| "theme-in-file".into())
            .text_size(NOTE)
            .text_color(muted);
        let title = subheading("appearance", strings::THEME);
        let card = card(cx)
            .debug_selector(|| "appearance".into())
            .child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .child(title.flex_1())
                    .children(change),
            )
            .child(pictures)
            .child(row(cx).child(in_file));
        InSight::new("theme-card", &self.page_scroll, card)
    }

    fn protection(&self, file: &ConfigFile, cx: &mut Context<Self>) -> Div {
        let how = self.how_to_change(Some(file), true, cx);
        let muted = cx.theme().muted_foreground;
        let (rules, protect) = (&file.config.rules, &file.config.protect);
        let paths = list("protect", protect.iter().map(|p| display_name(p)));
        let mono = cx.theme().mono_font_family.clone();
        let paths = paths.map(|p| p.font_family(mono.clone()).text_color(muted));
        let paths = below().children(paths);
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
        let rules_shown = below().children(rules_shown).children(more);
        let count = |id: &'static str, n: String| {
            text(id, n)
                .debug_selector(move || id.into())
                .text_size(NOTE)
                .text_color(muted)
        };
        section("paths-and-rules", strings::PATHS_AND_RULES, cx)
            .child(entry(
                tile(Extra::Shield, cx),
                strings::OWN_PROTECTED_PATHS,
                vec![
                    count("protected", strings::protected_paths(protect.len())).into_any_element(),
                    paths.into_any_element(),
                ],
                None,
                cx,
            ))
            .child(entry(
                tile(Extra::List, cx),
                strings::CUSTOM_RULES_ROW,
                vec![
                    count("rules", strings::custom_rules(rules.len())).into_any_element(),
                    rules_shown.into_any_element(),
                ],
                None,
                cx,
            ))
            .child(how)
    }

    /// Where all that is shown here can be changed.
    fn how_to_change(
        &self,
        file: Option<&ConfigFile>,
        buttons: bool,
        cx: &mut Context<Self>,
    ) -> InSight {
        let says = match file {
            Some(file) if !file.exists => text("no-file", strings::NO_SETTINGS_FILE),
            _ => text("how-to-change", strings::HOW_TO_CHANGE)
                .debug_selector(|| "how-to-change".into()),
        };
        let row = row(cx)
            .flex_col()
            .items_start()
            .gap_3()
            .child(says.text_size(NOTE).text_color(cx.theme().muted_foreground))
            .children(buttons.then(|| self.buttons(file, cx)));
        InSight::new("file-buttons", &self.page_scroll, row)
    }

    fn files(&self, file: Option<&ConfigFile>, cx: &mut Context<Self>) -> Div {
        let part = section("files", strings::FILES_PART, cx);
        // With mistakes, the buttons are next to those.
        let wrong = file.is_some_and(|file| !file.config.problems.is_empty());
        let how = self.how_to_change(file, !wrong, cx);
        let Some(file) = file else {
            return part.child(how);
        };
        let icon = IconName::FileText;
        part.child(self.path("config-path", icon, strings::SETTINGS_FILE, &file.path, cx))
            .child(how)
            .child(self.path("log", Extra::Clock, strings::LOG_OF_CLEANUPS, &file.log, cx))
    }

    /// Where something is kept, and a button that copies it.
    fn path(
        &self,
        id: &'static str,
        icon: impl Into<Icon>,
        what: &'static str,
        path: &Path,
        cx: &App,
    ) -> InSight {
        let shown = path.display().to_string();
        let copied = shown.clone();
        let copy = Button::new((id, 0usize))
            .debug_selector(move || format!("copy-{id}"))
            .icon(IconName::Copy)
            .label(strings::COPY)
            .accessibility_label(strings::copy_of(what))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            });
        let place = place(id, shown, cx).aria_label(what).into_any_element();
        let copy = Some(copy.into_any_element());
        let row = entry(tile(icon, cx), what, vec![place], copy, cx);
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
        let change = file.exists.then(|| {
            Self::edit("snapshots-change", file, cx).debug_selector(|| "snapshots-change".into())
        });
        let muted = cx.theme().muted_foreground;
        let quiet = |line: gpui::Stateful<Div>| line.text_size(NOTE).text_color(muted);
        let first = card(cx)
            .debug_selector(|| "snapshots".into())
            .p_4()
            .flex()
            .gap_4()
            .child(
                tile(Extra::Camera, cx)
                    .size(px(56.))
                    .rounded(BOX_CORNER)
                    .bg(soft_blue(cx))
                    .text_color(cx.theme().link),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(quiet(text("kept-now", strings::KEPT_NOW)))
                    .child(
                        text("kept-snapshots", kept)
                            .debug_selector(|| "kept-snapshots".into())
                            .text_size(HEADLINE)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(quiet(text("about-snapshots", strings::ABOUT_SNAPSHOTS)).pt_1()),
            );
        let saved = entry(
            tile(Extra::Zap, cx),
            strings::SAVED_BY_ITSELF,
            vec![quiet(text("save-snapshots", saved)).into_any_element()],
            change.map(IntoElement::into_any_element),
            cx,
        );
        let last = match self.asks && count > 0 {
            true => self.question(count, busy, cx),
            false => {
                let ask = cx.listener(|this, _, window, cx| {
                    this.asks = true;
                    this.keep_focus.focus(window, cx);
                    cx.notify();
                });
                let delete = button("delete-snapshots", strings::DELETE_SNAPSHOTS)
                    .track_focus(&self.delete_focus)
                    .disabled(busy || count == 0)
                    .on_click(ask);
                row(cx)
                    .child(tile(Extra::Trash, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(quiet(text("about-deleting", strings::ABOUT_DELETING))),
                    )
                    .child(delete)
            }
        };
        let how = section("how-kept", strings::HOW_THEY_ARE_KEPT, cx)
            .child(InSight::new("saved-row", &self.page_scroll, saved))
            .child(self.path(
                "snapshot-folder",
                IconName::Folder,
                strings::SNAPSHOT_FOLDER,
                &file.snapshots,
                cx,
            ))
            .child(InSight::new(
                ("snapshots-row", usize::from(self.asks)),
                &self.page_scroll,
                last,
            ));
        div().flex().flex_col().gap_3().child(first).child(how)
    }

    /// In the place of the button that asks. Its answers aren't where that
    /// button was.
    fn question(&self, count: usize, busy: bool, cx: &mut Context<Self>) -> Div {
        let no = cx.listener(|this, _, window, cx| {
            this.asks = false;
            this.delete_focus.focus(window, cx);
            cx.notify();
        });
        let yes = cx.listener(|this, click: &ClickEvent, _, cx| {
            // The first click of the two may have been meant for the question.
            if click.click_count() > 1 {
                return;
            }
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
        let danger = cx.theme().danger;
        let answers = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                button("delete-no", strings::CANCEL)
                    .track_focus(&self.keep_focus)
                    .on_click(no),
            )
            .child(
                button("delete-yes", strings::DELETE_FOR_GOOD)
                    .danger()
                    .disabled(busy)
                    .on_click(yes),
            );
        let question = text("ask-delete", strings::ask_delete_snapshots(count))
            .debug_selector(|| "ask-delete".into());
        row(cx)
            .items_start()
            // It is the last on its card.
            .rounded_b(CARD_CORNER)
            .bg(tint(danger, 0.1, cx))
            .child(
                tile(Extra::Trash, cx)
                    .bg(tint(danger, 0.1, cx))
                    .text_color(danger),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(question)
                    .child(answers),
            )
    }

    fn changed_settings(&self, file: &ConfigFile, cx: &App) -> Div {
        let how = text("how-to-put-back", strings::HOW_TO_PUT_BACK);
        section("changed-settings", strings::CHANGED_SETTINGS, cx)
            .child(self.path(
                "reverts",
                Extra::Undo,
                strings::REVERT_FILE,
                &file.reverts,
                cx,
            ))
            .child(row(cx).child(how.text_size(NOTE).text_color(cx.theme().muted_foreground)))
    }

    /// Next to something that the file sets: the way to change it.
    fn edit(id: &'static str, file: &ConfigFile, cx: &mut Context<Self>) -> Button {
        let path = file.path.clone();
        button(id, strings::OPEN_IN_NOTEPAD).on_click(cx.listener(move |this, _, _, cx| {
            let done = this.told(cx);
            this.session
                .update(cx, |s, cx| s.open_text(&path, done, cx));
        }))
    }

    fn create(id: &'static str, cx: &mut Context<Self>) -> Button {
        button(id, strings::CREATE_FILE).on_click(cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.create_config(cx));
        }))
    }

    fn buttons(
        &self,
        file: Option<&ConfigFile>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let busy = self.session.read(cx).is_loading_config();
        let mut row = div().flex().flex_wrap().items_center().gap_2();
        if let Some(file) = file {
            if file.exists {
                let show = file.path.clone();
                let show = cx.listener(move |this, _, _, cx| {
                    let done = this.told(cx);
                    this.session
                        .update(cx, |s, cx| s.show_file(&show, done, cx));
                });
                row = row
                    .child(Self::edit("config-edit", file, cx))
                    .child(button("config-show", strings::SHOW_IN_FOLDER).on_click(show));
            } else {
                row = row.child(Self::create("config-create", cx));
            }
        }
        let load = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.load_config(cx));
        });
        row.child(button("config-load", strings::LOAD_AGAIN).on_click(load))
            .children(busy.then(|| text("config-loading", strings::LOADING_SETTINGS)))
    }

    /// Where the new version is for those who fetch it themselves.
    pub(super) fn releases(&self, alone: bool, cx: &App) -> InSight {
        // No link: the app opens no browser (R52).
        let copy = button("copy-releases", strings::COPY_ADDRESS)
            .icon(IconName::Copy)
            .on_click(|_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(strings::RELEASES.into()))
            });
        let address = place("releases", strings::RELEASES.into(), cx).into_any_element();
        let copy = Some(copy.into_any_element());
        let icon = tile(IconName::Globe, cx);
        let row = entry(icon, strings::NEW_VERSIONS, vec![address], copy, cx)
            .when(alone, |row| row.border_t_0());
        InSight::new("releases-row", &self.page_scroll, row)
    }

    fn about(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let quiet = |line: gpui::Stateful<Div>| line.text_size(NOTE).text_color(muted);
        let app = div()
            .p_4()
            .flex()
            .gap_4()
            .child(img(APP_ICON).size(px(56.)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text("version", strings::version(env!("CARGO_PKG_VERSION")))
                            .text_size(HEADLINE)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(quiet(text("offline", strings::WHEN_IT_CONNECTS))),
            );
        let app = card(cx)
            .debug_selector(|| "about".into())
            .child(app)
            .child(self.releases(false, cx));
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
            .child(
                quiet(text("built-with", strings::BUILT_WITH))
                    .flex_1()
                    .min_w_0(),
            )
            .child(button("licenses", label).flex_none().on_click(toggle));
        let mut built_in = section("built-in", strings::BUILT_IN, cx).child(InSight::new(
            "licenses-row",
            &self.page_scroll,
            built_with,
        ));
        if self.licenses {
            let lines = div().px_4().pb_4().child(self.license_lines(cx));
            built_in = built_in.child(InSight::new("license-lines-row", &self.page_scroll, lines));
        }
        div().flex().flex_col().gap_3().child(app).child(built_in)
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
            .rounded(CELL_CORNER)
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

/// Things that belong together, on a card with a title.
pub(super) fn section(id: &'static str, title: &'static str, cx: &App) -> Div {
    card(cx)
        .flex_none()
        .debug_selector(|| id.into())
        .child(div().px_4().py_3().child(subheading(id, title)))
}

/// A line of a card.
fn row(cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py_3()
        .border_t_1()
        .border_color(cx.theme().border)
}

/// The same with an icon, what it is about, what there is to say, and
/// a button at the right.
fn entry(
    icon: Div,
    what: &'static str,
    says: Vec<AnyElement>,
    button: Option<AnyElement>,
    cx: &App,
) -> Div {
    let name = text(SharedString::from(what), what).font_weight(FontWeight::SEMIBOLD);
    row(cx)
        .items_start()
        .child(icon)
        .child(div().flex_1().min_w_0().child(name).children(says))
        .children(button.map(|button| div().flex_none().child(button)))
}

fn below() -> Div {
    div().pt_1().flex().flex_col().gap_1()
}

/// What stands for a line of a card.
fn tile(icon: impl Into<Icon>, cx: &App) -> Div {
    div()
        .size(TILE)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(CELL_CORNER)
        .bg(cx.theme().table_hover)
        .text_color(cx.theme().muted_foreground)
        .child(icon.into().small())
}

/// A path or an address.
fn place(id: &'static str, path: String, cx: &App) -> gpui::Stateful<Div> {
    text(id, path)
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(NOTE)
        .text_color(cx.theme().muted_foreground)
}

/// A small window in this theme; half of each, if it is up to Windows.
fn theme_picture(theme: ThemeSetting) -> Div {
    let window = |dark: bool| {
        let [ground, card, blue, grey] = window_picture(dark);
        let line = |colour, width| div().h(px(6.)).w(width).rounded(px(3.)).bg(colour);
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt_3()
            .pl_4()
            .bg(ground)
            .child(
                div()
                    .size_full()
                    .rounded_tl(PART_CORNER)
                    .rounded_br(BOX_CORNER)
                    .bg(card)
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(line(blue, gpui::relative(0.4)))
                    .child(line(grey, gpui::relative(0.7)))
                    .child(line(grey, gpui::relative(0.55))),
            )
    };
    let left = |window: Div| window.rounded_l(BOX_CORNER);
    let right = |window: Div| window.rounded_r(BOX_CORNER);
    let windows = match theme {
        ThemeSetting::System => vec![left(window(false)), right(window(true))],
        ThemeSetting::Light => vec![left(right(window(false)))],
        ThemeSetting::Dark => vec![left(right(window(true)))],
    };
    div().size_full().flex().children(windows)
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
        let danger = cx.theme().danger;
        let read = self.session.read(cx).config_file().cloned();
        let file = read.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        let error = read.and_then(Result::err);
        let told = |id: &'static str, what: String| {
            let says = text(id, what)
                .debug_selector(move || id.into())
                .text_color(danger);
            card(cx).p_4().child(says)
        };
        let error = error.map(|e| told("config-error", e));
        let notice = self.notice.clone().map(|n| told("notice", n));
        let file = file.as_deref();
        let mut cards = div()
            .flex_1()
            .min_w_0()
            .max_w(WIDEST)
            .flex()
            .flex_col()
            .gap_3()
            .children(notice);
        cards = match self.part {
            Part::General => cards
                .children(error)
                .children(file.and_then(|f| self.problems(f, cx)))
                .children(file.map(|f| self.theme(f, cx)))
                .child(self.files(file, cx))
                .children(file.map(|f| self.changed_settings(f, cx))),
            Part::Protection => cards
                .children(error)
                .children(file.map(|f| self.protection(f, cx))),
            Part::Snapshots => cards
                .children(error)
                .children(file.map(|f| self.snapshots(f, cx))),
            Part::Updates => cards.child(self.updates(window, cx)),
            Part::About => cards.child(self.about(cx)),
        };
        let beside = window.viewport_size().width >= BESIDE_FROM;
        let parts = div()
            .flex()
            .gap_4()
            .when(!beside, |all| all.flex_col().gap_3())
            .child(self.parts(beside, cx))
            .child(cards);
        let page = div()
            .flex()
            .flex_col()
            .gap_3()
            .pl(LEFT)
            .pr(RIGHT)
            .pb_4()
            .child(heading(strings::SETTINGS))
            .child(parts);
        scrolling("settings-page", &self.page_scroll, page).size_full()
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
        click("part-protection", &fake, cx);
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
        for part in ["appearance", "files", "changed-settings"] {
            assert!(last.bottom() <= place(part).top(), "{part}");
        }
        // In the other parts a sign leads there.
        for part in ["part-protection", "part-about"] {
            click(part, &fake, cx);
            let sign = cx.debug_bounds("part-general-sign").expect("no sign");
            let line = cx.debug_bounds("part-general").unwrap();
            assert!(sign.left() >= line.left() && sign.right() <= line.right());
        }
    }

    /// Before the settings were ever opened, and until it is put right.
    #[gpui::test]
    fn the_sidebar_says_that_the_file_has_mistakes(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let fake = Fake::with(&["C:\\"]);
        fake.set_config("[ui]\ntheme = 'blue'\n");
        let session = fake.session(cx);
        let (_, cx) = cx.add_window_view(|window, cx| Shell::new(session, window, cx));
        fake.run_jobs(cx);
        for width in [720., 1400.] {
            cx.simulate_resize(gpui::size(px(width), px(900.)));
            cx.run_until_parked();
            let sign = cx.debug_bounds("settings-trouble").expect("no sign");
            let line = cx.debug_bounds("settings").unwrap();
            assert!(sign.left() >= line.left() && sign.right() <= line.right());
        }
        click("settings", &fake, cx);
        assert!(cx.debug_bounds("problem-0").is_some());
        fake.set_config("[ui]\ntheme = 'dark'\n");
        click("config-load", &fake, cx);
        for gone in ["settings-trouble", "part-general-sign", "problem-0"] {
            assert!(cx.debug_bounds(gone).is_none(), "{gone}");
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
        for (part, value) in [("part-general", "theme"), ("part-protection", "protect-0")] {
            click(part, &fake, cx);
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
        assert!(!in_sight("copy-reverts", cx));
        let mut seen = false;
        for _ in 0..20 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            seen |= in_sight("copy-reverts", cx);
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
        click("part-snapshots", &fake, cx);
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
        click("part-snapshots", &fake, cx);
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

    /// Neither a double click nor two presses of Enter delete them.
    #[gpui::test]
    fn deleting_takes_two_decisions(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.add_snapshot("C:\\", -HOUR, |root| tree_of(root, 0));
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        click("part-snapshots", &fake, cx);
        for width in [720., 1000., 1920.] {
            cx.simulate_resize(gpui::size(px(width), px(900.)));
            cx.run_until_parked();
            let ask = cx.debug_bounds("delete-snapshots").expect("no button");
            click("delete-snapshots", &fake, cx);
            let yes = cx.debug_bounds("delete-yes").expect("not asked");
            assert!(!yes.intersects(&ask), "{width}: {yes:?} {ask:?}");
            for click_count in [2, 3] {
                double(yes.center(), click_count, cx);
                fake.run_jobs(cx);
                assert_eq!(fake.snapshots().len(), 1);
            }
            // Cancel has the focus, and then the button that asked.
            for asked in [false, true] {
                cx.simulate_keystrokes("enter");
                let keystroke = gpui::Keystroke::parse("enter").unwrap();
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
                fake.run_jobs(cx);
                cx.run_until_parked();
                assert_eq!(cx.debug_bounds("ask-delete").is_some(), asked);
            }
            click("delete-no", &fake, cx);
            assert_eq!(fake.snapshots().len(), 1);
        }
    }

    /// Whatever is pressed, and however long: the key that asks can't answer.
    #[gpui::test]
    fn held_keys_delete_nothing(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.add_snapshot("C:\\", -HOUR, |root| tree_of(root, 0));
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        click("part-snapshots", &fake, cx);
        for key in ["enter", "space"] {
            // Leaves the focus on the button that asks.
            click("delete-snapshots", &fake, cx);
            click("delete-no", &fake, cx);
            for asked in [true, false, true, false] {
                let keystroke = gpui::Keystroke::parse(key).unwrap();
                for i in 0..30 {
                    cx.simulate_event(KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: i > 0,
                        prefer_character_input: false,
                    });
                    fake.run_jobs(cx);
                    assert_eq!(cx.debug_bounds("ask-delete").is_some(), !asked, "{key}");
                }
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
                fake.run_jobs(cx);
                cx.run_until_parked();
                assert_eq!(cx.debug_bounds("ask-delete").is_some(), asked, "{key}");
                assert_eq!(fake.snapshots().len(), 1);
            }
        }
    }

    /// The pictures only show it, and the line below says where it is set.
    #[gpui::test]
    fn the_theme_says_where_it_is_set(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        // The file's own comments put it the same way.
        for theme in ["\"system\"", "\"light\"", "\"dark\""] {
            assert!(strings::THEME_IN_FILE.contains(theme));
            assert!(space_hunter_core::config::CONFIG_TEMPLATE.contains(theme));
        }
        let mut before = None;
        for theme in ["", "[ui]\ntheme = 'light'\n", "[ui]\ntheme = 'dark'\n"] {
            fake.set_config(theme);
            click("config-load", &fake, cx);
            assert!(cx.debug_bounds("theme-in-file").is_some());
            let used = cx.debug_bounds("theme-in-use").expect("none is in use");
            assert!(before.is_none_or(|x| used.left() > x), "{theme}");
            before = Some(used.left());
        }
    }

    /// The buttons beside the mistakes don't say what to do with them.
    #[gpui::test]
    fn mistakes_leave_the_way_to_change_things(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        // Without a file, nothing next to the Snapshots makes one.
        click("part-snapshots", &fake, cx);
        assert!(cx.debug_bounds("snapshots-change").is_none());
        fake.set_config("[ui]\ntheme = 'blue'\n");
        click("part-general", &fake, cx);
        click("config-load", &fake, cx);
        assert!(cx.debug_bounds("problem-0").is_some());
        assert!(cx.debug_bounds("how-to-change").is_some());
        click("part-snapshots", &fake, cx);
        assert!(cx.debug_bounds("snapshots-change").is_some());
    }

    /// A later click of several at the same place.
    fn double(position: gpui::Point<Pixels>, click_count: usize, cx: &mut VisualTestContext) {
        cx.simulate_event(gpui::MouseDownEvent {
            position,
            button: gpui::MouseButton::Left,
            click_count,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position,
            button: gpui::MouseButton::Left,
            click_count,
            ..Default::default()
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn what_could_not_be_deleted_is_told(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.add_snapshot("C:\\", -HOUR, |root| tree_of(root, 0));
        fake.fail("delete");
        let (session, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1000.), px(1600.)));
        click("part-snapshots", &fake, cx);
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
        click("part-snapshots", &fake, cx);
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
        click("part-about", &fake, cx);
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
        cx.simulate_resize(gpui::size(px(1000.), px(1600.)));
        click("part-about", &fake, cx);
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
        click("part-about", &fake, cx);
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

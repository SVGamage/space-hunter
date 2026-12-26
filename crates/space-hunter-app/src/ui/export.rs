//! Saving the rows of a page as a file. A page with a way back, not one of
//! the sidebar.

use std::path::Path;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, IntoElement, KeyBinding, Role,
    ScrollHandle, SharedString, WeakEntity, Window, actions, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::{ActiveTheme, Disableable, IconName, Sizable};
use space_hunter_core::export::{Format, Separator, Which};
use space_hunter_core::search::What;
use space_hunter_core::view::format::{date, display_name, size};

use super::icons::Extra;
use super::parts::{
    Fill, InSight, button, figure_of, meter, notice, opens, scrolling, subheading, text,
};
use super::theme::PART;
use super::volume::VolumeView;
use crate::session::{Ask, Export, Saved, Scanned, Session, Step, Subject, Wish};
use crate::strings;

const WIDEST: gpui::Pixels = px(720.);
/// The choices begin next to each other.
const LABELS: gpui::Pixels = px(150.);
const LEVELS: [Option<u16>; 5] = [Some(1), Some(2), Some(3), Some(5), None];
const SEPARATORS: [Separator; 3] = [Separator::Comma, Separator::Semicolon, Separator::Tab];
/// Excel opens no more, and the first one has the headings.
const EXCEL_ROWS: u64 = (1 << 20) - 1;

const CONTEXT: &str = "Export";

actions!(
    export,
    [
        /// Back to the rows.
        Leave
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Leave, Some(CONTEXT))]);
}

/// The way to this page, next to the rows it is about.
pub fn export_button(
    id: &'static str,
    page: WeakEntity<VolumeView>,
    in_short: bool,
) -> impl IntoElement {
    Button::new(id)
        .debug_selector(|| id.into())
        .ghost()
        .small()
        .icon(Extra::FileDown)
        .when(!in_short, |b| b.label(strings::EXPORT_MORE))
        .tooltip(strings::EXPORT_TIP)
        .accessibility_label(strings::EXPORT_MORE)
        .on_click(move |_, window, cx| {
            let page = page.clone();
            // The page may be what is being updated right now.
            window.defer(cx, move |window, cx| {
                // It fails when the page is closed.
                let _ = page.update(cx, |page, cx| page.open_export(window, cx));
            });
        })
}

/// `Space Hunter C 2026-12-24.csv`. No folder names, as others may see it.
fn suggested_name(root: &str, taken: i64, offset: i32, format: Format) -> String {
    let letter = root.chars().next();
    let letter = letter.filter(char::is_ascii_alphabetic);
    let day = date(taken, offset);
    let day = day.get(..10).unwrap_or_default();
    let mut name = strings::APP_NAME.to_string();
    if let Some(letter) = letter {
        name.extend([' ', letter]);
    }
    format!("{name} {day}.{}", format.extension())
}

/// How to add up a column of sizes without counting anything twice (R122).
fn advice(wish: &Wish) -> Option<&'static str> {
    if wish.format == Format::Html {
        return None;
    }
    match &wish.subject {
        Subject::Folders {
            which: Which::FoldersAndFiles,
            levels: None,
            ..
        } => Some(strings::ADD_UP_FILES),
        Subject::Folders {
            levels: Some(1), ..
        } => None,
        Subject::Folders { .. } => Some(strings::ADD_UP_LEVEL),
        Subject::Found(results) => matches!(
            results.wanted.what,
            What::Folders | What::FilesAndFolders | What::EmptyFolders
        )
        .then_some(strings::ADD_UP_FOUND),
        Subject::Growth { .. } => Some(strings::ADD_UP_CHANGES),
        Subject::Kinds { .. } => None,
    }
}

/// How far it is, as far as it is shown.
enum Now {
    Choosing(Option<String>),
    /// What is asked, and the words for no and for yes.
    Asking([&'static str; 3]),
    Writing {
        done: u64,
        stopping: bool,
    },
    Done(Result<Saved, String>),
}

impl Now {
    fn of(step: &Step) -> Now {
        match step {
            Step::Choosing(problem) => Now::Choosing(problem.clone()),
            Step::Asking(ask) => Now::Asking(match ask {
                Ask::Synced(_) => [
                    strings::EXPORT_SYNCED,
                    strings::OTHER_FOLDER,
                    strings::SAVE_ANYWAY,
                ],
                Ask::Replace(_) => [strings::EXPORT_REPLACE, strings::CANCEL, strings::REPLACE],
                Ask::InUse(_) => [strings::EXPORT_IN_USE, strings::CANCEL, strings::TRY_AGAIN],
            }),
            Step::Writing(writing) => Now::Writing {
                done: writing.progress.rows(),
                stopping: writing.is_stopping(),
            },
            Step::Done(result) => Now::Done(result.clone()),
        }
    }
}

/// Said by a screen reader when it appears, and not seen.
fn announced(id: &'static str, says: impl Into<SharedString>) -> AnyElement {
    LiveRegion::new(id, says)
        .absolute()
        .size_0()
        .overflow_hidden()
        .into_any_element()
}

fn drive(path: &Path) -> Option<char> {
    let first = path.to_string_lossy().chars().next();
    first.map(|c| c.to_ascii_uppercase())
}

pub struct ExportView {
    page: WeakEntity<VolumeView>,
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// Windows' dialog is open.
    in_dialog: bool,
    /// File Explorer did not open.
    no_explorer: Option<String>,
    /// Which of the steps was drawn last.
    step: Option<std::mem::Discriminant<Step>>,
}

impl ExportView {
    pub fn new(
        page: WeakEntity<VolumeView>,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_in(&session, window, |this, _, window, cx| {
            let step = this.export(cx).map(|e| std::mem::discriminant(&e.step));
            if step != this.step {
                this.step = step;
                this.no_explorer = None;
                if step.is_none() {
                    // It was closed, and there is nothing to show.
                    this.leave(window, cx);
                }
                // The buttons go, and must not take the keyboard with them.
                if this.focus.contains_focused(window, cx) {
                    this.focus(window, cx);
                }
            }
            cx.notify();
        })
        .detach();
        ExportView {
            page,
            session,
            scanned,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            in_dialog: false,
            no_explorer: None,
            step: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    fn root(&self) -> &str {
        &self.scanned.volume.root
    }

    fn export<'a>(&self, cx: &'a App) -> Option<&'a Export> {
        self.session.read(cx).export(self.root())
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Wish)) {
        let root = self.scanned.volume.root.clone();
        self.session
            .update(cx, |s, cx| s.change_export(&root, change, cx));
    }

    fn change_folders(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Which, &mut Option<u16>),
    ) {
        self.change(cx, |wish| {
            if let Subject::Folders { which, levels, .. } = &mut wish.subject {
                change(which, levels);
            }
        });
    }

    fn on_session(
        &self,
        act: fn(&mut Session, &str, &mut Context<Session>),
        cx: &mut Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, _, cx| {
            let root = this.scanned.volume.root.clone();
            this.session.update(cx, |s, cx| act(s, &root, cx));
        })
    }

    fn leave(&self, window: &mut Window, cx: &mut App) {
        let page = self.page.clone();
        // The page may be what is being updated right now.
        window.defer(cx, move |window, cx| {
            // It fails when the page is closed.
            let _ = page.update(cx, |page, cx| page.leave_export(window, cx));
        });
    }

    /// Opens Windows' dialog, in the folder that was used last: Windows
    /// remembers it, and the app doesn't.
    fn save_as(&mut self, cx: &mut Context<Self>) {
        let Some(export) = self.export(cx).filter(|_| !self.in_dialog) else {
            return;
        };
        let format = export.wish.format;
        let taken = self.scanned.taken;
        let offset = self.session.read(cx).utc_offset()(taken);
        let name = suggested_name(self.root(), taken, offset, format);
        let answer = cx.prompt_for_new_path(Path::new(""), Some(&name));
        self.in_dialog = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            // It fails when the page is closed.
            let _ = this.update(cx, |this, cx| {
                this.in_dialog = false;
                cx.notify();
                let root = this.scanned.volume.root.clone();
                this.session.update(cx, |s, cx| match answer {
                    Ok(Ok(Some(file))) => s.save_export(&root, &file, cx),
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => s.no_dialog(&root, strings::dialog_failed(&e), cx),
                    Err(_) => s.no_dialog(&root, strings::DIALOG_BROKE_OFF.into(), cx),
                });
            });
        })
        .detach();
    }

    fn show_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let done = move |result: std::io::Result<()>, cx: &mut App| {
            let problem = result.err().map(|e| strings::explorer_failed(&e));
            // It fails when the page is closed.
            let _ = this.update(cx, |this, cx| {
                this.no_explorer = problem;
                cx.notify();
            });
        };
        self.session.update(cx, |s, cx| s.show_file(path, done, cx));
    }

    /// A name, and what there is to choose.
    fn line(&self, id: &'static str, name: &'static str, choice: impl IntoElement) -> AnyElement {
        let line = div()
            .id(id)
            .role(Role::Group)
            .aria_label(name)
            .flex()
            .items_center()
            .gap_3()
            .min_h(px(32.))
            .child(div().flex_none().w(LABELS).child(name))
            .child(div().flex_1().min_w_0().flex().child(choice));
        InSight::new((id, 1usize), &self.scroll, line).into_any_element()
    }

    fn radios(
        id: &'static str,
        now: usize,
        names: [(&'static str, &'static str); 2],
        set: fn(&mut Self, usize, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let radios =
            names.map(|(id, name)| Radio::new(id).debug_selector(move || id.into()).label(name));
        RadioGroup::horizontal(id)
            .gap_x_6()
            .gap_y_1()
            .selected_index(Some(now))
            .children(radios)
            .on_click(cx.listener(move |this, i: &usize, _, cx| set(this, *i, cx)))
    }

    /// A button that says what is chosen, with all there is to choose from.
    fn menu<T: Copy + PartialEq + 'static>(
        id: &'static str,
        name: &'static str,
        now: T,
        all: Vec<(T, String)>,
        set: fn(&mut Self, T, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<T> {
        let label = all.iter().find(|(value, _)| *value == now);
        let label = label.map_or(String::new(), |(_, says)| says.clone());
        let view = cx.weak_entity();
        let button = Button::new(id)
            .debug_selector(|| id.into())
            .small()
            .outline()
            .label(label.clone())
            .accessibility_label(strings::say(name, &label))
            .dropdown_caret(true);
        opens(button).dropdown_menu(move |menu, _, _| {
            all.iter().fold(menu, |menu, (value, says)| {
                let (view, value) = (view.clone(), *value);
                let item = PopupMenuItem::new(says.clone())
                    .checked(value == now)
                    .on_click(move |_, _, cx| {
                        // It fails when the page is closed.
                        let _ = view.update(cx, |v, cx| set(v, value, cx));
                    });
                menu.item(item)
            })
        })
    }

    fn choices(&self, wish: &Wish, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let format = Self::radios(
            "export-format",
            usize::from(wish.format == Format::Html),
            [
                ("export-csv", strings::AS_CSV),
                ("export-html", strings::AS_HTML),
            ],
            |this, i, cx| {
                let format = [Format::Csv, Format::Html][i];
                this.change(cx, |wish| wish.format = format);
            },
            cx,
        );
        let mut lines = vec![self.line("export-as", strings::EXPORT_AS, format)];
        if let &Subject::Folders { which, levels, .. } = &wish.subject {
            let rows = Self::radios(
                "export-which",
                usize::from(which == Which::FoldersAndFiles),
                [
                    ("export-folders", strings::ONLY_FOLDERS),
                    ("export-files", strings::FOLDERS_AND_FILES),
                ],
                |this, i, cx| {
                    let to = [Which::Folders, Which::FoldersAndFiles][i];
                    this.change_folders(cx, |which, _| *which = to);
                },
                cx,
            );
            lines.push(self.line("export-rows", strings::ROWS, rows));
            let levels = Self::menu(
                "export-levels",
                strings::LEVELS,
                levels,
                LEVELS.map(|l| (l, strings::levels(l))).into(),
                |this, to, cx| this.change_folders(cx, |_, levels| *levels = to),
                cx,
            );
            lines.push(self.line("export-depth", strings::LEVELS, levels));
        }
        if wish.format == Format::Csv {
            let usual = self.session.read(cx).list_separator();
            let separator = Self::menu(
                "export-separator",
                strings::BETWEEN_COLUMNS,
                wish.separator,
                SEPARATORS
                    .map(|s| (s, strings::separator(s, s == usual)))
                    .into(),
                |this, to, cx| this.change(cx, |wish| wish.separator = to),
                cx,
            );
            lines.push(self.line("export-between", strings::BETWEEN_COLUMNS, separator));
        }
        lines
    }

    /// What to know before saving.
    fn says(&self, wish: &Wish, cx: &App) -> Vec<&'static str> {
        let session = self.session.read(cx);
        let mut says = Vec::from_iter(advice(wish));
        if !matches!(wish.subject, Subject::Kinds { .. }) {
            says.push(match session.elevated() {
                true => strings::FILE_LISTS_NAMES_OF_ALL,
                false => strings::FILE_LISTS_NAMES,
            });
        }
        if session.elevated() {
            says.push(match session.other_account() {
                true => strings::DIALOG_OF_OTHER_ACCOUNT,
                false => strings::MAPPED_DRIVES_MISSING,
            });
        }
        says
    }

    /// What went wrong, seen and announced.
    fn problem(why: String, cx: &App) -> [AnyElement; 2] {
        let icon = IconName::TriangleAlert;
        [
            announced("export-went-wrong", why.clone()),
            notice("export-problem", icon, why, cx).into_any_element(),
        ]
    }

    fn choosing(
        &self,
        wish: &Wish,
        rows: Option<u64>,
        problem: Option<String>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut parts = Vec::new();
        parts.extend(problem.into_iter().flat_map(|why| Self::problem(why, cx)));
        let choices = self.choices(wish, cx);
        parts.push(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(choices)
                .into_any_element(),
        );
        let count = match rows {
            None => strings::COUNTING.to_string(),
            Some(all) => {
                let rows = wish.rows_of(all);
                strings::rows_to_export(rows, all, wish.format.estimate(rows))
            }
        };
        parts.push(
            div()
                .debug_selector(|| "export-count".into())
                .child(LiveRegion::new("export-count", count))
                .into_any_element(),
        );
        if wish.format == Format::Csv && rows.is_some_and(|n| n > EXCEL_ROWS) {
            let says = match wish.subject {
                Subject::Folders { .. } => strings::TOO_MANY_FOLDERS_FOR_EXCEL,
                _ => strings::TOO_MANY_FOR_EXCEL,
            };
            let warning = notice("export-too-many", IconName::TriangleAlert, says, cx);
            parts.push(warning.into_any_element());
        }
        let muted = cx.theme().muted_foreground;
        let says = self.says(wish, cx);
        let last = says.len().saturating_sub(1);
        let says = says.into_iter().enumerate().map(|(i, says)| {
            text(("export-says", i), says).when(i == last, |line| {
                line.debug_selector(|| "export-says-last".into())
            })
        });
        parts.push(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_color(muted)
                .children(says)
                .into_any_element(),
        );
        let buttons = [
            button("export-cancel", strings::CANCEL)
                .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
            button("export-save", strings::SAVE_AS)
                .primary()
                .disabled(self.in_dialog)
                .on_click(cx.listener(|this, _, _, cx| this.save_as(cx))),
        ];
        parts.push(self.buttons(buttons));
        parts
    }

    fn buttons<const N: usize>(&self, buttons: [Button; N]) -> AnyElement {
        let line = div().flex().flex_wrap().gap_2().pt_2().children(buttons);
        InSight::new("export-buttons", &self.scroll, line).into_any_element()
    }

    /// What is asked, and its answers: first the one that changes nothing.
    fn asking(
        &self,
        [says, no, yes]: [&'static str; 3],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let synced = says == strings::EXPORT_SYNCED;
        let buttons = [(false, "export-no", no), (true, "export-yes", yes)];
        let buttons = buttons.map(|(yes, id, name)| {
            button(id, name).on_click(cx.listener(move |this, _, _, cx| {
                let root = this.scanned.volume.root.clone();
                this.session
                    .update(cx, |s, cx| s.answer_export(&root, yes, cx));
                if synced && !yes {
                    this.save_as(cx);
                }
            }))
        });
        let icon = IconName::TriangleAlert;
        vec![
            announced("export-asks", says),
            notice("export-question", icon, says, cx).into_any_element(),
            self.buttons(buttons),
        ]
    }

    fn writing(
        &self,
        done: u64,
        all: Option<u64>,
        stopping: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let share = all.map_or(0., |all| done as f32 / all.max(1) as f32);
        let stop = button("export-stop", strings::STOP)
            .disabled(stopping)
            .on_click(self.on_session(Session::stop_export, cx));
        vec![
            text("export-progress", strings::rows_written(done, all))
                .debug_selector(|| "export-progress".into())
                .into_any_element(),
            meter(share.min(1.), Fill::Normal, cx).into_any_element(),
            self.buttons([stop]),
        ]
    }

    fn done(&self, result: Result<Saved, String>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let close = button("export-close", strings::CLOSE)
            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx)));
        let saved = match result {
            Ok(saved) => saved,
            Err(why) => {
                let mut parts = Vec::from(Self::problem(why, cx));
                parts.push(self.buttons([close]));
                return parts;
            }
        };
        let wide: Vec<u16> = {
            use std::os::windows::ffi::OsStrExt;
            saved.path.as_os_str().encode_wide().collect()
        };
        let path = display_name(&wide);
        let mut parts = vec![
            announced("export-is-saved", strings::say(strings::SAVED, &path)),
            figure_of(PART, strings::SAVED, path, cx)
                .debug_selector(|| "export-saved".into())
                .into_any_element(),
            text(
                "export-size",
                strings::rows_and_size(saved.rows, &size(saved.bytes)),
            )
            .into_any_element(),
        ];
        if drive(&saved.path) == drive(Path::new(self.root())) {
            let muted = cx.theme().muted_foreground;
            parts.push(
                text("export-not-in-scan", strings::NOT_IN_THE_SCAN)
                    .text_color(muted)
                    .into_any_element(),
            );
        }
        if let Some(why) = self.no_explorer.clone() {
            parts.extend(Self::problem(why, cx));
        }
        let file = saved.path;
        let show = button("export-show", strings::SHOW_IN_EXPLORER)
            .on_click(cx.listener(move |this, _, _, cx| this.show_file(&file, cx)));
        parts.push(if self.session.read(cx).can_export_again(self.root()) {
            let again = button("export-again", strings::EXPORT_AGAIN)
                .on_click(self.on_session(Session::export_again, cx));
            self.buttons([show, again, close])
        } else {
            self.buttons([show, close])
        });
        parts
    }
}

impl ExportView {
    /// What it is about, and all below that.
    fn body(&self, cx: &mut Context<Self>) -> Option<(String, Vec<AnyElement>)> {
        let export = self.export(cx)?;
        let (title, rows) = (export.title.clone(), export.rows);
        let wish = export.wish.clone();
        let parts = match Now::of(&export.step) {
            Now::Choosing(problem) => self.choosing(&wish, rows, problem, cx),
            Now::Asking(words) => self.asking(words, cx),
            Now::Writing { done, stopping } => {
                let all = rows.map(|all| wish.rows_of(all));
                self.writing(done, all, stopping, cx)
            }
            Now::Done(result) => self.done(result, cx),
        };
        Some((title, parts))
    }
}

impl Render for ExportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, parts) = match self.body(cx) {
            Some((about, parts)) => (strings::say(strings::EXPORT, &about), parts),
            None => (strings::EXPORT.into(), Vec::new()),
        };
        let back = Button::new("back-from-export")
            .debug_selector(|| "back-from-export".into())
            .ghost()
            .small()
            .icon(IconName::ArrowLeft)
            .tooltip(strings::BACK)
            .accessibility_label(strings::BACK)
            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx)));
        let head: Div = div().flex().items_center().gap_2().child(back).child(
            subheading("export-heading", title)
                .flex_1()
                .min_w_0()
                .truncate(),
        );
        let page = div()
            .w_full()
            .max_w(WIDEST)
            .flex()
            .flex_col()
            .gap_3()
            .pb_4()
            .child(head)
            .children(parts);
        div()
            .debug_selector(|| "export-page".into())
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .child(scrolling("export-scroll", &self.scroll, page))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::export::PlaceError;

    use super::super::volume::Place;
    use super::super::volume::tests::{find, open, rows};
    use super::*;
    use crate::session::testing::{Fake, NOW, cleanable, tree_of};

    const C: &str = "C:\\";
    const FILE: &str = r"D:\lists\a.csv";

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn keys(keys: &str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    /// Files of a scanned `C:`, and then its rows as a file.
    fn opened(fake: &Fake, cx: &mut TestAppContext) -> (Entity<VolumeView>, VisualTestContext) {
        fake.set_tree(cleanable);
        let (view, mut cx) = open(fake, cx);
        keys("ctrl-s", fake, &mut cx);
        assert_eq!(place(&view, &cx), Place::Export);
        (view, cx)
    }

    fn place(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Place {
        view.read_with(cx, |v, _| v.place())
    }

    fn export<T>(
        view: &Entity<VolumeView>,
        cx: &VisualTestContext,
        read: impl FnOnce(&Export) -> T,
    ) -> T {
        view.read_with(cx, |v, cx| {
            read(v.session().read(cx).export(C).expect("no export"))
        })
    }

    fn change(
        view: &Entity<VolumeView>,
        fake: &Fake,
        cx: &mut VisualTestContext,
        change: impl FnOnce(&mut Wish),
    ) {
        let page = view.read_with(cx, |v, _| v.export().clone());
        page.update(cx, |page, cx| page.change(cx, change));
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn to_place(view: &Entity<VolumeView>, to: Place, fake: &Fake, cx: &mut VisualTestContext) {
        view.update_in(cx, |v, window, cx| v.set_place(to, window, cx));
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    /// Answers Windows' dialog.
    fn choose(file: Option<&str>, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        assert!(cx.did_prompt_for_new_path());
        let file = file.map(PathBuf::from);
        cx.simulate_new_path_selection(|folder| {
            // Windows opens the one that was used last.
            assert_eq!(folder, Path::new(""));
            file
        });
        cx.run_until_parked();
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn press_enter(fake: &Fake, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        cx.run_until_parked();
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn there(selector: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds(selector).is_some()
    }

    #[gpui::test]
    fn opens_with_the_folder_on_screen(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        let users = find(&view, "Users", cx);
        view.update(cx, |v, cx| v.enter(users, cx));
        click("export-files", &fake, cx);
        assert_eq!(place(&view, cx), Place::Export);
        export(&view, cx, |e| {
            assert_eq!(e.title, r"C:\Users");
            assert!(matches!(
                e.wish.subject,
                Subject::Folders { under, which: Which::Folders, levels: Some(3) } if under == users
            ));
            assert_eq!(e.wish.format, Format::Csv);
            assert!(e.rows.is_some());
        });
        // The sidebar still marks Files.
        assert_eq!(
            view.read_with(cx, |v, _| v.place_in_sidebar()),
            Place::Files
        );
        click("back-from-export", &fake, cx);
        assert_eq!(place(&view, cx), Place::Files);
        assert_eq!(view.read_with(cx, |v, _| v.selection().view_root), users);
    }

    #[gpui::test]
    fn choices_follow_the_format(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        assert!(there("export-separator", cx) && there("export-levels", cx));
        click("export-html", &fake, cx);
        assert!(!there("export-separator", cx) && there("export-levels", cx));
        assert_eq!(export(&view, cx, |e| e.wish.format), Format::Html);
        let before = export(&view, cx, |e| e.rows);
        click("export-files", &fake, cx);
        assert!(export(&view, cx, |e| e.rows) > before);
        click("export-csv", &fake, cx);
        assert!(there("export-separator", cx));
    }

    #[gpui::test]
    fn too_many_rows_for_excel_says_so(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(|root| tree_of(root, 1 << 20));
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        keys("ctrl-s", &fake, cx);
        assert!(!there("export-too-many", cx));
        change(&view, &fake, cx, |wish| {
            if let Subject::Folders { which, .. } = &mut wish.subject {
                *which = Which::FoldersAndFiles;
            }
        });
        assert!(export(&view, cx, |e| e.rows.unwrap()) > EXCEL_ROWS);
        assert!(there("export-too-many", cx));
        // Saving stays possible, and a page has fewer rows.
        click("export-save", &fake, cx);
        choose(None, &fake, cx);
        click("export-html", &fake, cx);
        assert!(!there("export-too-many", cx));
    }

    #[gpui::test]
    fn cancelled_dialog_changes_nothing(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        click("export-html", &fake, cx);
        click("export-save", &fake, cx);
        choose(None, &fake, cx);
        assert!(fake.files().is_empty());
        export(&view, cx, |e| {
            assert_eq!(e.wish.format, Format::Html);
            assert!(matches!(e.step, Step::Choosing(None)));
        });
        // And once more.
        click("export-save", &fake, cx);
        assert!(cx.did_prompt_for_new_path());
    }

    #[gpui::test]
    fn a_chosen_place_is_saved(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        click("export-save", &fake, cx);
        choose(Some(FILE), &fake, cx);
        assert_eq!(fake.files()[0].0, FILE);
        assert!(export(&view, cx, |e| matches!(&e.step, Step::Done(Ok(_)))));
        assert!(there("export-saved", cx) && !there("export-save", cx));
        click("export-again", &fake, cx);
        assert!(there("export-save", cx));
    }

    #[test]
    fn the_name_has_no_folder_in_it() {
        assert_eq!(
            suggested_name(C, NOW, 0, Format::Csv),
            "Space Hunter C 2026-12-23.csv"
        );
        let name = suggested_name(r"\\server\private\", NOW, 0, Format::Html);
        assert_eq!(name, "Space Hunter 2026-12-23.html");
    }

    #[gpui::test]
    fn questions_are_answered_by_keyboard(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        fake.add_file(FILE);
        click("export-save", &fake, cx);
        choose(Some(r"D:\lists\a"), &fake, cx);
        assert!(there("export-question", cx));
        // The way back, no, yes.
        for _ in 0..3 {
            cx.update(|window, cx| window.focus_next(cx));
        }
        assert_eq!(fake.files()[0].1, "old");
        press_enter(&fake, cx);
        assert!(export(&view, cx, |e| matches!(&e.step, Step::Done(Ok(_)))));
        assert_ne!(fake.files()[0].1, "old");
    }

    #[gpui::test]
    fn a_synced_folder_asks(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        click("export-save", &fake, cx);
        choose(Some(r"D:\synced\a.csv"), &fake, cx);
        assert!(there("export-question", cx) && fake.files().is_empty());
        // Another folder: the dialog opens again.
        click("export-no", &fake, cx);
        choose(Some(r"D:\synced\b.csv"), &fake, cx);
        click("export-yes", &fake, cx);
        assert_eq!(fake.files()[0].0, r"D:\synced\b.csv");
        assert!(export(&view, cx, |e| matches!(&e.step, Step::Done(Ok(_)))));
    }

    #[gpui::test]
    fn reachable_by_keyboard(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        // The way back, and then the first group.
        cx.update(|window, cx| window.focus_next(cx));
        cx.update(|window, cx| window.focus_next(cx));
        keys("right", &fake, cx);
        assert_eq!(export(&view, cx, |e| e.wish.format), Format::Html);
        cx.update(|window, cx| window.focus_next(cx));
        keys("right", &fake, cx);
        export(&view, cx, |e| {
            assert!(matches!(
                e.wish.subject,
                Subject::Folders {
                    which: Which::FoldersAndFiles,
                    ..
                }
            ));
        });
        // Levels, Cancel, Save as.
        for _ in 0..3 {
            cx.update(|window, cx| window.focus_next(cx));
        }
        press_enter(&fake, cx);
        assert!(cx.did_prompt_for_new_path());
    }

    #[gpui::test]
    fn escape_goes_back_to_the_table(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        let before = rows(&view, cx);
        keys("escape", &fake, cx);
        assert_eq!(place(&view, cx), Place::Files);
        view.read_with(cx, |v, cx| {
            assert!(v.session().read(cx).export(C).is_none())
        });
        // The table has the keyboard.
        keys("down", &fake, cx);
        assert_ne!(rows(&view, cx), before);
    }

    #[gpui::test]
    fn going_elsewhere_ends_the_choices(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        // Unaccounted Space has a way back too, but not to here.
        to_place(&view, Place::Unaccounted, &fake, cx);
        assert_eq!(place(&view, cx), Place::Unaccounted);
        view.update_in(cx, |v, window, cx| v.go_back(window, cx));
        cx.run_until_parked();
        assert_eq!(place(&view, cx), Place::Files);
        // There is nothing to save on these.
        for to in [Place::Overview, Place::Cleanup] {
            to_place(&view, to, &fake, cx);
            keys("ctrl-s", &fake, cx);
            assert_eq!(place(&view, cx), to);
        }
    }

    #[gpui::test]
    fn writing_goes_on_elsewhere(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        click("export-save", &fake, cx);
        cx.run_until_parked();
        cx.simulate_new_path_selection(|_| Some(FILE.into()));
        cx.run_until_parked();
        assert!(there("export-stop", cx) && there("export-progress", cx));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(place(&view, cx), Place::Files);
        fake.run_jobs(cx);
        cx.run_until_parked();
        assert_eq!(fake.files().len(), 1);
        // How it ended is there to see.
        keys("ctrl-s", &fake, cx);
        assert!(there("export-saved", cx));
    }

    #[gpui::test]
    fn a_new_scan_shows_what_is_written(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        click("export-save", &fake, cx);
        cx.run_until_parked();
        cx.simulate_new_path_selection(|_| Some(FILE.into()));
        cx.run_until_parked();
        let write = fake.take_job();
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        cx.run_until_parked();
        assert!(there("export-progress", cx));
        write();
        assert!(there("export-saved", cx));
        // Those choices were about the Scan before.
        assert!(!there("export-again", cx));
        click("export-close", &fake, cx);
        assert!(!there("export-page", cx));
    }

    #[gpui::test]
    fn growth_and_kinds_have_no_levels(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        view.update_in(cx, |v, window, cx| v.set_by_kind(true, window, cx));
        // They aren't counted yet.
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        assert_eq!(place(&view, cx), Place::Files);
        fake.run_jobs(cx);
        keys("ctrl-s", &fake, cx);
        assert_eq!(
            export(&view, cx, |e| e.title.clone()),
            r"Kinds of files in C:\"
        );
        assert!(there("export-separator", cx));
        assert!(!there("export-levels", cx) && !there("export-folders", cx));
        assert!(export(&view, cx, |e| e.rows.unwrap()) > 0);
        keys("escape", &fake, cx);
        assert!(view.read_with(cx, |v, _| v.by_kind()));
    }

    #[gpui::test]
    fn a_search_is_offered(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        to_place(&view, Place::Find, &fake, cx);
        // From the text field too.
        cx.update(|window, cx| window.focus_next(cx));
        click("export-find", &fake, cx);
        assert!(export(&view, cx, |e| matches!(
            &e.wish.subject,
            Subject::Found(_)
        )));
        assert!(!there("export-levels", cx));
        keys("escape", &fake, cx);
        assert_eq!(place(&view, cx), Place::Find);
        keys("ctrl-f ctrl-s", &fake, cx);
        assert_eq!(place(&view, cx), Place::Export);
    }

    fn folders(which: Which, levels: Option<u16>, format: Format) -> Wish {
        let tree = tree_of("C:", 0);
        Wish {
            subject: Subject::Folders {
                under: tree.root(),
                which,
                levels,
            },
            format,
            separator: Separator::Comma,
        }
    }

    #[test]
    fn says_how_to_add_up_sizes() {
        use Which::*;
        for (which, levels, says) in [
            (Folders, Some(3), strings::ADD_UP_LEVEL),
            (Folders, None, strings::ADD_UP_LEVEL),
            (FoldersAndFiles, Some(2), strings::ADD_UP_LEVEL),
            (FoldersAndFiles, None, strings::ADD_UP_FILES),
        ] {
            assert_eq!(advice(&folders(which, levels, Format::Csv)), Some(says));
            assert_eq!(advice(&folders(which, levels, Format::Html)), None);
        }
    }

    #[test]
    fn one_level_needs_no_advice() {
        for which in [Which::Folders, Which::FoldersAndFiles] {
            assert_eq!(advice(&folders(which, Some(1), Format::Csv)), None);
        }
    }

    fn what_it_says(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<&'static str> {
        view.read_with(cx, |v, cx| {
            let page = v.export().read(cx);
            page.says(&page.export(cx).unwrap().wish, cx)
        })
    }

    #[gpui::test]
    fn says_what_the_file_gives_away(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        for format in [Format::Csv, Format::Html] {
            change(&view, &fake, cx, |wish| wish.format = format);
            let says = what_it_says(&view, cx);
            assert!(says.contains(&strings::FILE_LISTS_NAMES));
            assert!(!says.contains(&strings::FILE_LISTS_NAMES_OF_ALL));
        }
        // Above the button that leads to the dialog.
        let last = cx.debug_bounds("export-says-last").unwrap();
        assert!(last.bottom() <= cx.debug_bounds("export-save").unwrap().top());
    }

    #[gpui::test]
    fn other_users_are_named_only_after_an_administrator_scan(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.run_as(true, true);
        let (view, cx) = opened(&fake, cx);
        let says = what_it_says(&view, &cx);
        assert_eq!(
            says[1..],
            [
                strings::FILE_LISTS_NAMES_OF_ALL,
                strings::MAPPED_DRIVES_MISSING
            ]
        );
    }

    #[gpui::test]
    fn another_account_has_other_folders(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.run_as(true, false);
        let (view, cx) = opened(&fake, cx);
        let says = what_it_says(&view, &cx);
        assert_eq!(says.last(), Some(&strings::DIALOG_OF_OTHER_ACCOUNT));
    }

    #[gpui::test]
    fn problems_are_shown(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        fake.fail_place(PlaceError::LittleSpace { needs: 1 << 20 });
        click("export-save", &fake, cx);
        choose(Some(FILE), &fake, cx);
        assert!(there("export-problem", cx) && there("export-save", cx));
        // Another choice, another try.
        click("export-html", &fake, cx);
        assert!(!there("export-problem", cx));
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.update(cx, |s, cx| {
            s.no_dialog(C, strings::dialog_failed(&"no"), cx)
        });
        assert!(there("export-problem", cx));
        assert_eq!(export(&view, cx, |e| e.wish.format), Format::Html);
    }

    #[gpui::test]
    fn result_offers_explorer(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (_, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        click("export-save", &fake, cx);
        choose(Some(FILE), &fake, cx);
        click("export-show", &fake, cx);
        assert_eq!(fake.shown(), [FILE]);
    }

    /// Nothing is out of reach in the smallest window.
    #[gpui::test]
    fn page_follows_the_focus(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (_, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        cx.run_until_parked();
        for _ in 0..7 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
        }
        assert!(there("export-save", cx));
        let save = cx.debug_bounds("export-save").unwrap();
        assert!(
            save.top() >= px(0.) && save.bottom() <= px(480.),
            "{save:?}"
        );
    }
}

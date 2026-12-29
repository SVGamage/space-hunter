//! Saving the rows of a page as a file: a dialog over that page, which shows
//! how the file will begin.

use std::path::Path;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, IntoElement,
    KeyBinding, KeyDownEvent, MouseButton, Pixels, Role, ScrollHandle, SharedString, WeakEntity,
    Window, actions, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{ActiveTheme, Disableable, IconName, Sizable};
use space_hunter_core::export::{Format, Separator, Which};
use space_hunter_core::search::What;
use space_hunter_core::view::format::{date, display_name, size};

use super::icons::Extra;
use super::parts::{
    Fill, InSight, button, card, figure_of, meter, notice, opens, subheading, text,
};
use super::theme::{BOX_CORNER, HEADLINE, NOTE, PART, SMALL, soft_blue};
use super::volume::VolumeView;
use crate::session::{
    Ask, Export, PREVIEW_ROWS, Preview, PreviewRow, Saved, Scanned, Session, Step, Subject, Wish,
};
use crate::strings;

const WIDEST: Pixels = px(720.);
/// Between it and the window.
const AROUND: Pixels = px(24.);
/// Below this height of the window everything is closer together, so that all
/// there is to know is in sight.
const LOW: Pixels = px(620.);
const CLOSE: Pixels = px(8.);
const TIGHT: Pixels = px(18.);
/// Rows of the preview there.
const FEW: usize = 3;
/// Between its edge and what is in it.
const INSET: Pixels = px(24.);
/// Of the preview.
const LINE: Pixels = px(22.);
const INDENT: Pixels = px(12.);
/// Longer names are cut off there.
const WIDEST_CELL: Pixels = px(300.);
/// How far a key moves it.
const STEP: Pixels = px(80.);
/// The choices begin next to each other.
const LABELS: Pixels = px(150.);
const LEVELS: [Option<u16>; 5] = [Some(1), Some(2), Some(3), Some(5), None];
const SEPARATORS: [Separator; 3] = [Separator::Comma, Separator::Semicolon, Separator::Tab];
/// Excel opens no more, and the first one has the headings.
const EXCEL_ROWS: u64 = (1 << 20) - 1;

const CONTEXT: &str = "Export";

actions!(
    export,
    [
        /// Back to the rows.
        Leave,
        /// To what comes next in the dialog, and after the last to the first.
        Next,
        /// The other way round.
        Previous,
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Leave, Some(CONTEXT)),
        KeyBinding::new("tab", Next, Some(CONTEXT)),
        KeyBinding::new("shift-tab", Previous, Some(CONTEXT)),
    ]);
}

/// The way to this dialog, next to the rows it is about.
pub fn export_button(
    id: &'static str,
    page: WeakEntity<VolumeView>,
    in_short: bool,
) -> impl IntoElement {
    ExportButton { id, page, in_short }
}

#[derive(IntoElement)]
struct ExportButton {
    id: &'static str,
    page: WeakEntity<VolumeView>,
    in_short: bool,
}

impl RenderOnce for ExportButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ExportButton { id, page, in_short } = self;
        // A click doesn't give it the keyboard, and it gets that back in the
        // end.
        let focus =
            window.use_keyed_state((id, 1usize), cx, |_, cx| cx.focus_handle().tab_stop(true));
        let focus = focus.read(cx).clone();
        Button::new(id)
            .debug_selector(|| id.into())
            .track_focus(&focus)
            .ghost()
            .small()
            .icon(Extra::FileDown)
            .when(!in_short, |b| b.label(strings::EXPORT_MORE))
            .tooltip(strings::EXPORT_TIP)
            .accessibility_label(strings::EXPORT_MORE)
            .on_click(move |_, window, cx| {
                let (page, focus) = (page.clone(), focus.clone());
                // The page may be what is being updated right now.
                window.defer(cx, move |window, cx| {
                    // It fails when the page is closed.
                    let _ = page.update(cx, |page, cx| {
                        page.open_export(Some(focus), window, cx);
                    });
                });
            })
    }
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
    preview_scroll: ScrollHandle,
    preview_focus: FocusHandle,
    /// The window is low.
    low: bool,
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
            preview_scroll: ScrollHandle::new(),
            preview_focus: cx.focus_handle().tab_stop(true),
            low: false,
            focus: cx.focus_handle(),
            in_dialog: false,
            no_explorer: None,
            step: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    /// Tab stays in the dialog: what lies under it can't be used now.
    fn step(&self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let started = window.focused(cx);
        loop {
            match back {
                false => window.focus_next(cx),
                true => window.focus_prev(cx),
            }
            let now = window.focused(cx);
            if now == started || now.is_none() || self.focus.contains_focused(window, cx) {
                return;
            }
        }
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

    /// The two kinds of file, side by side.
    fn formats(now: Format, low: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (line, chosen, muted) = (theme.border, theme.ring, theme.muted_foreground);
        let back = soft_blue(cx);
        let all = [
            (
                Format::Csv,
                "export-csv",
                strings::AS_CSV,
                strings::ABOUT_CSV,
            ),
            (
                Format::Html,
                "export-html",
                strings::AS_HTML,
                strings::ABOUT_HTML,
            ),
        ];
        let radios = all.map(|(format, id, name, about)| {
            let on = format == now;
            Radio::new(id)
                .debug_selector(move || id.into())
                .label(name)
                .accessibility_label(format!("{name}. {about}"))
                .flex_1()
                .min_w(px(230.))
                .when(low, |card| card.px_3().py_2())
                .when(!low, |card| card.p_3())
                .rounded(BOX_CORNER)
                .border_1()
                .border_color(if on { chosen } else { line })
                .when(on, |card| card.bg(back))
                .when(!low, |card| {
                    card.child(div().text_size(NOTE).text_color(muted).child(about))
                })
        });
        RadioGroup::horizontal("export-format")
            .w_full()
            .items_stretch()
            .selected_index(Some(usize::from(now == Format::Html)))
            .children(radios)
            .on_click(cx.listener(|this, i: &usize, _, cx| {
                let format = [Format::Csv, Format::Html][*i];
                this.change(cx, |wish| wish.format = format);
            }))
    }

    fn choices(&self, wish: &Wish, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let formats = div()
            .id("export-as")
            .role(Role::Group)
            .aria_label(strings::EXPORT_AS)
            .pb_1()
            .child(Self::formats(wish.format, self.low, cx));
        let formats = InSight::new(("export-as", 1usize), &self.scroll, formats);
        let mut lines = vec![formats.into_any_element()];
        // These two share a line in a low window.
        let mut last = Vec::new();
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
            last.push(self.line("export-depth", strings::LEVELS, levels));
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
            last.push(self.line("export-between", strings::BETWEEN_COLUMNS, separator));
        }
        if !self.low {
            lines.extend(last);
        } else if !last.is_empty() {
            let last = last.into_iter().map(|line| div().flex_1().child(line));
            lines.push(div().flex().gap_4().children(last).into_any_element());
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

    /// How the file will begin.
    fn preview(
        &self,
        format: Format,
        preview: Option<&Preview>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let all = if self.low { FEW } else { PREVIEW_ROWS } + 1;
        let rows = preview.map_or(&[][..], |p| &p.rows);
        let rows = &rows[..rows.len().min(all)];
        let said = rows.iter().map(|row| {
            let cells = row.cells.iter().map(|cell| cell.text.as_str());
            cells.collect::<Vec<_>>().join(", ")
        });
        let said = said.collect::<Vec<_>>().join("\n");
        let theme = cx.theme();
        let start = match format {
            Format::Csv => as_lines(rows)
                .font_family(theme.mono_font_family.clone())
                .into_any_element(),
            Format::Html => as_table(rows, cx).into_any_element(),
        };
        let inside = div()
            .id("export-start")
            .size_full()
            .overflow_x_scroll()
            // The wheel is for the dialog.
            .restrict_scroll_to_axis()
            .track_scroll(&self.preview_scroll)
            .child(div().flex().p_3().child(start));
        let preview = div()
            .id("export-preview")
            .debug_selector(|| "export-preview".into())
            .role(Role::Document)
            .aria_label(strings::PREVIEW)
            .aria_value(said)
            .track_focus(&self.preview_focus)
            .on_key_down(cx.listener(Self::preview_key))
            .relative()
            // The same with fewer rows, and before they are known.
            .h(LINE * all as f32 + INSET)
            .rounded(BOX_CORNER)
            .border_1()
            .border_color(theme.border)
            .focus(|s| s.border_color(theme.ring))
            // The soft shade, which is none in a contrast theme.
            .bg(theme.table_hover)
            .overflow_hidden()
            .text_size(SMALL)
            .child(inside)
            .horizontal_scrollbar(&self.preview_scroll);
        InSight::new(("export-preview", 1usize), &self.scroll, preview).into_any_element()
    }

    fn preview_key(&mut self, key: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let scroll = &self.preview_scroll;
        let (mut at, end) = (scroll.offset(), scroll.max_offset().x);
        let left = match key.keystroke.key.as_str() {
            "left" => -at.x - STEP,
            "right" => -at.x + STEP,
            "home" => px(0.),
            "end" => end,
            _ => return,
        };
        at.x = -left.clamp(px(0.), end);
        scroll.set_offset(at);
        cx.stop_propagation();
        cx.notify();
    }

    fn choosing(
        &self,
        wish: &Wish,
        rows: Option<u64>,
        preview: Option<Preview>,
        problem: Option<String>,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let mut parts = Vec::new();
        parts.extend(problem.into_iter().flat_map(|why| Self::problem(why, cx)));
        let choices = self.choices(wish, cx);
        parts.push(
            div()
                .flex()
                .flex_col()
                .when(!self.low, |all| all.gap_1())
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
        let count = div()
            .debug_selector(|| "export-count".into())
            .flex_1()
            .min_w_0()
            .font_weight(FontWeight::SEMIBOLD)
            .child(LiveRegion::new("export-count", count));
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
                .debug_selector(|| "export-says".into())
                .flex()
                .flex_col()
                .when(self.low, |says| says.line_height(TIGHT))
                .when(!self.low, |says| says.gap_1())
                .text_size(NOTE)
                .text_color(muted)
                .children(says)
                .into_any_element(),
        );
        // Below what there is to know, which must not be out of sight.
        parts.push(self.preview(wish.format, preview.as_ref(), cx));
        let cancel = button("export-cancel", strings::CANCEL)
            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx)))
            .into_any_element();
        let save = button("export-save", strings::SAVE_AS)
            .icon(Extra::FileDown)
            .primary()
            .disabled(self.in_dialog)
            .on_click(cx.listener(|this, _, _, cx| this.save_as(cx)))
            .into_any_element();
        let below = div()
            .flex()
            .items_center()
            .gap_4()
            .child(count)
            .child(div().flex_none().child(buttons([cancel, save])));
        (parts, below.into_any_element())
    }

    /// What is asked, and its answers: first the one that changes nothing.
    fn asking(
        &self,
        [says, no, yes]: [&'static str; 3],
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let synced = says == strings::EXPORT_SYNCED;
        let answers = [(false, "export-no", no), (true, "export-yes", yes)];
        let answers = answers.map(|(yes, id, name)| {
            let answer = cx.listener(move |this, click: &ClickEvent, _, cx| {
                // One yes can lead to another question, whose yes is at the
                // same place. A double click must not answer both.
                if yes && click.click_count() > 1 {
                    return;
                }
                let root = this.scanned.volume.root.clone();
                this.session
                    .update(cx, |s, cx| s.answer_export(&root, yes, cx));
                if synced && !yes {
                    this.save_as(cx);
                }
            });
            button(id, name).on_click(answer).into_any_element()
        });
        let icon = IconName::TriangleAlert;
        let parts = vec![
            announced("export-asks", says),
            notice("export-question", icon, says, cx).into_any_element(),
        ];
        (parts, buttons(answers))
    }

    fn writing(
        &self,
        done: u64,
        all: Option<u64>,
        stopping: bool,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let share = all.map_or(0., |all| done as f32 / all.max(1) as f32);
        let stop = button("export-stop", strings::STOP)
            .disabled(stopping)
            .on_click(self.on_session(Session::stop_export, cx))
            .into_any_element();
        let parts = vec![
            text("export-progress", strings::rows_written(done, all))
                .debug_selector(|| "export-progress".into())
                .into_any_element(),
            meter(share.min(1.), Fill::Normal, cx).into_any_element(),
        ];
        (parts, buttons([stop]))
    }

    fn done(
        &self,
        result: Result<Saved, String>,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let close = button("export-close", strings::CLOSE)
            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx)))
            .into_any_element();
        let saved = match result {
            Ok(saved) => saved,
            Err(why) => {
                return (Vec::from(Self::problem(why, cx)), buttons([close]));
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
            .on_click(cx.listener(move |this, _, _, cx| this.show_file(&file, cx)))
            .into_any_element();
        let buttons = if self.session.read(cx).can_export_again(self.root()) {
            let again = button("export-again", strings::EXPORT_AGAIN)
                .on_click(self.on_session(Session::export_again, cx))
                .into_any_element();
            buttons([show, again, close])
        } else {
            buttons([show, close])
        };
        (parts, buttons)
    }
}

/// Below all that scrolls.
fn buttons<const N: usize>(buttons: [AnyElement; N]) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap_2()
        .children(buttons)
        .into_any_element()
}

/// The rows of a CSV file, as they are in it.
fn as_lines(rows: &[PreviewRow]) -> Div {
    let texts = rows.iter().flat_map(|row| &row.cells);
    let lines = texts.map(|cell| preview_line().child(cell.text.clone()));
    div().children(lines)
}

/// Those of a page, column by column, so that each is as wide as it has to
/// be.
fn as_table(rows: &[PreviewRow], cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let columns = rows.first().map_or(0, |row| row.cells.len());
    let columns = (0..columns).map(|column| {
        let cells = rows.iter().enumerate().map(|(i, row)| {
            let cell = row.cells.get(column);
            let indent = if column == 0 { row.level } else { 0 };
            preview_line()
                .max_w(WIDEST_CELL)
                .truncate()
                .pl(INDENT * f32::from(indent))
                .when(cell.is_some_and(|cell| cell.number), |line| {
                    line.text_right()
                })
                .when(i == 0, |line| {
                    line.font_weight(FontWeight::SEMIBOLD).text_color(muted)
                })
                .children(cell.map(|cell| cell.text.clone()))
        });
        div().flex_none().children(cells)
    });
    div().flex().gap_5().children(columns)
}

fn preview_line() -> Div {
    div().h(LINE).line_height(LINE).whitespace_nowrap()
}

impl ExportView {
    /// What it is about, all below that, and the buttons.
    fn body(&self, cx: &mut Context<Self>) -> Option<(String, Vec<AnyElement>, AnyElement)> {
        let session = self.session.clone();
        let export = session.read(cx).export(self.root())?;
        let title = export.title.clone();
        let (parts, buttons) = match Now::of(&export.step) {
            Now::Choosing(problem) => {
                let (wish, rows) = (export.wish.clone(), export.rows);
                let preview = export.preview.clone();
                self.choosing(&wish, rows, preview, problem, cx)
            }
            Now::Asking(words) => self.asking(words, cx),
            Now::Writing { done, stopping } => {
                let all = export.rows.map(|all| export.wish.rows_of(all));
                self.writing(done, all, stopping, cx)
            }
            Now::Done(result) => self.done(result, cx),
        };
        Some((title, parts, buttons))
    }

    /// What it is, and a way out that is always there.
    fn head(&self, about: String, cx: &mut Context<Self>) -> Div {
        let close = Button::new("back-from-export")
            .debug_selector(|| "back-from-export".into())
            .ghost()
            .icon(IconName::Close)
            .tooltip(strings::CLOSE)
            .accessibility_label(strings::CLOSE)
            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx)));
        let about = text("export-about", about)
            .truncate()
            .text_color(cx.theme().muted_foreground);
        let title = subheading("export-heading", strings::EXPORT).text_size(HEADLINE);
        div()
            .flex_none()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(self.low, |names| names.flex().items_center().gap_3())
                    .child(title.flex_none())
                    .child(about.min_w_0()),
            )
            .child(close)
    }
}

impl Render for ExportView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.low = window.viewport_size().height < LOW;
        let (around, inset) = match self.low {
            true => (CLOSE, CLOSE * 2.),
            false => (AROUND, INSET),
        };
        let (about, parts, buttons) = match self.body(cx) {
            Some((about, parts, buttons)) => (about, parts, Some(buttons)),
            None => (String::new(), Vec::new(), None),
        };
        let name = strings::say(strings::EXPORT, &about);
        // As high as it has to be, and no higher than the window: then this
        // part scrolls, and the buttons stay in sight.
        let inside = div()
            .id("export-scroll")
            .debug_selector(|| "export-scroll".into())
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(inset)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .when(self.low, |all| all.gap_2())
                    .when(!self.low, |all| all.gap_3())
                    .children(parts),
            );
        let inside = div()
            .relative()
            .min_h_0()
            .flex()
            .flex_col()
            .child(inside)
            .vertical_scrollbar(&self.scroll);
        let dialog = card(cx)
            .id("export-dialog")
            .debug_selector(|| "export-page".into())
            .role(Role::Dialog)
            .aria_label(name)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .on_action(cx.listener(|this, _: &Next, window, cx| this.step(false, window, cx)))
            .on_action(cx.listener(|this, _: &Previous, window, cx| this.step(true, window, cx)))
            .track_focus(&self.focus)
            .w_full()
            .max_w(WIDEST)
            .max_h_full()
            .py(inset)
            .flex()
            .flex_col()
            .when(self.low, |dialog| dialog.gap_2())
            .when(!self.low, |dialog| dialog.gap_4())
            .border_color(cx.theme().border)
            .child(self.head(about, cx).px(inset))
            .child(inside)
            .children(buttons.map(|buttons| div().flex_none().px(inset).child(buttons)));
        // Nothing under it can be pressed, and a press beside it changes
        // nothing.
        div()
            .size_full()
            .debug_selector(|| "export-around".into())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .p(around)
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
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
        // Levels, the preview, Cancel, Save as.
        for _ in 0..4 {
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
        for _ in 0..8 {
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

    /// Where the keyboard is, as text.
    fn focused(cx: &mut VisualTestContext) -> String {
        cx.update(|window, cx| format!("{:?}", window.focused(cx)))
    }

    #[gpui::test]
    fn tab_stays_in_the_dialog(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        let page = view.read_with(cx, |v, _| v.export().clone());
        for key in ["tab", "shift-tab"] {
            let mut places = Vec::new();
            for _ in 0..20 {
                keys(key, &fake, cx);
                let inside = page.read_with(cx, |page, _| page.focus.clone());
                assert!(cx.update(|window, cx| inside.contains_focused(window, cx)));
                places.push(focused(cx));
            }
            // Close, five choices with the preview, Cancel, Save as.
            assert_eq!(places[..8], places[8..16], "{key}");
            assert_ne!(places[0], places[1], "{key}");
        }
    }

    #[gpui::test]
    fn the_button_gets_the_keyboard_back(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        for (way, key) in [
            ("export-cancel", ""),
            ("back-from-export", ""),
            ("", "escape"),
        ] {
            click("export-files", &fake, cx);
            assert_eq!(place(&view, cx), Place::Export);
            match way {
                "" => keys(key, &fake, cx),
                way => click(way, &fake, cx),
            }
            assert_eq!(place(&view, cx), Place::Files);
            // It is pressed again.
            press_enter(&fake, cx);
            assert_eq!(place(&view, cx), Place::Export, "{way}{key}");
            keys("escape", &fake, cx);
        }
    }

    #[gpui::test]
    fn nothing_under_the_dialog_can_be_used(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C, "D:\\"]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1360.), px(860.)));
        cx.run_until_parked();
        let before = (rows(&view, cx), view.read_with(cx, |v, _| v.selection()));
        for key in [
            "down",
            "right",
            "enter",
            "backspace",
            "delete",
            "space",
            "ctrl-i",
            "ctrl-f",
            "ctrl-s",
            "ctrl-k",
            "ctrl-1",
            "ctrl-3",
            "ctrl-tab",
            "alt-left",
        ] {
            keys(key, &fake, cx);
            assert_eq!(place(&view, cx), Place::Export, "{key}");
            assert!(!there("palette", cx) && there("export-page", cx), "{key}");
        }
        for what in [
            "all-volumes",
            "side-D:\\",
            "place-find",
            "settings",
            "go-to",
            "by-kind",
            "export-files",
            "details-toggle",
            "again-C:\\",
        ] {
            click(what, &fake, cx);
            assert_eq!(place(&view, cx), Place::Export, "{what}");
            assert!(!there("palette", cx) && there("export-page", cx), "{what}");
        }
        let after = (rows(&view, cx), view.read_with(cx, |v, _| v.selection()));
        assert_eq!(before, after);
        assert_eq!(fake.scanned(), [C]);
        view.read_with(cx, |v, cx| {
            assert_eq!(v.session().read(cx).chosen_count(C), 0);
        });
        // The keyboard is still in the dialog.
        keys("escape", &fake, cx);
        assert_eq!(place(&view, cx), Place::Files);
    }

    #[gpui::test]
    fn not_while_something_is_cleaned(cx: &mut TestAppContext) {
        use super::super::review::tests::{NPM, c, stand};
        let (s, cx) = stand(c(), &[NPM], cx);
        let view = s.shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        view.update_in(cx, |v, window, cx| v.set_place(Place::Files, window, cx));
        s.fake.run_jobs(cx);
        let scanned = s.scanned.clone();
        s.session.update(cx, |s, cx| s.review(&scanned, cx));
        s.fake.run_jobs(cx);
        s.session.read_with(cx, |s, _| assert!(s.stage().is_some()));
        cx.simulate_keystrokes("ctrl-s");
        view.update_in(cx, |v, window, cx| v.open_export(None, window, cx));
        s.fake.run_jobs(cx);
        assert_eq!(view.read_with(cx, |v, _| v.place()), Place::Files);
        assert!(!there("export-page", cx));
        s.session
            .read_with(cx, |s, _| assert!(s.export(C).is_none()));
    }

    /// "Save here anyway" can lead to "Replace" at the same place.
    #[gpui::test]
    fn a_double_click_answers_only_one_question(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        fake.add_file(r"D:\synced\a.csv");
        click("export-save", &fake, cx);
        choose(Some(r"D:\synced\a"), &fake, cx);
        for click_count in [1, 2] {
            let at = cx.debug_bounds("export-yes").unwrap().center();
            cx.simulate_event(gpui::MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            cx.simulate_event(gpui::MouseUpEvent {
                position: at,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            fake.run_jobs(cx);
            cx.run_until_parked();
        }
        assert!(export(&view, cx, |e| matches!(
            &e.step,
            Step::Asking(Ask::Replace(_))
        )));
        assert_eq!(fake.files()[0].1, "old");
    }

    #[gpui::test]
    fn the_preview_follows_the_choices(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        let first = |cx: &VisualTestContext| {
            export(&view, cx, |e| e.preview.clone().expect("no preview").rows)
        };
        let csv = first(cx);
        assert_eq!(csv.len(), PREVIEW_ROWS + 1);
        let place = cx.debug_bounds("export-preview").unwrap();
        change(&view, &fake, cx, |wish| wish.separator = Separator::Tab);
        assert!(first(cx)[0].cells[0].text.contains("\tKind\t"));
        click("export-html", &fake, cx);
        assert_eq!(first(cx)[0].cells.len(), 7);
        // It doesn't grow or shrink.
        let now = cx.debug_bounds("export-preview").unwrap();
        assert_eq!(now.size, place.size);
    }

    #[gpui::test]
    fn the_dialog_fits_every_window(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (_, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        for (width, height) in [(720., 480.), (960., 540.), (1360., 860.), (2560., 1440.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            assert!(there("export-page", cx));
            for what in [
                "export-page",
                "back-from-export",
                "export-cancel",
                "export-save",
            ] {
                let b = cx.debug_bounds(what).unwrap();
                assert!(
                    b.left() >= px(0.) && b.right() <= px(width),
                    "{what}: {b:?}"
                );
                assert!(
                    b.top() >= px(0.) && b.bottom() <= px(height),
                    "{what}: {b:?}"
                );
            }
        }
    }

    /// What there is to know is seen before saving, however low the window is.
    #[gpui::test]
    fn everything_to_know_is_in_sight(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        // The longest texts, and all of them.
        fake.run_as(true, false);
        let (view, mut cx) = opened(&fake, cx);
        let cx = &mut cx;
        let session = view.read_with(cx, |v, _| v.session().clone());
        for (width, height) in [(720., 480.), (720., 560.), (960., 480.), (1360., 860.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            for format in [Format::Html, Format::Csv] {
                change(&view, &fake, cx, |wish| wish.format = format);
                session.update(cx, |s, cx| {
                    s.set_export_rows(C, EXCEL_ROWS + 1);
                    cx.notify();
                });
                cx.run_until_parked();
                assert_eq!(there("export-too-many", cx), format == Format::Csv);
                let seen = cx.debug_bounds("export-scroll").expect("no page");
                let save = cx.debug_bounds("export-save").unwrap();
                let mut all = vec!["export-says", "export-says-last"];
                all.extend((format == Format::Csv).then_some("export-too-many"));
                for what in all {
                    let b = cx.debug_bounds(what).expect(what);
                    assert!(
                        b.top() >= seen.top() && b.bottom() <= seen.bottom(),
                        "{width} x {height}, {what}: {b:?} in {seen:?}"
                    );
                }
                let count = cx.debug_bounds("export-count").unwrap();
                assert!(count.bottom() <= px(height) && count.right() <= save.left());
                assert!(count.top() >= seen.bottom(), "{count:?}");
            }
        }
    }
}

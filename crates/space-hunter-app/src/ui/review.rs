//! The last look at a Cleanup Plan before it runs. It stands in place of the
//! page, so nothing behind it can be reached.

use std::cell::Cell;
use std::collections::HashMap;
use std::mem::{Discriminant, discriminant};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle, Hsla, IntoElement,
    MouseDownEvent, Pixels, Role, ScrollHandle, SharedString, Stateful, UniformListScrollHandle,
    Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::{ActiveTheme, Disableable, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{ChoiceId, Disposal, PlanAction, PlanItem, PlanWarning};
use space_hunter_core::view::format::{count, display_name, size};

use super::cleanup::{total_figure, total_line, total_lines, what_happens};
use super::icons::Extra;
use super::overview::WIDEST;
use super::parts::{
    InSight, button, card, heading, plain_scrollbar, scrolling, set_off, subheading, text,
};
use super::run::{free_space, scroll_by};
use super::theme::{BOX_CORNER, FIGURE, HEADLINE, LOW_FIGURE, NOTE, SMALL};
use super::{LEFT, RIGHT};
use crate::session::{Planned, Review, Scanned, Session, Stage, stops};
use crate::strings;

/// In windows narrower or lower than this, the summary is above the list.
const ROOMY_FROM: (Pixels, Pixels) = (px(1100.), px(720.));
/// How wide the card beside a list is.
pub(super) const SIDE: Pixels = px(340.);
/// How high its buttons are.
const BUTTON: Pixels = px(40.);
/// How high the figures above them are in the lowest window with that card,
/// and how much more at most in a higher one.
const FIGURES: (Pixels, Pixels) = (px(390.), px(100.));
const FOR_SCROLLBAR: Pixels = px(16.);
/// How high the line with the buttons below the list is.
const FOOTER: Pixels = px(45.);
/// How high a button in an item of the list is.
const ROW_BUTTON: Pixels = px(32.);
/// Of small text beside a button.
const LINE: Pixels = px(18.);

/// So many copies are listed at first, and so many more each time.
const FIRST_COPIES: usize = 20;
const MORE_COPIES: usize = 200;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Page {
    Review,
    Running,
    Done,
    Revert,
}

/// The parts of the list in the review.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Group {
    Solve,
    Confirm,
    Rest,
}

/// What is known of an entry until the review closes, also once it is taken
/// out.
struct Kept {
    /// In the list. No other entry gets it.
    place: usize,
    group: Group,
    /// It came when others were shown already, so it is below them.
    late: bool,
    name: String,
    /// All that ever kept it from running while the review was open.
    problems: Vec<Problem>,
    /// The user went ahead in a review before this one.
    agreed_before: bool,
    /// Of "Take out", and of what stands there afterwards.
    focus: FocusHandle,
    /// Of its row.
    height: Rc<Cell<Pixels>>,
    /// Where its tick box was drawn last.
    tick: Rc<Cell<Bounds<Pixels>>>,
}

struct Problem {
    what: (Discriminant<PlanWarning>, Option<String>),
    says: String,
}

impl Problem {
    /// What tells one from another: its kind, and the program.
    fn is(w: &PlanWarning) -> (Discriminant<PlanWarning>, Option<String>) {
        let exe = match w {
            PlanWarning::AppRunning { exe, .. } => Some(exe.clone()),
            _ => None,
        };
        (discriminant(w), exe)
    }

    fn is_program(&self) -> bool {
        self.what.1.is_some()
    }
}

/// The review, the run and its report, and putting a setting back.
pub struct RunView {
    pub(super) session: Entity<Session>,
    /// Of the button that does no harm, on every page.
    pub(super) harmless: FocusHandle,
    page: Option<Page>,
    /// What went wrong with a button of the report.
    pub(super) notice: Option<SharedString>,
    /// Whether the report lists what went well, too.
    pub(super) all_shown: bool,
    /// Of the items in the review.
    scroll: ScrollHandle,
    /// Of the figures beside them.
    figures_scroll: ScrollHandle,
    figures_focus: FocusHandle,
    /// Each entry, from the opening of the review until it closes.
    kept: HashMap<ChoiceId, Kept>,
    /// The entry whose tick box the first of several quick clicks was on.
    on_tick: Option<ChoiceId>,
    /// Of the warnings of a result, if they have little room.
    pub(super) warnings_scroll: ScrollHandle,
    pub(super) warnings_focus: FocusHandle,
    /// How many copies the review lists.
    copies_shown: usize,
    /// Of the steps of a run, and the one it was moved to last.
    pub(super) steps: UniformListScrollHandle,
    pub(super) step: Cell<usize>,
}

impl RunView {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_in(&session, window, |this, session, window, cx| {
            let page = session.read(cx).stage().map(|s| match s {
                Stage::Review(_) => Page::Review,
                Stage::Running(_) => Page::Running,
                Stage::Done(_) => Page::Done,
                Stage::Revert(_) => Page::Revert,
            });
            if page != Some(Page::Review) {
                this.kept.clear();
                this.on_tick = None;
            }
            if page != this.page {
                this.page = page;
                this.notice = None;
                this.all_shown = false;
                this.scroll = ScrollHandle::new();
                this.figures_scroll = ScrollHandle::new();
                this.warnings_scroll = ScrollHandle::new();
                this.copies_shown = FIRST_COPIES;
                this.steps = UniformListScrollHandle::new();
                this.step.set(0);
                if page.is_some() {
                    this.harmless.focus(window, cx);
                }
            }
            cx.notify();
        })
        .detach();
        RunView {
            session,
            harmless: cx.focus_handle(),
            page: None,
            notice: None,
            all_shown: false,
            scroll: ScrollHandle::new(),
            figures_scroll: ScrollHandle::new(),
            figures_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            kept: HashMap::new(),
            on_tick: None,
            warnings_scroll: ScrollHandle::new(),
            warnings_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            copies_shown: FIRST_COPIES,
            steps: UniformListScrollHandle::new(),
            step: Cell::new(0),
        }
    }

    /// The button that has the focus at first.
    pub(super) fn harmless_button(&self, id: &'static str, label: &'static str) -> Button {
        button(id, label).track_focus(&self.harmless)
    }

    fn review(&self, review: &Review, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let root = &review.scanned.volume.root;
        let title = heading(strings::review_title(root.trim_end_matches('\\')));
        let cancel = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.leave_stage(cx));
        });
        let cancel = self
            .harmless_button("review-cancel", strings::CANCEL)
            .on_click(cancel);
        let Some(planned) = &review.planned else {
            let waits = page_card(cx)
                .child(title)
                .child(text("checking", strings::CHECKING))
                .child(div().flex().child(cancel));
            return page(window).child(waits).into_any_element();
        };
        let run = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.run_reviewed(cx));
        });
        let run = button("run", strings::CLEAN_NOW)
            .danger()
            .disabled(!self.session.read(cx).can_run())
            .on_click(run);
        let muted = cx.theme().muted_foreground;
        let hint = self.why_off(review, planned, cx);
        let hint = hint.map(|h| text("hint", h).text_color(muted));
        let changed = review.changed.then(|| self.changed(cx));
        let list = scrolling("review-list", &self.scroll, self.items(review, planned, cx));
        let list = list.debug_selector(|| "review-list".into());
        if !is_roomy(window) {
            // While the line beside the buttons says what changed, this is
            // above. Neither makes anything higher.
            let (above, beside) = if changed.is_some() {
                (hint, None)
            } else {
                (None, hint)
            };
            // The buttons are to the left: at the right is where the button
            // was that led here, and a double click would clean at once.
            let buttons = div()
                .flex_none()
                .h(FOOTER)
                .flex()
                .items_center()
                .gap_3()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(cancel.flex_none())
                .child(run.flex_none())
                .children(beside.map(|h| h.flex_1().min_w_0().line_clamp(2).text_size(NOTE)))
                .children(changed.map(|c| c.flex_1().min_w_0()));
            let title = div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(title.flex_none().text_size(HEADLINE))
                .children(above.map(|h| h.min_w_0().truncate().text_size(NOTE)));
            let above = page_card(cx)
                .flex_none()
                .child(title)
                .child(self.low_summary(review, planned, cx));
            let below = page_card(cx).flex_1().min_h_0().child(list).child(buttons);
            return page(window).child(above).child(below).into_any_element();
        }
        // They are not at the bottom, for the same reason. The first in order
        // is Cancel, which is drawn below. The figures always have the same
        // room, so that no change moves one button to where the other was.
        let buttons = div()
            .flex_none()
            .flex()
            .flex_col_reverse()
            .gap_2()
            .child(cancel.w_full().h(BUTTON))
            .child(run.w_full().h(BUTTON));
        let more = window.viewport_size().height - ROOMY_FROM.1;
        let ring = cx.theme().ring;
        let figures = div()
            .id("review-figures")
            .role(Role::Group)
            .aria_label(strings::WHAT_WILL_HAPPEN)
            .track_focus(&self.figures_focus)
            .on_key_down(cx.listener(|this, key, _, cx| scroll_by(key, &this.figures_scroll, cx)))
            // An edge at all times, or they would move with the focus.
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(BOX_CORNER)
            .focus_visible(move |s| s.border_color(ring))
            .flex_none()
            .relative()
            .h(FIGURES.0 + more.min(FIGURES.1))
            // The scrollbar, if there is one, is beside the card's content.
            .mr(-FOR_SCROLLBAR)
            .child(self.summary(review, planned, cx))
            .child(plain_scrollbar(&self.figures_scroll));
        let danger = cx.theme().danger;
        let changed = changed.map(|c| set_off(danger, cx).flex_none().p_2().child(c));
        let side = card(cx)
            .flex_none()
            .w(SIDE)
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .child(figures)
            .child(buttons)
            .children(hint.map(|h| h.flex_none().line_clamp(4).text_size(NOTE)))
            .children(changed);
        let main = page_card(cx)
            .flex_1()
            .min_w_0()
            .h_full()
            .p_5()
            .child(title)
            .child(list);
        page(window)
            .flex_row()
            .child(main)
            .child(side)
            .into_any_element()
    }

    /// Something is not as it was, and the user has to say that they saw it.
    fn changed(&self, cx: &mut Context<Self>) -> gpui::Div {
        let seen = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.accept_change(cx));
        });
        let danger = cx.theme().danger;
        let says = text("changed", strings::PLAN_CHANGED).text_color(danger);
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(sign(danger))
            .child(says.flex_1().min_w_0().text_size(NOTE).line_height(LINE))
            .child(button("seen", strings::I_HAVE_LOOKED).on_click(seen))
    }

    /// Why "Clean now" is off, if it is.
    fn why_off(&self, review: &Review, planned: &Planned, cx: &App) -> Option<String> {
        let root = &review.scanned.volume.root;
        if planned.built.items.is_empty() {
            Some(strings::NOTHING_LEFT.to_string())
        } else if planned.blocked().0 > 0 {
            let name = self.first_of(planned, |i| is_blocked(planned, i));
            Some(strings::must_be_solved(&name, planned.blocked().0))
        } else if planned.unconfirmed() > 0 {
            let items = planned.built.plan.items();
            let name = self.first_of(planned, |i| {
                items[i].needs_confirmation && !items[i].confirmed
            });
            Some(strings::must_be_confirmed(&name, planned.unconfirmed()))
        } else if self.session.read(cx).is_checking(root) {
            Some(strings::CHECKING.into())
        } else {
            None
        }
    }

    /// The name of an entry like this. One that is not among those at the top
    /// is harder to find, so it is named before them.
    fn first_of(&self, planned: &Planned, is_so: impl Fn(usize) -> bool) -> String {
        let all = planned.built.items.iter().enumerate();
        let all = all.filter(|(i, _)| is_so(*i));
        let kept = all.filter_map(|(_, id)| Some((id, self.kept.get(id)?)));
        let first = kept.min_by_key(|(_, k)| (k.group != Group::Rest, k.place));
        first.map_or_else(String::new, |(id, kept)| match id {
            // The whole path has no room there.
            ChoiceId::Picked(_) => kept.name.rsplit('\\').next().unwrap_or_default().into(),
            _ => kept.name.clone(),
        })
    }

    /// Of the entries that had to be solved when they came, and how many it
    /// is about.
    fn solve_heading(&self, planned: &Planned) -> (&'static str, usize) {
        let all = planned.built.items.iter().enumerate();
        let first = all.filter(|(_, id)| self.group(id) == Group::Solve);
        let first: Vec<_> = first.collect();
        let blocked = first.iter().filter(|(i, _)| is_blocked(planned, *i));
        match (blocked.count(), planned.blocked().0) {
            (0, 0) => (strings::ALL_SOLVED, first.len()),
            (0, below) => (strings::SOLVE_BELOW, below),
            (n, _) => (strings::SOLVE_FIRST, n),
        }
    }

    /// What has to be solved comes first, then what has to be confirmed. Each
    /// one keeps its number in the plan. It also keeps its place when it is
    /// solved or taken out: a second click would else be for the entry that
    /// moves there.
    fn items(&self, review: &Review, planned: &Planned, cx: &mut Context<Self>) -> gpui::Div {
        let muted = cx.theme().muted_foreground;
        let mut all: Vec<_> = self.kept.iter().collect();
        all.sort_by_key(|(_, kept)| kept.place);
        let of = |group| -> Vec<_> {
            let all = all.iter().copied();
            all.filter(|(_, kept)| kept.group == group).collect()
        };
        let [solve, confirm, others] = [Group::Solve, Group::Confirm, Group::Rest].map(of);
        let left = |part: &[(&ChoiceId, &Kept)]| {
            let left = part.iter().filter(|(id, _)| planned.item(id).is_some());
            left.count()
        };
        let rest = if solve.is_empty() && confirm.is_empty() {
            strings::IN_THE_PLAN
        } else {
            strings::REST_OF_PLAN
        };
        let (asked, others_left) = (left(&confirm), left(&others));
        let mut items = Vec::new();
        for (id, (title, n), part) in [
            ("solve-first", self.solve_heading(planned), solve),
            ("confirm-first", (strings::CONFIRM_FIRST, asked), confirm),
            ("rest-of-plan", (rest, others_left), others),
        ] {
            if part.is_empty() {
                continue;
            }
            // The heading stays in any case, or what is below would move.
            let (title, n) = match n {
                0 => (strings::TAKEN_OUT, part.len()),
                n => (title, n),
            };
            let title = subheading(id, strings::with_number(title, n));
            items.push(title.debug_selector(|| id.into()).into_any_element());
            let part = part.into_iter();
            items.extend(part.map(|(id, kept)| match planned.item(id) {
                Some((i, _)) => self.review_item(&review.scanned, planned, (i, id), kept, cx),
                None => self.taken_out(kept, cx),
            }));
        }
        let refused = planned
            .built
            .refused
            .iter()
            .enumerate()
            .map(|(i, (id, why))| {
                let line =
                    strings::left_out_of_plan(&choice_name(&review.scanned, planned, id), why);
                text(("review-refused", i), line).text_color(muted)
            });
        let held = planned.built.held_back.len();
        let held = (held > 0).then(|| {
            text("review-held-back", strings::held_back(held))
                .debug_selector(|| "review-held-back".into())
                .text_color(muted)
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            // For the scrollbar.
            .pr_4()
            .children(items)
            .children(held)
            .children(refused)
    }

    /// Free space now, and once the plan has run.
    fn free(&self, review: &Review, planned: &Planned, cx: &App) -> (u64, u64, u64) {
        let volume = &review.scanned.volume;
        let volume = self.session.read(cx).volume(&volume.root).unwrap_or(volume);
        let after = volume.free_bytes.saturating_add(planned.summary.freed_now);
        let total = volume.total_bytes;
        (volume.free_bytes, after.min(total), total)
    }

    /// Beside the list: what is freed, and what happens for that.
    fn summary(&self, review: &Review, planned: &Planned, cx: &App) -> Stateful<gpui::Div> {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let (now, after, total) = self.free(review, planned, cx);
        let words = (strings::FREE_NOW, strings::FREE_AFTERWARDS);
        let others = amounts(planned);
        let others: Vec<_> = others.iter().filter(|a| !is_for_good(a.what)).collect();
        let gone = for_good(planned);
        let gone = (!gone.is_empty()).then(|| {
            let icon = Icon::new(Extra::Trash).small().flex_none();
            let lines = gone.into_iter().map(|(what, says)| {
                let title = text(what, what).font_weight(gpui::FontWeight::SEMIBOLD);
                div()
                    .child(title)
                    .child(text(("for-good", says.len()), says))
            });
            set_off(danger, cx)
                .debug_selector(|| "review-deleted".into())
                .flex()
                .gap_3()
                .child(icon.text_color(danger))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(lines),
                )
        });
        let others = others.iter().map(|a| total_line(a.what, a.says(), muted));
        let line = |part: gpui::Div| part.pt_2().border_t_1().border_color(border);
        let figure = total_figure(planned, FIGURE, cx).line_height(relative(1.2));
        div()
            .id("review-summary")
            .debug_selector(|| "review-summary".into())
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.figures_scroll)
            .pr(FOR_SCROLLBAR)
            .flex()
            .flex_col()
            .gap_2()
            .text_size(NOTE)
            .child(figure.whitespace_nowrap())
            .child(free_space((now, after), Some(total), words, cx))
            .child(subheading("what-happens", strings::WHAT_WILL_HAPPEN))
            .children(gone)
            .child(div().flex().flex_col().gap_1().children(others))
            .child(line(total_lines(planned, muted)))
    }

    /// The same above the list, where there is little room.
    fn low_summary(&self, review: &Review, planned: &Planned, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let amounts = amounts(planned);
        let amounts = amounts.iter().filter(|a| !is_for_good(a.what));
        let amounts: Vec<_> = amounts
            .map(|a| total_line(a.what, a.says(), muted))
            .collect();
        // What can't be brought back stands out, below the rest.
        let gone = for_good(planned).into_iter();
        let gone: Vec<_> = gone
            .map(|(what, says)| text(what, strings::say(what, &says)).text_color(danger))
            .collect();
        let gone = (!gone.is_empty()).then(|| {
            let icon = Icon::new(Extra::Trash).small().flex_none();
            div()
                .debug_selector(|| "review-deleted".into())
                .flex()
                .items_center()
                .gap_2()
                .child(icon.text_color(danger))
                .child(div().flex_1().min_w_0().children(gone))
        });
        // Alone, it is what the heading is about.
        let (alone, gone) = if amounts.is_empty() {
            (gone, None)
        } else {
            (None, gone)
        };
        let (now, after, _) = self.free(review, planned, cx);
        let free = [(strings::FREE_NOW, now), (strings::FREE_AFTERWARDS, after)];
        let free = free.map(|(what, bytes)| total_line(what, size(bytes), muted));
        let lines = || div().flex_1().min_w_0().flex().flex_col();
        let figure = total_figure(planned, LOW_FIGURE, cx).line_height(relative(1.2));
        let figures = div()
            .flex()
            .gap_6()
            .child(figure.flex_none().whitespace_nowrap())
            .child(
                lines()
                    .max_w(px(320.))
                    .child(subheading("what-happens", strings::WHAT_WILL_HAPPEN).text_size(SMALL))
                    .children(amounts)
                    .children(alone),
            )
            .child(
                lines()
                    .max_w(px(320.))
                    .children(free)
                    .child(total_lines(planned, muted).gap_0()),
            );
        div()
            .debug_selector(|| "review-summary".into())
            .text_size(SMALL)
            .flex()
            .flex_col()
            .gap_1()
            .child(figures)
            .children(gone)
    }

    /// Each copy that goes, with one that stays.
    fn copies(&self, item: &PlanItem, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let PlanAction::Paths(targets) = &item.action else {
            return Vec::new();
        };
        let copies = targets.iter().filter_map(|t| {
            let staying = t.copy_of.as_ref()?.staying.first()?;
            Some((display_name(&t.path), display_name(staying)))
        });
        let muted = cx.theme().muted_foreground;
        let mut lines: Vec<AnyElement> = copies
            .take(self.copies_shown)
            .enumerate()
            .map(|(i, (goes, stays))| {
                div()
                    .debug_selector(|| format!("review-copy-{i}"))
                    .child(text(("copy-goes", i), goes))
                    .child(
                        text(("copy-stays", i), strings::stays_instead(&stays))
                            .text_size(SMALL)
                            .text_color(muted),
                    )
                    .into_any_element()
            })
            .collect();
        let left = targets.len() - lines.len();
        if !lines.is_empty() && left > 0 {
            let more = left.min(MORE_COPIES);
            let show = Button::new("more-copies")
                .debug_selector(|| "more-copies".into())
                .label(strings::more_copies(more, left))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.copies_shown += MORE_COPIES;
                    cx.notify();
                }));
            lines.push(div().flex().child(show).into_any_element());
        }
        lines
    }

    /// For a program that runs.
    fn program_buttons(
        &self,
        scanned: &Arc<Scanned>,
        (i, place): (usize, usize),
        id: &ChoiceId,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let (a, b, id) = (scanned.clone(), scanned.clone(), id.clone());
        let check = cx.listener(move |this, _, _, cx| {
            this.session.update(cx, |s, cx| s.refresh_context(&a, cx));
        });
        let anyway = cx.listener(move |this, _, _, cx| {
            this.session.update(cx, |s, cx| s.clean_anyway(&b, &id, cx));
        });
        [
            row_button(("review-check", place), i, strings::CHECK_AGAIN, check),
            row_button(("review-anyway", place), i, strings::CLEAN_ANYWAY, anyway),
        ]
    }

    fn group(&self, id: &ChoiceId) -> Group {
        self.kept.get(id).map_or(Group::Rest, |k| k.group)
    }

    /// Notes the place of each entry when it is shown first.
    fn keep(&mut self, scanned: &Scanned, planned: &Planned, cx: &App) {
        let late = !self.kept.is_empty();
        for (i, id) in planned.built.items.iter().enumerate() {
            let item = &planned.built.plan.items()[i];
            let place = self.kept.len();
            let kept = self.kept.entry(id.clone()).or_insert_with(|| Kept {
                place,
                group: if is_blocked(planned, i) && !late {
                    Group::Solve
                } else {
                    Group::Rest
                },
                late,
                name: choice_name(scanned, planned, id),
                problems: Vec::new(),
                agreed_before: item.acknowledged_running,
                focus: cx.focus_handle().tab_index(0).tab_stop(true),
                height: Rc::default(),
                tick: Rc::default(),
            });
            if item.needs_confirmation && kept.group == Group::Rest && !kept.late {
                kept.group = Group::Confirm;
            }
            for w in planned.warnings(i).filter(|w| stops(w)) {
                let (what, says) = (Problem::is(w), strings::warning(w));
                match kept.problems.iter_mut().find(|p| p.what == what) {
                    Some(known) => known.says = says,
                    None => kept.problems.push(Problem { what, says }),
                }
            }
        }
    }

    /// A second click on the same tick box takes the first one back. Any
    /// other click that belongs to the one before is for what was there then,
    /// and that can be gone.
    fn on_mouse_down(&mut self, click: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = click.position;
        let on = self.scroll.bounds().contains(&at).then(|| {
            let mut kept = self.kept.iter();
            kept.find(|(_, kept)| kept.tick.get().contains(&at))
        });
        let on = on.flatten().map(|(id, _)| id.clone());
        if click.click_count <= 1 {
            self.on_tick = on;
        } else if on.is_none() || on != self.on_tick {
            cx.stop_propagation();
        }
    }

    /// An entry that was taken out. Its row stays as high as it was, and has
    /// nothing to press.
    fn taken_out(&self, kept: &Kept, cx: &App) -> AnyElement {
        let (place, muted) = (kept.place, cx.theme().muted_foreground);
        kept.tick.take();
        let ring = cx.theme().ring;
        let says = text(("review-taken-out", place), strings::TAKEN_OUT)
            .debug_selector(|| format!("review-taken-out-{place}"))
            .aria_label(strings::taken_out(&kept.name))
            .track_focus(&kept.focus)
            // An edge at all times, or it would move with the focus.
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(BOX_CORNER)
            .focus_visible(move |s| s.border_color(ring))
            .flex_none()
            .px_2();
        let name = text(("review-name", place), kept.name.clone());
        let row = div()
            .min_h(kept.height.get())
            .pb_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_color(muted)
            .flex()
            .items_start()
            .gap_3()
            .child(name.flex_1().min_w_0())
            .child(says);
        InSight::new(("review-item", place), &self.scroll, row).into_any_element()
    }

    fn review_item(
        &self,
        scanned: &Arc<Scanned>,
        planned: &Planned,
        (i, id): (usize, &ChoiceId),
        kept: &Kept,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &planned.built.plan.items()[i];
        // The number in the plan can be another entry's a moment later.
        let place = kept.place;
        let (muted, border, danger, warning) = {
            let t = cx.theme();
            (t.muted_foreground, t.border, t.danger, t.warning)
        };
        let name = &kept.name;
        let (s, gone) = (scanned.clone(), id.clone());
        let take_out = cx.listener(move |this, _, _, cx| {
            this.session.update(cx, |session, cx| {
                session.choose(&s, |b| b.remove(&gone), cx)
            });
        });
        let take_out = Button::new(("review-take-out", place))
            .track_focus(&kept.focus)
            .debug_selector(|| format!("review-take-out-{i}"))
            .label(strings::TAKE_OUT)
            .accessibility_label(strings::take_out(name))
            .on_click(take_out);
        let mut lines = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                text(("review-name", place), name.clone()).font_weight(gpui::FontWeight::SEMIBOLD),
            )
            .child(text(("review-about", place), about(item)).text_color(muted));
        let bytes = text(("review-size", place), about_bytes(item));
        let problems = &kept.problems;
        if kept.agreed_before {
            // It keeps its room when it doesn't hold any more.
            let says = text(("review-agreed", place), strings::GOES_ANYWAY);
            lines = lines.child(match item.acknowledged_running {
                true => div()
                    .debug_selector(|| format!("review-agreed-{i}"))
                    .child(says),
                false => div().invisible().child(strings::GOES_ANYWAY),
            });
        }
        for (n, problem) in problems.iter().enumerate() {
            let there = planned.warnings(i).any(|w| Problem::is(w) == problem.what);
            let id = SharedString::from(format!("review-problem-{place}-{n}"));
            let says = problem.says.clone();
            lines = lines.child(if there {
                div().child(text(id, says).text_color(danger))
            } else {
                // It has the room of the warning.
                let agreed = |exe| item.acknowledged_apps.contains(exe);
                let solved = if problem.what.1.as_ref().is_some_and(agreed) {
                    strings::GOES_ANYWAY
                } else {
                    strings::SOLVED
                };
                let solved = text(id, solved).debug_selector(|| format!("review-solved-{i}"));
                div()
                    .relative()
                    .child(div().invisible().child(says))
                    .child(solved.absolute().inset_0())
            });
        }
        if problems.iter().any(Problem::is_program) {
            let runs = |w: &PlanWarning| matches!(w, PlanWarning::AppRunning { .. });
            let buttons = planned.warnings(i).any(runs);
            let buttons = buttons.then(|| self.program_buttons(scanned, (i, place), id, cx));
            // Also when they are gone, their room stays.
            let line = div().h(ROW_BUTTON).flex().gap_2();
            lines = lines.child(line.children(buttons.into_iter().flatten()));
        }
        for (n, w) in planned.warnings(i).enumerate() {
            // The others are above, or have a tick box.
            if !stops(w) && !matches!(w, PlanWarning::NeedsConfirmation { .. }) {
                let id = SharedString::from(format!("review-warning-{place}-{n}"));
                lines = lines.child(text(id, strings::warning(w)));
            }
        }
        lines = lines.children(self.copies(item, cx));
        kept.tick.take();
        if item.needs_confirmation {
            let id = id.clone();
            let label =
                strings::confirm(&item.loses, matches!(item.action, PlanAction::Tunable(_)));
            let tick = Checkbox::new(("confirm", place))
                .checked(self.session.read(cx).is_confirmed(&id))
                .accessibility_label(format!("{name}: {label}"))
                .label(label)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.session.update(cx, |s, cx| s.confirm(&id, *on, cx));
                }));
            // What is lost has to be read, so it is never cut off.
            let tick = div()
                .debug_selector(|| format!("confirm-{i}"))
                .on_children_prepainted({
                    let drawn = kept.tick.clone();
                    move |bounds, _, _| drawn.set(bounds.first().copied().unwrap_or_default())
                })
                .min_w_0()
                .child(tick);
            lines = lines.child(div().flex().child(tick));
        }
        let row = if is_blocked(planned, i) {
            set_off(danger, cx)
        } else if kept.group == Group::Solve {
            // Solved. It has the same room as before.
            set_off(border, cx).border_color(border)
        } else if item.needs_confirmation {
            set_off(warning, cx)
        } else {
            div().pb_3().border_b_1().border_color(border)
        };
        let row = row
            .debug_selector(|| format!("review-item-{i}"))
            .flex()
            .items_start()
            .gap_3()
            .child(lines)
            .child(
                bytes
                    .flex_none()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .when(item.estimate.is_none(), |b| b.text_color(muted)),
            )
            .child(div().flex_none().child(take_out));
        let height = kept.height.clone();
        let row = div()
            .on_children_prepainted(move |bounds, _, _| {
                height.set(bounds.first().map_or(px(0.), |b| b.size.height));
            })
            .child(row);
        InSight::new(("review-item", place), &self.scroll, row).into_any_element()
    }
}

/// What the plan does in one way, all of it together.
#[derive(Debug, Eq, PartialEq)]
struct Amount {
    what: &'static str,
    bytes: u64,
    items: usize,
    /// Items without an estimate.
    unknown: usize,
}

impl Amount {
    fn says(&self) -> String {
        if self.what == strings::CHANGES_SETTING {
            strings::settings_changed(self.items)
        } else if self.unknown == self.items {
            strings::UNKNOWN.into()
        } else if self.unknown > 0 {
            format!(
                "{} {}",
                size(self.bytes),
                strings::plus_unknown(self.unknown)
            )
        } else {
            size(self.bytes)
        }
    }
}

/// In the order in which they first come in the plan.
fn amounts(planned: &Planned) -> Vec<Amount> {
    let mut all: Vec<Amount> = Vec::new();
    for item in planned.built.plan.items() {
        let what = what_happens(item.disposal, &item.source);
        let at = all.iter().position(|a| a.what == what);
        let at = at.unwrap_or_else(|| {
            all.push(Amount {
                what,
                bytes: 0,
                items: 0,
                unknown: 0,
            });
            all.len() - 1
        });
        let amount = &mut all[at];
        amount.items += 1;
        amount.bytes += item.estimate.unwrap_or(0);
        amount.unknown += usize::from(item.estimate.is_none());
    }
    all
}

/// In an item of the list, which is the `i`th of the plan. A `Button` is so
/// large that handing over several of them would need much of the stack.
fn row_button(
    (id, place): (&'static str, usize),
    i: usize,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let button = Button::new((id, place)).debug_selector(|| format!("{id}-{i}"));
    let button = button.label(label).on_click(on_click);
    button.h(ROW_BUTTON).into_any_element()
}

/// Whether this can't be brought back.
fn is_for_good(what: &str) -> bool {
    [strings::DELETED, strings::EMPTIES_BIN].contains(&what)
}

/// What can't be brought back, in the words for it.
fn for_good(planned: &Planned) -> Vec<(&'static str, String)> {
    let items = planned.built.plan.items().iter();
    let items = items.filter(|i| i.disposal == Disposal::Delete);
    let targets = items.flat_map(|i| match &i.action {
        PlanAction::Paths(targets) => &targets[..],
        _ => &[],
    });
    let (copies, places): (Vec<_>, Vec<_>) = targets.partition(|t| t.copy_of.is_some());
    let gone = amounts(planned);
    let gone = gone.iter().filter(|a| is_for_good(a.what)).map(|a| {
        let bytes = if a.unknown == a.items {
            strings::SIZE_NOT_KNOWN.into()
        } else {
            a.says()
        };
        let says = if a.what == strings::DELETED {
            strings::not_in_the_bin(copies.len(), places.len(), &bytes)
        } else {
            strings::bin_is_emptied(&bytes)
        };
        (a.what, says)
    });
    let mut gone: Vec<_> = gone.collect();
    gone.sort_by_key(|(what, _)| *what != strings::DELETED);
    gone
}

/// Whether what a page is about has room beside its list. In a lower window
/// "Clean now" could come where the button was that led to it.
pub(super) fn is_roomy(window: &Window) -> bool {
    let seen = window.viewport_size();
    seen.width >= ROOMY_FROM.0 && seen.height >= ROOMY_FROM.1
}

/// It lies on the ground, with cards of its own.
pub(super) fn page(window: &Window) -> gpui::Div {
    let low = !is_roomy(window);
    div()
        .size_full()
        .max_w(WIDEST + LEFT + RIGHT)
        .pl(LEFT)
        .pr(RIGHT)
        .flex()
        .flex_col()
        .map(|page| match low {
            true => page.gap_2().pb_2(),
            false => page.gap_3().pb_4(),
        })
}

/// A card there, with one thing below the other.
pub(super) fn page_card(cx: &App) -> gpui::Div {
    card(cx).flex().flex_col().gap_2().px_4().py_3()
}

/// In front of what the user should look at.
pub(super) fn sign(colour: Hsla) -> Icon {
    let icon = Icon::new(IconName::TriangleAlert).small().flex_none();
    icon.text_color(colour)
}

/// Whether it can't run until something is done about it.
fn is_blocked(planned: &Planned, i: usize) -> bool {
    planned.warnings(i).any(stops)
}

/// What happens to an item, and in how many places.
fn about(item: &PlanItem) -> String {
    let what = what_happens(item.disposal, &item.source);
    match &item.action {
        PlanAction::Paths(targets) if targets.len() > 1 => {
            let places = strings::places(&count(targets.len() as u64));
            format!("{what}  ·  {places}")
        }
        PlanAction::Tunable(c) => format!("{what}: {}", strings::change(&c.from, &c.to)),
        _ => what.into(),
    }
}

/// What an item takes, as far as that is known.
pub(super) fn about_bytes(item: &PlanItem) -> String {
    item.estimate.map_or_else(
        || strings::UNKNOWN.into(),
        |b| strings::about_size(&size(b)),
    )
}

/// Picked entries go by their whole path here.
fn choice_name(scanned: &Scanned, planned: &Planned, id: &ChoiceId) -> String {
    match id {
        ChoiceId::Picked(node) => display_name(&scanned.result.tree.path_utf16(*node)),
        ChoiceId::Finding(source) => super::cleanup::source_name(source),
        ChoiceId::Duplicates => strings::EXTRA_COPIES.into(),
        ChoiceId::Tunable(id) => planned.setting_name(id),
    }
}

impl Render for RunView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(stage) = self.session.read(cx).stage().cloned() else {
            return div().into_any_element();
        };
        if let Stage::Review(Review {
            scanned,
            planned: Some(planned),
            ..
        }) = &stage
        {
            self.keep(scanned, planned, cx);
        }
        let drawn = match &stage {
            Stage::Review(r) => self.review(r, window, cx),
            Stage::Running(r) => self.running(r, window, cx),
            Stage::Done(o) => self.report(o, window, cx),
            Stage::Revert(r) => self.revert(r, window, cx),
        };
        div()
            .debug_selector(|| "stage".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .size_full()
            .when(matches!(stage, Stage::Review(_)), |page| {
                page.capture_any_mouse_down(cx.listener(Self::on_mouse_down))
            })
            .child(drawn)
            .into_any_element()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use gpui::{
        Bounds, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Point,
        TestAppContext, VisualTestContext,
    };
    use space_hunter_core::cleanup::{
        CleanupError, ItemStatus, RecycleCapacity, SkipReason, Skipped, Source,
    };
    use space_hunter_core::tunable::TunableId;
    use space_hunter_core::volume::VolumeEntry;

    use super::super::Shell;
    use super::super::run::report_text;
    use super::super::volume::{GoUp, Place};
    use super::*;
    use crate::session::testing::{Fake, cleanable, is_ready, report_of};

    type MadeReport = Result<space_hunter_core::cleanup::CleanupReport, CleanupError>;

    pub const NPM: &str = "dev.npm_cache";
    const CHROME: &str = "browser.chrome";
    pub const INSTALLERS: &str = "windows.old_installers";

    pub struct Stand {
        pub fake: Fake,
        pub shell: Entity<Shell>,
        pub session: Entity<Session>,
        pub scanned: Arc<Scanned>,
    }

    fn id(category: &str) -> ChoiceId {
        ChoiceId::Finding(Source::Category(category.into()))
    }

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    /// Presses a key and lets it go, which is when a button is clicked.
    fn press(key: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(key);
        let keystroke = Keystroke::parse(key).unwrap();
        cx.simulate_event(KeyUpEvent { keystroke });
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    pub fn shows(selector: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(selector).is_some()
    }

    /// The Clean up tab with these Categories ticked.
    pub fn stand<'a>(
        fake: Fake,
        categories: &[&str],
        cx: &'a mut TestAppContext,
    ) -> (Stand, &'a mut VisualTestContext) {
        fake.set_tree(cleanable);
        stand_as_is(fake, categories, cx)
    }

    /// The same, with the tree that the fake has.
    fn stand_as_is<'a>(
        fake: Fake,
        categories: &[&str],
        cx: &'a mut TestAppContext,
    ) -> (Stand, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            super::super::init(cx);
        });
        let session = fake.session(cx);
        let s = session.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
        fake.run_jobs(cx);
        click("scan-C:\\", &fake, cx);
        let view = shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        view.update_in(cx, |v, window, cx| v.set_place(Place::Cleanup, window, cx));
        fake.run_jobs(cx);
        let scanned = view.read_with(cx, |v, _| v.scanned().clone());
        for c in categories {
            let source = Source::Category(c.to_string());
            session.update(cx, |s, cx| {
                s.choose(&scanned, |b| b.set_finding(&source, true), cx);
            });
        }
        fake.run_jobs(cx);
        let stand = Stand {
            fake,
            shell,
            session,
            scanned,
        };
        (stand, cx)
    }

    /// The review of a plan with these Categories.
    fn review<'a>(
        fake: Fake,
        categories: &[&str],
        cx: &'a mut TestAppContext,
    ) -> (Stand, &'a mut VisualTestContext) {
        let (s, cx) = stand(fake, categories, cx);
        s.click("review", cx);
        assert!(shows("run", cx));
        (s, cx)
    }

    pub fn c() -> Fake {
        Fake::with(&["C:\\"])
    }

    impl Stand {
        fn can_run(&self, cx: &VisualTestContext) -> bool {
            self.session.read_with(cx, |s, _| s.can_run())
        }

        fn is_cleaning(&self, cx: &VisualTestContext) -> bool {
            self.session.read_with(cx, |s, _| s.is_cleaning())
        }

        pub fn click(&self, selector: &'static str, cx: &mut VisualTestContext) {
            click(selector, &self.fake, cx);
        }

        /// Clicks "Clean now", and leaves the run waiting.
        pub fn start(&self, cx: &mut VisualTestContext) {
            cx.run_until_parked();
            let bounds = cx.debug_bounds("run").unwrap();
            cx.simulate_click(bounds.center(), Modifiers::default());
            cx.run_until_parked();
        }

        fn report(&self, cx: &VisualTestContext) -> Vec<String> {
            self.session.read_with(cx, |s, _| match s.stage() {
                Some(Stage::Done(o)) => report_text(o),
                _ => panic!("no report"),
            })
        }

        /// Has the installers deleted for good, which needs a confirmation.
        fn delete_installers(&self, cx: &mut VisualTestContext) {
            self.session.update(cx, |s, cx| {
                s.set_disposal(&self.scanned, &id(INSTALLERS), Disposal::Delete, cx);
            });
            self.fake.run_jobs(cx);
        }
    }

    #[gpui::test]
    fn runs_exactly_the_reviewed_plan(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM, INSTALLERS, CHROME], cx);
        s.delete_installers(cx);
        s.click("confirm-0", cx);
        s.click("review-take-out-1", cx);
        assert!(s.can_run(cx));
        s.start(cx);
        assert!(s.is_cleaning(cx));
        // Nothing can be changed now.
        s.session.update(cx, |session, cx| {
            session.choose(&s.scanned, |b| b.remove(&id(NPM)), cx);
            session.scan("C:\\", cx);
            session.restart_as_admin(None, cx);
        });
        s.fake.run_jobs(cx);
        assert_eq!(
            s.fake.runs(),
            [["!Old installers in Downloads", "npm cache"]]
        );
        assert!(!s.fake.was_stopped());
        assert!(s.fake.restarts().is_empty());
    }

    #[gpui::test]
    fn plan_bar_shows_its_own_volume(cx: &mut TestAppContext) {
        let fake = c();
        fake.add(VolumeEntry::Ready(crate::session::testing::numbered(
            "D:\\",
        )));
        let (s, cx) = stand(fake, &[NPM], cx);
        for (volume, there) in [("D:\\", false), ("C:\\", true)] {
            s.shell.update_in(cx, |shell, window, cx| {
                if volume == "D:\\" {
                    shell.start_scan(volume, window, cx);
                } else {
                    shell.go(
                        super::super::sidebar::Page::Volume(volume.into()),
                        window,
                        cx,
                    );
                }
            });
            s.fake.run_jobs(cx);
            s.shell.update_in(cx, |shell, window, cx| {
                shell.go_to(Place::Files, window, cx);
            });
            cx.run_until_parked();
            assert!(cx.debug_bounds("treemap").is_some(), "{volume}");
            assert_eq!(cx.debug_bounds("plan-bar").is_some(), there, "{volume}");
        }
    }

    #[gpui::test]
    fn sidebar_is_off_during_a_run(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        let here = |s: &Stand, cx: &VisualTestContext| {
            s.shell.read_with(cx, |s, _| s.shown().map(str::to_string))
        };
        s.start(cx);
        assert!(s.is_cleaning(cx));
        for line in ["all-volumes", "side-C:\\", "settings"] {
            let bounds = cx.debug_bounds(line).expect("no line");
            cx.simulate_click(bounds.center(), Modifiers::default());
        }
        cx.simulate_keystrokes("ctrl-1 alt-left");
        assert_eq!(here(&s, cx).as_deref(), Some("C:\\"));
        assert!(s.is_cleaning(cx));
        // The card of the open Volume has no menu to choose from.
        let card = cx.debug_bounds("side-C:\\").expect("no card");
        cx.simulate_click(card.center(), Modifiers::default());
        cx.simulate_keystrokes("down down enter");
        assert_eq!(here(&s, cx).as_deref(), Some("C:\\"));
        cx.simulate_keystrokes("escape");
        // And the title bar leads nowhere.
        assert!(!shows("rights", cx) && !shows("go-to", cx));
        cx.simulate_keystrokes("ctrl-k");
        assert!(!shows("palette", cx));
        assert!(s.is_cleaning(cx) && !s.fake.was_stopped());
    }

    #[gpui::test]
    fn run_is_off_until_everything_is_confirmed(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[INSTALLERS], cx);
        assert!(s.can_run(cx));
        s.delete_installers(cx);
        assert!(!s.can_run(cx));
        s.click("run", cx);
        assert!(s.fake.runs().is_empty());
        s.click("confirm-0", cx);
        assert!(s.can_run(cx));
        s.click("confirm-0", cx);
        assert!(!s.can_run(cx));
        s.click("confirm-0", cx);
        // Another review asks anew.
        s.click("review-cancel", cx);
        s.click("review", cx);
        assert!(!s.can_run(cx));
    }

    #[gpui::test]
    fn confirmations_come_first(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &["windows.temp.user", INSTALLERS, NPM], cx);
        assert!(!shows("confirm-first", cx));
        s.delete_installers(cx);
        cx.run_until_parked();
        let mut top = |what: &'static str| cx.debug_bounds(what).expect(what).top();
        // The second one of the plan is above the first.
        assert!(top("confirm-first") < top("confirm-1"));
        assert!(top("confirm-1") < top("rest-of-plan"));
        assert!(top("rest-of-plan") < top("review-take-out-0"));
        assert!(top("review-take-out-0") < top("review-take-out-2"));
    }

    #[gpui::test]
    fn problems_come_before_successes(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_report(|plan| {
            let mut r = report_of(plan);
            r.items[1].status = ItemStatus::Failed("access denied".into());
            r.items[2].skipped_count = 1;
            r.items[2].status = ItemStatus::Partial;
            Ok(r)
        });
        let (s, cx) = review(fake, &["windows.temp.user", CHROME, NPM], cx);
        s.click("run", cx);
        // They are there without a click, and the rest is not.
        assert!(shows("report-line-1", cx) && shows("report-line-2", cx));
        assert!(!shows("report-line-0", cx));
        s.click("report-all", cx);
        cx.run_until_parked();
        let mut top = |what: &'static str| cx.debug_bounds(what).expect(what).top();
        assert!(top("report-line-1") < top("report-line-2"));
        assert!(top("report-line-2") < top("report-line-0"));
        s.click("report-all", cx);
        assert!(shows("report-line-1", cx) && !shows("report-line-0", cx));
    }

    #[gpui::test]
    fn a_blocked_item_can_be_taken_out(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_bin(RecycleCapacity::Disabled);
        let (s, cx) = review(fake, &[NPM, INSTALLERS], cx);
        assert!(!s.can_run(cx));
        s.click("review-take-out-0", cx);
        assert!(s.can_run(cx));
        s.click("review-take-out-0", cx);
        assert!(!s.can_run(cx), "nothing is left");
    }

    #[gpui::test]
    fn summary_adds_up_to_the_plan(cx: &mut TestAppContext) {
        let (s, cx) = stand(
            c(),
            &[INSTALLERS, NPM, CHROME, "windows.component_store"],
            cx,
        );
        s.click("review", cx);
        for (width, height) in [(720., 480.), (1360., 860.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            assert!(shows("review-summary", cx));
        }
        let Some(Stage::Review(review)) = s.session.read_with(cx, |s, _| s.stage().cloned()) else {
            panic!("no review");
        };
        let planned = review.planned.unwrap();
        let all = amounts(&planned);
        let says: Vec<_> = all.iter().map(|a| (a.what, a.says())).collect();
        assert!(
            says.contains(&(strings::RECYCLED, "40.0 MiB".into())),
            "{says:?}"
        );
        assert!(
            says.contains(&(strings::DELETED, "60.0 MiB".into())),
            "{says:?}"
        );
        let items = planned.built.plan.items();
        assert_eq!(all.iter().map(|a| a.items).sum::<usize>(), items.len());
        let bytes: u64 = items.iter().filter_map(|i| i.estimate).sum();
        assert_eq!(all.iter().map(|a| a.bytes).sum::<u64>(), bytes);
    }

    #[gpui::test]
    fn cancel_is_the_focused_button(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        let run = s.shell.read_with(cx, |s, _| s.run.clone());
        let focused = run.update_in(cx, |r, window, _| r.harmless.is_focused(window));
        assert!(focused);
        press("space", &s.fake, cx);
        assert!(!shows("run", cx));
        // The keyboard is back in the list.
        let before = s.session.read_with(cx, |s, _| s.chosen_count("C:\\"));
        press("space", &s.fake, cx);
        let after = s.session.read_with(cx, |s, _| s.chosen_count("C:\\"));
        assert_ne!(before, after);
    }

    #[gpui::test]
    fn the_keyboard_works_after_a_run(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        s.start(cx);
        s.fake.run_jobs(cx);
        press("space", &s.fake, cx);
        assert!(shows("old", cx), "the report is still open");
        // The list is not drawn any more, and keys that are sent to it would
        // go nowhere.
        let heard = cx.update(|window, cx| window.is_action_available(&GoUp, cx));
        assert!(heard);
    }

    #[gpui::test]
    fn enter_does_not_start_a_run(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        press("enter", &s.fake, cx);
        assert!(s.fake.runs().is_empty());
        assert!(!shows("run", cx));
        // The plan is still there.
        s.click("review", cx);
        assert!(s.can_run(cx));
    }

    #[gpui::test]
    fn a_change_during_review_asks_again(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[CHROME], cx);
        // Something else was started, which does not matter.
        s.fake.set_running(&["notepad.exe"]);
        let look = |cx: &mut VisualTestContext| {
            s.session
                .update(cx, |x, cx| x.refresh_context(&s.scanned, cx));
        };
        look(cx);
        assert!(!s.can_run(cx), "not before that is known");
        s.fake.run_jobs(cx);
        assert!(s.can_run(cx));
        s.fake.set_running(&["chrome.exe"]);
        look(cx);
        s.fake.run_jobs(cx);
        assert!(!s.can_run(cx));
        s.fake.set_running(&[]);
        s.click("review-check-0", cx);
        assert!(!s.can_run(cx), "the user has not looked yet");
        s.click("seen", cx);
        assert!(s.can_run(cx));
    }

    #[gpui::test]
    fn review_ends_with_its_scan(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        s.session.update(cx, |s, cx| s.scan("C:\\", cx));
        s.session.read_with(cx, |s, _| assert!(s.stage().is_none()));
        s.fake.run_jobs(cx);
        assert!(!shows("run", cx));
    }

    #[gpui::test]
    fn report_shows_measured_not_estimated(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_report(|plan| {
            let mut r = report_of(plan);
            let item = &mut r.items[1];
            item.status = ItemStatus::Partial;
            item.skipped_count = 1002;
            item.skipped = vec![Skipped {
                path: "C:\\in use".encode_utf16().collect(),
                reason: SkipReason::Locked,
            }];
            Ok(r)
        });
        let (s, cx) = review(fake, &[NPM, CHROME], cx);
        s.click("run", cx);
        assert_eq!(
            s.report(cx),
            [
                "Freed: 2.0 MiB",
                "Sent to the Recycle Bin: 0 B",
                "Change in free space: +3.0 MiB",
                "Chrome cache | Done  ·  1.0 MiB freed",
                "npm cache | Done in part  ·  1.0 MiB freed  ·  1,002 skipped",
                "C:\\in use | In use by a program",
                "and 1,001 more skipped | Too many to list",
            ]
        );
        assert!(!shows("report-warning-0", cx));
        s.click("open-log", cx);
        assert_eq!(s.fake.logs().len(), 1);
    }

    #[gpui::test]
    fn unverified_recycling_is_a_warning(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_report(|plan| {
            let mut r = report_of(plan);
            r.items[0].unverified_recycle = 5 << 20;
            r.log_error = Some("disk full".into());
            Ok(r)
        });
        let (s, cx) = review(fake, &[INSTALLERS], cx);
        s.click("run", cx);
        assert!(shows("report-warning-0", cx) && shows("report-warning-1", cx));
        let first = &s.report(cx)[0];
        assert!(first.contains("5.0 MiB") && first.contains("deleted for good"));
    }

    #[gpui::test]
    fn plan_is_emptied_and_scan_marked_old(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        s.click("run", cx);
        s.click("report-close", cx);
        assert!(shows("old", cx));
        assert!(!shows("review", cx));
        s.session.update(cx, |session, cx| {
            assert_eq!(session.chosen_count("C:\\"), 0);
            // What is listed is gone already.
            let tree = &s.scanned.result.tree;
            let node = tree.children(tree.root()).next().unwrap();
            session.set_picked(&s.scanned, node, true, cx);
            assert_eq!(session.chosen_count("C:\\"), 0);
        });
        s.click("again-C:\\", cx);
        s.session.read_with(cx, |s, _| {
            assert!(is_ready(s, "C:\\"));
            assert!(!s.is_out_of_date("C:\\"));
        });
    }

    #[gpui::test]
    fn a_run_that_did_nothing_keeps_the_plan(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_report(|_| Err(CleanupError::Log(std::io::Error::other("read-only"))));
        let (s, cx) = review(fake, &[NPM], cx);
        s.click("run", cx);
        assert!(s.report(cx)[0].contains("read-only"));
        s.fake.set_report(|plan| {
            let mut r = report_of(plan);
            r.cancelled = true;
            r.items[0].status = ItemStatus::NotStarted;
            Ok(r)
        });
        s.click("report-close", cx);
        s.click("review", cx);
        s.click("run", cx);
        s.session.read_with(cx, |s, _| {
            assert!(!s.is_out_of_date("C:\\"));
            assert_eq!(s.chosen_count("C:\\"), 1);
        });
    }

    #[gpui::test]
    fn a_run_that_broke_off_marks_the_scan_old(cx: &mut TestAppContext) {
        let fake = c();
        let (s, cx) = review(fake, &[NPM], cx);
        s.start(cx);
        s.fake.drop_jobs();
        cx.run_until_parked();
        assert!(s.report(cx)[0].contains("unexpectedly"));
        s.session
            .read_with(cx, |s, _| assert!(s.is_out_of_date("C:\\")));
    }

    /// The panel with details says why, as the menu does.
    #[gpui::test]
    fn an_old_scan_adds_nothing(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        s.click("run", cx);
        s.click("report-close", cx);
        cx.simulate_resize(gpui::size(gpui::px(1360.), gpui::px(860.)));
        let view = s.shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        view.update_in(cx, |v, window, cx| v.set_place(Place::Files, window, cx));
        s.fake.run_jobs(cx);
        s.click("details-pick", cx);
        view.read_with(cx, |v, cx| {
            let node = v.selection().node.expect("nothing is selected");
            assert!(!v.is_picked(node, cx));
            assert_eq!(v.status(), strings::SCAN_TO_CLEAN_MORE);
        });
    }

    #[gpui::test]
    fn a_run_can_be_cancelled(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        s.start(cx);
        s.click("run-stop", cx);
        assert!(s.fake.was_stopped());
        // What was done until then is still reported.
        assert!(shows("report-close", cx));
    }

    #[gpui::test]
    fn closing_waits_for_the_run(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM], cx);
        let closed = std::rc::Rc::new(std::cell::Cell::new(false));
        let end = closed.clone();
        cx.update(|_, cx| {
            cx.subscribe(&s.session, move |_, event, _| {
                if matches!(event, crate::session::SessionEvent::Close) {
                    end.set(true);
                }
            })
            .detach();
        });
        s.start(cx);
        let close = |cx: &mut VisualTestContext| s.session.update(cx, |s, cx| s.may_close(cx));
        assert!(!cx.simulate_close());
        assert!(shows("close-no", cx));
        s.session.update(cx, |s, cx| s.answer_close(false, cx));
        assert!(!shows("close-no", cx));
        assert!(!close(cx));
        s.session.update(cx, |s, cx| s.answer_close(true, cx));
        cx.run_until_parked();
        assert!(!close(cx), "not before the run has ended");
        assert!(!closed.get());
        s.fake.run_jobs(cx);
        assert!(s.fake.was_stopped());
        assert!(closed.get());
        assert!(close(cx));
    }

    pub const SIZES: [(f32, f32); 5] = [
        (1360., 860.),
        (1000., 700.),
        (720., 480.),
        // The lowest and the narrowest with the summary beside the list.
        (1360., 720.),
        (1100., 720.),
    ];

    pub fn resize((width, height): (f32, f32), cx: &mut VisualTestContext) {
        cx.simulate_resize(gpui::size(px(width), px(height)));
        cx.run_until_parked();
    }

    pub fn place(what: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
        cx.run_until_parked();
        cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"))
    }

    /// Clicks twice at the same place, with everything done in between.
    pub fn double_click(at: Point<Pixels>, fake: &Fake, cx: &mut VisualTestContext) {
        clicks(at, &[1, 2], fake, cx);
    }

    /// The same with these numbers, by which Windows says that clicks belong
    /// together.
    fn clicks(at: Point<Pixels>, counts: &[usize], fake: &Fake, cx: &mut VisualTestContext) {
        for &click_count in counts {
            cx.simulate_event(MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            cx.simulate_event(MouseUpEvent {
                position: at,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            fake.run_jobs(cx);
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_double_click_on_review_does_not_clean(cx: &mut TestAppContext) {
        // One entry, and one of each way with the longest summary.
        let many = [
            NPM,
            CHROME,
            INSTALLERS,
            "windows.temp.user",
            "windows.component_store",
        ];
        let fake = c();
        fake.run_as(true, true);
        fake.set_settings(|| {
            let records = space_hunter_core::tunable::revert::RevertStore::default();
            crate::session::Settings::new(crate::session::testing::facts(), Ok(records))
        });
        let (s, cx) = stand(fake, &[NPM], cx);
        let view = s.shell.read_with(cx, |s, _| s.view().cloned().unwrap());
        for full in [false, true] {
            if full {
                s.session.update(cx, |session, cx| {
                    let choose = |b: &mut space_hunter_core::cleanup::Basket| {
                        for c in many {
                            b.set_finding(&Source::Category(c.into()), true);
                        }
                    };
                    session.choose(&s.scanned, choose, cx);
                });
                s.fake.run_jobs(cx);
            }
            for size in SIZES {
                resize(size, cx);
                for (from, button) in [
                    (Place::Cleanup, "review"),
                    (Place::Files, "plan-review"),
                    (Place::Overview, "plan-review"),
                ] {
                    view.update_in(cx, |v, window, cx| v.set_place(from, window, cx));
                    s.fake.run_jobs(cx);
                    let was = place(button, cx);
                    double_click(was.center(), &s.fake, cx);
                    let what = format!("{size:?}, {from:?}, {full}");
                    assert!(s.fake.runs().is_empty(), "{what}");
                    assert!(shows("run", cx), "it is closed again: {what}");
                    let run = place("run", cx);
                    assert!(!run.intersects(&was), "{what}: {run:?} {was:?}");
                    press("enter", &s.fake, cx);
                    assert!(s.fake.runs().is_empty(), "{what}");
                    if !shows("run", cx) {
                        // Enter pressed Cancel.
                        continue;
                    }
                    s.click("review-cancel", cx);
                    assert!(!shows("run", cx), "{what}");
                }
            }
        }
    }

    #[gpui::test]
    fn nothing_starts_where_cancel_was(cx: &mut TestAppContext) {
        const BUTTONS: [&str; 3] = ["report-close", "report-scan", "open-log"];
        fn failed(_: &space_hunter_core::cleanup::CleanupPlan) -> MadeReport {
            Err(CleanupError::Log(std::io::Error::other("read-only")))
        }
        fn partly(plan: &space_hunter_core::cleanup::CleanupPlan) -> MadeReport {
            let mut r = report_of(plan);
            r.cancelled = true;
            r.items[0].status = ItemStatus::Cancelled;
            // More to say than there is room for.
            r.items[1].unverified_recycle = 5;
            r.log_error = Some("disk full ".repeat(60));
            r.restart_needed = true;
            Ok(r)
        }
        fn fine(plan: &space_hunter_core::cleanup::CleanupPlan) -> MadeReport {
            Ok(report_of(plan))
        }
        let made: [(fn(&_) -> _, bool); 3] = [(fine, false), (partly, true), (failed, false)];
        for (report, has_problems) in made {
            for size in SIZES {
                let fake = c();
                fake.set_report(report);
                let (s, cx) = review(fake, &[NPM, CHROME], cx);
                resize(size, cx);
                let run = place("run", cx);
                s.start(cx);
                let stop = place("run-stop", cx);
                assert!(!stop.intersects(&run), "{size:?}: {stop:?} {run:?}");
                assert!(!cx.simulate_close());
                for answer in ["close-no", "close-yes"] {
                    let answer = place(answer, cx);
                    assert!(!answer.intersects(&stop), "{size:?}: {answer:?}");
                    assert!(!answer.intersects(&run), "{size:?}: {answer:?}");
                }
                s.session.update(cx, |s, cx| s.answer_close(false, cx));
                cx.run_until_parked();
                assert_eq!(place("run-stop", cx), stop);
                double_click(stop.center(), &s.fake, cx);
                assert!(s.fake.was_stopped());
                // The result is there, and nothing was pressed in it.
                for button in BUTTONS {
                    let Some(there) = cx.debug_bounds(button) else {
                        assert!(button != "report-close");
                        continue;
                    };
                    assert!(!there.intersects(&stop), "{size:?}: {button} {there:?}");
                    assert!(!there.intersects(&run), "{size:?}: {button} {there:?}");
                }
                let close = place("report-close", cx);
                assert!(close.bottom() <= px(size.1), "{size:?}: {close:?}");
                if has_problems {
                    let first = place("report-line-0", cx);
                    assert!(first.bottom() <= px(size.1), "{size:?}: {first:?}");
                }
                assert_eq!(s.fake.scanned().len(), 1);
                assert!(s.fake.logs().is_empty());
            }
        }
    }

    #[gpui::test]
    fn cancel_stays_where_it_is(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM, CHROME], cx);
        s.start(cx);
        for size in SIZES {
            resize(size, cx);
            let before = place("run-stop", cx);
            s.session.update(cx, |s, cx| s.stop_run(cx));
            assert_eq!(place("run-stop", cx), before, "{size:?}");
            assert!(shows("step-0", cx) && shows("step-1", cx), "{size:?}");
        }
    }

    #[gpui::test]
    fn what_has_to_be_solved_comes_first(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_bin(RecycleCapacity::Disabled);
        let (s, cx) = review(fake, &[NPM, INSTALLERS], cx);
        assert!(!s.can_run(cx));
        let mut top = |what: &'static str| place(what, cx).top();
        assert!(top("solve-first") < top("review-take-out-0"));
        assert!(top("review-take-out-0") < top("rest-of-plan"));
        assert!(top("rest-of-plan") < top("review-take-out-1"));
        assert!(!shows("confirm-first", cx));
    }

    /// Whatever is chosen, its buttons can be seen without scrolling.
    #[gpui::test]
    fn buttons_of_the_review_are_in_sight(cx: &mut TestAppContext) {
        let (s, cx) = review(c(), &[NPM, INSTALLERS, CHROME], cx);
        s.delete_installers(cx);
        for size in SIZES {
            resize(size, cx);
            for what in ["figure", "review-cancel", "run", "confirm-0"] {
                let there = place(what, cx);
                assert!(
                    there.bottom() <= px(size.1),
                    "{what} at {size:?}: {there:?}"
                );
            }
        }
    }

    const TEAMS: &str = "app.teams";
    const DISCORD: &str = "app.discord";
    const SLACK: &str = "app.slack";
    /// Teams has two of them.
    const PROGRAMS: [&str; 4] = ["ms-teams.exe", "teams.exe", "discord.exe", "slack.exe"];

    fn programs(root: &str) -> space_hunter_core::tree::Tree {
        const FILES: [(&str, u64); 6] = [
            (r"Users\me\AppData\Roaming\Microsoft\Teams\Cache\a", 10),
            (r"Users\me\AppData\Roaming\discord\Cache\a", 20),
            (r"Users\me\AppData\Roaming\discord\Code Cache\a", 5),
            (r"Users\me\AppData\Roaming\Slack\Cache\a", 30),
            (r"Users\me\AppData\Local\npm-cache\c", 20),
            (r"$Recycle.Bin\S-1-5-21-1\$RAB.iso", 40),
        ];
        crate::session::testing::tree_of_files(root, &FILES)
    }

    /// The review of what belongs to programs that run, and of two settings,
    /// one of which says a lot about what is lost.
    fn review_of_programs<'a>(
        categories: &[&str],
        size: (f32, f32),
        cx: &'a mut TestAppContext,
    ) -> (Stand, &'a mut VisualTestContext) {
        let fake = c();
        fake.set_tree(programs);
        fake.run_as(true, true);
        fake.set_running(&PROGRAMS);
        fake.set_settings(|| {
            let records = space_hunter_core::tunable::revert::RevertStore::default();
            crate::session::Settings::new(crate::session::testing::facts(), Ok(records))
        });
        let (s, cx) = stand_as_is(fake, categories, cx);
        s.session.update(cx, |session, cx| {
            let settings = |b: &mut space_hunter_core::cleanup::Basket| {
                b.set_tunable(&TunableId::Hibernation, Some(0));
                b.set_tunable(&TunableId::SystemRestore, Some(0));
            };
            session.choose(&s.scanned, settings, cx);
        });
        s.fake.run_jobs(cx);
        resize(size, cx);
        s.click("review", cx);
        (s, cx)
    }

    impl Stand {
        fn planned(&self, cx: &VisualTestContext) -> Arc<Planned> {
            self.session.read_with(cx, |s, _| match s.stage() {
                Some(Stage::Review(r)) => r.planned.clone().expect("no plan"),
                _ => panic!("no review"),
            })
        }

        /// Where a button is, after the list was scrolled to it.
        fn bring(&self, what: &str, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
            let list = place("review-list", cx);
            let there = find(what, cx)?;
            let down = (list.top() - there.top()).max(px(0.));
            let up = (there.bottom() - list.bottom()).max(px(0.)) - down;
            let view = self.shell.read_with(cx, |s, _| s.run.clone());
            view.update(cx, |v, cx| {
                let at = v.scroll.offset();
                v.scroll.set_offset(gpui::point(at.x, at.y - up));
                cx.notify();
            });
            cx.run_until_parked();
            let there = find(what, cx)?;
            assert!(
                list.contains(&there.center()),
                "{what}: {there:?} in {list:?}"
            );
            Some(there)
        }

        /// What the user agreed to of each entry: to clean it although its
        /// program runs, and what it loses.
        fn agreed(&self, cx: &VisualTestContext) -> Vec<(ChoiceId, bool, bool)> {
            let planned = self.planned(cx);
            let items = planned.built.plan.items().iter();
            let all = items.zip(&planned.built.items);
            all.map(|(i, id)| (id.clone(), i.acknowledged_running, i.confirmed))
                .collect()
        }
    }

    /// Every button that agrees, ticks or takes out, and the ones beside.
    fn buttons_of(i: usize) -> [String; 4] {
        [
            "review-check",
            "review-anyway",
            "confirm",
            "review-take-out",
        ]
        .map(|what| format!("{what}-{i}"))
    }

    fn find(what: &str, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
        cx.debug_bounds(Box::leak(what.to_string().into_boxed_str()))
    }

    #[gpui::test]
    fn one_click_agrees_for_one_entry(cx: &mut TestAppContext) {
        let three = SIZES.map(|size| (&[TEAMS, DISCORD, SLACK][..], size));
        let two = (&[DISCORD, SLACK][..], SIZES[0]);
        for (categories, size) in three.into_iter().chain([two]) {
            let (s, cx) = review_of_programs(categories, size, cx);
            assert_eq!(s.planned(cx).blocked().0, categories.len());
            // Two and three together, and two that are clicks of their own.
            let counts = [&[1, 2][..], &[1, 2, 3], &[1, 1]];
            for (i, counts) in counts.into_iter().enumerate().take(categories.len()) {
                let at = s.bring(&format!("review-anyway-{i}"), cx).unwrap();
                clicks(at.center(), counts, &s.fake, cx);
                let what = format!("{categories:?} {size:?} {counts:?}");
                let agreed = s.agreed(cx);
                assert_eq!(agreed.len(), categories.len() + 2, "{what}");
                for (k, (_, anyway, lost)) in agreed.into_iter().enumerate() {
                    assert_eq!(anyway, k <= i, "{what}: {k}");
                    assert!(!lost, "{what}: {k}");
                }
            }
        }
    }

    /// Meanwhile programs are closed, and rows go.
    #[gpui::test]
    fn no_click_is_for_another_entry(cx: &mut TestAppContext) {
        for size in [SIZES[0], SIZES[2]] {
            let (s, cx) = review_of_programs(&[TEAMS, DISCORD, SLACK, NPM], size, cx);
            for (running, i, button) in [
                (&PROGRAMS[..], 0, "review-check"),
                (&["slack.exe"], 1, "review-check"),
                (&["slack.exe"], 2, "review-anyway"),
                (&PROGRAMS, 4, "confirm"),
                (&PROGRAMS, 4, "review-take-out"),
                (&PROGRAMS, 1, "review-take-out"),
                (&PROGRAMS, 0, "review-take-out"),
            ] {
                let what = format!("{button}-{i}");
                let before = s.agreed(cx);
                s.fake.set_running(running);
                let at = s.bring(&what, cx).unwrap_or_else(|| panic!("no {what}"));
                clicks(at.center(), &[1, 2, 3], &s.fake, cx);
                let now = s.agreed(cx);
                assert_ne!(now == before, button != "review-check", "{what} {size:?}");
                for (k, was) in before.iter().enumerate() {
                    let is = now.iter().find(|n| n.0 == was.0);
                    assert!(k == i || is == Some(was), "{what} {size:?}: {is:?}");
                }
            }
        }
    }

    #[gpui::test]
    fn entries_keep_their_place(cx: &mut TestAppContext) {
        for size in SIZES {
            let (s, cx) = review_of_programs(&[TEAMS, DISCORD, SLACK, NPM], size, cx);
            // In the list, however far it is scrolled.
            let all = |cx: &mut VisualTestContext| -> Vec<_> {
                let view = s.shell.read_with(cx, |s, _| s.run.clone());
                let up = view.read_with(cx, |v, _| v.scroll.offset().y);
                let all = (0..6).flat_map(buttons_of);
                let at = |b: Bounds<Pixels>| (b.left(), b.top() - up, b.size);
                all.map(|b| (find(&b, cx).map(at), b)).collect()
            };
            let before = all(cx);
            for press in ["review-anyway-0", "review-check-1", "seen"] {
                if press != "review-anyway-0" {
                    s.fake.set_running(&[]);
                }
                if press != "seen" {
                    s.bring(press, cx);
                }
                s.click(press, cx);
                for ((was, button), (is, _)) in before.iter().zip(all(cx)) {
                    // Those of a solved entry are gone.
                    let same = is == *was || is.is_none();
                    assert!(same, "{size:?} {press}: {button} {was:?} {is:?}");
                }
                assert!(shows("review-solved-0", cx), "{size:?} {press}");
            }
        }
    }

    #[gpui::test]
    fn buttons_of_a_warning_are_inside_its_card(cx: &mut TestAppContext) {
        for size in SIZES {
            let (_s, cx) = review_of_programs(&[TEAMS, DISCORD], size, cx);
            for i in 0..2 {
                let card = find(&format!("review-item-{i}"), cx).expect("no card");
                for button in ["review-check", "review-anyway"] {
                    let button = find(&format!("{button}-{i}"), cx).expect("no button");
                    let inside = card.left() < button.left()
                        && button.right() < card.right()
                        && card.top() < button.top()
                        && button.bottom() < card.bottom();
                    assert!(inside, "{size:?}: {button:?} in {card:?}");
                }
            }
        }
    }

    /// Something can be worked out in the background while the review is
    /// open. The user looks at it before it can run, and no button moves
    /// under the mouse.
    #[gpui::test]
    fn a_plan_made_again_is_looked_at_first(cx: &mut TestAppContext) {
        for size in SIZES {
            let fake = c();
            fake.run_as(true, true);
            let (s, cx) = review(fake, &[NPM], cx);
            resize(size, cx);
            assert!(s.can_run(cx));
            let buttons = ["run", "review-cancel"];
            let before = buttons.map(|b| place(b, cx));
            // As when a search ends that finds more.
            s.session.update(cx, |session, cx| {
                let more = |b: &mut space_hunter_core::cleanup::Basket| {
                    for c in [
                        CHROME,
                        INSTALLERS,
                        "windows.temp.user",
                        "windows.component_store",
                    ] {
                        b.set_finding(&Source::Category(c.into()), true);
                    }
                };
                session.choose(&s.scanned, more, cx);
            });
            s.fake.run_jobs(cx);
            assert!(!s.can_run(cx), "{size:?}");
            assert_eq!(buttons.map(|b| place(b, cx)), before, "{size:?}");
            s.click("run", cx);
            assert!(s.fake.runs().is_empty());
            s.click("seen", cx);
            assert_eq!(buttons.map(|b| place(b, cx)), before, "{size:?}");
            assert!(s.can_run(cx), "{size:?}");
        }
    }

    #[gpui::test]
    fn what_goes_for_good_is_counted(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_tree(programs);
        let bin = "windows.recycle_bin";
        let (s, cx) = stand_as_is(fake, &[DISCORD, SLACK, bin], cx);
        s.click("review", cx);
        let deleted = "3 places  ·  55.0 MiB. This skips the Recycle Bin.";
        let emptied = "40.0 MiB. What is in the bin can't be brought back.";
        assert_eq!(
            for_good(&s.planned(cx)),
            [
                (strings::DELETED, deleted.to_string()),
                (strings::EMPTIES_BIN, emptied.to_string()),
            ]
        );
        for size in SIZES {
            resize(size, cx);
            let there = place("review-deleted", cx);
            assert!(there.bottom() < px(size.1), "{size:?}");
        }
        // It is there for the bin alone as well.
        s.click("review-take-out-0", cx);
        s.click("review-take-out-0", cx);
        assert_eq!(for_good(&s.planned(cx)).len(), 1);
        assert!(shows("review-deleted", cx));
    }

    #[gpui::test]
    fn all_warnings_of_the_result_can_be_read(cx: &mut TestAppContext) {
        fn warned(plan: &space_hunter_core::cleanup::CleanupPlan) -> MadeReport {
            let mut r = report_of(plan);
            r.items[0].unverified_recycle = 5 << 20;
            r.log_error = Some("The disk is full. ".repeat(20));
            Ok(r)
        }
        for size in SIZES {
            let fake = c();
            fake.set_report(warned);
            let (s, cx) = review(fake, &[INSTALLERS], cx);
            resize(size, cx);
            s.click("run", cx);
            let all = place("warnings", cx);
            let hidden = |cx: &mut VisualTestContext| {
                place("report-warning-1", cx).bottom() > all.bottom() + px(1.)
            };
            if hidden(cx) {
                // Close has the focus, and this comes before it.
                let view = s.shell.read_with(cx, |s, _| s.run.clone());
                let there = |cx: &mut VisualTestContext| {
                    view.update_in(cx, |v, window, _| v.warnings_focus.is_focused(window))
                };
                for _ in 0..3 {
                    if !there(cx) {
                        cx.update(|window, cx| window.focus_prev(cx));
                    }
                }
                assert!(there(cx), "{size:?}");
                cx.simulate_keystrokes("end");
                assert!(!hidden(cx), "{size:?}");
            }
            assert!(all.bottom() < px(size.1), "{size:?}");
        }
    }

    /// The second press is slow enough to be one of its own, so Windows says
    /// nothing about it.
    #[gpui::test]
    fn taking_out_is_for_one_entry(cx: &mut TestAppContext) {
        for size in SIZES {
            let (s, cx) = review_of_programs(&[TEAMS, DISCORD, SLACK, NPM], size, cx);
            let ids = s.planned(cx).built.items.clone();
            assert_eq!(ids.len(), 6);
            // One with a warning, one without, and one with a tick box.
            for (gone, taken) in [1, 3, 5].into_iter().enumerate() {
                let now = s.planned(cx);
                let i = now.item(&ids[taken]).unwrap().0;
                let what = format!("{size:?}: {taken}");
                let at = s.bring(&format!("review-take-out-{i}"), cx).unwrap();
                let rest: Vec<_> = (0..now.built.items.len()).filter(|k| *k != i).collect();
                let tops = |of: &[usize], cx: &mut VisualTestContext| -> Vec<_> {
                    let row = |k: &usize| find(&format!("review-item-{k}"), cx).unwrap();
                    of.iter().map(row).collect()
                };
                let before = tops(&rest, cx);
                for _ in 0..3 {
                    clicks(at.center(), &[1], &s.fake, cx);
                    assert_eq!(s.planned(cx).built.items.len(), 5 - gone, "{what}");
                }
                assert!(s.planned(cx).item(&ids[taken]).is_none(), "{what}");
                let left: Vec<_> = (0..rest.len()).collect();
                assert_eq!(tops(&left, cx), before, "{what}");
                let row = find(&format!("review-taken-out-{taken}"), cx);
                assert!(row.is_some(), "{what}");
            }
        }
    }

    #[gpui::test]
    fn a_key_takes_out_one_entry(cx: &mut TestAppContext) {
        let (s, cx) = review_of_programs(&[TEAMS, DISCORD, SLACK], SIZES[0], cx);
        let view = s.shell.read_with(cx, |s, _| s.run.clone());
        let second = s.planned(cx).built.items[1].clone();
        let focus = view.read_with(cx, |v, _| v.kept[&second].focus.clone());
        cx.update(|window, cx| focus.focus(window, cx));
        for key in ["space", "space", "enter"] {
            press(key, &s.fake, cx);
            assert_eq!(s.planned(cx).built.items.len(), 4, "{key}");
            // Tab goes on from there.
            assert!(cx.update(|window, _| focus.is_focused(window)), "{key}");
        }
        assert!(s.planned(cx).item(&second).is_none());
    }

    /// What was a part of it can now be an entry of its own.
    #[gpui::test]
    fn what_comes_in_is_below_the_others(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_tree(|root| {
            let files = [(r"stuff\mine\one", 50), (r"more\two", 60)];
            crate::session::testing::tree_of_files(root, &files)
        });
        fake.set_config(
            r"[[rule]]
            name = 'Mine'
            risk = 'review'
            paths = ['C:\stuff\mine']",
        );
        let (s, cx) = stand_as_is(fake, &[], cx);
        let tree = &s.scanned.result.tree;
        let picked = ["stuff", "more"].map(|folder| {
            let mut all = tree.children(tree.root());
            let named = |n: &_| display_name(tree.name_utf16(*n)) == folder;
            all.find(named).expect("no folder")
        });
        let mine = Source::CustomRule("Mine".into());
        s.session.update(cx, |session, cx| {
            session.choose(&s.scanned, |b| b.set_finding(&mine, true), cx);
            for node in picked {
                session.set_picked(&s.scanned, node, true, cx);
            }
        });
        s.fake.run_jobs(cx);
        s.click("review", cx);
        let [stuff, more] = picked.map(ChoiceId::Picked);
        let before = s.planned(cx);
        assert_eq!(before.built.items.len(), 2);
        let i = before.item(&stuff).expect("not in the plan").0;
        let at = find(&format!("review-take-out-{i}"), cx).unwrap();
        for _ in 0..3 {
            clicks(at.center(), &[1], &s.fake, cx);
        }
        let now = s.planned(cx);
        // It is the first one of the plan, but not of the list.
        assert_eq!(now.built.items, [ChoiceId::Finding(mine), more]);
        let mut top = |row| place(row, cx).top();
        assert!(top("review-item-1") < top("review-item-0"));
        assert!(!s.can_run(cx), "nobody has looked at it");
    }

    #[gpui::test]
    fn solved_is_said_only_if_all_is(cx: &mut TestAppContext) {
        let (s, cx) = review_of_programs(&[TEAMS, DISCORD, SLACK], SIZES[0], cx);
        s.session.update(cx, |session, cx| {
            let none = |b: &mut space_hunter_core::cleanup::Basket| {
                b.set_tunable(&TunableId::Hibernation, None);
                b.set_tunable(&TunableId::SystemRestore, None);
            };
            session.choose(&s.scanned, none, cx);
        });
        s.click("review-cancel", cx);
        s.fake.set_running(&["discord.exe"]);
        s.click("review", cx);
        let view = s.shell.read_with(cx, |s, _| s.run.clone());
        let says = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let review = s.session.read_with(cx, |s, _| match s.stage() {
                Some(Stage::Review(r)) => r.clone(),
                _ => panic!("no review"),
            });
            let planned = review.planned.clone().unwrap();
            view.read_with(cx, |v, cx| {
                let hint = v.why_off(&review, &planned, cx);
                (v.solve_heading(&planned), hint.unwrap_or_default())
            })
        };
        let (heading, hint) = says(cx);
        assert_eq!(heading, (strings::SOLVE_FIRST, 1));
        assert!(hint.starts_with("Discord"), "{hint}");
        // It is closed, but one below was started.
        s.fake.set_running(&["slack.exe"]);
        s.click("review-check-1", cx);
        let (heading, hint) = says(cx);
        assert_eq!(heading, (strings::SOLVE_BELOW, 1));
        assert!(hint.starts_with("Slack"), "{hint}");
        assert!(shows("review-check-2", cx));
        s.fake.set_running(&[]);
        s.click("review-check-2", cx);
        assert_eq!(says(cx).0, (strings::ALL_SOLVED, 1));
    }

    #[gpui::test]
    fn a_second_click_takes_a_confirmation_back(cx: &mut TestAppContext) {
        for size in [SIZES[0], SIZES[2]] {
            let (s, cx) = review_of_programs(&[NPM], size, cx);
            let lost = |cx: &VisualTestContext| -> Vec<_> {
                s.agreed(cx).into_iter().map(|a| a.2).collect()
            };
            let at = s.bring("confirm-1", cx).unwrap().center();
            clicks(at, &[1, 2], &s.fake, cx);
            assert_eq!(lost(cx), [false; 3], "{size:?}");
            clicks(at, &[1, 2, 3], &s.fake, cx);
            assert_eq!(lost(cx), [false, true, false], "{size:?}");
            clicks(at, &[1], &s.fake, cx);
            // Before the plan was made again.
            for click_count in [1, 2] {
                let (position, button) = (at, MouseButton::Left);
                cx.simulate_event(MouseDownEvent {
                    position,
                    button,
                    click_count,
                    ..Default::default()
                });
                cx.simulate_event(MouseUpEvent {
                    position,
                    button,
                    click_count,
                    ..Default::default()
                });
                assert!(!s.can_run(cx));
            }
            s.fake.run_jobs(cx);
            assert_eq!(lost(cx), [false; 3], "{size:?}");
            // The first of them was for something else.
            clicks(place("review-list", cx).origin, &[1], &s.fake, cx);
            clicks(at, &[2], &s.fake, cx);
            assert_eq!(lost(cx), [false; 3], "{size:?}");
        }
    }

    #[gpui::test]
    fn an_agreement_is_said_when_opened_again(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_tree(programs);
        fake.set_running(&["teams.exe"]);
        let (s, cx) = stand_as_is(fake, &[TEAMS], cx);
        s.click("review", cx);
        assert!(!shows("review-agreed-0", cx));
        s.click("review-anyway-0", cx);
        assert!(s.can_run(cx));
        s.click("review-cancel", cx);
        s.click("review", cx);
        assert!(s.can_run(cx));
        assert!(shows("review-agreed-0", cx));
        // The other program of the same entry was not agreed to.
        s.click("review-cancel", cx);
        s.fake.set_running(&["teams.exe", "ms-teams.exe"]);
        s.click("review", cx);
        assert!(!s.can_run(cx));
        assert_eq!(s.planned(cx).warnings(0).count(), 1);
        assert!(shows("review-agreed-0", cx));
        s.click("review-anyway-0", cx);
        assert!(s.can_run(cx) && s.fake.runs().is_empty());
    }
}

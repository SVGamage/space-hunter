//! A running cleanup, and what it did.

use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, FontWeight, Hsla, KeyDownEvent, Pixels, Role, ScrollHandle,
    ScrollStrategy, Stateful, Window, div, px, relative, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{
    CleanupReport, ItemReport, ItemStatus, PlanAction, PlanItem, Source,
};
use space_hunter_core::view::format::{count, display_name, size};

use super::cleanup::total_line;
use super::parts::{
    blue_card, button, card, figure_in, heading, on_blue_card, plain_scrollbar, quiet_on_blue_card,
    set_off, space_bar, subheading, tag, text,
};
use super::review::{RunView, SIDE, about_bytes, is_roomy, page, page_card, sign};
use super::ring::{ring, turning_ring};
use super::start::invitation_picture;
use super::theme::{
    BOX_CORNER, FIGURE, HEADLINE, LOW_FIGURE, NOTE, PART, SMALL, field_edge, on_blue, track,
};
use crate::session::{Closing, Outcome, Running};
use crate::strings;

/// A line of the report.
#[derive(Copy, Clone)]
enum Line {
    /// By its place in the plan.
    Item(usize),
    /// An entry that an item left in place.
    Skipped(usize, usize),
    /// How many more an item left, which the core only counted.
    More(usize, u64),
}

/// A row of the list on the page.
#[derive(Copy, Clone)]
enum Row {
    Line(Line),
    /// How many items have problems.
    Problems(usize),
    /// Shows or hides the rest.
    Fold(usize),
}

/// Whether the user should look at it: not all of it is cleaned as planned.
fn is_problem(item: &ItemReport) -> bool {
    item.status != ItemStatus::Done || item.skipped_count > 0 || item.unverified_recycle > 0
}

/// What went wrong comes first, and is never hidden.
fn rows(report: &CleanupReport, all: bool) -> Vec<Row> {
    let item = |line: &Line| match line {
        Line::Item(i) | Line::Skipped(i, _) | Line::More(i, _) => *i,
    };
    let is_bad = |line: &Line| is_problem(&report.items[item(line)]);
    let (bad, good): (Vec<Line>, Vec<Line>) = lines(report).into_iter().partition(is_bad);
    let problems = report.items.iter().filter(|i| is_problem(i)).count();
    let mut rows = Vec::new();
    if problems > 0 {
        rows.push(Row::Problems(problems));
        rows.extend(bad.into_iter().map(Row::Line));
    }
    if !good.is_empty() {
        rows.push(Row::Fold(good.len()));
        if all {
            rows.extend(good.into_iter().map(Row::Line));
        }
    }
    rows
}

/// In the order of the plan.
fn lines(report: &CleanupReport) -> Vec<Line> {
    let mut lines = Vec::new();
    for (i, item) in report.items.iter().enumerate() {
        lines.push(Line::Item(i));
        let kept = item.skipped.len();
        lines.extend((0..kept).map(|k| Line::Skipped(i, k)));
        let more = item.skipped_count.saturating_sub(kept as u64);
        if more > 0 {
            lines.push(Line::More(i, more));
        }
    }
    lines
}

/// What else there is to know about the result.
fn notes(report: &CleanupReport, old: bool, quiet: Hsla) -> Div {
    let restart = report.restart_needed;
    let restart = restart.then(|| text("needs-restart", strings::RESTART_WINDOWS));
    let old = old.then(|| text("old", strings::SCAN_IS_OLD).text_color(quiet));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(NOTE)
        // Beside the picture.
        .max_w(px(470.))
        .children(restart)
        .children(old)
}

/// Whether all went as planned and there is more free space now. What is in
/// the Recycle Bin is not free, and only what is free is good news.
fn went_well(report: &CleanupReport) -> bool {
    let as_planned = !report.cancelled && !report.items.iter().any(is_problem);
    as_planned && report.log_error.is_none() && report.freed_now > 0 && report.free_space_delta > 0
}

/// Whether the user can't stop it once it has begun.
fn is_unstoppable(item: &PlanItem) -> bool {
    matches!(item.action, PlanAction::ComponentStoreCleanup)
}

/// What a report says, all of it measured.
fn facts(report: &CleanupReport) -> [(&'static str, String); 3] {
    let delta = report.free_space_delta;
    let sign = if delta < 0 { "−" } else { "+" };
    [
        (strings::FREED, size(report.freed_now)),
        (strings::SENT_TO_BIN, size(report.sent_to_bin)),
        (
            strings::FREE_SPACE_CHANGE,
            format!("{sign}{}", size(delta.unsigned_abs())),
        ),
    ]
}

/// The used part of the bar, what the cleanup added to the free one, and
/// what was free before, each as a share of 0 to 1. `None` if nothing was
/// added.
fn shares((before, after): (u64, u64), total: u64) -> Option<[f32; 3]> {
    if after <= before || after > total {
        return None;
    }
    let share = |bytes: u64| bytes as f32 / total as f32;
    Some([share(total - after), share(after - before), share(before)])
}

/// Free space before and after, in the words for each.
pub(super) fn free_space(
    free: (u64, u64),
    total: Option<u64>,
    (before, after): (&'static str, &'static str),
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let shares = total.and_then(|total| shares(free, total));
    let bar = shares.map(|shares| {
        let colours = [theme.progress_bar, theme.success, track(cx)];
        let parts = shares.into_iter().zip(colours);
        let parts = parts.map(|(share, colour)| {
            let part = div().size_full().bg(colour).into_any_element();
            (share, part)
        });
        space_bar(px(14.), parts.collect(), cx).debug_selector(|| "report-bar".into())
    });
    let lines = [(before, free.0), (after, free.1)];
    let lines = lines.map(|(what, bytes)| total_line(what, size(bytes), theme.muted_foreground));
    let lines = div().flex().flex_col().gap_1().children(lines);
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        .children(bar)
        .child(lines)
}

/// What needs a warning at the top.
fn warnings(report: &CleanupReport) -> Vec<String> {
    let unverified: u64 = report.items.iter().map(|i| i.unverified_recycle).sum();
    let mut lines = Vec::new();
    if unverified > 0 {
        lines.push(strings::unverified(&size(unverified)));
    }
    if let Some(why) = &report.log_error {
        lines.push(strings::log_broke(why));
    }
    lines
}

/// The two lines about one row of the report.
fn describe(report: &CleanupReport, plan: &[PlanItem], line: Line) -> (String, String) {
    match line {
        Line::Item(i) => {
            let r = &report.items[i];
            let name = plan.get(i).map_or("", |p| &p.name);
            let mut about = vec![strings::item_status(&r.status)];
            if r.freed_now > 0 {
                about.push(strings::freed(&size(r.freed_now)));
            }
            if r.sent_to_bin > 0 {
                about.push(strings::sent_to_bin(&size(r.sent_to_bin)));
            }
            if r.skipped_count > 0 {
                about.push(strings::skipped(&count(r.skipped_count)));
            }
            (name.to_string(), about.join("  ·  "))
        }
        Line::Skipped(i, k) => {
            let s = &report.items[i].skipped[k];
            (display_name(&s.path), strings::skip_reason(&s.reason))
        }
        Line::More(_, n) => (strings::more_skipped(&count(n)), strings::TOO_MANY.into()),
    }
}

/// The ring of a run: how large, and how thick.
const RING: (Pixels, Pixels) = (px(260.), px(26.));
const LOW_RING: (Pixels, Pixels) = (px(128.), px(14.));
/// Of the step that runs, in the list.
const STEP_RING: (Pixels, Pixels) = (px(18.), px(4.));
/// The card with the free space, where there is little room.
const LOW_SIDE: Pixels = px(260.);
/// How high the warnings above the figure get. Two usual ones have room in the
/// first of these.
const WARNINGS: Pixels = px(160.);
const LOW_WARNINGS: Pixels = px(60.);
/// How far a key moves what scrolls.
const LINE: Pixels = px(20.);
const STEP_ROW: Pixels = px(40.);
const REPORT_ROW: Pixels = px(48.);
/// The picture on the blue card needs a window this wide.
const PICTURE_FROM: Pixels = px(1300.);

impl RunView {
    pub(super) fn running(
        &self,
        r: &Running,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let roomy = is_roomy(window);
        let question = self.closing(r, cx);
        let title = heading(strings::CLEANING);
        let progress = self.progress(r, roomy, cx);
        let steps = self.steps(r, cx);
        let page = page(window).children(question);
        if !roomy {
            let all = page_card(cx)
                .flex_1()
                .min_h_0()
                .child(title.text_size(HEADLINE))
                .child(progress)
                .child(steps);
            return page.child(all).into_any_element();
        }
        let main = page_card(cx)
            .flex_1()
            .min_w_0()
            .h_full()
            .p_5()
            .child(title)
            .child(progress);
        let side = page_card(cx).flex_none().w(SIDE).h_full().p_5();
        let row = div().flex_1().min_h_0().flex().gap_3();
        page.child(row.child(main).child(side.child(steps)))
            .into_any_element()
    }

    /// The question before the window closes, or that it will.
    fn closing(&self, r: &Running, cx: &mut Context<Self>) -> Option<Div> {
        let notice = page_card(cx).flex_none();
        let answer = |yes| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                this.session.update(cx, |s, cx| s.answer_close(yes, cx));
            })
        };
        match r.closing {
            Closing::No => None,
            Closing::Asked => {
                let (no, yes) = (answer(false), answer(true));
                let mut question = strings::CLOSE_QUESTION.to_string();
                // Any that is still to come may be the one running soon.
                if r.planned.built.plan.items().iter().any(is_unstoppable) {
                    question = format!("{question} {}", strings::CLOSE_WAITS_FOR_WINDOWS);
                }
                let no = button("close-no", strings::GO_ON).on_click(no);
                let yes = button("close-yes", strings::STOP_AND_CLOSE).on_click(yes);
                Some(
                    notice
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(sign(cx.theme().warning))
                        .child(text("close-question", question).flex_1().min_w_0())
                        .child(no.flex_none())
                        .child(yes.flex_none()),
                )
            }
            Closing::Agreed => Some(notice.child(text("closing", strings::CLOSES_SOON))),
        }
    }

    /// How far it is, and the way to stop it. Lines that come and go have
    /// their room from the start, so that Cancel stays where it is.
    fn progress(&self, r: &Running, roomy: bool, cx: &mut Context<Self>) -> Div {
        let items = r.planned.built.plan.items();
        let at = r.progress.item.load(Relaxed);
        let item = items.get(at);
        let theme = cx.theme();
        let (muted, colour) = (theme.muted_foreground, theme.progress_bar);
        let name = item.map_or("", |i| &i.name);
        let files = count(r.progress.files.load(Relaxed));
        let freed = r.progress.bytes.load(Relaxed);
        let elapsed = r.started.elapsed().as_secs();
        let copies = item.is_some_and(|i| i.source == Source::Duplicates);
        let compared = copies.then(|| {
            let compared = size(r.progress.compared.load(Relaxed));
            text("compared", strings::comparing(&compared))
        });
        let stop = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.stop_run(cx));
        });
        let stop = self
            .harmless_button("run-stop", strings::CANCEL)
            .on_click(stop);
        let unstoppable = item.is_some_and(is_unstoppable);
        let hint = match (r.is_stopping(), unstoppable) {
            (_, true) => Some(strings::CANT_STOP_THIS),
            (true, false) => Some(strings::STOPPING),
            (false, false) => None,
        };
        let of = items.len().max(1);
        let step = strings::step((at + 1).min(of), of);
        let summary = &r.planned.summary;
        let (number, unit) = strings::short_size(freed);
        // Without all sizes nobody knows how much it will be, and the small
        // ring has no room for it.
        let below = if roomy && summary.unknown == 0 && summary.freed_now > 0 {
            strings::unit_of_about(&unit, &size(summary.freed_now))
        } else {
            unit
        };
        let (figure, small) = if roomy {
            (FIGURE, NOTE)
        } else {
            (LOW_FIGURE, SMALL)
        };
        let middle = div()
            .id("freed-so-far")
            .debug_selector(|| "freed-so-far".into())
            .role(Role::Label)
            .aria_value(strings::say(strings::FREED_SO_FAR, &size(freed)))
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .text_size(small)
            .text_color(muted)
            // In the small ring its name would not fit. The line beside it
            // says it.
            .when(roomy, |middle| middle.child(strings::FREED_SO_FAR))
            .child(
                div()
                    .text_size(figure)
                    .line_height(relative(1.15))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(number),
            )
            .child(below);
        let (across, thick) = if roomy { RING } else { LOW_RING };
        // A single step says nothing about how far it is.
        let ring = if of == 1 {
            turning_ring(across, thick, colour, track(cx), cx)
        } else {
            let share = at as f32 / of as f32;
            ring(
                across,
                thick,
                vec![(share, colour.into())],
                track(cx),
                None,
                cx,
            )
        };
        let line = || div().min_h(px(24.)).text_color(muted);
        // A long path takes two lines, and all of them have room for that.
        let now = text("now", strings::cleaning_item(name))
            .w_full()
            .h(px(44.))
            .line_height(px(22.))
            .line_clamp(2)
            .text_ellipsis()
            .text_size(PART)
            .font_weight(FontWeight::SEMIBOLD);
        let done = strings::run_progress(&files, &size(freed), elapsed);
        let says = div()
            .min_w_0()
            .flex()
            .flex_col()
            .child(now)
            .child(text("step", step).text_color(muted))
            .child(line().child(text("done", done)))
            .child(line().children(compared));
        let hint = line().children(hint.map(|h| text("hint", h)));
        let progress = div().flex();
        if roomy {
            progress
                .flex_1()
                .min_h_0()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(ring.child(middle))
                .child(says.w_full().text_center())
                .child(stop)
                .child(hint)
        } else {
            let stop = div().flex().items_center().gap_3().child(stop);
            progress
                .flex_none()
                .items_center()
                .gap_4()
                .child(ring.child(middle))
                .child(says.flex_1().child(stop.child(hint.flex_1().min_w_0())))
        }
    }

    /// All steps, with the one that runs in sight.
    fn steps(&self, r: &Running, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let planned = r.planned.clone();
        let at = r.progress.item.load(Relaxed);
        if self.step.replace(at) != at {
            self.steps.scroll_to_item(at, ScrollStrategy::Center);
        }
        let len = planned.built.plan.items().len();
        let list = uniform_list("steps", len, move |range, _, cx| {
            let items = planned.built.plan.items();
            range
                .map(|i| step_row(&items[i], i, at, cx))
                .collect::<Vec<_>>()
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(subheading("steps-title", strings::STEPS))
            .child(
                text("about-steps", strings::ABOUT_STEPS)
                    .text_size(SMALL)
                    .text_color(muted),
            )
            .child(list.track_scroll(&self.steps).flex_1().min_h_0())
    }

    pub(super) fn report(
        &self,
        outcome: &Outcome,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let roomy = is_roomy(window);
        let good = outcome.result.as_ref().is_ok_and(|r| went_well(r));
        let danger = cx.theme().danger;
        let ink = if good { on_blue(cx) } else { danger };
        let notice = self
            .notice
            .clone()
            .map(|n| text("notice", n).text_color(ink));
        let buttons = self.report_buttons(outcome, good && roomy, cx);
        let report = match &outcome.result {
            Ok(report) => report,
            Err(why) => {
                let title = div().flex().items_center().gap_2().child(sign(danger));
                let card = page_card(cx)
                    .py_4()
                    .when(!roomy, |card| card.flex_1())
                    .child(title.child(heading(strings::NOT_CLEANED)))
                    .child(text("run-failed", why.clone()).text_color(danger))
                    .when(!roomy, |card| card.child(div().flex_1()))
                    .child(buttons.when(!roomy, |buttons| buttons.justify_end()));
                return page(window).child(card).into_any_element();
            }
        };
        let old = self.session.read(cx).is_out_of_date(&outcome.root);
        let picture = good && window.viewport_size().width >= PICTURE_FROM;
        let result = self.result(report, old, (good, picture), roomy, cx);
        let space = self.space(report, &outcome.root, cx);
        let rows = Rc::new(rows(report, self.all_shown));
        // With nothing but the button that shows the rest it would be a large
        // empty card.
        let short = rows.len() == 1;
        let list = self.report_list(rows, outcome, report, cx);
        let list = page_card(cx).child(if short {
            div().flex().flex_col().h(REPORT_ROW).child(list)
        } else {
            div().flex().flex_col().flex_1().min_h_0().child(list)
        });
        let list = list.min_h_0().when(!short, |list| list.flex_1());
        if roomy {
            let result = result.flex_1().min_w_0().children(notice).child(buttons);
            let space = page_card(cx).flex_none().w(SIDE).p_5().child(space);
            let above = div().flex_none().flex().gap_3().child(result).child(space);
            return page(window).child(above).child(list).into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        // The buttons are to the right: at the left was "Clean now".
        let list = list
            .children(notice.map(|n| n.text_color(danger)))
            .child(buttons.flex_none().justify_end());
        let space = page_card(cx)
            .flex_none()
            .w(LOW_SIDE)
            .child(space.child(notes(report, old, muted)).text_size(SMALL));
        let above = div().flex_none().flex().gap_2();
        let above = above.child(result.flex_1().min_w_0()).child(space);
        page(window).child(above).child(list).into_any_element()
    }

    /// The first of them does no harm and has the focus.
    fn report_buttons(&self, outcome: &Outcome, blue: bool, cx: &mut Context<Self>) -> Div {
        let quiet = |button: Button, cx: &App| match blue {
            true => quiet_on_blue_card(button, cx),
            false => button,
        };
        let close = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.leave_stage(cx));
        });
        let close = self
            .harmless_button("report-close", strings::CLOSE)
            .on_click(close);
        let mut buttons = div().flex().gap_3().child(quiet(close, cx));
        if self.session.read(cx).is_out_of_date(&outcome.root) {
            let root = outcome.root.clone();
            let again = cx.listener(move |this, _, _, cx| {
                this.session.update(cx, |s, cx| {
                    s.leave_stage(cx);
                    s.scan(&root, cx);
                });
            });
            let again = button("report-scan", strings::SCAN_AGAIN).on_click(again);
            buttons = buttons.child(match blue {
                true => on_blue_card(again, cx),
                false => again.primary(),
            });
        }
        let Ok(report) = &outcome.result else {
            return buttons;
        };
        let log = report.log_path.clone();
        let open_text = cx.listener(move |this, _, _, cx| {
            this.notice = None;
            let view = cx.weak_entity();
            let done = move |result: std::io::Result<()>, cx: &mut App| {
                if let Err(e) = result {
                    // It fails when the window is gone.
                    let _ = view.update(cx, |v, cx| {
                        v.notice = Some(strings::log_failed(&e).into());
                        cx.notify();
                    });
                }
            };
            this.session.update(cx, |s, cx| s.open_text(&log, done, cx));
        });
        let open = button("open-log", strings::OPEN_LOG).on_click(open_text);
        buttons.child(quiet(open, cx))
    }

    /// How it ended, and what is free now because of it. It is blue only if
    /// all went well, and else says first what did not.
    fn result(
        &self,
        report: &CleanupReport,
        old: bool,
        (good, has_picture): (bool, bool),
        roomy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (muted, danger, warning) = (theme.muted_foreground, theme.danger, theme.warning);
        let quiet = if good { on_blue(cx) } else { muted };
        let title = if report.cancelled {
            strings::CLEANUP_CANCELLED
        } else {
            strings::CLEANUP_DONE
        };
        let warnings = warnings(report);
        let problems = report.items.iter().filter(|i| is_problem(i)).count();
        let has_warnings = !warnings.is_empty();
        let bad = report.cancelled || problems > 0 || has_warnings;
        let icon = if good {
            Some(Icon::new(IconName::CircleCheck).flex_none())
        } else {
            bad.then(|| sign(warning))
        };
        let problems = (problems > 0).then(|| {
            let says = strings::with_number(strings::NOT_ALL_DONE, problems);
            tag(cx).text_color(warning).child(says)
        });
        let title = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(icon)
            .child(heading(title).text_size(HEADLINE))
            .children(problems);
        let warning_lines = warnings.into_iter().enumerate().map(|(i, w)| {
            let says = text(("report-warning", i), w).text_color(danger);
            set_off(danger, cx)
                .debug_selector(move || format!("report-warning-{i}"))
                .when(!roomy, |warning| warning.py_1().text_size(NOTE))
                .child(says)
        });
        let warnings = has_warnings.then(|| warning_lines.collect::<Vec<_>>());
        let warnings = warnings.map(|lines| self.warnings(lines, roomy, cx));
        let size = if roomy { FIGURE } else { LOW_FIGURE };
        let [(what, freed), ..] = facts(report);
        let figure = figure_in(size, what, freed, quiet).line_height(relative(1.2));
        let picture = |card: Div| {
            let picture = invitation_picture(cx).filter(|_| has_picture && roomy);
            card.relative().overflow_hidden().children(picture)
        };
        let back = if good { blue_card(cx) } else { card(cx) };
        back.map(picture)
            .flex()
            .flex_col()
            .map(|card| match roomy {
                true => card.gap_3().p_5(),
                false => card.gap_1().px_4().py_2(),
            })
            .child(title)
            .children(warnings)
            .child(figure)
            .when(roomy, |card| card.child(notes(report, old, quiet)))
            .when(roomy, |card| card.child(div().flex_1()))
    }

    /// Long ones scroll, or no room would be left for the list. The keyboard
    /// gets there too.
    fn warnings(&self, lines: Vec<Div>, roomy: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let scroll = &self.warnings_scroll;
        let list = div()
            .id("warning-lines")
            .flex()
            .flex_col()
            .gap_2()
            .max_h(if roomy { WARNINGS } else { LOW_WARNINGS })
            .overflow_y_scroll()
            .track_scroll(scroll)
            // For the scrollbar.
            .pr_4()
            .children(lines.into_iter().map(|line| line.flex_none()));
        let ring = cx.theme().ring;
        div()
            .id("warnings")
            .debug_selector(|| "warnings".into())
            .flex_none()
            .relative()
            .role(Role::Group)
            .aria_label(strings::NOT_ALL_DONE)
            .track_focus(&self.warnings_focus)
            .on_key_down(cx.listener(|this, key, _, cx| scroll_by(key, &this.warnings_scroll, cx)))
            // An edge at all times, or the lines would move with the focus.
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(BOX_CORNER)
            .focus_visible(move |s| s.border_color(ring))
            .child(list)
            .child(plain_scrollbar(scroll))
    }

    /// What else was measured. What is in the Recycle Bin is not free.
    fn space(&self, report: &CleanupReport, root: &str, cx: &App) -> Div {
        let theme = cx.theme();
        let total = self.session.read(cx).volume(root).map(|v| v.total_bytes);
        let words = (strings::FREE_BEFORE, strings::FREE_AFTERWARDS);
        let space = report
            .free_space
            .map(|free| free_space(free, total, words, cx));
        let [_, others @ ..] = facts(report);
        let others = others.map(|(what, value)| total_line(what, value, theme.muted_foreground));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(others)
            .children(space)
    }

    fn report_list(
        &self,
        rows: Rc<Vec<Row>>,
        outcome: &Outcome,
        report: &Arc<CleanupReport>,
        cx: &mut Context<Self>,
    ) -> gpui::UniformList {
        let (report, planned) = (Arc::clone(report), outcome.planned.clone());
        let (view, all_shown) = (cx.weak_entity(), self.all_shown);
        let list = uniform_list("report-lines", rows.len(), move |range, _, cx| {
            let muted = cx.theme().muted_foreground;
            let plan = planned.built.plan.items();
            let row = |i: usize| {
                let place = div().w_full().h(REPORT_ROW);
                let line = match rows[i] {
                    Row::Line(line) => line,
                    Row::Problems(n) => {
                        let title = strings::with_number(strings::NOT_ALL_DONE, n);
                        let title = text("problems", title)
                            .role(gpui::Role::Heading)
                            .text_size(PART)
                            .font_weight(gpui::FontWeight::SEMIBOLD);
                        return place.flex().items_center().child(title);
                    }
                    Row::Fold(n) => {
                        let (icon, what) = if all_shown {
                            (IconName::ChevronDown, strings::HIDE_CLEANED)
                        } else {
                            (IconName::ChevronRight, strings::SHOW_CLEANED)
                        };
                        let view = view.clone();
                        let fold = Button::new("report-all")
                            .debug_selector(|| "report-all".into())
                            .ghost()
                            .icon(icon)
                            .label(strings::with_number(what, n))
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    v.all_shown = !v.all_shown;
                                    cx.notify();
                                });
                            });
                        return place.flex().items_center().child(fold);
                    }
                };
                let (first, second) = describe(&report, plan, line);
                let (indent, bad) = match line {
                    Line::Item(i) => (0., is_problem(&report.items[i])),
                    Line::Skipped(..) | Line::More(..) => (24., false),
                };
                let icon = if bad {
                    Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning)
                } else {
                    Icon::new(IconName::Check).text_color(cx.theme().success)
                };
                let is_item = matches!(line, Line::Item(_));
                let words = div()
                    .flex_1()
                    .min_w_0()
                    .child(text(("report-name", i), first).truncate())
                    .child(
                        text(("report-about", i), second)
                            .truncate()
                            .text_size(SMALL)
                            .text_color(muted),
                    );
                place
                    .debug_selector(move || match line {
                        Line::Item(i) => format!("report-line-{i}"),
                        Line::Skipped(..) | Line::More(..) => "report-skipped".into(),
                    })
                    .pl(px(indent))
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(is_item, |line| line.child(icon.small().flex_none()))
                    .child(words)
            };
            range.map(row).collect::<Vec<_>>()
        });
        list.flex_1().min_h_0()
    }
}

/// Moves a part of a page by the keyboard.
pub(super) fn scroll_by(key: &KeyDownEvent, scroll: &ScrollHandle, cx: &mut Context<RunView>) {
    let (mut at, end) = (scroll.offset(), scroll.max_offset().y);
    let page = scroll.bounds().size.height - LINE;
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

/// A step: whether it is over, runs or is still to come, and what it takes
/// by estimate. How it went is not known before the end.
fn step_row(item: &PlanItem, i: usize, at: usize, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (muted, blue) = (theme.muted_foreground, theme.progress_bar);
    let (across, thick) = STEP_RING;
    let is_now = i == at;
    let (state, icon) = match i.cmp(&at) {
        Ordering::Less => {
            let tick = Icon::new(IconName::Check).small().text_color(muted);
            (strings::STEP_ENDED, div().child(tick))
        }
        Ordering::Equal => {
            let ring = turning_ring(across, thick, blue, track(cx), cx);
            (strings::STEP_NOW, div().child(ring))
        }
        Ordering::Greater => {
            let empty = div().size(px(16.)).rounded(px(8.)).border_1();
            (
                strings::STEP_WAITS,
                div().child(empty.border_color(field_edge(cx))),
            )
        }
    };
    let bytes = about_bytes(item);
    div()
        .id(("step", i))
        .debug_selector(move || format!("step-{i}"))
        .role(Role::Label)
        .aria_value(format!("{}, {state}, {bytes}", item.name))
        .w_full()
        .h(STEP_ROW)
        .pr_4()
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(theme.border)
        .child(icon.w(across).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(is_now, |name| name.font_weight(FontWeight::SEMIBOLD))
                .when(i > at, |name| name.text_color(muted))
                .child(item.name.clone()),
        )
        .child(
            div()
                .flex_none()
                .text_size(NOTE)
                .text_color(muted)
                .child(bytes),
        )
}

/// Every text of the report page, for tests, with the items in the order of
/// the plan.
#[cfg(test)]
pub(super) fn report_text(outcome: &Outcome) -> Vec<String> {
    let report = match &outcome.result {
        Ok(report) => report,
        Err(why) => return vec![why.clone()],
    };
    let plan = outcome.planned.built.plan.items();
    let facts = facts(report).into_iter();
    let facts = facts.map(|(what, value)| format!("{what}: {value}"));
    let rows = lines(report).into_iter().map(|l| {
        let (a, b) = describe(report, plan, l);
        format!("{a} | {b}")
    });
    warnings(report)
        .into_iter()
        .chain(facts)
        .chain(rows)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_bar_uses_measured_values() {
        assert_eq!(shares((10, 30), 100), Some([0.7, 0.2, 0.1]));
        // Something else wrote more than the cleanup freed.
        assert_eq!(shares((30, 10), 100), None);
        assert_eq!(shares((10, 10), 100), None);
        assert_eq!(shares((10, 30), 0), None);
    }

    fn report() -> CleanupReport {
        let item = ItemReport {
            item: 0,
            status: ItemStatus::Done,
            freed_now: 5,
            sent_to_bin: 0,
            unverified_recycle: 0,
            files: 1,
            skipped: Vec::new(),
            skipped_count: 0,
            restart_needed: false,
        };
        CleanupReport {
            items: vec![item],
            freed_now: 5,
            sent_to_bin: 0,
            free_space_delta: 5,
            free_space: None,
            cancelled: false,
            restart_needed: false,
            elapsed: Default::default(),
            log_path: Default::default(),
            log_error: None,
        }
    }

    #[test]
    fn only_a_clean_success_is_good_news() {
        assert!(went_well(&report()));
        let bad: [fn(&mut CleanupReport); 9] = [
            |r| r.cancelled = true,
            |r| r.log_error = Some("disk full".into()),
            |r| r.items[0].status = ItemStatus::Failed("no".into()),
            |r| r.items[0].skipped_count = 1,
            |r| r.items[0].unverified_recycle = 1,
            |r| r.freed_now = 0,
            // Something else took more than was freed.
            |r| r.free_space_delta = 0,
            |r| r.free_space_delta = -5,
            // All of it is in the Recycle Bin, and still takes its space.
            |r| (r.freed_now, r.sent_to_bin) = (0, 5),
        ];
        for (i, change) in bad.into_iter().enumerate() {
            let mut r = report();
            change(&mut r);
            assert!(!went_well(&r), "{i}");
        }
    }
}

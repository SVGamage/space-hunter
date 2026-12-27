//! A running cleanup, and what it did.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, div, px, uniform_list};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{
    CleanupReport, ItemReport, ItemStatus, PlanAction, PlanItem, Source,
};
use space_hunter_core::view::format::{count, display_name, size};

use super::cleanup::total_line;
use super::parts::{Fill, button, figure, heading, meter, space_bar, text};
use super::review::{RunView, page};
use super::theme::{PART, SMALL, track};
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

/// Whether the user can't stop it once it has begun.
fn is_unstoppable(item: &PlanItem) -> bool {
    matches!(item.action, PlanAction::ComponentStoreCleanup)
}

/// What a report says, all of it measured.
fn facts(report: &CleanupReport) -> Vec<(&'static str, String)> {
    let delta = report.free_space_delta;
    let sign = if delta < 0 { "−" } else { "+" };
    vec![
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

/// Free space before and after, as Windows said it.
fn free_space(free: (u64, u64), total: Option<u64>, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let shares = total.and_then(|total| shares(free, total));
    let bar = shares.map(|shares| {
        let colours = [theme.muted_foreground, theme.success, track(cx)];
        let parts = shares.into_iter().zip(colours);
        let parts = parts.map(|(share, colour)| {
            let part = div().size_full().bg(colour).into_any_element();
            (share, part)
        });
        space_bar(px(10.), parts.collect(), cx).debug_selector(|| "report-bar".into())
    });
    let lines = [
        (strings::FREE_BEFORE, free.0),
        (strings::FREE_AFTERWARDS, free.1),
    ];
    let lines = lines
        .map(|(what, bytes)| total_line(what, size(bytes), theme.muted_foreground).justify_start());
    let lines = div().flex().flex_wrap().gap_x_6().children(lines);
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

impl RunView {
    pub(super) fn running(&self, r: &Running, cx: &mut Context<Self>) -> AnyElement {
        let items = r.planned.built.plan.items();
        let at = r.progress.item.load(Relaxed);
        let item = items.get(at);
        let muted = cx.theme().muted_foreground;
        let name = item.map_or("", |i| &i.name);
        let files = count(r.progress.files.load(Relaxed));
        let bytes = size(r.progress.bytes.load(Relaxed));
        let elapsed = r.started.elapsed().as_secs();
        let copies = item.is_some_and(|i| i.source == Source::Duplicates);
        let compared = copies.then(|| {
            let compared = size(r.progress.compared.load(Relaxed));
            text("compared", strings::comparing(&compared)).text_color(muted)
        });
        let stop = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.stop_run(cx));
        });
        let unstoppable = item.is_some_and(is_unstoppable);
        let hint = match (r.is_stopping(), unstoppable) {
            (_, true) => Some(strings::CANT_STOP_THIS),
            (true, false) => Some(strings::STOPPING),
            (false, false) => None,
        };
        let mut page = page().child(heading(strings::CLEANING));
        match r.closing {
            Closing::No => {}
            Closing::Asked => {
                let answer = |yes| {
                    cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                        this.session.update(cx, |s, cx| s.answer_close(yes, cx));
                    })
                };
                let (no, yes) = (answer(false), answer(true));
                let mut question = strings::CLOSE_QUESTION.to_string();
                // Any that is still to come may be the one running soon.
                if items.iter().any(is_unstoppable) {
                    question = format!("{question} {}", strings::CLOSE_WAITS_FOR_WINDOWS);
                }
                page = page.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .p_3()
                        .bg(cx.theme().muted)
                        .child(text("close-question", question).flex_1())
                        .child(button("close-no", strings::GO_ON).on_click(no))
                        .child(button("close-yes", strings::STOP_AND_CLOSE).on_click(yes)),
                );
            }
            Closing::Agreed => {
                page = page.child(text("closing", strings::CLOSES_SOON));
            }
        }
        let of = items.len().max(1);
        let step = strings::step((at + 1).min(of), of);
        page.child(meter(at as f32 / of as f32, Fill::Normal, cx))
            .child(text("step", step).text_color(muted))
            .child(text("now", strings::cleaning_item(name)))
            .children(compared)
            .child(text("done", strings::run_progress(&files, &bytes, elapsed)).text_color(muted))
            .children(hint.map(|h| text("hint", h).text_color(muted)))
            .child(
                div().flex().child(
                    self.harmless_button("run-stop", strings::CANCEL)
                        .on_click(stop),
                ),
            )
            .into_any_element()
    }

    pub(super) fn report(&self, outcome: &Outcome, cx: &mut Context<Self>) -> AnyElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let close = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.leave_stage(cx));
        });
        let close = self
            .harmless_button("report-close", strings::CLOSE)
            .on_click(close);
        let mut buttons = div().flex().gap_3().child(close);
        let old = self.session.read(cx).is_out_of_date(&outcome.root);
        if old {
            let root = outcome.root.clone();
            let again = cx.listener(move |this, _, _, cx| {
                this.session.update(cx, |s, cx| {
                    s.leave_stage(cx);
                    s.scan(&root, cx);
                });
            });
            buttons = buttons.child(
                button("report-scan", strings::SCAN_AGAIN)
                    .primary()
                    .on_click(again),
            );
        }
        let notice = self.notice.clone();
        let notice = notice.map(|n| text("notice", n).text_color(danger));
        let report = match &outcome.result {
            Ok(report) => report,
            Err(why) => {
                return page()
                    .child(heading(strings::NOT_CLEANED))
                    .child(text("run-failed", why.clone()).text_color(danger))
                    .child(buttons)
                    .into_any_element();
            }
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
        buttons = buttons.child(button("open-log", strings::OPEN_LOG).on_click(open_text));
        let title = if report.cancelled {
            strings::CLEANUP_CANCELLED
        } else {
            strings::CLEANUP_DONE
        };
        let warnings = warnings(report).into_iter().enumerate();
        let warnings = warnings.map(|(i, w)| {
            text(("report-warning", i), w)
                .debug_selector(move || format!("report-warning-{i}"))
                .text_color(danger)
        });
        let mut facts = facts(report).into_iter();
        let freed = facts.next();
        let freed = freed.map(|(what, value)| figure(what, value, cx));
        let facts = facts.map(|(what, value)| {
            div()
                .id(what)
                .role(gpui::Role::Label)
                .aria_value(format!("{what}: {value}"))
                .child(div().text_size(SMALL).text_color(muted).child(what))
                .child(value)
        });
        let total = self.session.read(cx).volume(&outcome.root);
        let total = total.map(|v| v.total_bytes);
        let space = report.free_space.map(|free| free_space(free, total, cx));
        let rows = Rc::new(rows(report, self.all_shown));
        let (report2, planned) = (Arc::clone(report), outcome.planned.clone());
        let (view, all_shown) = (cx.weak_entity(), self.all_shown);
        let list = uniform_list("report-lines", rows.len(), move |range, _, cx| {
            let muted = cx.theme().muted_foreground;
            let plan = planned.built.plan.items();
            let row = |i: usize| {
                let place = div().w_full().h(px(48.));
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
                let (first, second) = describe(&report2, plan, line);
                let (indent, bad) = match line {
                    Line::Item(i) => (0., is_problem(&report2.items[i])),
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
        page()
            .child(heading(title))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_8()
                    .children(freed)
                    .children(facts),
            )
            .children(space)
            .children(warnings)
            .children(
                report
                    .restart_needed
                    .then(|| text("needs-restart", strings::RESTART_WINDOWS)),
            )
            .children(old.then(|| text("old", strings::SCAN_IS_OLD).text_color(muted)))
            .child(list.flex_1().min_h_0())
            .children(notice)
            .child(buttons)
            .into_any_element()
    }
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
}

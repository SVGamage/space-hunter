//! A running cleanup, and what it did.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, div, px, uniform_list};
use gpui_component::ActiveTheme;
use space_hunter_core::cleanup::{CleanupReport, PlanAction, PlanItem};
use space_hunter_core::view::format::{count, display_name, size};

use super::parts::{button, heading, text};
use super::review::{RunView, page};
use super::theme::SMALL;
use crate::session::{Closing, Outcome, Running};
use crate::strings;

/// A line of the report.
#[derive(Copy, Clone)]
enum Line {
    /// By its place in the plan.
    Item(usize),
    /// An entry that an item left in place.
    Skipped(usize, usize),
    /// How many more there are, which the core only counted.
    More(u64),
}

fn lines(report: &CleanupReport) -> Vec<Line> {
    let mut lines = Vec::new();
    for (i, item) in report.items.iter().enumerate() {
        lines.push(Line::Item(i));
        let kept = item.skipped.len();
        lines.extend((0..kept).map(|k| Line::Skipped(i, k)));
        let more = item.skipped_count.saturating_sub(kept as u64);
        if more > 0 {
            lines.push(Line::More(more));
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
        Line::More(n) => (strings::more_skipped(&count(n)), strings::TOO_MANY.into()),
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
        page.child(text("now", strings::cleaning_item(name)))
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
            buttons = buttons.child(button("report-scan", strings::SCAN_AGAIN).on_click(again));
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
        let facts = facts(report).into_iter().map(|(what, value)| {
            div()
                .id(what)
                .role(gpui::Role::Label)
                .aria_value(format!("{what}: {value}"))
                .child(div().text_size(SMALL).text_color(muted).child(what))
                .child(value)
        });
        let rows = Rc::new(lines(report));
        let (report2, planned) = (Arc::clone(report), outcome.planned.clone());
        let list = uniform_list("report-lines", rows.len(), move |range, _, cx| {
            let muted = cx.theme().muted_foreground;
            let plan = planned.built.plan.items();
            let row = |i: usize| {
                let (first, second) = describe(&report2, plan, rows[i]);
                let indent = match rows[i] {
                    Line::Item(_) => 0.,
                    Line::Skipped(..) | Line::More(..) => 24.,
                };
                div()
                    .w_full()
                    .h(px(48.))
                    .pl(px(indent))
                    .child(text(("report-name", i), first).truncate())
                    .child(
                        text(("report-about", i), second)
                            .truncate()
                            .text_size(SMALL)
                            .text_color(muted),
                    )
            };
            range.map(row).collect::<Vec<_>>()
        });
        page()
            .child(heading(title))
            .children(warnings)
            .child(div().flex().gap_6().children(facts))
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

/// Every text of the report page, for tests.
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

//! The last look at a Cleanup Plan before it runs. It stands in place of the
//! page, so nothing behind it can be reached.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, FocusHandle, IntoElement, Pixels, ScrollHandle, SharedString,
    Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::{ActiveTheme, Disableable};
use space_hunter_core::cleanup::{ChoiceId, PlanAction, PlanItem, PlanWarning};
use space_hunter_core::view::format::{count, display_name, size};

use super::cleanup::{total_figure, total_line, total_lines, what_happens};
use super::parts::{InSight, button, heading, raised, scrolling, subheading, text};
use super::theme::{FIGURE, LOW_FIGURE, PART, SMALL};
use crate::session::{Planned, Review, Scanned, Session, Stage, stops};
use crate::strings;

/// In windows narrower than this, the summary is above the list.
const BESIDE_FROM: Pixels = px(960.);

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
    /// How many copies the review lists.
    copies_shown: usize,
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
            if page != this.page {
                this.page = page;
                this.notice = None;
                this.all_shown = false;
                this.scroll = ScrollHandle::new();
                this.copies_shown = FIRST_COPIES;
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
            copies_shown: FIRST_COPIES,
        }
    }

    /// The button that has the focus at first.
    pub(super) fn harmless_button(&self, id: &'static str, label: &'static str) -> Button {
        button(id, label).track_focus(&self.harmless)
    }

    fn review(&self, review: &Review, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let root = &review.scanned.volume.root;
        let (can_run, checking) = (session.can_run(), session.is_checking(root));
        let title = strings::review_title(root.trim_end_matches('\\'));
        let page = page().max_w(px(1100.)).child(heading(title));
        let cancel = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.leave_stage(cx));
        });
        let cancel = self
            .harmless_button("review-cancel", strings::CANCEL)
            .on_click(cancel);
        let Some(planned) = &review.planned else {
            return page
                .child(text("checking", strings::CHECKING))
                .child(div().flex().child(cancel))
                .into_any_element();
        };
        let run = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.run_reviewed(cx));
        });
        let run = button("run", strings::CLEAN_NOW)
            .danger()
            .disabled(!can_run)
            .on_click(run);
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        // What has to be confirmed comes first. Each one keeps its number.
        let all = planned.built.items.iter().enumerate();
        let asks = |i: usize| planned.built.plan.items()[i].needs_confirmation;
        let (first, others): (Vec<_>, Vec<_>) = all.partition(|&(i, _)| asks(i));
        let mut items = Vec::new();
        let rest = if first.is_empty() {
            strings::IN_THE_PLAN
        } else {
            strings::REST_OF_PLAN
        };
        for (id, title, part) in [
            ("confirm-first", strings::CONFIRM_FIRST, first),
            ("rest-of-plan", rest, others),
        ] {
            if part.is_empty() {
                continue;
            }
            let title = strings::with_number(title, part.len());
            let title = text(id, title)
                .role(gpui::Role::Heading)
                .debug_selector(|| id.into())
                .text_size(PART)
                .font_weight(gpui::FontWeight::SEMIBOLD);
            items.push(title.into_any_element());
            let part = part.into_iter();
            items.extend(part.map(|(i, id)| self.review_item(&review.scanned, planned, i, id, cx)));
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
        let list = div()
            .flex()
            .flex_col()
            .gap_3()
            .children(items)
            .children(held)
            .children(refused);
        let beside = window.viewport_size().width >= BESIDE_FROM;
        let amounts = amounts(planned);
        let amounts = amounts.iter().map(|a| total_line(a.what, a.says(), muted));
        let summary = if beside {
            let line = |part: gpui::Div| part.pt_3().border_t_1().border_color(cx.theme().border);
            raised(cx)
                .debug_selector(|| "review-summary".into())
                .w(px(320.))
                .self_start()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .child(subheading("what-happens", strings::WHAT_WILL_HAPPEN))
                .child(div().flex().flex_col().gap_1().children(amounts))
                .child(line(div()).child(total_figure(planned, FIGURE, cx)))
                .child(total_lines(planned, muted))
        } else {
            let amounts = div().flex().flex_col().gap_1().children(amounts);
            div()
                .debug_selector(|| "review-summary".into())
                .flex_none()
                .flex()
                .items_end()
                .gap_6()
                .child(total_figure(planned, LOW_FIGURE, cx).flex_none())
                .child(amounts.flex_1().min_w_0().max_w(px(260.)))
                .child(
                    total_lines(planned, muted)
                        .flex_1()
                        .min_w_0()
                        .max_w(px(320.)),
                )
        };
        // Why "Run" is off, if it is.
        let hint = if planned.built.items.is_empty() {
            Some(strings::NOTHING_LEFT.to_string())
        } else if planned.blocked().0 > 0 {
            Some(strings::must_be_solved(planned.blocked().0))
        } else if planned.unconfirmed() > 0 {
            Some(strings::must_be_confirmed(planned.unconfirmed()))
        } else if checking {
            Some(strings::CHECKING.into())
        } else {
            None
        };
        page.children(review.changed.then(|| {
            let seen = cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| s.accept_change(cx));
            });
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(text("changed", strings::PLAN_CHANGED).text_color(danger))
                .child(button("seen", strings::I_HAVE_LOOKED).on_click(seen))
        }))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .gap_4()
                // What comes first is above the list where it is narrow.
                .when(!beside, |parts| parts.flex_col())
                .when(beside, |parts| parts.flex_row_reverse())
                .child(summary)
                .child(scrolling("review-list", &self.scroll, list)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(cancel)
                .child(run)
                .children(hint.map(|h| text("hint", h).text_color(muted))),
        )
        .into_any_element()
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

    fn review_item(
        &self,
        scanned: &Arc<Scanned>,
        planned: &Planned,
        i: usize,
        id: &ChoiceId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (_, item) = planned.item(id).expect("of this plan");
        let (muted, border, danger) = {
            let t = cx.theme();
            (t.muted_foreground, t.border, t.danger)
        };
        let name = choice_name(scanned, planned, id);
        let (s, gone) = (scanned.clone(), id.clone());
        let take_out = cx.listener(move |this, _, _, cx| {
            this.session.update(cx, |session, cx| {
                session.choose(&s, |b| b.remove(&gone), cx)
            });
        });
        let take_out = Button::new(("review-take-out", i))
            .debug_selector(|| format!("review-take-out-{i}"))
            .label(strings::TAKE_OUT)
            .accessibility_label(strings::take_out(&name))
            .on_click(take_out);
        let mut lines = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(text(("review-name", i), name.clone()).font_weight(gpui::FontWeight::SEMIBOLD))
            .child(text(("review-about", i), about(item)).text_color(muted));
        for (n, w) in planned.warnings(i).enumerate() {
            // That one has a tick box.
            if matches!(w, PlanWarning::NeedsConfirmation { .. }) {
                continue;
            }
            let line = text(
                SharedString::from(format!("review-warning-{i}-{n}")),
                strings::warning(w),
            );
            let line = line.when(stops(w), |line| line.text_color(danger));
            let line = div().flex().items_center().gap_2().child(line);
            lines = lines.child(match w {
                PlanWarning::AppRunning { .. } => {
                    let (a, b, id) = (scanned.clone(), scanned.clone(), id.clone());
                    let check = cx.listener(move |this, _, _, cx| {
                        this.session.update(cx, |s, cx| s.refresh_context(&a, cx));
                    });
                    let anyway = cx.listener(move |this, _, _, cx| {
                        this.session.update(cx, |s, cx| s.clean_anyway(&b, &id, cx));
                    });
                    line.child(
                        Button::new(("review-check", i))
                            .debug_selector(|| format!("review-check-{i}"))
                            .label(strings::CHECK_AGAIN)
                            .on_click(check),
                    )
                    .child(
                        Button::new(("review-anyway", i))
                            .debug_selector(|| format!("review-anyway-{i}"))
                            .label(strings::CLEAN_ANYWAY)
                            .on_click(anyway),
                    )
                }
                _ => line,
            });
        }
        lines = lines.children(self.copies(item, cx));
        if item.needs_confirmation {
            let id = id.clone();
            let label =
                strings::confirm(&item.loses, matches!(item.action, PlanAction::Tunable(_)));
            let tick = Checkbox::new(("confirm", i))
                .checked(item.confirmed)
                .accessibility_label(format!("{name}: {label}"))
                .label(label)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.session.update(cx, |s, cx| s.confirm(&id, *on, cx));
                }));
            // What is lost has to be read, so it is never cut off.
            let tick = div()
                .debug_selector(|| format!("confirm-{i}"))
                .min_w_0()
                .child(tick);
            lines = lines.child(div().flex().child(tick));
        }
        let item = div()
            .flex()
            .items_start()
            .gap_3()
            .pb_3()
            .border_b_1()
            .border_color(border)
            .child(lines)
            .child(div().flex_none().pr_4().child(take_out));
        InSight::new(("review-item", i), &self.scroll, item).into_any_element()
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

pub(super) fn page() -> gpui::Div {
    // Longer lines are hard to read.
    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .max_w(px(860.))
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
}

/// What happens to an item, to how much, and in how many places.
fn about(item: &PlanItem) -> String {
    let what = what_happens(item.disposal, &item.source);
    let bytes = item.estimate.map_or_else(
        || strings::UNKNOWN.into(),
        |b| strings::about_size(&size(b)),
    );
    match &item.action {
        PlanAction::Paths(targets) if targets.len() > 1 => {
            let places = strings::places(&count(targets.len() as u64));
            format!("{what}  ·  {bytes}  ·  {places}")
        }
        PlanAction::Tunable(c) => {
            let change = strings::change(&c.from, &c.to);
            format!("{what}: {change}  ·  {bytes}")
        }
        _ => format!("{what}  ·  {bytes}"),
    }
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
        let drawn = match &stage {
            Stage::Review(r) => self.review(r, window, cx),
            Stage::Running(r) => self.running(r, cx),
            Stage::Done(o) => self.report(o, cx),
            Stage::Revert(r) => self.revert(r, cx),
        };
        div()
            .debug_selector(|| "stage".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .size_full()
            .child(drawn)
            .into_any_element()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use gpui::{KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::cleanup::{
        CleanupError, Disposal, ItemStatus, RecycleCapacity, SkipReason, Skipped, Source,
    };
    use space_hunter_core::volume::VolumeEntry;

    use super::super::Shell;
    use super::super::run::report_text;
    use super::super::volume::{GoUp, Place};
    use super::*;
    use crate::session::testing::{Fake, cleanable, is_ready, report_of};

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
        cx.update(|cx| {
            gpui_component::init(cx);
            super::super::init(cx);
        });
        fake.set_tree(cleanable);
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
}

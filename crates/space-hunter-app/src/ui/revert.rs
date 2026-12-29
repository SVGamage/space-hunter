//! Putting a Windows setting back to what it was.

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, Pixels, SharedString, Window, div, px};
use gpui_component::checkbox::Checkbox;
use gpui_component::{ActiveTheme, Disableable};

use super::parts::{button, heading, set_off, text};
use super::review::{RunView, page, page_card, sign};
use super::theme::BOX_CORNER;
use crate::session::{Revert, RevertStep, Session};
use crate::strings;

/// Wider lines are hard to read.
const WIDE: Pixels = px(860.);

impl RunView {
    pub(super) fn revert(&self, r: &Revert, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (muted, danger, warning, input, ring) = {
            let t = cx.theme();
            (t.muted_foreground, t.danger, t.warning, t.input, t.ring)
        };
        let leave = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.leave_stage(cx));
        });
        let card = page_card(cx).gap_3().py_4().max_w(WIDE);
        let card = card.child(heading(strings::revert_title(&r.name)));
        let page = page(window);
        let error = match &r.step {
            RevertStep::Running { closing } => {
                let card = card
                    .child(text("reverting", strings::REVERTING))
                    .children(closing.then(|| text("closing", strings::CLOSES_SOON)));
                return page.child(card).into_any_element();
            }
            RevertStep::Done { restart } => {
                let close = self.harmless_button("revert-close", strings::CLOSE);
                let card = card
                    .child(text("reverted", strings::reverted(&r.now)))
                    .children(restart.then(|| text("needs-restart", strings::RESTART_WINDOWS)))
                    .child(div().flex().child(close.on_click(leave)));
                return page.child(card).into_any_element();
            }
            RevertStep::Asking(error) => error.clone(),
        };
        let again = error.is_some();
        let changes = [strings::is_now(&r.now), strings::will_be_again(&r.to)];
        let changes = changes.into_iter().enumerate();
        let changes = changes.map(|(i, line)| {
            let line = text(("revert-line", i), line).font_weight(FontWeight::SEMIBOLD);
            div()
                .flex_1()
                .min_w_0()
                .p_3()
                .rounded(BOX_CORNER)
                .border_1()
                .border_color(if i == 0 { input } else { ring })
                .child(line)
        });
        let changes = div().flex().gap_3().children(changes);
        let agree = |id: &'static str,
                     label: String,
                     on: bool,
                     set: fn(&mut Session, bool, &mut Context<Session>)| {
            let tick = Checkbox::new(id)
                .checked(on)
                .label(SharedString::from(label))
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.session.update(cx, |s, cx| set(s, *on, cx));
                }));
            set_off(warning, cx)
                .flex()
                .child(div().debug_selector(|| id.into()).min_w_0().child(tick))
        };
        let change = r.changed.then(|| {
            let label = strings::revert_anyway(&r.now);
            agree("agree-change", label, r.change_agreed, |s, on, cx| {
                s.agree_to_change(on, cx);
            })
        });
        let loss = (!r.loses.is_empty()).then(|| {
            let label = strings::confirm(&r.loses, true);
            agree("agree-loss", label, r.loss_agreed, |s, on, cx| {
                s.agree_to_loss(on, cx);
            })
        });
        let run = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.run_revert(cx));
        });
        let label = if again {
            strings::TRY_AGAIN
        } else {
            strings::REVERT
        };
        let hint = (!r.is_agreed()).then(|| text("hint", strings::AGREE_FIRST).text_color(muted));
        let error = error.map(|e| {
            let says = text("revert-error", e).text_color(danger);
            let error = set_off(danger, cx).flex().items_center().gap_3();
            error.child(sign(danger)).child(says.flex_1().min_w_0())
        });
        let card = card
            .children(error)
            .child(changes)
            .children(change)
            .children(loss)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        self.harmless_button("revert-cancel", strings::CANCEL)
                            .on_click(leave),
                    )
                    .child(
                        button("revert-run", label)
                            .disabled(!self.session.read(cx).can_revert())
                            .on_click(run),
                    )
                    .children(hint),
            );
        page.child(card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use space_hunter_core::cleanup::{ChoiceId, RevertError, RevertReport, Source};
    use space_hunter_core::tunable::revert::RevertStore;
    use space_hunter_core::tunable::{Fact, HibernationMode, Loss, TunableId, TunableValue};

    use super::super::review::tests::{SIZES, Stand, c, double_click, place, resize, shows, stand};
    use super::*;
    use crate::session::testing::{Fake, facts};
    use crate::session::{Settings, Stage};

    const GIB: u64 = 1 << 30;

    /// Space Hunter lowered the System Restore limit from 200 to 100 GiB.
    fn records() -> std::io::Result<RevertStore> {
        let text = r#"
            [[record]]
            id = "system_restore"
            volume = 'C:\'
            original = { max_bytes = 214748364800 }
            previous = { max_bytes = 214748364800 }
            applied = { max_bytes = 107374182400 }
            at = "2026-12-23"
        "#;
        RevertStore::parse(text).map_err(std::io::Error::other)
    }

    /// The same, but something else has raised it to 300 GiB since, so that
    /// going back deletes restore points.
    fn changed_since() -> Settings {
        let mut f = facts();
        if let Fact::Known(Some(s)) = &mut f.shadow {
            (s.max, s.allocated) = (Some(300 * GIB), 250 * GIB);
        }
        Settings::new(f, records())
    }

    fn ask(fake: Fake, cx: &mut TestAppContext) -> (Stand, &mut VisualTestContext) {
        fake.run_as(true, true);
        let (s, cx) = stand(fake, &[], cx);
        s.session.update(cx, |session, cx| {
            session.ask_revert(&s.scanned, &TunableId::SystemRestore, cx);
        });
        assert!(shows("revert-run", cx));
        (s, cx)
    }

    fn revert(s: &Stand, cx: &VisualTestContext) -> Revert {
        s.session.read_with(cx, |s, _| match s.stage() {
            Some(Stage::Revert(r)) => r.clone(),
            _ => panic!("no revert"),
        })
    }

    fn done() -> Result<RevertReport, RevertError> {
        Ok(RevertReport {
            now: TunableValue::MaxBytes(Some(200 * GIB)),
            restart_needed: true,
        })
    }

    #[gpui::test]
    fn a_setting_is_put_back(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_settings(|| Settings::new(facts(), records()));
        fake.answer_revert(done());
        let (s, cx) = ask(fake, cx);
        assert!(!shows("agree-change", cx) && !shows("agree-loss", cx));
        s.click("revert-run", cx);
        assert_eq!(s.fake.reverts(), ["system_restore false []"]);
        assert!(matches!(
            revert(&s, cx).step,
            RevertStep::Done { restart: true }
        ));
        s.click("revert-close", cx);
        assert!(!shows("revert-run", cx));
        // The Scan is as good as it was.
        s.session
            .read_with(cx, |s, _| assert!(!s.is_out_of_date("C:\\")));
    }

    #[gpui::test]
    fn revert_asks_again_when_changed_since(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_settings(|| Settings::new(facts(), records()));
        let now = TunableValue::MaxBytes(Some(150 * GIB));
        fake.answer_revert(Err(RevertError::ChangedSince(now.clone())));
        fake.answer_revert(done());
        let (s, cx) = ask(fake, cx);
        s.click("revert-run", cx);
        let r = revert(&s, cx);
        assert!(r.changed && !r.change_agreed && r.now == now);
        s.click("revert-run", cx);
        assert_eq!(s.fake.reverts().len(), 1, "not agreed to yet");
        s.click("agree-change", cx);
        s.click("revert-run", cx);
        assert_eq!(s.fake.reverts()[1], "system_restore true []");
    }

    #[gpui::test]
    fn revert_that_loses_restore_points_needs_agreement(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_settings(changed_since);
        fake.answer_revert(Err(RevertError::Loses(vec![Loss::OldestRestorePoints {
            copies: 9,
        }])));
        fake.answer_revert(done());
        let (s, cx) = ask(fake, cx);
        s.click("agree-change", cx);
        s.click("revert-run", cx);
        assert!(s.fake.reverts().is_empty());
        s.click("agree-loss", cx);
        s.click("revert-run", cx);
        // There are more of them by now, which is another question.
        assert!(!revert(&s, cx).loss_agreed);
        s.click("revert-run", cx);
        assert_eq!(s.fake.reverts().len(), 1);
        s.click("agree-loss", cx);
        s.click("revert-run", cx);
        assert_eq!(
            s.fake.reverts(),
            [
                "system_restore true [OldestRestorePoints { copies: 4 }]",
                "system_restore true [OldestRestorePoints { copies: 9 }]",
            ]
        );
    }

    #[gpui::test]
    fn a_failed_revert_can_be_tried_again(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_settings(|| Settings::new(facts(), records()));
        let busy = "another Space Hunter is changing a setting";
        fake.answer_revert(Err(RevertError::Failed(busy.into())));
        fake.answer_revert(done());
        let (s, cx) = ask(fake, cx);
        s.click("revert-run", cx);
        let RevertStep::Asking(Some(why)) = revert(&s, cx).step else {
            panic!("no reason");
        };
        assert!(why.contains(busy));
        s.click("revert-run", cx);
        assert!(matches!(revert(&s, cx).step, RevertStep::Done { .. }));
    }

    #[gpui::test]
    fn a_choice_stays_the_same_value(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_settings(|| Settings::new(facts(), records()));
        fake.run_as(true, true);
        let (s, cx) = stand(fake, &[], cx);
        let (restore, off) = (TunableId::SystemRestore, TunableId::Hibernation);
        s.session.update(cx, |session, cx| {
            let choose = |b: &mut space_hunter_core::cleanup::Basket| {
                b.set_tunable(&TunableId::SystemRestore, Some(1));
                b.set_tunable(&TunableId::Hibernation, Some(1));
            };
            session.choose(&s.scanned, choose, cx);
        });
        s.fake.run_jobs(cx);
        // Now one value less is offered for the first, and none is the same
        // for the second.
        s.fake.set_settings(|| {
            let mut s = Settings::new(facts(), records());
            for state in &mut s.states {
                match state.id {
                    TunableId::SystemRestore => drop(state.choices.remove(0)),
                    TunableId::Hibernation => state.choices.truncate(1),
                    _ => {}
                }
            }
            s
        });
        s.session
            .update(cx, |session, cx| session.read_settings(&s.scanned, cx));
        s.fake.run_jobs(cx);
        s.session.read_with(cx, |s, _| {
            let basket = &s.cleanup("C:\\").unwrap().basket;
            assert_eq!(basket.tunable_choice(&restore), Some(0));
            assert_eq!(basket.tunable_choice(&off), None);
        });
    }

    #[gpui::test]
    fn nothing_else_happens_during_a_revert(cx: &mut TestAppContext) {
        let fake = c();
        fake.set_settings(|| Settings::new(facts(), records()));
        fake.answer_revert(done());
        let (s, cx) = ask(fake, cx);
        s.session.update(cx, |session, cx| {
            session.run_revert(cx);
            assert!(session.is_cleaning());
            session.leave_stage(cx);
            assert!(session.stage().is_some());
            session.scan("C:\\", cx);
            assert!(!session.is_scanning());
            assert!(!session.may_close(cx));
        });
        s.fake.run_jobs(cx);
        s.session.update(cx, |s, cx| assert!(s.may_close(cx)));
    }

    #[gpui::test]
    fn losses_are_listed_before_confirming(cx: &mut TestAppContext) {
        const ALL: [Loss; 5] = [
            Loss::Hibernate,
            Loss::FastStartup,
            Loss::OldestRestorePoints { copies: 3 },
            Loss::UpdateSpaceGuarantee,
            Loss::CrashDumpMayNotFit,
        ];
        let fake = c();
        fake.set_settings(|| {
            let mut s = Settings::new(facts(), records());
            s.states[0].choices[0].loses = ALL.to_vec();
            s
        });
        fake.run_as(true, true);
        let (s, cx) = stand(fake, &[], cx);
        s.session.update(cx, |session, cx| {
            let change = |b: &mut space_hunter_core::cleanup::Basket| {
                b.set_tunable(&TunableId::Hibernation, Some(0));
            };
            session.choose(&s.scanned, change, cx);
        });
        s.fake.run_jobs(cx);
        s.click("review", cx);
        s.session.read_with(cx, |s, _| {
            assert!(!s.can_run());
            let Some(Stage::Review(r)) = s.stage() else {
                panic!("no review");
            };
            let planned = r.planned.as_ref().unwrap();
            let id = ChoiceId::Tunable(TunableId::Hibernation);
            let (_, item) = planned.item(&id).unwrap();
            assert_eq!(item.source, Source::Tunable(TunableId::Hibernation));
            let label = strings::confirm(&item.loses, true);
            for loss in ALL {
                assert!(label.contains(&loss.to_string()), "{label}");
            }
        });
        // All of it can be read, on several lines if need be.
        for width in [720., 1360.] {
            cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(860.)));
            cx.run_until_parked();
            let label = cx.debug_bounds("confirm-0").expect("no tick box");
            let button = cx.debug_bounds("review-take-out-0").expect("no button");
            assert!(label.right() <= button.left(), "{label:?} {button:?}");
            assert!(label.size.height > gpui::px(30.), "{label:?}");
        }
        s.click("confirm-0", cx);
        s.session.read_with(cx, |s, _| assert!(s.can_run()));
        let off = TunableValue::Hibernation(HibernationMode::Off);
        assert_eq!(strings::is_now(&off), "Now: off");
    }

    /// The button that leads here is not where the one is that does it.
    #[gpui::test]
    fn a_double_click_puts_nothing_back(cx: &mut TestAppContext) {
        for size in SIZES {
            let fake = c();
            fake.set_settings(|| Settings::new(facts(), records()));
            fake.run_as(true, true);
            fake.answer_revert(done());
            let (s, cx) = stand(fake, &[], cx);
            resize(size, cx);
            let view = s.shell.read_with(cx, |s, _| s.view().cloned().unwrap());
            let cleanup = view.read_with(cx, |v, _| v.cleanup().clone());
            cleanup.update(cx, |v, cx| v.show_setting(TunableId::SystemRestore, cx));
            s.fake.run_jobs(cx);
            let was = place("revert", cx);
            s.session.update(cx, |session, cx| {
                session.ask_revert(&s.scanned, &TunableId::SystemRestore, cx);
            });
            // That one scrolls, so it can be at any height.
            for button in ["revert-cancel", "revert-run"] {
                let there = place(button, cx);
                assert!(there.right() < was.left(), "{size:?}: {there:?} {was:?}");
            }
            let run = place("revert-run", cx);
            // Nor is the result closed before it is read.
            double_click(run.center(), &s.fake, cx);
            assert_eq!(s.fake.reverts().len(), 1);
            assert!(shows("revert-close", cx), "{size:?}");
        }
    }
}

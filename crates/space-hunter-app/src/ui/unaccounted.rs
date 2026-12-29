//! What the Unaccounted Space of a Volume consists of. A page with a way
//! back, not one of the sidebar.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, IntoElement, Pixels, Role,
    ScrollHandle, SharedString, WeakEntity, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, IconName, Sizable};
use space_hunter_core::scan::{Breakdown, PartKind, ScanMethod, Sureness};
use space_hunter_core::tree::{NodeFlags, NodeId};
use space_hunter_core::tunable::{Fact, TunableId};
use space_hunter_core::volume::VolumeKind;

use super::icons::Extra;
use super::overview::WIDEST;
use super::parts::{
    InSight, blue_card, button, card, heading, on_blue_card, part_swatch, scrolling, space_bar,
    subheading, text,
};
use super::theme::{FIGURE, HEADLINE, LOW_FIGURE, NOTE, PartLook, part_look, unexplained};
use super::volume::VolumeView;
use super::{LEFT, RIGHT};
use crate::session::{Checked, Scanned, Session};
use crate::strings;

/// From this width of the page on, the explanation is beside the parts.
const BESIDE_FROM: Pixels = px(900.);
/// How wide it is there.
const SIDE: Pixels = px(352.);
const BETWEEN: Pixels = px(12.);
/// Buttons end where the figures begin, whatever the figures are.
const FIGURES: Pixels = px(116.);
/// A smaller change during a Scan is normal, and changes no figure that is
/// shown.
const CHANGED_FROM: u64 = 1 << 20;
/// Where Windows keeps restore points.
const RESTORE_POINTS_IN: &str = "System Volume Information";

pub struct UnaccountedView {
    page: WeakEntity<VolumeView>,
    session: gpui::Entity<Session>,
    scanned: Arc<Scanned>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

/// What a part, or what is left over, says.
#[derive(Debug, PartialEq)]
struct Line {
    name: &'static str,
    figure: String,
    about: &'static str,
}

fn line_of(kind: PartKind, bytes: u64, sureness: Sureness) -> Line {
    Line {
        name: strings::part_name(kind),
        figure: strings::how_sure(sureness, bytes),
        about: strings::about_part(kind),
    }
}

/// The last line, which is always there.
fn rest_line(b: &Breakdown) -> Line {
    let (name, about) = if b.rest < 0 {
        (strings::COUNTED_TOO_MUCH, strings::ABOUT_TOO_MUCH)
    } else {
        (strings::NOT_EXPLAINED, strings::ABOUT_NOT_EXPLAINED)
    };
    Line {
        name,
        figure: strings::signed(b.rest),
        about,
    }
}

impl UnaccountedView {
    pub fn new(
        page: WeakEntity<VolumeView>,
        session: gpui::Entity<Session>,
        scanned: Arc<Scanned>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        UnaccountedView {
            page,
            session,
            scanned,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    fn settings<'a>(&self, cx: &'a App) -> Option<&'a Checked> {
        let cleanup = self.session.read(cx).cleanup(&self.scanned.volume.root)?;
        Some(&cleanup.settings)
    }

    /// The folder with the restore points, directly in the root.
    fn restore_folder(&self) -> Option<NodeId> {
        let tree = &self.scanned.result.tree;
        tree.children(tree.root())
            .find(|&n| tree.name_lossy(n).eq_ignore_ascii_case(RESTORE_POINTS_IN))
    }

    /// What restore points take, where the Scan did not see their files.
    /// `None` if that isn't known.
    fn restore_points(&self, cx: &App) -> Option<u64> {
        let Some(Checked::Done(settings)) = self.settings(cx) else {
            return None;
        };
        match &settings.facts.shadow {
            Fact::Known(Some(s)) if s.on_same_volume => Some(s.allocated),
            Fact::Known(_) => Some(0),
            _ => None,
        }
    }

    /// Whether the files of restore points can be in what isn't explained.
    fn misses_restore_points(&self) -> bool {
        let Scanned { volume, result, .. } = &*self.scanned;
        let closed = |n| result.tree.flags(n).contains(NodeFlags::ACCESS_DENIED);
        result.method == ScanMethod::Walk
            && volume.is_ntfs()
            && self.restore_folder().is_none_or(closed)
    }

    fn breakdown(&self, cx: &App) -> Breakdown {
        let b = &self.scanned.result.breakdown;
        match self.restore_points(cx) {
            Some(bytes) if self.misses_restore_points() => b.with_shadow_copies(bytes),
            _ => b.clone(),
        }
    }

    fn sees_more_elevated(&self, cx: &App) -> bool {
        self.page
            .read_with(cx, |page, cx| page.sees_more_elevated(cx))
            .unwrap_or_default()
    }

    /// What the rest can be. Only what is possible for this Scan.
    fn reasons(&self, b: &Breakdown, cx: &App) -> Vec<String> {
        let Scanned { volume, result, .. } = &*self.scanned;
        if b.rest <= 0 {
            return Vec::new();
        }
        if volume.kind == VolumeKind::Network {
            return vec![strings::NOTHING_ABOUT_NETWORK.into()];
        }
        let mut reasons: Vec<String> = Vec::new();
        let walk = result.method == ScanMethod::Walk;
        if self.misses_restore_points() && self.restore_points(cx).is_none() {
            reasons.push(strings::MAYBE_RESTORE_POINTS.into());
        }
        if b.notes.denied_folders > 0 {
            reasons.push(strings::maybe_denied(b.notes.denied_folders));
        }
        if walk && volume.is_ntfs() {
            reasons.push(strings::MAYBE_STREAMS.into());
            reasons.push(strings::MAYBE_DELETED.into());
        }
        if walk {
            reasons.push(strings::MAYBE_RECORDS.into());
        }
        if b.notes.damaged_records > 0 {
            reasons.push(strings::maybe_damaged(b.notes.damaged_records));
        }
        if reasons.is_empty() {
            reasons.push(strings::MAYBE_CHANGED.into());
        }
        let list = reasons.into_iter().map(|r| format!("•  {r}"));
        std::iter::once(strings::IT_CAN_BE.into())
            .chain(list)
            .collect()
    }

    /// What can make the figures a little off.
    fn notes(&self, b: &Breakdown) -> Vec<String> {
        let mut notes = Vec::new();
        if b.total < 0 {
            notes.push(strings::files_are_more(b.total.unsigned_abs()));
        }
        if let Some(by) = b.notes.changed
            && by.unsigned_abs() >= CHANGED_FROM
        {
            notes.push(strings::changed_during_scan(by));
        }
        if b.notes.quota {
            notes.push(strings::HAS_QUOTA.into());
        }
        notes
    }

    /// The setting that is about a part, unless this Volume doesn't have it.
    fn setting(&self, kind: PartKind, cx: &App) -> Option<TunableId> {
        let id = match kind {
            PartKind::UpdateReserve => TunableId::ReservedStorage,
            PartKind::ShadowCopies => TunableId::SystemRestore,
            _ => return None,
        };
        match self.settings(cx) {
            Some(Checked::Done(settings)) => settings.state(&id).is_some().then_some(id),
            _ => Some(id),
        }
    }

    /// The page may be what is being updated right now.
    fn on_page(
        &self,
        act: impl Fn(&mut VolumeView, &mut Window, &mut Context<VolumeView>) + Clone + 'static,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let page = self.page.clone();
        move |_, window, cx| {
            let (page, act) = (page.clone(), act.clone());
            window.defer(cx, move |window, cx| {
                // It fails when the page is closed.
                let _ = page.update(cx, |page, cx| act(page, window, cx));
            });
        }
    }

    fn row(&self, id: SharedString, line: Line, look: PartLook, act: Option<Button>) -> Div {
        let Line {
            name,
            figure,
            about,
        } = line;
        let says = format!("{name}, {figure}. {about}");
        let selector = id.to_string();
        let what = div()
            .id(id)
            .debug_selector(move || selector)
            .role(Role::Label)
            .aria_value(says)
            .tooltip(move |window, cx| Tooltip::new(about).build(window, cx))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(part_swatch(look))
            .child(div().flex_1().min_w_0().truncate().child(name));
        div()
            .min_h(px(46.))
            .flex()
            .items_center()
            .gap_3()
            .child(what)
            .children(act.map(|act| div().flex_none().child(act)))
            .child(
                div()
                    .flex_none()
                    .min_w(FIGURES)
                    .text_right()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(figure),
            )
    }

    fn head(&self, cx: &App) -> Div {
        let back = Button::new("back-from-unaccounted")
            .debug_selector(|| "back-from-unaccounted".into())
            .icon(IconName::ArrowLeft)
            .size(px(36.))
            .tooltip(strings::BACK)
            .accessibility_label(strings::BACK)
            .on_click(self.on_page(VolumeView::go_back));
        div()
            .flex_none()
            .pl(LEFT)
            .pr(RIGHT)
            .pt_1()
            .pb_3()
            .flex()
            .items_center()
            .gap_3()
            .child(div().flex_none().pl_1().child(back))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(heading(strings::UNACCOUNTED_SPACE).truncate())
                    .child(
                        text("unaccounted-is", strings::UNACCOUNTED_IS)
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
    }

    /// The figure, and what it consists of.
    fn parts(&self, b: &Breakdown, low: bool, cx: &mut Context<Self>) -> Div {
        let Scanned { volume, result, .. } = &*self.scanned;
        let (muted, line) = (cx.theme().muted_foreground, cx.theme().border);
        let total = strings::signed(result.unaccounted.min(i64::MAX as u64) as i64);
        let tree = &result.tree;
        let [_, files, scan] = strings::volume_facts(
            (volume.used_bytes(), volume.total_bytes),
            (
                tree.sizes(tree.root()).allocated,
                tree.file_count(tree.root()),
            ),
            (result.method, result.elapsed),
        );
        let letter = volume.root.trim_end_matches('\\');
        let used = strings::used_in_all(volume.used_bytes(), letter);
        let of = div()
            .flex_1()
            .min_w(px(220.))
            .text_right()
            .text_size(NOTE)
            .text_color(muted)
            .child(text("used", used))
            .child(text("files", format!("{files}, {scan}")));
        let figure = text("unaccounted-total", total)
            .text_size(if low { LOW_FIGURE } else { FIGURE })
            .line_height(relative(1.1))
            .font_weight(FontWeight::SEMIBOLD);
        let rows = b.parts.iter().enumerate().map(|(i, p)| {
            let act = self.setting(p.kind, cx).map(|id| {
                let go = move |page: &mut VolumeView,
                               window: &mut Window,
                               cx: &mut Context<VolumeView>| {
                    page.show_setting(&id, window, cx);
                };
                Button::new(("part-setting", i))
                    .debug_selector(move || format!("part-setting-{i}"))
                    .ghost()
                    .small()
                    .text_color(cx.theme().link)
                    .label(strings::SHOW_IN_CLEAN_UP)
                    .on_click(self.on_page(go))
            });
            let of_part = line_of(p.kind, p.bytes, p.sureness);
            let row = self.row(format!("part-{i}").into(), of_part, part_look(i, cx), act);
            let row = row.border_t_1().border_color(line);
            InSight::new(("see-part", i), &self.scroll, row).into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        let rest = self.row("rest".into(), rest_line(b), unexplained(cx), None);
        let rest = rest
            .border_t_1()
            .border_color(cx.theme().input)
            .font_weight(FontWeight::SEMIBOLD);
        card(cx)
            .flex_1()
            .min_w_0()
            .px(px(if low { 16. } else { 24. }))
            .pt_5()
            .pb_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_x_4()
                    .gap_y_1()
                    .child(figure.flex_none())
                    .child(of),
            )
            .child(div().pt_4().pb_3().children(shares(b, cx)))
            .children(rows)
            .child(rest)
    }

    /// What is not explained can be this, as far as anyone can tell.
    fn explanation(&self, b: &Breakdown, cx: &App) -> Option<Div> {
        let (title, lines) = if b.rest < 0 {
            let title = strings::COUNTED_TOO_MUCH.to_string();
            (title, vec![strings::ABOUT_TOO_MUCH.to_string()])
        } else {
            let title = strings::so_much_not_explained(&strings::signed(b.rest));
            (title, self.reasons(b, cx))
        };
        let muted = cx.theme().muted_foreground;
        let lines = lines.into_iter().enumerate();
        let lines = lines.map(|(i, line)| text(("reason", i), line).text_color(muted));
        (b.rest != 0).then(|| {
            card(cx)
                .p_5()
                .flex()
                .flex_col()
                .gap_2()
                .child(subheading("can-be", title))
                .children(lines)
        })
    }

    /// Restore points whose files the Scan found are no part of the figure.
    fn restore_points_card(&self, cx: &App) -> Option<InSight> {
        let tree = &self.scanned.result.tree;
        let node = self.restore_folder().filter(|&n| {
            self.scanned.result.method == ScanMethod::Mft && tree.sizes(n).allocated > 0
        })?;
        let go = move |page: &mut VolumeView, window: &mut Window, cx: &mut Context<VolumeView>| {
            page.show_in_files(node, window, cx);
        };
        let show =
            button("restore-points-in-files", strings::SHOW_IN_FILES).on_click(self.on_page(go));
        let says = strings::restore_points_are_files(tree.sizes(node).allocated);
        let says = text("restore-points-are-files", says).text_color(cx.theme().muted_foreground);
        let card = card(cx)
            .p_5()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .child(says)
            .child(show);
        Some(InSight::new("see-restore-points", &self.scroll, card))
    }

    /// The way to rights that show more of what isn't explained.
    fn restart(&self, cx: &mut Context<Self>) -> InSight {
        let click = cx.listener(|this, _, _, cx| {
            let root = this.scanned.volume.root.clone();
            this.session
                .update(cx, |s, cx| s.restart_as_admin(Some(&root), cx));
        });
        let restart = button("restart-for-rest", strings::RESTART_AS_ADMIN)
            .icon(Extra::Shield)
            .h(px(36.))
            .on_click(click);
        let card = blue_card(cx)
            .p_5()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .child(subheading("see-more", strings::SEE_WHAT_IT_IS).text_size(HEADLINE))
            .child(text("why-restart", strings::WHY_RESTART_FOR_REST))
            .child(on_blue_card(restart, cx));
        InSight::new("see-restart", &self.scroll, card)
    }
}

/// The parts next to each other, and hatched what isn't explained. The list
/// below says all of it. Nothing, if there is nothing to show.
fn shares(b: &Breakdown, cx: &App) -> Option<Div> {
    let parts = b.parts.iter().enumerate();
    let mut all: Vec<(u64, PartLook)> = parts.map(|(i, p)| (p.bytes, part_look(i, cx))).collect();
    all.push((b.rest.max(0) as u64, unexplained(cx)));
    all.retain(|(bytes, _)| *bytes > 0);
    // If too much was counted, the parts are more than the figure.
    let whole = all.iter().map(|p| p.0 as f64).sum::<f64>();
    let bar = all.into_iter().map(|(bytes, look)| {
        let part = div().size_full().border_1().border_color(look.line);
        let part = part.bg(look.back).into_any_element();
        ((bytes as f64 / whole) as f32, part)
    });
    let bar: Vec<_> = bar.collect();
    (!bar.is_empty()).then(|| space_bar(px(14.), bar, cx))
}

impl Render for UnaccountedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let b = self.breakdown(cx);
        let muted = cx.theme().muted_foreground;
        let seen = window.viewport_size();
        let width = (seen.width - super::beside_page(window)).min(WIDEST);
        let beside = width >= BESIDE_FROM;
        let parts = self.parts(&b, !beside || seen.height < px(640.), cx);
        let restart = (b.rest > 0 && self.sees_more_elevated(cx)).then(|| self.restart(cx));
        let notes = self.notes(&b).into_iter().enumerate();
        let notes = notes.map(|(i, note)| text(("note", i), note).px_2().text_color(muted));
        let side = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(BETWEEN)
            .when(beside, |side| side.w(SIDE))
            .children(self.explanation(&b, cx))
            .children(restart)
            .children(self.restore_points_card(cx))
            .children(notes);
        let page = div()
            .flex()
            .gap(BETWEEN)
            .map(|page| match beside {
                true => page.items_start(),
                false => page.flex_col(),
            })
            .pl(LEFT)
            .pr(RIGHT)
            .pb_4()
            .max_w(WIDEST + LEFT + RIGHT)
            .child(parts)
            .child(side);
        div()
            .debug_selector(|| "unaccounted-page".into())
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .child(self.head(cx))
            .child(scrolling("unaccounted-scroll", &self.scroll, page))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::scan::{Notes, Part, ScanResult};
    use space_hunter_core::tree::{Sizes, Tree, TreeBuilder};
    use space_hunter_core::tunable::revert::RevertStore;
    use space_hunter_core::volume::{VolumeEntry, VolumeInfo};

    use super::super::volume::tests::first;
    use super::super::volume::{Place, tests::rows};
    use super::*;
    use crate::session::Settings;
    use crate::session::testing::{Fake, cleanable, facts, numbered, result, tree_of};

    const C: &str = "C:\\";
    const MIB: u64 = 1 << 20;

    fn part(kind: PartKind, mib: u64, sureness: Sureness) -> Part {
        Part {
            kind,
            bytes: mib * MIB,
            sureness,
        }
    }

    /// The total and the parts are in MiB.
    fn made_of(tree: Tree, total: i64, parts: Vec<Part>) -> ScanResult {
        let sum: u64 = parts.iter().map(|p| p.bytes).sum();
        let total = total * MIB as i64;
        ScanResult {
            unaccounted: total.max(0) as u64,
            breakdown: Breakdown {
                rest: total - sum as i64,
                parts,
                total,
                notes: Notes::default(),
            },
            ..result(tree)
        }
    }

    fn usual(root: &str) -> ScanResult {
        use Sureness::*;
        let parts = vec![
            part(PartKind::UpdateReserve, 20, Exact),
            part(PartKind::FileTable, 10, AtLeast),
            part(PartKind::Journals, 4, About),
        ];
        made_of(tree_of(root, 0), 50, parts)
    }

    fn usual_mft(root: &str) -> ScanResult {
        ScanResult {
            method: ScanMethod::Mft,
            ..usual(root)
        }
    }

    /// The page, in place of the Overview that a Volume opens with.
    fn open_with(
        scan: fn(&str) -> ScanResult,
        fake: &Fake,
        cx: &mut TestAppContext,
    ) -> (Entity<VolumeView>, VisualTestContext) {
        fake.set_result(scan);
        let (view, mut cx) = first(fake, cx);
        view.update_in(&mut cx, |v, window, cx| {
            v.set_place(Place::Unaccounted, window, cx);
        });
        fake.run_jobs(&mut cx);
        (view, cx)
    }

    fn page<R>(
        view: &Entity<VolumeView>,
        cx: &VisualTestContext,
        f: impl FnOnce(&UnaccountedView, &App) -> R,
    ) -> R {
        view.read_with(cx, |v, cx| f(v.unaccounted().read(cx), cx))
    }

    /// The rows as `name, figure`, the last one included.
    fn lines(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        page(view, cx, |v, cx| {
            let b = v.breakdown(cx);
            let parts = b.parts.iter().map(|p| line_of(p.kind, p.bytes, p.sureness));
            let lines = parts.chain([rest_line(&b)]);
            lines.map(|l| format!("{}, {}", l.name, l.figure)).collect()
        })
    }

    fn reasons(view: &Entity<VolumeView>, cx: &VisualTestContext) -> String {
        page(view, cx, |v, cx| v.reasons(&v.breakdown(cx), cx).join("\n"))
    }

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        fake.run_jobs(cx);
        cx.run_until_parked();
    }

    fn place(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Place {
        view.read_with(cx, |v, _| v.place())
    }

    #[gpui::test]
    fn rows_add_up_to_the_figure(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = open_with(usual, &fake, cx);
        let cx = &mut cx;
        page(&view, cx, |v, cx| {
            let b = v.breakdown(cx);
            let sum: i64 = b.parts.iter().map(|p| p.bytes as i64).sum();
            assert_eq!(sum + b.rest, v.scanned.result.unaccounted as i64);
        });
        cx.run_until_parked();
        for row in ["part-0", "part-1", "part-2", "rest"] {
            assert!(cx.debug_bounds(row).is_some(), "{row}");
        }
        assert!(cx.debug_bounds("part-3").is_none());
    }

    /// This page has a title of its own, without the buttons of the others.
    #[gpui::test]
    fn an_old_scan_can_be_repeated_here(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, mut cx) = open_with(usual, &fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        assert!(cx.debug_bounds("old").is_none());
        assert!(cx.debug_bounds("again-C:\\").is_none());
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.update(cx, |s, cx| s.make_out_of_date(C, cx));
        cx.run_until_parked();
        assert_eq!(place(&view, cx), Place::Unaccounted);
        assert!(cx.debug_bounds("old").is_some());
        let before = fake.scanned().len();
        click("again-C:\\", &fake, cx);
        assert_eq!(fake.scanned().len(), before + 1);
    }

    #[gpui::test]
    fn estimates_say_so(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, cx) = open_with(usual, &fake, cx);
        assert_eq!(
            lines(&view, &cx),
            [
                "Kept free for Windows updates, 20.0 MiB",
                "File table, at least 10.0 MiB",
                "File system journals, about 4.0 MiB",
                "Not explained, 16.0 MiB",
            ]
        );
    }

    #[gpui::test]
    fn too_much_has_a_minus_and_a_reason(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fn scan(root: &str) -> ScanResult {
            let table = part(PartKind::FileTable, 30, Sureness::Exact);
            made_of(tree_of(root, 0), 20, vec![table])
        }
        let (view, cx) = open_with(scan, &fake, cx);
        assert_eq!(lines(&view, &cx)[1], "Counted too much, \u{2212}10.0 MiB");
        assert_eq!(reasons(&view, &cx), "");
        page(&view, &cx, |v, cx| {
            let b = v.breakdown(cx);
            assert_eq!(rest_line(&b).about, strings::ABOUT_TOO_MUCH);
            assert!(v.notes(&b).is_empty());
        });
        // Even the files alone are more than what is used.
        let fake = Fake::with(&[C]);
        fn less(root: &str) -> ScanResult {
            made_of(tree_of(root, 0), -5, Vec::new())
        }
        let mut cx = cx.cx.clone();
        let (view, cx) = open_with(less, &fake, &mut cx);
        page(&view, &cx, |v, cx| {
            let notes = v.notes(&v.breakdown(cx));
            assert!(notes[0].contains("5.0 MiB more"), "{notes:?}");
            assert_eq!(v.scanned.result.unaccounted, 0);
        });
    }

    #[gpui::test]
    fn only_possible_reasons_are_named(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, cx) = open_with(usual, &fake, cx);
        let walk = reasons(&view, &cx);
        for reason in [
            strings::MAYBE_RESTORE_POINTS,
            strings::MAYBE_STREAMS,
            strings::MAYBE_DELETED,
            strings::MAYBE_RECORDS,
        ] {
            assert!(walk.contains(reason), "{reason}: {walk}");
        }
        assert!(!walk.contains("opened") && !walk.contains("damaged"));
        // An MFT Scan sees all of that.
        let mut cx = cx.cx.clone();
        let fake = Fake::with(&[C]);
        let (view, cx) = open_with(usual_mft, &fake, &mut cx);
        let mft = reasons(&view, &cx);
        assert_eq!(
            mft,
            format!("{}\n•  {}", strings::IT_CAN_BE, strings::MAYBE_CHANGED)
        );
        fn damaged(root: &str) -> ScanResult {
            let mut scan = usual_mft(root);
            scan.breakdown.notes.damaged_records = 3;
            scan
        }
        let mut cx = cx.cx.clone();
        let fake = Fake::with(&[C]);
        let (view, cx) = open_with(damaged, &fake, &mut cx);
        assert!(reasons(&view, &cx).contains("3 damaged records"));
    }

    #[gpui::test]
    fn denied_folders_are_counted(cx: &mut TestAppContext) {
        fn scan(root: &str) -> ScanResult {
            let mut scan = usual(root);
            scan.breakdown.notes.denied_folders = 2;
            scan
        }
        let fake = Fake::with(&[C]);
        let (view, cx) = open_with(scan, &fake, cx);
        assert!(reasons(&view, &cx).contains("2 folders"));
        assert!(strings::maybe_denied(1).contains("1 folder that"));
    }

    #[gpui::test]
    fn administrators_are_not_told_to_restart(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.run_as(true, true);
        let (_, mut cx) = open_with(usual, &fake, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("restart-for-rest").is_none());
        let mut cx = cx.cx.clone();
        let fake = Fake::with(&[C]);
        let (_, mut cx) = open_with(usual, &fake, &mut cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("restart-for-rest").is_some());
    }

    #[gpui::test]
    fn opens_at_any_size(cx: &mut TestAppContext) {
        fn tiny(root: &str) -> ScanResult {
            let mut scan = made_of(tree_of(root, 0), 0, Vec::new());
            (scan.unaccounted, scan.breakdown.total) = (4096, 4096);
            scan.breakdown.rest = 4096;
            scan
        }
        let fake = Fake::with(&[C]);
        fake.set_result(tiny);
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        // From the bar and from its legend, and back.
        for from in ["bar-unaccounted", "why"] {
            click(from, &fake, cx);
            assert_eq!(place(&view, cx), Place::Unaccounted, "{from}");
            assert!(cx.debug_bounds("unaccounted-page").is_some());
            click("back-from-unaccounted", &fake, cx);
            assert_eq!(place(&view, cx), Place::Overview);
        }
        // And from the line above another page.
        view.update_in(cx, |v, window, cx| v.set_place(Place::Files, window, cx));
        click("why", &fake, cx);
        assert_eq!(place(&view, cx), Place::Unaccounted);
        assert!(cx.debug_bounds("why").is_none());
        // It belongs to the page that it was opened from.
        view.read_with(cx, |v, _| assert_eq!(v.place_in_sidebar(), Place::Files));
        view.update_in(cx, |v, window, cx| {
            v.set_place(Place::Unaccounted, window, cx);
        });
        view.read_with(cx, |v, _| assert_eq!(v.place_in_sidebar(), Place::Files));
        cx.simulate_keystrokes("alt-left");
        assert_eq!(place(&view, cx), Place::Files);
    }

    fn settings() -> Settings {
        Settings::new(facts(), Ok(RevertStore::default()))
    }

    #[gpui::test]
    fn reserve_leads_to_its_setting_and_ticks_nothing(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_settings(settings);
        let (view, mut cx) = open_with(usual, &fake, cx);
        let cx = &mut cx;
        // Only the first part has a setting.
        cx.run_until_parked();
        assert!(cx.debug_bounds("part-setting-1").is_none());
        click("part-setting-0", &fake, cx);
        assert_eq!(place(&view, cx), Place::Cleanup);
        let cleanup = view.read_with(cx, |v, _| v.cleanup().clone());
        let setting = cleanup.read_with(cx, |c, cx| c.selected_setting(cx));
        assert_eq!(setting, Some(TunableId::ReservedStorage));
        let session = view.read_with(cx, |v, _| v.session().clone());
        assert_eq!(session.read_with(cx, |s, _| s.chosen_count(C)), 0);
    }

    #[gpui::test]
    fn the_setting_is_found_under_a_closed_heading(cx: &mut TestAppContext) {
        fn scan(root: &str) -> ScanResult {
            ScanResult {
                tree: cleanable(root),
                ..usual(root)
            }
        }
        let fake = Fake::with(&[C]);
        fake.set_settings(settings);
        let (view, mut cx) = open_with(scan, &fake, cx);
        let cx = &mut cx;
        let cleanup = view.read_with(cx, |v, _| v.cleanup().clone());
        view.update_in(cx, |v, window, cx| v.set_place(Place::Cleanup, window, cx));
        fake.run_jobs(cx);
        cleanup.update(cx, |c, cx| c.close_everything(cx));
        assert_eq!(cleanup.read_with(cx, |c, cx| c.selected_setting(cx)), None);
        view.update_in(cx, |v, window, cx| {
            v.set_place(Place::Unaccounted, window, cx);
        });
        // Clean up has read what restore points take, which are more.
        click("part-setting-1", &fake, cx);
        let setting = cleanup.read_with(cx, |c, cx| c.selected_setting(cx));
        assert_eq!(setting, Some(TunableId::ReservedStorage));
    }

    #[gpui::test]
    fn a_setting_that_is_not_listed_has_no_button(cx: &mut TestAppContext) {
        fn elsewhere() -> Settings {
            let mut facts = facts();
            facts.volume.has_windows = false;
            Settings::new(facts, Ok(RevertStore::default()))
        }
        let fake = Fake::with(&[C]);
        fake.run_as(true, true);
        fake.set_settings(elsewhere);
        let (view, cx) = open_with(usual, &fake, cx);
        page(&view, &cx, |v, cx| {
            assert_eq!(v.setting(PartKind::UpdateReserve, cx), None);
            assert!(v.setting(PartKind::ShadowCopies, cx).is_some());
        });
    }

    #[gpui::test]
    fn restore_points_follow_later(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.run_as(true, true);
        fake.set_settings(settings);
        fake.set_result(usual);
        let (view, mut cx) = first(&fake, cx);
        let cx = &mut cx;
        view.update_in(cx, |v, window, cx| {
            v.set_place(Place::Unaccounted, window, cx);
        });
        cx.run_until_parked();
        // The page is there before the answer is.
        assert!(cx.debug_bounds("unaccounted-page").is_some());
        assert_eq!(lines(&view, cx).len(), 4);
        assert!(reasons(&view, cx).contains(strings::MAYBE_RESTORE_POINTS));
        fake.run_jobs(cx);
        let now = lines(&view, cx);
        assert_eq!(now[0], "Restore points, 40.0 GiB");
        assert!(now[4].starts_with("Counted too much"), "{now:?}");
        assert!(!reasons(&view, cx).contains(strings::MAYBE_RESTORE_POINTS));
    }

    /// With 30 MiB in the folder of the restore points.
    fn with_restore_points(root: &str) -> Tree {
        let u = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let sizes = Sizes {
            allocated: 30 * MIB,
            logical: 30 * MIB,
        };
        let none = NodeFlags::empty();
        let mut b = TreeBuilder::new(0, &u(root.trim_end_matches('\\')));
        b.push_dir(1, 0, &u(RESTORE_POINTS_IN), 0, none);
        b.push_file(1, &u("{1}{2}"), sizes, 0, none, None);
        b.build()
    }

    #[gpui::test]
    fn restore_points_lead_to_files_after_an_mft_scan(cx: &mut TestAppContext) {
        fn scan(root: &str) -> ScanResult {
            ScanResult {
                tree: with_restore_points(root),
                ..usual_mft(root)
            }
        }
        let fake = Fake::with(&[C]);
        fake.run_as(true, true);
        fake.set_settings(settings);
        let (view, mut cx) = open_with(scan, &fake, cx);
        let cx = &mut cx;
        // Even if the settings are known, they are no part here.
        view.update_in(cx, |v, window, cx| v.set_place(Place::Cleanup, window, cx));
        fake.run_jobs(cx);
        view.update_in(cx, |v, window, cx| {
            v.set_place(Place::Unaccounted, window, cx);
        });
        assert_eq!(lines(&view, cx).len(), 4);
        click("restore-points-in-files", &fake, cx);
        assert_eq!(place(&view, cx), Place::Files);
        assert_eq!(rows(&view, cx), [format!("*{RESTORE_POINTS_IN}")]);
    }

    #[gpui::test]
    fn seen_restore_points_are_not_counted_twice(cx: &mut TestAppContext) {
        // A Walk Scan that could open the folder.
        fn scan(root: &str) -> ScanResult {
            ScanResult {
                tree: with_restore_points(root),
                ..usual(root)
            }
        }
        let fake = Fake::with(&[C]);
        fake.run_as(true, true);
        fake.set_settings(settings);
        let (view, cx) = open_with(scan, &fake, cx);
        assert_eq!(lines(&view, &cx).len(), 4);
        assert!(!reasons(&view, &cx).contains(strings::MAYBE_RESTORE_POINTS));
    }

    #[gpui::test]
    fn a_change_during_the_scan_is_named(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (view, cx) = open_with(usual, &fake, cx);
        page(&view, &cx, |v, _| {
            let notes = |changed| {
                let mut b = v.scanned.result.breakdown.clone();
                b.notes.changed = changed;
                v.notes(&b).concat()
            };
            assert!(notes(Some(800 << 20)).contains("grew by 800.0 MiB"));
            assert!(notes(Some(-(2 << 20))).contains("shrank by 2.0 MiB"));
            assert_eq!(notes(Some(8192)), "");
            assert_eq!(notes(None), "");
        });
    }

    #[gpui::test]
    fn network_volume_has_one_line(cx: &mut TestAppContext) {
        fn scan(root: &str) -> ScanResult {
            made_of(tree_of(root, 0), 50, Vec::new())
        }
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(VolumeInfo {
            kind: VolumeKind::Network,
            ..numbered(C)
        }));
        let (view, cx) = open_with(scan, &fake, cx);
        assert_eq!(lines(&view, &cx), ["Not explained, 50.0 MiB"]);
        assert_eq!(reasons(&view, &cx), strings::NOTHING_ABOUT_NETWORK);
    }

    #[gpui::test]
    fn reachable_by_keyboard(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_settings(settings);
        let (view, mut cx) = open_with(usual, &fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        // What Tab does; the frame that binds it is not in this test. A button
        // is pressed when the key goes up again.
        let press = |nth: usize, cx: &mut VisualTestContext| {
            for _ in 0..nth {
                cx.update(|window, cx| window.focus_next(cx));
                cx.run_until_parked();
            }
            cx.simulate_keystrokes("enter");
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
            });
        };
        // The way back, and the setting after it.
        press(1, cx);
        assert_eq!(place(&view, cx), Place::Overview);
        view.update_in(cx, |v, window, cx| {
            v.set_place(Place::Unaccounted, window, cx);
        });
        cx.run_until_parked();
        press(2, cx);
        fake.run_jobs(cx);
        assert_eq!(place(&view, cx), Place::Cleanup);
    }
}

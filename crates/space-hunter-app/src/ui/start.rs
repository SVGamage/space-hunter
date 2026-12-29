//! The Volume list.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, FontWeight, Role, SharedString, Stateful, Window, div, px,
    relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::popover::Popover;
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme, Icon, IconName};
use space_hunter_core::scan::ScanPhase;
use space_hunter_core::view::format::{count, display_name};
use space_hunter_core::volume::{VolumeEntry, VolumeInfo, VolumeKind};

use super::Shell;
use super::icons::Extra;
use super::parts::{
    Fill, InSight, button, chip, figure_of, fill, heading, meter, notice, opens, raised, scrolling,
    subheading, text,
};
use super::sidebar::{Page, volume_icon};
use super::theme::{FIGURE, PART, SMALL};
use super::volume::Place;
use crate::session::{Session, VolumeState, root_of};
use crate::strings;

/// `C: Windows`.
pub fn volume_name(root: &str, label: &str) -> String {
    let label: Vec<u16> = label.encode_utf16().collect();
    let letter = root.trim_end_matches('\\');
    format!("{letter} {}", display_name(&label)).trim().into()
}

impl Shell {
    pub(super) fn start_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let volumes = session.volumes().to_vec();
        let listing = session.is_listing();
        let any_ntfs = volumes
            .iter()
            .any(|v| matches!(v, VolumeEntry::Ready(v) if v.is_ntfs()));
        let faster_as_admin = any_ntfs && !session.elevated();
        let (left, busy) = (session.left_to_scan().len(), session.busy_count());

        let mut head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(heading(strings::ALL_VOLUMES).flex_1());
        if busy > 1 {
            let cancel_all = cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| s.cancel_all(cx));
            });
            head = head.child(button("cancel-all", strings::CANCEL_ALL).on_click(cancel_all));
        }
        if left + busy > 1 && left > 0 {
            let scan_all = cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| s.scan_all(cx));
            });
            let scan_all = button("scan-all", strings::SCAN_ALL)
                .icon(Extra::ScanSearch)
                .on_click(scan_all);
            head = head.child(scan_all);
        }
        let mut page = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .max_w(px(1100.))
            .child(head);
        if session.other_account() {
            let icon = IconName::TriangleAlert;
            page = page.child(notice("other-account", icon, strings::OTHER_ACCOUNT, cx));
        }
        let muted = cx.theme().muted_foreground;
        if volumes.is_empty() && listing {
            page = page
                .child(text("none", strings::LOOKING_FOR_VOLUMES).text_color(muted))
                .children((0..3).map(|_| placeholder(cx)));
        } else if volumes.is_empty() {
            page = page
                .child(text("none", strings::NO_VOLUMES))
                .child(text("none-help", strings::NO_VOLUMES_HELP).text_color(muted));
        }
        let nothing_yet = volumes.iter().all(|v| {
            let state = session.state(root_of(v));
            matches!(state, VolumeState::Idle | VolumeState::Failed(_))
        });
        if nothing_yet && !volumes.is_empty() {
            page = page.child(about_scans(cx));
        }
        let first = nothing_yet.then(|| fullest(&volumes)).flatten();
        let mut rows = raised(cx);
        for (i, v) in volumes.iter().enumerate() {
            let row = match v {
                VolumeEntry::Ready(info) => {
                    self.volume_row(info, first == Some(info.root.as_str()), cx)
                }
                VolumeEntry::NoAnswer { .. } => {
                    let id = |what: &str| part(what, root_of(v));
                    let why = if listing {
                        strings::WAITING_FOR_ANSWER
                    } else {
                        strings::NOT_ANSWERING
                    };
                    row(IconName::HardDrive.into(), cx)
                        .child(names(name(id("name"), volume_name(root_of(v), ""))))
                        .child(text(id("why"), why).flex_1().min_w_0().text_color(muted))
                        .into_any_element()
                }
            };
            let line = cx.theme().border;
            let row = div()
                .when(i > 0, |row| row.border_t_1().border_color(line))
                .child(row);
            rows = rows.child(InSight::new(part("card", root_of(v)), &self.scroll, row));
        }
        if !volumes.is_empty() {
            page = page.child(rows);
        }
        if faster_as_admin {
            let restart = self.restart(cx);
            page = page.child(InSight::new("restart-card", &self.scroll, restart));
        }
        scrolling("start-page", &self.scroll, page).into_any_element()
    }

    /// The way to administrator rights, and what they are good for.
    fn restart(&self, cx: &mut Context<Self>) -> Div {
        let click = cx.listener(|this, _, _, cx| this.restart_as_admin(cx));
        let why = why_restart(self.session.read(cx));
        notice("faster", Extra::Shield, why, cx)
            .child(button("restart", strings::RESTART_AS_ADMIN).on_click(click))
    }

    /// The new window scans the Volume that is shown.
    pub(super) fn restart_as_admin(&self, cx: &mut Context<Self>) {
        let root = self.shown().map(str::to_string);
        self.session
            .update(cx, |s, cx| s.restart_as_admin(root.as_deref(), cx));
    }

    /// Says in the title bar that Scans could be faster. Pressed, it says why
    /// and offers it.
    pub(super) fn rights(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let session = self.session.read(cx);
        if session.elevated() {
            return None;
        }
        let offer = if session.is_restarting() {
            strings::RESTARTING
        } else {
            strings::SCAN_FASTER
        };
        let chip = chip("rights", Extra::Shield, strings::NORMAL_USER)
            .accessibility_label(strings::say(strings::NORMAL_USER, offer))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().link)
                    .child(offer),
            );
        let shell = cx.entity();
        let popover = Popover::new("about-rights")
            .trigger(opens(chip))
            .content(move |_, _, cx| {
                let why = why_restart(shell.read(cx).session.read(cx));
                let shell = shell.clone();
                let click = cx.listener(move |popover, _, window, cx| {
                    popover.dismiss(window, cx);
                    shell.update(cx, |shell, cx| shell.restart_as_admin(cx));
                });
                div()
                    .debug_selector(|| "about-rights".into())
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .max_w(px(300.))
                    .child(text("faster", why).debug_selector(|| "faster".into()))
                    .child(button("restart", strings::RESTART_AS_ADMIN).on_click(click))
            });
        Some(popover)
    }

    fn volume_row(&self, v: &VolumeInfo, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = |what: &str| part(what, &v.root);
        let used = v.used_bytes();
        let share = used as f32 / v.total_bytes.max(1) as f32;
        let level = fill(used, v.total_bytes);
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let (free, of) = strings::free_of(v.free_bytes, v.total_bytes);
        let almost_full = level == Fill::AlmostFull;
        let label = name(id("name"), volume_name(&v.root, &v.label));
        let what = names(label.truncate()).child(
            text(id("fs"), v.file_system.clone())
                .text_size(SMALL)
                .text_color(muted),
        );
        let space = div()
            .id(id("free"))
            .role(Role::Label)
            .aria_value(format!("{free} {of}"))
            .flex()
            .flex_wrap()
            .gap_x_1()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(almost_full, |free| free.text_color(danger))
                    .child(free),
            )
            .child(div().text_color(muted).child(of));
        let full = almost_full.then(|| {
            text(id("almost-full"), strings::ALMOST_FULL)
                .debug_selector(|| id("almost-full").to_string())
                .flex_none()
                .text_color(danger)
        });
        let space = div()
            .flex()
            .flex_wrap()
            .justify_between()
            .gap_x_3()
            .child(space)
            .children(full);
        let bar = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(space)
            .child(meter(share, level, cx))
            .child(
                div()
                    .flex()
                    .text_size(SMALL)
                    .child(self.scan_line(&v.root, cx)),
            );
        row(volume_icon(v.kind), cx)
            .child(what)
            .child(bar)
            .child(self.scan_buttons(&v.root, first, cx))
            .into_any_element()
    }

    /// The page of a Volume that has no Scan to show: what a Scan does, how
    /// it is going, or why it failed.
    pub(super) fn scan_page(&self, root: &str, cx: &mut Context<Self>) -> AnyElement {
        let state = self.session.read(cx).state(root);
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let mut panel = raised(cx)
            .debug_selector(|| "scan-panel".into())
            .max_w(px(720.))
            .p_6()
            .flex()
            .flex_col()
            .gap_4();
        let volume = self.session.read(cx).volume(root);
        if let Some(v) = volume.filter(|_| !matches!(state, VolumeState::Scanning { .. })) {
            let used = v.used_bytes();
            let share = used as f32 / v.total_bytes.max(1) as f32;
            panel = panel.child(meter(share, fill(used, v.total_bytes), cx));
        }
        panel = match state {
            VolumeState::Idle => panel.child(text("about-scan", strings::ABOUT_SCANS)),
            VolumeState::Queued => panel.child(text("queued", strings::QUEUED)),
            VolumeState::Failed(why) => panel
                .child(subheading("failed", strings::SCAN_FAILED))
                .child(
                    text("why-failed", why)
                        .debug_selector(|| "why-failed".into())
                        .text_color(danger),
                ),
            VolumeState::Scanning { progress, started } => {
                let building = progress.phase() == ScanPhase::Building;
                let fraction = progress.fraction().filter(|_| !building);
                let doing = if building {
                    strings::BUILDING
                } else if fraction.is_none() && cx.reduce_motion() {
                    // Nothing moves that would say so.
                    strings::STILL_SCANNING
                } else {
                    strings::READING
                };
                let sofar = strings::so_far(progress.bytes(), started.elapsed());
                let entries = count(progress.entries());
                panel
                    .child(figure_of(FIGURE, strings::ENTRIES_FOUND, entries, cx))
                    .child(self.progress_bar(root, fraction, cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_between()
                            .gap_x_4()
                            .text_color(muted)
                            .child(text("doing", doing))
                            .child(text("so-far", sofar)),
                    )
            }
            // It has a page of its own.
            VolumeState::Ready(_) => panel,
        };
        panel
            .child(div().flex().child(self.scan_buttons(root, true, cx)))
            .into_any_element()
    }

    fn progress_bar(&self, root: &str, fraction: Option<f32>, cx: &App) -> Progress {
        Progress::new(part("progress", root))
            .accessibility_label(strings::on_volume(strings::SCAN, &self.name_of(root, cx)))
            .loading(fraction.is_none())
            .value(fraction.unwrap_or(0.0) * 100.0)
    }

    /// Says once that a Scan has ended. Not what the user did, such as
    /// cancelling it.
    pub(super) fn announce_scans(&mut self, cx: &App) {
        let session = self.session.read(cx);
        let was = std::mem::take(&mut self.scanning);
        for root in session.volumes().iter().map(root_of) {
            match session.state(root) {
                VolumeState::Scanning { .. } => {
                    if !was.iter().any(|r| r == root) {
                        // Or the same words as before would not be read out.
                        self.announced = SharedString::default();
                    }
                    self.scanning.push(root.into());
                }
                VolumeState::Ready(_) if was.iter().any(|r| r == root) => {
                    self.announced = strings::scan_done(&self.name_of(root, cx)).into();
                }
                VolumeState::Failed(why) if was.iter().any(|r| r == root) => {
                    let name = self.name_of(root, cx);
                    self.announced = strings::scan_failed(&name, &why).into();
                }
                _ => {}
            }
        }
    }

    /// How the Scan of a Volume is doing.
    pub(super) fn scan_line(&self, root: &str, cx: &App) -> AnyElement {
        let session = self.session.read(cx);
        let id = |what: &str| part(what, root);
        let (danger, muted) = (cx.theme().danger, cx.theme().muted_foreground);
        let line = |what: SharedString| text(id("state"), what).flex_1().min_w_0();
        match session.state(root) {
            VolumeState::Idle => line(strings::NOT_SCANNED.into()).text_color(muted),
            VolumeState::Queued => line(strings::QUEUED.into()).text_color(muted),
            VolumeState::Failed(why) => line(why.into()).text_color(danger),
            VolumeState::Ready(scanned) => {
                let r = &scanned.result;
                line(strings::scanned_in(r.method, r.elapsed).into()).text_color(muted)
            }
            VolumeState::Scanning { progress, started } => {
                let building = progress.phase() == ScanPhase::Building;
                let fraction = progress.fraction().filter(|_| !building);
                let doing: String = if building {
                    strings::BUILDING.into()
                } else {
                    let (entries, bytes) = (progress.entries(), progress.bytes());
                    strings::scan_progress(entries, bytes, started.elapsed())
                };
                let bar = self.progress_bar(root, fraction, cx);
                return div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(bar)
                    .child(line(doing.into()).text_color(muted))
                    .into_any_element();
            }
        }
        .into_any_element()
    }

    /// Scans it, and shows how that goes.
    pub(super) fn start_scan(&mut self, root: &str, window: &mut Window, cx: &mut Context<Self>) {
        let from_list = self.page == Page::Volumes;
        self.scan_from_list = from_list.then(|| root.into());
        self.go(Page::Volume(root.into()), window, cx);
        self.session.update(cx, |s, cx| s.scan(root, cx));
    }

    /// Leads back to where the Scan was started.
    pub(super) fn cancel_scan(&mut self, root: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| s.cancel_scan(root, cx));
        if self.scan_from_list.take().as_deref() == Some(root) {
            self.go(Page::Volumes, window, cx);
        }
    }

    fn name_of(&self, root: &str, cx: &App) -> String {
        let volume = self.session.read(cx).volume(root);
        volume_name(root, volume.map_or("", |v| &v.label))
    }

    /// What can be done about the Scan of a Volume. On the Volume's own page
    /// there is no need to open it. `first` is where to begin.
    pub(super) fn scan_buttons(
        &self,
        root: &str,
        first: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own_page = self.shown().is_some();
        let name = self.name_of(root, cx);
        let act = |what: &str, label: &'static str| {
            let id = part(what, root);
            Button::new(id.clone())
                .debug_selector(move || id.to_string())
                .label(label)
                .accessibility_label(strings::on_volume(label, &name))
        };
        let at = root.to_string();
        let scan = cx.listener(move |this, _, window, cx| this.start_scan(&at, window, cx));
        let session = self.session.read(cx);
        let row = div().flex_none().flex().items_center().gap_2();
        match session.state(root) {
            VolumeState::Idle => row.child(
                act("scan", strings::SCAN)
                    .icon(Extra::ScanSearch)
                    .when(first, ButtonVariants::primary)
                    .on_click(scan),
            ),
            VolumeState::Queued | VolumeState::Scanning { .. } => {
                let root = root.to_string();
                let cancel =
                    cx.listener(move |this, _, window, cx| this.cancel_scan(&root, window, cx));
                row.child(act("cancel", strings::CANCEL).on_click(cancel))
            }
            VolumeState::Ready(_) => {
                let again = act("again", strings::SCAN_AGAIN)
                    .icon(IconName::RefreshCw)
                    .on_click(scan);
                if own_page {
                    // Nothing else on the Overview leads on then.
                    let here = self.view().map(|view| view.read(cx).place());
                    let only = session.is_out_of_date(root) && here == Some(Place::Overview);
                    let again = again.when(only, ButtonVariants::primary);
                    return row.child(again).into_any_element();
                }
                let last = session.last_scanned() == Some(root);
                let open = {
                    let root = root.to_string();
                    cx.listener(move |this, _, window, cx| {
                        this.go(Page::Volume(root.clone()), window, cx);
                    })
                };
                row.child(again.ghost()).child(
                    act("open", strings::OPEN)
                        .when(last, ButtonVariants::primary)
                        .on_click(open),
                )
            }
            VolumeState::Failed(_) => {
                let again = act("scan", strings::SCAN_AGAIN);
                row.child(again.when(first, ButtonVariants::primary).on_click(scan))
            }
        }
        .into_any_element()
    }
}

/// What administrator rights are good for, or that Windows is being asked.
fn why_restart(session: &Session) -> &'static str {
    if session.is_restarting() {
        strings::RESTARTING
    } else {
        strings::FASTER_AS_ADMIN
    }
}

/// The id of a part of a Volume's card.
fn part(what: &str, root: &str) -> SharedString {
    format!("{what}-{root}").into()
}

fn name(id: SharedString, name: String) -> Stateful<Div> {
    text(id, name)
        .text_size(PART)
        .font_weight(FontWeight::SEMIBOLD)
}

/// Of a Volume, one above the other.
fn names(name: impl IntoElement) -> Div {
    div()
        .flex_none()
        .w(relative(0.26))
        .flex()
        .flex_col()
        .child(name)
}

/// One Volume.
fn row(icon: Icon, cx: &App) -> Div {
    let icon = icon.flex_none().text_color(cx.theme().muted_foreground);
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py_4()
        .child(icon)
}

/// For who has not seen one yet.
fn about_scans(cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .debug_selector(|| "about-scans".into())
        .flex()
        .flex_col()
        .gap_1()
        .child(subheading("find-out", strings::FIND_OUT))
        .child(text("about-scans", strings::ABOUT_SCANS).text_color(muted))
}

/// The fixed Volume that is most in need of a Scan.
fn fullest(volumes: &[VolumeEntry]) -> Option<&str> {
    let fixed = volumes.iter().filter_map(|v| match v {
        VolumeEntry::Ready(v) if v.kind == VolumeKind::Fixed => Some(v),
        VolumeEntry::Ready(_) | VolumeEntry::NoAnswer { .. } => None,
    });
    let share =
        |v: &VolumeInfo| u128::from(v.used_bytes()) * 1_000_000 / u128::from(v.total_bytes.max(1));
    // The first of those that are as full.
    let fullest = fixed.rev().max_by_key(|v| share(v));
    fullest.map(|v| v.root.as_str())
}

/// Where a Volume will be, while they are looked for.
fn placeholder(cx: &App) -> Div {
    raised(cx).h(px(98.))
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use gpui_component as component;

    use super::*;
    use crate::session::testing::{Fake, volume};

    fn page<'a>(
        fake: &Fake,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Session>, Entity<Shell>, &'a mut VisualTestContext) {
        cx.update(component::init);
        cx.update(super::super::init);
        let session = fake.session(cx);
        let s = session.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
        fake.run_jobs(cx);
        cx.run_until_parked();
        (session, shell, cx)
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn is_there(selector: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(selector).is_some()
    }

    #[gpui::test]
    fn first_start_says_that_a_scan_only_reads(cx: &mut TestAppContext) {
        assert!(strings::ABOUT_SCANS.contains("only reads"));
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, _, cx) = page(&fake, cx);
        assert!(is_there("about-scans", cx));
        click("scan-all", cx);
        fake.run_jobs(cx);
        assert!(!is_there("about-scans", cx));
    }

    #[test]
    fn the_fullest_drive_of_the_pc_comes_first() {
        let stick = VolumeEntry::Ready(VolumeInfo {
            kind: VolumeKind::Removable,
            ..match drive("F:\\", 0) {
                VolumeEntry::Ready(v) => v,
                VolumeEntry::NoAnswer { .. } => unreachable!(),
            }
        });
        let all = [drive("C:\\", 300 << 30), drive("D:\\", 20 << 30), stick];
        assert_eq!(fullest(&all), Some("D:\\"));
        assert_eq!(fullest(&all[2..]), None);
    }

    #[gpui::test]
    fn scan_shows_its_progress_on_the_volumes_page(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, shell, cx) = page(&fake, cx);
        click("scan-C:\\", cx);
        shell.read_with(cx, |s, _| assert_eq!(s.shown(), Some("C:\\")));
        assert!(is_there("scan-panel", cx) && is_there("figure", cx));
        assert!(is_there("cancel-C:\\", cx));
        fake.run_jobs(cx);
        assert!(!is_there("scan-panel", cx) && is_there("bar-0", cx));
    }

    #[gpui::test]
    fn scan_all_stays_on_the_list(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, shell, cx) = page(&fake, cx);
        click("scan-all", cx);
        fake.run_jobs(cx);
        shell.read_with(cx, |s, _| assert_eq!(s.page, Page::Volumes));
    }

    #[gpui::test]
    fn a_cancelled_scan_leads_back(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, shell, cx) = page(&fake, cx);
        click("scan-C:\\", cx);
        click("cancel-C:\\", cx);
        shell.read_with(cx, |s, _| assert_eq!(s.page, Page::Volumes));
        // From its own page it stays there.
        click("side-C:\\", cx);
        click("scan-C:\\", cx);
        click("cancel-C:\\", cx);
        shell.read_with(cx, |s, _| assert_eq!(s.shown(), Some("C:\\")));
        assert!(is_there("scan-C:\\", cx));
    }

    #[gpui::test]
    fn a_failed_scan_says_why(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.fail("C:\\");
        let (_, _, cx) = page(&fake, cx);
        click("scan-C:\\", cx);
        fake.run_jobs(cx);
        assert!(is_there("why-failed", cx) && is_there("scan-C:\\", cx));
    }

    #[gpui::test]
    fn the_end_is_announced_once(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (session, shell, cx) = page(&fake, cx);
        let said = |cx: &VisualTestContext| shell.read_with(cx, |s, _| s.announced.to_string());
        for _ in 0..2 {
            click(
                if said(cx).is_empty() {
                    "scan-C:\\"
                } else {
                    "again-C:\\"
                },
                cx,
            );
            assert_eq!(said(cx), "");
            fake.run_jobs(cx);
            assert_eq!(said(cx), strings::scan_done("C: Data"));
        }
        session.update(cx, |s, cx| {
            s.scan("C:\\", cx);
        });
        cx.run_until_parked();
        click("cancel-C:\\", cx);
        assert_eq!(said(cx), "");
    }

    fn drive(root: &str, free: u64) -> VolumeEntry {
        VolumeEntry::Ready(VolumeInfo {
            free_bytes: free,
            total_bytes: 1000 << 30,
            ..volume(root)
        })
    }

    #[test]
    fn free_space_is_shown() {
        let (free, of) = strings::free_of(88 << 30, 500 << 30);
        assert_eq!((&*free, &*of), ("88.0 GiB free", "of 500.0 GiB"));
    }

    #[gpui::test]
    fn nearly_full_says_so(cx: &mut TestAppContext) {
        let fake = Fake::with(&[]);
        fake.add(drive("C:\\", 30 << 30));
        fake.add(drive("D:\\", 70 << 30));
        let (_, _, cx) = page(&fake, cx);
        assert!(cx.debug_bounds("almost-full-C:\\").is_some());
        assert!(cx.debug_bounds("almost-full-D:\\").is_none());
    }

    #[gpui::test]
    fn states_offer_the_right_button(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        fake.fail("E:\\");
        let (session, _, cx) = page(&fake, cx);
        let offers = |root: &str, cx: &mut VisualTestContext| {
            let mut offers = Vec::new();
            for what in ["scan", "cancel", "again", "open"] {
                // A selector lives as long as the program.
                let id: &'static str = Box::leak(format!("{what}-{root}").into_boxed_str());
                if cx.debug_bounds(id).is_some() {
                    offers.push(what);
                }
            }
            offers
        };
        assert_eq!(offers("C:\\", cx), ["scan"]);
        session.update(cx, |s, cx| s.scan_all(cx));
        cx.run_until_parked();
        // One is being scanned, the other waits.
        assert_eq!(offers("C:\\", cx), ["cancel"]);
        assert_eq!(offers("D:\\", cx), ["cancel"]);
        fake.run_jobs(cx);
        assert_eq!(offers("C:\\", cx), ["again", "open"]);
        assert_eq!(offers("E:\\", cx), ["scan"]);
    }

    /// Only the Volume scanned last has a coloured button.
    #[gpui::test]
    fn one_accent_button_at_most(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        fake.fail("E:\\");
        let (session, _, cx) = page(&fake, cx);
        let last = |cx: &VisualTestContext| {
            session.read_with(cx, |s, _| s.last_scanned().map(str::to_string))
        };
        assert_eq!(last(cx), None);
        session.update(cx, |s, cx| s.scan_all(cx));
        fake.run_jobs(cx);
        // The one after it failed.
        assert_eq!(last(cx).as_deref(), Some("D:\\"));
        session.update(cx, |s, cx| s.scan("C:\\", cx));
        fake.run_jobs(cx);
        assert_eq!(last(cx).as_deref(), Some("C:\\"));
    }
}

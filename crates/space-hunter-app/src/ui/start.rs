//! The Volume list.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Role, SharedString, Stateful, Window,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme, Icon, IconName};
use space_hunter_core::scan::ScanPhase;
use space_hunter_core::view::format::display_name;
use space_hunter_core::volume::{VolumeEntry, VolumeInfo};

use super::Shell;
use super::icons::Extra;
use super::parts::{Fill, InSight, button, fill, heading, meter, notice, raised, scrolling, text};
use super::sidebar::{Page, volume_icon};
use super::theme::PART;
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
        for v in &volumes {
            let card = match v {
                VolumeEntry::Ready(info) => self.volume_card(info, cx),
                VolumeEntry::NoAnswer { .. } => {
                    let id = |what: &str| part(what, root_of(v));
                    let why = if listing {
                        strings::WAITING_FOR_ANSWER
                    } else {
                        strings::NOT_ANSWERING
                    };
                    let what = div()
                        .flex_1()
                        .min_w_0()
                        .child(name(id("name"), volume_name(root_of(v), "")))
                        .child(text(id("why"), why).text_color(muted));
                    card(IconName::HardDrive.into(), cx)
                        .child(what)
                        .into_any_element()
                }
            };
            page = page.child(InSight::new(part("card", root_of(v)), &self.scroll, card));
        }
        if faster_as_admin {
            let restart = self.restart(None, cx);
            page = page.child(InSight::new("restart-card", &self.scroll, restart));
        }
        scrolling("start-page", &self.scroll, page).into_any_element()
    }

    /// The way to administrator rights, and what they are good for. The new
    /// window scans `root`.
    pub(super) fn restart(&self, root: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let waiting = session.is_restarting();
        let error = session.restart_error().map(str::to_string);
        let danger = cx.theme().danger;
        let root = root.map(str::to_string);
        let click = cx.listener(move |this, _, _, cx| {
            this.session
                .update(cx, |s, cx| s.restart_as_admin(root.as_deref(), cx));
        });
        let why = if waiting {
            strings::RESTARTING
        } else {
            strings::FASTER_AS_ADMIN
        };
        let row = notice("faster", Extra::Shield, why, cx)
            .child(button("restart", strings::RESTART_AS_ADMIN).on_click(click));
        let error = error.map(|e| text("restart-error", e).text_color(danger));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(row)
            .children(error)
            .into_any_element()
    }

    fn volume_card(&self, v: &VolumeInfo, cx: &mut Context<Self>) -> AnyElement {
        let id = |what: &str| part(what, &v.root);
        let used = v.used_bytes();
        let share = used as f32 / v.total_bytes.max(1) as f32;
        let level = fill(used, v.total_bytes);
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let (free, of) = strings::free_of(v.free_bytes, v.total_bytes);
        let almost_full = level == Fill::AlmostFull;
        let label = name(id("name"), volume_name(&v.root, &v.label));
        let head = div()
            .flex()
            .items_baseline()
            .gap_2()
            .child(label.min_w_0().truncate())
            .child(text(id("fs"), v.file_system.clone()).text_color(muted))
            .child(div().flex_1())
            .child(
                div()
                    .id(id("free"))
                    .role(Role::Label)
                    .aria_value(format!("{free} {of}"))
                    .flex_none()
                    .flex()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(almost_full, |free| free.text_color(danger))
                            .child(free),
                    )
                    .child(div().text_color(muted).child(of)),
            );
        let full = almost_full.then(|| {
            text(id("almost-full"), strings::ALMOST_FULL)
                .debug_selector(|| id("almost-full").to_string())
                .flex_none()
                .text_color(danger)
        });
        let state = div()
            .flex()
            .gap_3()
            .children(full)
            .child(self.scan_line(&v.root, cx));
        let what = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(head)
            .child(meter(share, level, cx))
            .child(state);
        card(volume_icon(v.kind), cx)
            .child(what)
            .child(self.scan_buttons(&v.root, cx))
            .into_any_element()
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
                let name = self.name_of(root, cx);
                let bar = Progress::new(id("progress"))
                    .accessibility_label(strings::on_volume(strings::SCAN, &name))
                    .loading(fraction.is_none())
                    .value(fraction.unwrap_or(0.0) * 100.0);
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

    fn name_of(&self, root: &str, cx: &App) -> String {
        let volume = self.session.read(cx).volume(root);
        volume_name(root, volume.map_or("", |v| &v.label))
    }

    /// What can be done about the Scan of a Volume. On the Volume's own page
    /// there is no need to open it, and the first Scan is the main thing.
    pub(super) fn scan_buttons(&self, root: &str, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let own_page = self.shown().is_some();
        let name = self.name_of(root, cx);
        let act = |what: &str, label: &'static str| {
            let id = part(what, root);
            Button::new(id.clone())
                .debug_selector(move || id.to_string())
                .label(label)
                .accessibility_label(strings::on_volume(label, &name))
        };
        let on_click = |act: fn(&mut Session, &str, &mut Context<Session>)| {
            let (session, root) = (self.session.clone(), root.to_string());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                session.update(cx, |s, cx| act(s, &root, cx));
            }
        };
        let row = div().flex_none().flex().items_center().gap_2();
        match session.state(root) {
            VolumeState::Idle => row.child(
                act("scan", strings::SCAN)
                    .icon(Extra::ScanSearch)
                    .when(own_page, ButtonVariants::primary)
                    .on_click(on_click(Session::scan)),
            ),
            VolumeState::Queued | VolumeState::Scanning { .. } => {
                row.child(act("cancel", strings::CANCEL).on_click(on_click(Session::cancel_scan)))
            }
            VolumeState::Ready(_) => {
                let again = act("again", strings::SCAN_AGAIN)
                    .icon(IconName::RefreshCw)
                    .on_click(on_click(Session::scan));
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
                row.child(act("scan", strings::SCAN_AGAIN).on_click(on_click(Session::scan)))
            }
        }
        .into_any_element()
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

fn card(icon: Icon, cx: &App) -> Div {
    let icon = div()
        .flex_none()
        .size(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(cx.theme().radius)
        .bg(cx.theme().muted)
        .child(icon);
    raised(cx).flex().items_center().gap_4().p_4().child(icon)
}

/// Where a Volume will be, while they are looked for.
fn placeholder(cx: &App) -> Div {
    raised(cx).h(px(98.))
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use gpui_component as component;

    use super::*;
    use crate::session::testing::{Fake, volume};

    fn page<'a>(
        fake: &Fake,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Session>, &'a mut VisualTestContext) {
        cx.update(component::init);
        cx.update(super::super::init);
        let session = fake.session(cx);
        let s = session.clone();
        let (_, cx) = cx.add_window_view(|window, cx| Shell::new(s, window, cx));
        fake.run_jobs(cx);
        (session, cx)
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
        let (_, cx) = page(&fake, cx);
        assert!(cx.debug_bounds("almost-full-C:\\").is_some());
        assert!(cx.debug_bounds("almost-full-D:\\").is_none());
    }

    #[gpui::test]
    fn states_offer_the_right_button(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        fake.fail("E:\\");
        let (session, cx) = page(&fake, cx);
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
        let (session, cx) = page(&fake, cx);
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

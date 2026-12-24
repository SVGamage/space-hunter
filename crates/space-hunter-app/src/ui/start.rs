//! The Volume list.

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Context, SharedString, Window, div, px, relative};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::progress::Progress;
use gpui_component::scroll::ScrollableElement;
use gpui_component::{ActiveTheme, Sizable};
use space_hunter_core::scan::ScanPhase;
use space_hunter_core::view::format::display_name;
use space_hunter_core::volume::{VolumeEntry, VolumeInfo};

use super::settings::SettingsView;
use super::{Shell, heading, text};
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

        let mut page = div().flex().flex_col().gap_3().p_6().max_w(px(760.));
        let settings = cx.listener(|this, _, _, cx| {
            let session = this.session.clone();
            this.settings = Some(cx.new(|cx| SettingsView::new(session, cx)));
            cx.notify();
        });
        page = page.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(heading(strings::VOLUMES))
                .child(button("settings", strings::SETTINGS_AND_ABOUT).on_click(settings)),
        );
        if session.other_account() {
            page = page.child(
                text("other-account", strings::OTHER_ACCOUNT)
                    .debug_selector(|| "other-account".into())
                    .p_3()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(cx.theme().warning),
            );
        }
        if volumes.is_empty() {
            let what = if listing {
                strings::LOOKING_FOR_VOLUMES
            } else {
                strings::NO_VOLUMES
            };
            page = page.child(text("none", what));
        }
        for v in &volumes {
            page = page.child(match v {
                VolumeEntry::Ready(info) => self.volume_card(info, cx),
                VolumeEntry::NoAnswer { .. } => {
                    let id = |what: &str| part(what, root_of(v));
                    let why = if listing {
                        strings::WAITING_FOR_ANSWER
                    } else {
                        strings::NOT_ANSWERING
                    };
                    let muted = cx.theme().muted_foreground;
                    card(cx)
                        .child(text(id("name"), volume_name(root_of(v), "")))
                        .child(text(id("why"), why).text_color(muted))
                        .into_any_element()
                }
            });
        }
        let mut all = div().flex().gap_2();
        if left + busy > 1 && left > 0 {
            let scan_all = cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| s.scan_all(cx));
            });
            all = all.child(button("scan-all", strings::SCAN_ALL).on_click(scan_all));
        }
        if busy > 1 {
            let cancel_all = cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| s.cancel_all(cx));
            });
            all = all.child(button("cancel-all", strings::CANCEL_ALL).on_click(cancel_all));
        }
        page = page.child(all);
        if faster_as_admin {
            page = page.child(self.restart(None, cx));
        }
        div()
            .flex_1()
            .min_h_0()
            .child(div().size_full().child(page).overflow_y_scrollbar())
            .into_any_element()
    }

    /// The way to administrator rights, and what they are good for. The new
    /// window scans `root`.
    pub(super) fn restart(&self, root: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let waiting = session.is_restarting();
        let error = session.restart_error().map(str::to_string);
        let (danger, muted) = (cx.theme().danger, cx.theme().muted_foreground);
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
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(button("restart", strings::RESTART_AS_ADMIN).on_click(click))
            .child(text("faster", why).flex_1().text_color(muted));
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
        let full = if v.total_bytes > 0 {
            used as f32 / v.total_bytes as f32
        } else {
            0.0
        };
        let theme = cx.theme();
        let (muted, track, bar) = (theme.muted_foreground, theme.muted, theme.primary);
        let head = div()
            .flex()
            .justify_between()
            .child(text(id("name"), volume_name(&v.root, &v.label)))
            .child(text(id("fs"), v.file_system.clone()).text_color(muted));
        let usage = div()
            .h(px(10.))
            .rounded(px(3.))
            .bg(track)
            .child(div().h_full().w(relative(full)).rounded(px(3.)).bg(bar));
        card(cx)
            .child(head)
            .child(usage)
            .child(text(id("used"), strings::used_of(used, v.total_bytes)).text_color(muted))
            .child(self.scan_state(&v.root, cx))
            .into_any_element()
    }

    /// How the Scan of a Volume is doing, and what can be done about it.
    pub(super) fn scan_state(&self, root: &str, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let name = match session.volume(root) {
            Some(v) => volume_name(root, &v.label),
            None => volume_name(root, ""),
        };
        let state = session.state(root);
        let id = |what: &str| part(what, root);
        let act = |what: &str, label: &'static str| {
            Button::new(id(what))
                .debug_selector(|| id(what).to_string())
                .small()
                .label(label)
                .accessibility_label(strings::on_volume(label, &name))
        };
        let on_click = |act: fn(&mut Session, &str, &mut Context<Session>)| {
            let (session, root) = (self.session.clone(), root.to_string());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                session.update(cx, |s, cx| act(s, &root, cx));
            }
        };
        let (danger, muted) = (cx.theme().danger, cx.theme().muted_foreground);
        let row = div().flex().items_center().gap_2();
        match state {
            VolumeState::Idle => row.child(
                act("scan", strings::SCAN)
                    .primary()
                    .on_click(on_click(Session::scan)),
            ),
            VolumeState::Queued => row
                .child(act("cancel", strings::CANCEL).on_click(on_click(Session::cancel_scan)))
                .child(text(id("state"), strings::QUEUED).text_color(muted)),
            VolumeState::Scanning { progress, started } => {
                let building = progress.phase() == ScanPhase::Building;
                let fraction = progress.fraction().filter(|_| !building);
                let doing: String = if building {
                    strings::BUILDING.into()
                } else {
                    let (entries, bytes) = (progress.entries(), progress.bytes());
                    strings::scan_progress(entries, bytes, started.elapsed())
                };
                let bar = Progress::new(id("progress"))
                    .accessibility_label(strings::on_volume(strings::SCAN, &name))
                    .loading(fraction.is_none())
                    .value(fraction.unwrap_or(0.0) * 100.0);
                row.child(act("cancel", strings::CANCEL).on_click(on_click(Session::cancel_scan)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(bar)
                            .child(text(id("state"), doing).text_color(muted)),
                    )
            }
            VolumeState::Ready(scanned) => {
                let open = {
                    let root = root.to_string();
                    cx.listener(move |this, _, window, cx| this.open(&root, window, cx))
                };
                let r = &scanned.result;
                row.when(self.open.is_none(), |row| {
                    row.child(act("open", strings::OPEN).primary().on_click(open))
                })
                .child(act("again", strings::SCAN_AGAIN).on_click(on_click(Session::scan)))
                .child(
                    text(id("state"), strings::scanned_in(r.method, r.elapsed)).text_color(muted),
                )
            }
            VolumeState::Failed(why) => row
                .child(act("scan", strings::SCAN_AGAIN).on_click(on_click(Session::scan)))
                .child(text(id("state"), why).flex_1().text_color(danger)),
        }
        .into_any_element()
    }
}

/// The id of a part of a Volume's card.
fn part(what: &str, root: &str) -> SharedString {
    format!("{what}-{root}").into()
}

pub(super) fn button(id: &'static str, text: &'static str) -> Button {
    Button::new(id).debug_selector(|| id.into()).label(text)
}

fn card(cx: &Context<Shell>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded(px(6.))
        .border_1()
        .border_color(cx.theme().border)
}

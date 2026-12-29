//! The Volume list.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, Pixels, Role, SharedString,
    Stateful, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::scan::{ScanPhase, ScanProgress};
use space_hunter_core::view::format::{count, display_name, size};
use space_hunter_core::volume::{VolumeEntry, VolumeInfo};

use super::icons::Extra;
use super::parts::{
    Fill, InSight, blue_card, button, card, chip, figure_of, fill, fill_colour, heading, notice,
    on_blue_card, opens, scrolling, space_bar, subheading, swatch, tag, text,
};
use super::ring::{drawn_ring, ring, turning_ring};
use super::sidebar::{Page, volume_icon};
use super::theme::{
    BOX_CORNER, FIGURE, HEADLINE, LOW_FIGURE, NOTE, PART, PART_CORNER, SMALL, blue_picture,
    current, edge, part_look, soft_blue, tint, track,
};
use super::volume::Place;
use super::{LEFT, RIGHT, Shell, beside_page};
use crate::session::{Session, VolumeState, root_of, same_volume};
use crate::strings;

/// The cards are at least this wide, and share what is left up to this.
const LEAST_CARD: f32 = 244.;
const WIDEST_CARD: f32 = 360.;
const BETWEEN_CARDS: f32 = 12.;
/// Of the page, which is four of the widest cards.
const WIDEST: Pixels = px(4. * WIDEST_CARD + 3. * BETWEEN_CARDS);
/// Of the buttons on a card.
const ACTION: Pixels = px(36.);
/// Of Cancel on a card. It has the place of the line that says how the Scan
/// is doing, and ends above the buttons that are there afterwards.
const CANCEL: Pixels = px(28.);
/// Of each side of the row below the ring of one Volume. The middle of the
/// page is between them.
const SIDE: Pixels = px(210.);
/// About as wide as "Scan all" with its icon.
const SCAN_ALL_ROOM: Pixels = px(120.);
/// How high a card is about, while there is nothing in it.
const EMPTY_CARD: Pixels = px(400.);
/// In windows lower or narrower than this the rings are smaller.
const LOW_BELOW: Pixels = px(640.);
const NARROW_BELOW: Pixels = px(960.);

/// The rings: how large, and how thick.
type RingSize = (Pixels, Pixels);
const CARD_RING: RingSize = (px(184.), px(18.));
const LOW_CARD_RING: RingSize = (px(136.), px(14.));
/// On the page of one Volume.
const PAGE_RING: RingSize = (px(330.), px(26.));
const LOW_PAGE_RING: RingSize = (px(200.), px(18.));

/// The picture on the blue card: from where it has room, its size, where its
/// middle is, and its rings with where their part begins and how long it is.
const PICTURE_FROM: Pixels = px(860.);
const PICTURE: (Pixels, Pixels) = (px(420.), px(230.));
const PICTURE_MIDDLE: (f32, f32) = (265., 150.);
const PICTURE_RINGS: [(f32, f32, f32); 3] =
    [(334., 0.77, 0.27), (242., 0.91, 0.26), (150., 0.72, 0.33)];
const PICTURE_THICKNESS: Pixels = px(34.);

/// The one button of the page that stands out.
#[derive(Debug, Eq, PartialEq)]
enum MainButton {
    ScanAll,
    /// To scan or to open the Volume with this root.
    Of(String),
}

/// `C: Windows`.
pub fn volume_name(root: &str, label: &str) -> String {
    let label: Vec<u16> = label.encode_utf16().collect();
    let letter = root.trim_end_matches('\\');
    format!("{letter} {}", display_name(&label)).trim().into()
}

impl Shell {
    pub(super) fn start_page(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let nothing_yet = nothing_yet(self.session.read(cx));
        let head = self.start_head(nothing_yet, cx);
        let session = self.session.read(cx);
        let volumes = session.volumes().to_vec();
        let listing = session.is_listing();
        let any_ntfs = volumes
            .iter()
            .any(|v| matches!(v, VolumeEntry::Ready(v) if v.is_ntfs()));
        let faster_as_admin = any_ntfs && !session.elevated();
        let main = self.main_button(cx);
        let room = window.viewport_size().width - beside_page(window);

        let mut page = div()
            .flex()
            .flex_col()
            .gap_3()
            .pl(LEFT)
            .pr(RIGHT)
            .pb_4()
            .max_w(WIDEST + LEFT + RIGHT)
            .child(head);
        if session.other_account() {
            let icon = IconName::TriangleAlert;
            page = page.child(notice("other-account", icon, strings::OTHER_ACCOUNT, cx));
        }
        let muted = cx.theme().muted_foreground;
        if volumes.is_empty() {
            let (what, help) = if listing {
                (strings::LOOKING_FOR_VOLUMES, None)
            } else {
                (strings::NO_VOLUMES, Some(strings::NO_VOLUMES_HELP))
            };
            let help = help.map(|help| text("none-help", help).text_color(muted));
            let says = card(cx)
                .p_5()
                .flex()
                .flex_col()
                .gap_1()
                .child(text("none", what).debug_selector(|| "none".into()))
                .children(help);
            page = page.child(says);
        } else if nothing_yet {
            let all = main == Some(MainButton::ScanAll);
            let invites = self.invitation(all, room, cx);
            page = page.child(InSight::new("invitation-card", &self.scroll, invites));
        } else {
            page = page.children(total_card(&volumes, cx));
        }
        let low = window.viewport_size().height < LOW_BELOW
            || window.viewport_size().width < NARROW_BELOW;
        let ring = if low { LOW_CARD_RING } else { CARD_RING };
        let columns = columns(room, volumes.len());
        if volumes.is_empty() && listing {
            let empty = (0..3).map(|_| card(cx).h(EMPTY_CARD));
            page = page.child(grid(3.min(columns)).children(empty));
        }
        let cards = volumes.iter().map(|v| {
            let card = match v {
                VolumeEntry::Ready(info) => {
                    let first = main == Some(MainButton::Of(info.root.clone()));
                    self.volume_card(info, first, ring, cx)
                }
                VolumeEntry::NoAnswer { root } => silent_card(root, listing, ring, cx),
            };
            InSight::new(part("card", root_of(v)), &self.scroll, card.h_full())
        });
        if !volumes.is_empty() {
            page = page.child(grid(columns).children(cards));
        }
        if faster_as_admin {
            let restart = self.restart(cx);
            page = page.child(InSight::new("restart-card", &self.scroll, restart));
        }
        scrolling("start-page", &self.scroll, page).into_any_element()
    }

    /// The title, how the Scans are doing, and what is for all of them.
    fn start_head(&self, nothing_yet: bool, cx: &mut Context<Self>) -> Div {
        let session = self.session.read(cx);
        let (left, busy) = (session.left_to_scan().len(), session.busy_count());
        let state = |v: &&VolumeEntry| session.state(root_of(v));
        let volumes = session.volumes();
        let scanning = volumes
            .iter()
            .find(|v| matches!(state(v), VolumeState::Scanning { .. }));
        let says = if let Some(v) = scanning {
            Some(strings::scanning_and(
                &self.name_of(root_of(v), cx),
                busy.saturating_sub(1),
            ))
        } else if nothing_yet || volumes.is_empty() {
            None
        } else {
            let (scanned, of) = scanned_of_all(session);
            Some(strings::scanned_of(scanned, of))
        };
        let muted = cx.theme().muted_foreground;
        let says = says.map(|says| text("scans", says).text_color(muted));
        let mut head = div().flex().items_end().gap_2().px_1().py_1().child(
            div()
                .flex_1()
                .min_w_0()
                .child(heading(strings::ALL_VOLUMES))
                .children(says),
        );
        if busy > 1 {
            let cancel_all = cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| s.cancel_all(cx));
            });
            let cancel_all = button("cancel-all", strings::CANCEL_ALL).on_click(cancel_all);
            head = head.child(cancel_all.h(ACTION));
        }
        // Before that it is on the blue card.
        if left + busy > 1 && left > 0 && !nothing_yet {
            head = head.child(Self::scan_all(cx).h(ACTION));
        } else if busy > 1 {
            // Or it would come up where "Cancel all" was.
            head = head.child(div().flex_none().w(SCAN_ALL_ROOM));
        }
        head
    }

    fn scan_all(cx: &mut Context<Self>) -> Button {
        let scan_all = cx.listener(|this, click: &ClickEvent, _, cx| {
            if is_first(click) {
                this.session.update(cx, |s, cx| s.scan_all(cx));
            }
        });
        button("scan-all", strings::SCAN_ALL)
            .icon(Extra::ScanSearch)
            .on_click(scan_all)
    }

    /// The button that stands out: before the first Scan that for all
    /// Volumes, then that of the fullest one that isn't opened yet (R169).
    /// Nobody has to look at a stick, so one is only named once it is scanned.
    fn main_button(&self, cx: &App) -> Option<MainButton> {
        let session = self.session.read(cx);
        if nothing_yet(session) {
            return match session.left_to_scan().as_slice() {
                [] => None,
                [only] => Some(MainButton::Of(only.clone())),
                _ => Some(MainButton::ScanAll),
            };
        }
        let is_ready = |v: &VolumeEntry| matches!(session.state(root_of(v)), VolumeState::Ready(_));
        if !session.volumes().iter().any(is_ready) {
            return None;
        }
        let waits = |v: &VolumeInfo| match session.state(&v.root) {
            VolumeState::Ready(_) => !self.views.contains_key(&v.root),
            VolumeState::Idle => v.is_fixed(),
            // It says why, or can only be cancelled.
            VolumeState::Failed(_) | VolumeState::Queued | VolumeState::Scanning { .. } => false,
        };
        fullest(session.volumes(), waits).map(|root| MainButton::Of(root.into()))
    }

    /// For who has not seen a Scan yet.
    fn invitation(&self, all: bool, room: Pixels, cx: &mut Context<Self>) -> Div {
        let roomy = room >= PICTURE_FROM;
        let title = subheading("find-out", strings::FIND_OUT).text_size(LOW_FIGURE);
        let what = text("about-scans", strings::ABOUT_SCANS)
            .max_w(px(470.))
            .text_size(PART);
        let scan = all.then(|| {
            div()
                .mt_3()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(on_blue_card(Self::scan_all(cx), cx).h(px(44.)).px_5())
                .child(text("can-cancel", strings::CAN_CANCEL).text_size(NOTE))
        });
        blue_card(cx)
            .debug_selector(|| "about-scans".into())
            .relative()
            .overflow_hidden()
            .children(roomy.then(|| invitation_picture(cx)).flatten())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_5()
                    .when(roomy, |card| card.p_8())
                    .child(title.line_height(px(38.)))
                    .child(what)
                    .children(scan),
            )
    }

    /// The way to administrator rights, and what they are good for.
    fn restart(&self, cx: &mut Context<Self>) -> Div {
        let click = cx.listener(|this, _, _, cx| this.restart_as_admin(cx));
        let why = if self.session.read(cx).is_restarting() {
            strings::RESTARTING
        } else {
            strings::WHY_FASTER
        };
        let theme = cx.theme();
        let tile = div()
            .flex_none()
            .size(px(52.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(BOX_CORNER)
            .bg(soft_blue(cx))
            .text_color(theme.link)
            .child(Icon::from(Extra::Zap));
        let says = div()
            .flex_1()
            .min_w(px(220.))
            .child(subheading("much-faster", strings::MUCH_FASTER))
            .child(
                text("faster", why)
                    .debug_selector(|| "faster".into())
                    .text_color(theme.muted_foreground),
            );
        let restart = button("restart", strings::RESTART_AS_ADMIN)
            .icon(Extra::Shield)
            .h(ACTION)
            .on_click(click);
        card(cx)
            .flex()
            .flex_wrap()
            .items_center()
            .gap_5()
            .px_6()
            .py_5()
            .child(tile)
            .child(says)
            .child(restart)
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

    fn volume_card(
        &self,
        v: &VolumeInfo,
        first: bool,
        ring: RingSize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = |what: &str| part(what, &v.root);
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let almost_full = fill(v.used_bytes(), v.total_bytes) == Fill::AlmostFull;
        let of = if v.total_bytes == 0 {
            strings::SIZE_NOT_KNOWN.into()
        } else {
            size(v.total_bytes)
        };
        let corner = if almost_full {
            let says = text(id("almost-full"), strings::ALMOST_FULL);
            let says = says.debug_selector(|| id("almost-full").to_string());
            tag(cx)
                .text_color(danger)
                .border_color(edge(danger, cx))
                .bg(tint(danger, 0.1, cx))
                .child(says)
                .into_any_element()
        } else {
            icon_of(volume_icon(v.kind), cx)
        };
        let about = text(id("fs"), format!("{}, {of}", v.file_system));
        let state = self.session.read(cx).state(&v.root);
        let picture = match &state {
            VolumeState::Scanning { progress, .. } => self.scan_ring(&v.root, progress, ring, cx),
            _ => fullness(v, ring, LOW_FIGURE, cx),
        };
        let row = |what: &'static str, bytes: u64, colour: Hsla| {
            div()
                .id(id(what))
                .role(Role::Label)
                .aria_value(strings::say(what, &size(bytes)))
                .flex()
                .justify_between()
                .text_size(NOTE)
                .child(div().text_color(muted).child(what))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colour)
                        .child(size(bytes)),
                )
        };
        let ink = cx.theme().foreground;
        let space = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(row(
                strings::FREE,
                v.free_bytes,
                if almost_full { danger } else { ink },
            ))
            .child(row(strings::USED, v.used_bytes(), ink));
        let busy = matches!(state, VolumeState::Queued | VolumeState::Scanning { .. });
        let line = self.scan_line(&v.root, cx);
        let buttons = self.scan_buttons(&v.root, first, cx);
        // The card keeps its height when a Scan begins or ends, and nothing
        // that starts a Scan comes to where Cancel was.
        let (cancel, buttons) = if busy {
            (Some(buttons), None)
        } else {
            (None, Some(buttons))
        };
        volume_shape(&v.root, volume_name(&v.root, &v.label), about, corner, cx)
            .child(in_the_middle(picture))
            .when(v.total_bytes > 0, |card| card.child(space))
            .child(
                div()
                    .min_h(px(18.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(line)
                    .children(cancel),
            )
            .child(
                div()
                    .mt_auto()
                    .when(busy, |row| row.h(ACTION - (CANCEL - px(18.))))
                    .children(buttons),
            )
    }

    /// The ring of a Scan on the card of its Volume.
    fn scan_ring(
        &self,
        root: &str,
        progress: &ScanProgress,
        size: RingSize,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (share, entries) = (how_far(progress), count(progress.entries()));
        let found = strings::say(strings::ENTRIES_FOUND, &entries);
        let (figure, below) = match share {
            Some(share) => (
                div()
                    .text_size(LOW_FIGURE)
                    .line_height(relative(1.15))
                    .text_color(theme.link)
                    .child(strings::full(share)),
                format!("{entries} {}", strings::FOUND),
            ),
            None => (
                div().text_size(HEADLINE).child(entries),
                strings::FOUND.into(),
            ),
        };
        let below = div()
            .text_size(SMALL)
            .text_color(theme.muted_foreground)
            .child(below);
        self.progress_ring(root, share, size, cx)
            .aria_description(found)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(figure.font_weight(FontWeight::SEMIBOLD))
                    .child(below),
            )
    }

    /// How far a Scan is. The ring turns while nobody knows.
    fn progress_ring(
        &self,
        root: &str,
        share: Option<f32>,
        (size, thickness): RingSize,
        cx: &App,
    ) -> Stateful<Div> {
        let (blue, track) = (cx.theme().progress_bar, track(cx));
        let ring = match share {
            Some(share) => ring(size, thickness, vec![(share, blue.into())], track, None, cx)
                .aria_numeric_value(f64::from(share) * 100.),
            None => turning_ring(size, thickness, blue, track, cx),
        };
        ring.role(Role::ProgressIndicator)
            .aria_label(strings::on_volume(strings::SCAN, &self.name_of(root, cx)))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
    }

    /// The page of a Volume that has no Scan to show: what a Scan does, how
    /// it is going, or why it failed.
    pub(super) fn scan_page(
        &self,
        root: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.session.read(cx);
        let (state, volume) = (session.state(root), session.volume(root));
        let name = self.name_of(root, cx);
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let low = window.viewport_size().height < LOW_BELOW;
        let (size, figure) = if low {
            (LOW_PAGE_RING, LOW_FIGURE)
        } else {
            (PAGE_RING, FIGURE)
        };
        let used = volume
            .filter(|v| v.total_bytes > 0)
            .map(|v| strings::used_of(v.used_bytes(), v.total_bytes))
            .map(|used| text("used", used).text_color(muted));
        let full = volume.map(|v| fullness(v, size, figure, cx));
        let about =
            |id: &'static str, what: SharedString| text(id, what).max_w(px(520.)).text_center();
        let says = div().flex().flex_col().items_center().gap_1();
        let title = |title: String| heading(title).text_size(HEADLINE);
        let (picture, says) = match &state {
            VolumeState::Scanning { progress, .. } => {
                let fraction = how_far(progress);
                let doing = if progress.phase() == ScanPhase::Building {
                    strings::BUILDING
                } else if fraction.is_none() && cx.reduce_motion() {
                    // Nothing moves that would say so.
                    strings::STILL_SCANNING
                } else {
                    strings::READING
                };
                let entries = count(progress.entries());
                let picture = self.progress_ring(root, fraction, size, cx).child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .text_center()
                        .when(low, |inside| inside.text_size(SMALL))
                        .child(figure_of(figure, strings::ENTRIES_FOUND, entries, cx)),
                );
                let says = says
                    .child(title(strings::scanning(&name)))
                    .child(about("doing", doing.into()).text_color(muted));
                (Some(picture), says)
            }
            VolumeState::Failed(why) => {
                let says = says
                    .child(title(name))
                    .children(used)
                    .child(subheading("failed", strings::SCAN_FAILED).mt_2())
                    .child(
                        about("why-failed", why.into())
                            .debug_selector(|| "why-failed".into())
                            .text_color(danger),
                    );
                // Why matters more, where there is little room.
                (full.filter(|_| !low), says)
            }
            VolumeState::Queued => {
                let says = says.child(title(name)).children(used);
                (full, says)
            }
            // A scanned one has a page of its own.
            VolumeState::Idle | VolumeState::Ready(_) => {
                let says = says.child(title(name)).children(used);
                let what = about("about-scan", strings::ABOUT_SCANS.into());
                (full, says.child(what.mt_2()))
            }
        };
        let panel = div()
            .debug_selector(|| "scan-panel".into())
            .flex_none()
            .w_full()
            .p_4()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .children(picture)
            .child(says)
            .child(self.scan_row(root, cx));
        div()
            .id("scan-page")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .min_h_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(panel),
            )
            .into_any_element()
    }

    /// The button below the ring, and what there is to say about it. Cancel is
    /// on the left and what starts a Scan on the right, so that neither comes
    /// to where the other was when a Scan ends.
    fn scan_row(&self, root: &str, cx: &mut Context<Self>) -> Div {
        let buttons = self.scan_buttons(root, true, cx);
        let muted = cx.theme().muted_foreground;
        let says = |id: &'static str, what: SharedString| {
            text(id, what).text_color(muted).into_any_element()
        };
        let (left, right) = match self.session.read(cx).state(root) {
            VolumeState::Scanning { progress, started } => {
                let sofar = strings::so_far(progress.bytes(), started.elapsed());
                (buttons, says("so-far", sofar.into()))
            }
            VolumeState::Queued => (buttons, says("queued", strings::QUEUED.into())),
            VolumeState::Idle | VolumeState::Failed(_) | VolumeState::Ready(_) => {
                (says("can-cancel", strings::CAN_CANCEL.into()), buttons)
            }
        };
        let side = || div().w(SIDE).flex();
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(side().justify_end().child(left))
            .child(side().child(right))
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

    /// How the Scan of a Volume is doing, in one line.
    fn scan_line(&self, root: &str, cx: &App) -> AnyElement {
        let session = self.session.read(cx);
        let theme = cx.theme();
        let (danger, warning, muted) = (theme.danger, theme.warning, theme.muted_foreground);
        let (says, colour) = match session.state(root) {
            VolumeState::Idle => (strings::NOT_SCANNED.into(), muted),
            VolumeState::Queued => (strings::QUEUED.into(), muted),
            VolumeState::Failed(why) => (why, danger),
            VolumeState::Ready(scanned) => {
                let r = &scanned.result;
                let scan = strings::scanned_in(r.method, r.elapsed);
                if session.is_out_of_date(root) {
                    (strings::scanned_before_cleanup(&scan), warning)
                } else {
                    (scan, muted)
                }
            }
            VolumeState::Scanning { progress, .. } if progress.phase() == ScanPhase::Building => {
                (strings::BUILDING.into(), muted)
            }
            VolumeState::Scanning { progress, started } => {
                (strings::so_far(progress.bytes(), started.elapsed()), muted)
            }
        };
        let sign = Icon::new(IconName::TriangleAlert).xsmall();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .gap_1()
            .text_size(SMALL)
            .text_color(colour)
            // Not only the colour says it.
            .when(colour != muted, |line| {
                line.child(div().flex_none().pt(px(3.)).child(sign))
            })
            .child(text(part("state", root), says).flex_1().min_w_0())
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
                .accessibility_label(strings::on_volume(label, &name))
                .h(ACTION)
        };
        // On a card the main button is as wide as the card.
        let wide = |button: Button| button.when(!own_page, |button| button.flex_1());
        let at = root.to_string();
        let scan = cx.listener(move |this, click: &ClickEvent, window, cx| {
            if is_first(click) {
                this.start_scan(&at, window, cx);
            }
        });
        let session = self.session.read(cx);
        let row = div().flex().items_center().gap_2();
        let whole = |row: Div| row.when(!own_page, |row| row.w_full());
        match session.state(root) {
            VolumeState::Idle => whole(row).child(
                wide(act("scan", strings::SCAN))
                    .label(strings::SCAN)
                    .icon(Extra::ScanSearch)
                    .when(first, ButtonVariants::primary)
                    .on_click(scan),
            ),
            VolumeState::Queued | VolumeState::Scanning { .. } => {
                let root = root.to_string();
                let cancel =
                    cx.listener(move |this, _, window, cx| this.cancel_scan(&root, window, cx));
                let button = act("cancel", strings::CANCEL).label(strings::CANCEL);
                let button = button.when(!own_page, |button| button.h(CANCEL));
                row.flex_none().child(button.on_click(cancel))
            }
            VolumeState::Ready(_) => {
                let again = act("again", strings::SCAN_AGAIN)
                    .icon(IconName::RefreshCw)
                    .on_click(scan);
                if own_page {
                    // Nothing else on the Overview leads on then.
                    let here = self.view().map(|view| view.read(cx).place());
                    let only = session.is_out_of_date(root) && here == Some(Place::Overview);
                    let again = again.label(strings::SCAN_AGAIN);
                    let again = again.when(only, ButtonVariants::primary);
                    return row.flex_none().child(again).into_any_element();
                }
                let open = {
                    let root = root.to_string();
                    cx.listener(move |this, _, window, cx| {
                        this.go(Page::Volume(root.clone()), window, cx);
                    })
                };
                whole(row)
                    .child(
                        wide(act("open", strings::OPEN))
                            .label(strings::OPEN)
                            .when(first, ButtonVariants::primary)
                            .on_click(open),
                    )
                    .child(again.w(ACTION).tooltip(strings::SCAN_AGAIN))
            }
            VolumeState::Failed(_) => {
                let again = wide(act("scan", strings::SCAN_AGAIN)).label(strings::SCAN_AGAIN);
                let again = again.icon(IconName::RefreshCw);
                whole(row).child(again.when(first, ButtonVariants::primary).on_click(scan))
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

/// Not the second one of a double-click. The first may have been on Cancel,
/// or on something else that has gone.
fn is_first(click: &ClickEvent) -> bool {
    click.click_count() < 2
}

/// How many Volumes are scanned, and of how many. One that has stopped
/// answering is in neither, even if its Scan is still there.
fn scanned_of_all(session: &Session) -> (usize, usize) {
    let answer = |v: &&VolumeEntry| matches!(v, VolumeEntry::Ready(_));
    let those: Vec<_> = session.volumes().iter().filter(answer).collect();
    let scanned = |v: &&&VolumeEntry| matches!(session.state(root_of(v)), VolumeState::Ready(_));
    (those.iter().filter(scanned).count(), those.len())
}

/// The id of a part of a Volume's card.
fn part(what: &str, root: &str) -> SharedString {
    format!("{what}-{root}").into()
}

/// Whether no Volume was scanned yet, and none is being scanned.
fn nothing_yet(session: &Session) -> bool {
    session.volumes().iter().all(|v| {
        let state = session.state(root_of(v));
        matches!(state, VolumeState::Idle | VolumeState::Failed(_))
    })
}

/// The share that was read, if that is known. At the end it isn't: adding up
/// takes a while of its own.
pub(super) fn how_far(progress: &ScanProgress) -> Option<f32> {
    let building = progress.phase() == ScanPhase::Building;
    progress.fraction().filter(|_| !building)
}

/// How many cards are next to each other.
fn columns(room: Pixels, volumes: usize) -> usize {
    let room = f32::from(room.min(WIDEST)) + BETWEEN_CARDS;
    let fit = (room / (LEAST_CARD + BETWEEN_CARDS)) as usize;
    fit.min(volumes.max(3)).max(1)
}

fn grid(columns: usize) -> Div {
    let between = (columns - 1) as f32 * BETWEEN_CARDS;
    div()
        .grid()
        .grid_cols(columns as u16)
        .gap(px(BETWEEN_CARDS))
        .max_w(px(columns as f32 * WIDEST_CARD + between))
}

/// What every card of a Volume begins with.
fn volume_shape(
    root: &str,
    name: String,
    about: Stateful<Div>,
    corner: AnyElement,
    cx: &App,
) -> Stateful<Div> {
    let name = text(part("name", root), name)
        .text_size(PART)
        .font_weight(FontWeight::SEMIBOLD)
        .truncate();
    let about = about
        .truncate()
        .text_size(NOTE)
        .text_color(cx.theme().muted_foreground);
    let names = div().flex_1().min_w_0().child(name).child(about);
    // The id keeps the parts of one card apart from those of the others.
    card(cx)
        .id(part("volume", root))
        .p_5()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(names)
                .child(corner),
        )
}

fn icon_of(icon: Icon, cx: &App) -> AnyElement {
    let icon = icon.flex_none().text_color(cx.theme().muted_foreground);
    icon.into_any_element()
}

fn in_the_middle(ring: Stateful<Div>) -> Div {
    div().flex().justify_center().py_1().child(ring)
}

/// Of a drive that Windows says nothing about.
fn silent_card(root: &str, listing: bool, (size, thickness): RingSize, cx: &App) -> Stateful<Div> {
    let why = if listing {
        strings::WAITING_FOR_ANSWER
    } else {
        strings::NOT_ANSWERING
    };
    let ring = ring(size, thickness, Vec::new(), track(cx), None, cx);
    let icon = icon_of(IconName::HardDrive.into(), cx);
    volume_shape(
        root,
        volume_name(root, ""),
        text(part("why", root), why),
        div().into_any_element(),
        cx,
    )
    .child(in_the_middle(ring.child(icon)))
}

/// The ring that says how full a Volume is.
fn fullness(
    v: &VolumeInfo,
    (size, thickness): RingSize,
    figure: Pixels,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    if v.total_bytes == 0 {
        // As with a drive that is locked.
        let ring = ring(size, thickness, Vec::new(), track(cx), None, cx);
        return ring.child(icon_of(volume_icon(v.kind), cx));
    }
    let share = v.used_bytes() as f32 / v.total_bytes as f32;
    let level = fill(v.used_bytes(), v.total_bytes);
    let parts = vec![(share, fill_colour(level, theme.progress_bar, cx).into())];
    let says = strings::percent_full(share).into();
    ring(size, thickness, parts, track(cx), Some(says), cx).child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .text_size(figure)
                    .line_height(relative(1.15))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fill_colour(level, theme.foreground, cx))
                    .child(strings::full(share)),
            )
            .child(
                div()
                    .text_size(SMALL)
                    .text_color(theme.muted_foreground)
                    .child(strings::FULL),
            ),
    )
}

/// Three rings in the corner of the blue card. A contrast theme has nothing
/// that is only pretty.
pub(super) fn invitation_picture(cx: &App) -> Option<Div> {
    if current(cx).windows.contrast.is_some() {
        return None;
    }
    let (colours, behind) = blue_picture();
    let rings = PICTURE_RINGS.into_iter().zip(colours);
    let rings = rings.map(|((size, from, share), colour)| {
        let at = |middle: f32| px(middle - size / 2.);
        drawn_ring(
            px(size),
            PICTURE_THICKNESS,
            (from, share, colour),
            behind,
            cx,
        )
        .absolute()
        .left(at(PICTURE_MIDDLE.0))
        .top(at(PICTURE_MIDDLE.1))
    });
    let (width, height) = PICTURE;
    let picture = div().absolute().right_0().top_0().w(width).h(height);
    Some(picture.children(rings))
}

/// What counts for the free space of all Volumes: every one that is shown
/// and says how large it is. A folder that Windows was told to show as a
/// drive, or a share with two letters, is there twice but counts once.
fn counted(volumes: &[VolumeEntry]) -> Vec<&VolumeInfo> {
    let mut all: Vec<&VolumeInfo> = Vec::new();
    for v in volumes {
        let VolumeEntry::Ready(v) = v else { continue };
        let known = v.serial.is_some() && all.iter().any(|other| same_volume(other, v));
        if v.total_bytes > 0 && !known {
            all.push(v);
        }
    }
    all
}

/// The letters of the others, each with why it doesn't count.
fn left_out(volumes: &[VolumeEntry]) -> Vec<(String, String)> {
    let letter = |root: &str| root.trim_end_matches('\\').to_string();
    let counted = counted(volumes);
    let why = |v: &VolumeEntry| {
        let VolumeEntry::Ready(info) = v else {
            return Some(strings::NO_ANSWER.into());
        };
        if info.total_bytes == 0 {
            return Some(strings::NO_SIZE.into());
        }
        let same = counted.iter().find(|other| same_volume(other, info));
        let first = same.filter(|first| info.serial.is_some() && first.root != info.root)?;
        Some(strings::again(&letter(&first.root)))
    };
    let out = volumes.iter();
    out.filter_map(|v| Some((letter(root_of(v)), why(v)?)))
        .collect()
}

/// The free space of all Volumes, and what is used on each. One Volume says
/// that on its own card.
fn total_card(volumes: &[VolumeEntry], cx: &App) -> Option<Div> {
    let left_out = left_out(volumes);
    let volumes = counted(volumes);
    if volumes.len() < 2 {
        return None;
    }
    let free: u64 = volumes.iter().map(|v| v.free_bytes).sum();
    let total: u64 = volumes.iter().map(|v| v.total_bytes).sum();
    let muted = cx.theme().muted_foreground;
    let (free, on) = (size(free), strings::free_on(volumes.len()));
    let figure = div()
        .id("total")
        .debug_selector(|| "total".into())
        .role(Role::Label)
        .aria_value(format!("{free} {on}"))
        .flex_none()
        .child(
            div()
                .text_size(LOW_FIGURE)
                .line_height(px(36.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(free),
        )
        .child(div().text_size(NOTE).text_color(muted).child(on));
    let contrast = current(cx).windows.contrast.is_some();
    let look = |i: usize, v: &VolumeInfo| {
        let look = part_look(i, cx);
        match fill(v.used_bytes(), v.total_bytes) {
            Fill::AlmostFull => (cx.theme().danger.into(), cx.theme().danger),
            Fill::High | Fill::Normal => (look.back, look.line),
        }
    };
    let parts = volumes.iter().enumerate().map(|(i, v)| {
        let (back, line) = look(i, v);
        let share = v.used_bytes() as f32 / total as f32;
        let used = strings::used_of(v.used_bytes(), v.total_bytes);
        // Several can have the same colour.
        let says = SharedString::from(strings::say(&volume_name(&v.root, &v.label), &used));
        let tip = says.clone();
        let element = div()
            .id(part("in-bar", &v.root))
            .role(Role::Image)
            .aria_label(says)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .size_full()
            .rounded(PART_CORNER)
            .border_1()
            .border_color(line)
            .bg(back);
        (share, element.into_any_element())
    });
    let names = volumes.iter().enumerate().map(|(i, v)| {
        let name = volume_name(&v.root, &v.label);
        div()
            .id(part("in-total", &v.root))
            .role(Role::Label)
            .aria_value(strings::say(
                &name,
                &strings::used_of(v.used_bytes(), v.total_bytes),
            ))
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            // Without shades only the order says which is which.
            .children((!contrast).then(|| swatch(look(i, v).1, cx)))
            .child(div().min_w_0().truncate().child(name))
    });
    let bar = space_bar(px(14.), parts.collect(), cx);
    let bar = bar.when(!contrast, |bar| bar.bg(track(cx)));
    Some(
        card(cx)
            .px_5()
            .py_4()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_6()
            .gap_y_3()
            .child(figure)
            .child(
                div()
                    .flex_1()
                    .min_w(px(260.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(bar)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_x_5()
                            .gap_y_1()
                            .text_size(NOTE)
                            .text_color(muted)
                            .children(names),
                    )
                    .children((!left_out.is_empty()).then(|| {
                        text("not-counted", strings::not_counted(&left_out))
                            .debug_selector(|| "not-counted".into())
                            .text_size(NOTE)
                            .text_color(muted)
                    })),
            ),
    )
}

/// The fullest Volume of those that may be it.
fn fullest(volumes: &[VolumeEntry], may: impl Fn(&VolumeInfo) -> bool) -> Option<&str> {
    let those = volumes.iter().filter_map(|v| match v {
        VolumeEntry::Ready(v) if may(v) => Some(v),
        VolumeEntry::Ready(_) | VolumeEntry::NoAnswer { .. } => None,
    });
    let share =
        |v: &VolumeInfo| u128::from(v.used_bytes()) * 1_000_000 / u128::from(v.total_bytes.max(1));
    // The first of those that are as full.
    let fullest = those.rev().max_by_key(|v| share(v));
    fullest.map(|v| v.root.as_str())
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use gpui_component as component;
    use space_hunter_core::volume::VolumeKind;

    use super::*;
    use crate::session::testing::{Fake, no_answer, volume};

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
        assert_eq!(fullest(&all, VolumeInfo::is_fixed), Some("D:\\"));
        assert_eq!(fullest(&all[2..], VolumeInfo::is_fixed), None);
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

    fn main_button(shell: &Entity<Shell>, cx: &VisualTestContext) -> Option<MainButton> {
        shell.read_with(cx, |s, cx| s.main_button(cx))
    }

    /// Before the first Scan that is "Scan all", then the button of the
    /// fullest Volume that isn't opened yet.
    #[gpui::test]
    fn one_accent_button_at_most(cx: &mut TestAppContext) {
        let of = |root: &str| Some(MainButton::Of(root.into()));
        let fake = Fake::with(&[]);
        for (root, free) in [("C:\\", 500), ("D:\\", 100), ("E:\\", 20), ("F:\\", 300)] {
            fake.add(drive(root, free << 30));
        }
        fake.fail("E:\\");
        let (session, shell, cx) = page(&fake, cx);
        assert_eq!(main_button(&shell, cx), Some(MainButton::ScanAll));
        // Nothing to open yet, and one Scan is enough for now.
        session.update(cx, |s, cx| s.scan("C:\\", cx));
        assert_eq!(main_button(&shell, cx), None);
        fake.run_jobs(cx);
        assert_eq!(main_button(&shell, cx), of("E:\\"));
        // The fullest one fails, and says why.
        session.update(cx, |s, cx| s.scan_all(cx));
        fake.run_jobs(cx);
        for root in ["D:\\", "F:\\", "C:\\"] {
            assert_eq!(main_button(&shell, cx), of(root));
            shell.update_in(cx, |s, window, cx| {
                s.go(Page::Volume(root.into()), window, cx);
                s.go(Page::Volumes, window, cx);
            });
        }
        assert_eq!(main_button(&shell, cx), None);
        // A new Scan has not been looked at.
        session.update(cx, |s, cx| s.scan("F:\\", cx));
        fake.run_jobs(cx);
        assert_eq!(main_button(&shell, cx), of("F:\\"));
    }

    #[gpui::test]
    fn a_single_volume_has_no_scan_all(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, shell, cx) = page(&fake, cx);
        assert_eq!(main_button(&shell, cx), Some(MainButton::Of("C:\\".into())));
        assert!(is_there("about-scans", cx) && !is_there("scan-all", cx));
        click("scan-C:\\", cx);
        fake.run_jobs(cx);
        click("all-volumes", cx);
        // Its own card says all there is to say.
        assert!(!is_there("total", cx));
    }

    #[test]
    fn total_counts_each_volume_once() {
        let numbered = |root: &str, serial, total: u64| {
            VolumeEntry::Ready(VolumeInfo {
                serial,
                total_bytes: total,
                ..volume(root)
            })
        };
        let gib = 1000 << 30;
        let all = [
            numbered("C:\\", Some(1), gib),
            numbered("D:\\", Some(2), gib),
            VolumeEntry::NoAnswer {
                root: "N:\\".into(),
            },
            // A folder of C: with a letter, and one that says no size.
            numbered("S:\\", Some(1), gib),
            numbered("T:\\", Some(3), 0),
            // Without a number nobody can tell.
            numbered("X:\\", None, gib),
            numbered("Y:\\", None, gib),
        ];
        let roots: Vec<&str> = counted(&all).iter().map(|v| v.root.as_str()).collect();
        assert_eq!(roots, ["C:\\", "D:\\", "X:\\", "Y:\\"]);
        assert_eq!(
            strings::not_counted(&left_out(&all)),
            "Not counted: N: (not answering), S: (seems to be C: again), T: (size not known)"
        );
        assert!(left_out(&all[..2]).is_empty());
        assert_eq!(strings::free_on(roots.len()), "free on 4 Volumes");
    }

    #[gpui::test]
    fn no_total_before_the_first_scan(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, _, cx) = page(&fake, cx);
        assert!(!is_there("total", cx));
        click("scan-all", cx);
        assert!(is_there("total", cx) && is_there("cancel-all", cx));
        click("cancel-all", cx);
        assert!(!is_there("total", cx) && is_there("about-scans", cx));
    }

    /// Nothing is known about a Scan that has just begun.
    #[gpui::test]
    fn an_unknown_share_is_no_percentage(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (_, _, cx) = page(&fake, cx);
        for still in [false, true] {
            cx.update(|_, cx| cx.set_reduce_motion(still));
            assert!(!is_there("turning", cx));
            click("scan-all", cx);
            assert!(is_there("turning", cx));
            click("cancel-all", cx);
        }
    }

    /// A Scan ends when it likes. Whoever is about to press Cancel then must
    /// not start another one, which would drop what is chosen.
    #[gpui::test]
    fn no_scan_starts_where_cancel_was(cx: &mut TestAppContext) {
        #[derive(Copy, Clone, Debug, PartialEq)]
        enum End {
            Done,
            Failed,
            Cancelled,
        }
        for (width, height) in [(1360., 860.), (720., 480.)] {
            for end in [End::Done, End::Failed, End::Cancelled] {
                for (volumes, on_its_page) in [(1, false), (1, true), (4, false)] {
                    let case = format!("{width}, {end:?}, {volumes}, {on_its_page}");
                    let fake = Fake::with(&["C:\\", "D:\\", "E:\\", "F:\\"][..volumes]);
                    if end == End::Failed {
                        fake.fail("C:\\");
                    }
                    let (session, shell, cx) = page(&fake, cx);
                    cx.simulate_resize(gpui::size(px(width), px(height)));
                    if on_its_page {
                        shell.update_in(cx, |s, window, cx| {
                            s.go(Page::Volume("C:\\".into()), window, cx);
                        });
                    }
                    session.update(cx, |s, cx| s.scan("C:\\", cx));
                    cx.run_until_parked();
                    let cancel = cx.debug_bounds("cancel-C:\\").expect(&case);
                    match end {
                        End::Cancelled => session.update(cx, |s, cx| s.cancel_scan("C:\\", cx)),
                        End::Done | End::Failed => fake.run_jobs(cx),
                    }
                    cx.run_until_parked();
                    let starts = ["scan-C:\\", "again-C:\\"].map(|id| cx.debug_bounds(id));
                    assert!(starts.iter().any(Option::is_some), "{case}");
                    for start in starts.into_iter().flatten() {
                        assert!(!start.intersects(&cancel), "{case}: {start:?}, {cancel:?}");
                    }
                }
            }
        }
    }

    /// The second click of a double-click on Cancel, wherever that leads.
    #[gpui::test]
    fn a_double_click_starts_no_scan(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (session, _, cx) = page(&fake, cx);
        let at = cx.debug_bounds("scan-C:\\").unwrap().center();
        for (click_count, busy) in [(2, 0), (1, 1)] {
            cx.simulate_event(gpui::MouseDownEvent {
                position: at,
                button: gpui::MouseButton::Left,
                click_count,
                ..Default::default()
            });
            cx.simulate_event(gpui::MouseUpEvent {
                position: at,
                button: gpui::MouseButton::Left,
                click_count,
                ..Default::default()
            });
            session.read_with(cx, |s, _| assert_eq!(s.busy_count(), busy));
        }
    }

    #[gpui::test]
    fn scanned_and_all_are_the_same_volumes(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let (session, shell, cx) = page(&fake, cx);
        session.update(cx, |s, cx| s.scan_all(cx));
        fake.run_jobs(cx);
        let says = |cx: &VisualTestContext| {
            shell.read_with(cx, |s, cx| scanned_of_all(s.session.read(cx)))
        };
        assert_eq!(says(cx), (2, 2));
        fake.remove("D:\\");
        fake.add(no_answer("D:\\"));
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        assert_eq!(says(cx), (1, 1));
    }

    #[gpui::test]
    fn cards_wrap(cx: &mut TestAppContext) {
        let roots = ["C:\\", "D:\\", "E:\\", "F:\\", "G:\\", "H:\\"];
        let fake = Fake::with(&roots);
        let (_, _, cx) = page(&fake, cx);
        for (width, height, in_a_row) in [(720., 480., 2), (1360., 860., 4)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.run_until_parked();
            let scans = [
                "scan-C:\\",
                "scan-D:\\",
                "scan-E:\\",
                "scan-F:\\",
                "scan-G:\\",
                "scan-H:\\",
            ];
            let places = scans.map(|scan| cx.debug_bounds(scan).expect(scan));
            assert!(places.iter().all(|b| b.right() <= px(width)));
            let first = places.iter().filter(|b| b.top() == places[0].top());
            assert_eq!(first.count(), in_a_row, "{width}: {places:?}");
        }
    }

    #[gpui::test]
    fn a_scan_fits_into_a_low_window(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let (_, _, cx) = page(&fake, cx);
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        click("side-C:\\", cx);
        for button in ["scan-C:\\", "cancel-C:\\"] {
            let place = cx.debug_bounds(button).expect(button);
            assert!(place.bottom() <= px(480.), "{button}: {place:?}");
            click(button, cx);
        }
    }
}

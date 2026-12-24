//! The way to every page: all Volumes, each Volume, and the settings.

use gpui::prelude::*;
use gpui::{App, Context, FocusHandle, KeyDownEvent, Pixels, Role, SharedString, Window, div, px};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::volume::{VolumeEntry, VolumeKind};

use super::Shell;
use super::icons::Extra;
use super::parts::{Fill, fill, meter};
use super::start::volume_name;
use super::theme::{SMALL, tint};
use crate::session::{VolumeState, root_of};
use crate::strings;

const WIDTH: Pixels = px(236.);
const NARROW_WIDTH: Pixels = px(48.);
/// In windows narrower than this only the icons are left.
const NARROW_BELOW: Pixels = px(960.);

/// What the content area shows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Page {
    Volumes,
    /// The Volume with this root.
    Volume(String),
    Settings,
}

/// One line of the sidebar.
struct Item {
    page: Page,
    id: SharedString,
    icon: Icon,
    name: SharedString,
    /// For screen readers, and for the tooltip next to an icon alone.
    says: SharedString,
    /// A Volume's bar, and the figure next to its name.
    bar: Option<(f32, Fill, SharedString)>,
    off: bool,
}

impl Item {
    fn plain(page: Page, id: &'static str, icon: impl Into<Icon>, name: &'static str) -> Self {
        Item {
            page,
            id: id.into(),
            icon: icon.into(),
            name: name.into(),
            says: name.into(),
            bar: None,
            off: false,
        }
    }
}

pub fn volume_icon(kind: VolumeKind) -> Icon {
    match kind {
        VolumeKind::Fixed => IconName::HardDrive.into(),
        VolumeKind::Removable => Extra::Usb.into(),
        VolumeKind::Network => IconName::Network.into(),
        VolumeKind::Other => Extra::Disc.into(),
    }
}

impl Shell {
    /// From top to bottom.
    fn items(&self, cx: &App) -> Vec<Item> {
        let session = self.session.read(cx);
        let mut items = vec![Item::plain(
            Page::Volumes,
            "all-volumes",
            Extra::LayoutGrid,
            strings::ALL_VOLUMES,
        )];
        for entry in session.volumes() {
            let root = root_of(entry);
            let mut item = Item {
                page: Page::Volume(root.into()),
                id: format!("side-{root}").into(),
                icon: IconName::HardDrive.into(),
                name: volume_name(root, "").into(),
                says: SharedString::default(),
                bar: None,
                off: true,
            };
            let VolumeEntry::Ready(v) = entry else {
                item.says = strings::on_volume(strings::NOT_ANSWERING, &item.name).into();
                items.push(item);
                continue;
            };
            let used = v.used_bytes();
            let in_use = used as f32 / v.total_bytes.max(1) as f32;
            let how_full = fill(used, v.total_bytes);
            let full = strings::full(in_use);
            let (share, level, figure, state) = match session.state(root) {
                VolumeState::Scanning { progress, .. } => {
                    let done = progress.fraction().unwrap_or(0.);
                    let figure = strings::full(done);
                    (done, Fill::Normal, figure, Some(strings::SCANNING))
                }
                VolumeState::Queued => (in_use, how_full, full, Some(strings::QUEUED)),
                VolumeState::Failed(_) => (in_use, how_full, full, Some(strings::SCAN_FAILED)),
                VolumeState::Idle | VolumeState::Ready(_) => (in_use, how_full, full, None),
            };
            item.icon = volume_icon(v.kind);
            item.name = volume_name(root, &v.label).into();
            item.says =
                strings::volume_in_sidebar(&item.name, in_use, how_full == Fill::AlmostFull, state)
                    .into();
            item.bar = Some((share, level, figure.into()));
            item.off = false;
            items.push(item);
        }
        items.push(Item::plain(
            Page::Settings,
            "settings",
            IconName::Settings,
            strings::SETTINGS_AND_ABOUT,
        ));
        items
    }

    /// Keeps one handle for each line, however often the list changes.
    fn handle(&mut self, page: &Page, cx: &mut Context<Self>) -> FocusHandle {
        if let Some((_, handle)) = self.side.iter().find(|(p, _)| p == page) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        self.side.push((page.clone(), handle.clone()));
        handle
    }

    pub(super) fn sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let narrow = window.viewport_size().width < NARROW_BELOW;
        // Nothing may get in the way of a cleanup.
        let all_off = self.session.read(cx).stage().is_some();
        let items = self.items(cx);
        self.side
            .retain(|(page, _)| items.iter().any(|i| i.page == *page));
        let mut top = Vec::new();
        let mut last = None;
        let count = items.len();
        for (i, item) in items.into_iter().enumerate() {
            let line = self.line(item, narrow, all_off, cx).into_any_element();
            if i + 1 == count {
                last = Some(line);
            } else {
                top.push(line);
            }
        }
        div()
            .id("sidebar")
            .role(Role::Navigation)
            .aria_label(strings::VOLUMES)
            .flex_none()
            .w(if narrow { NARROW_WIDTH } else { WIDTH })
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .px_1()
            .pb_2()
            .on_key_down(cx.listener(Self::sidebar_key))
            .child(
                div()
                    .id("sidebar-volumes")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(top),
            )
            .children(last)
    }

    fn line(
        &mut self,
        item: Item,
        narrow: bool,
        all_off: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let here = self.page == item.page;
        let off = all_off || item.off;
        let handle = self.handle(&item.page, cx);
        let theme = cx.theme();
        let (accent, ink, muted) = (theme.primary, theme.foreground, theme.muted_foreground);
        let (ring, radius) = (theme.ring, theme.radius);
        // Mica may be behind it, so the shade has to be see-through.
        let (chosen, hovered) = (tint(ink, 0.09, cx), tint(ink, 0.05, cx));
        let page = item.page.clone();
        let Item {
            id,
            icon,
            says,
            bar,
            ..
        } = item;
        let selector = id.to_string();
        let mut names = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon.small().text_color(if here { ink } else { muted }));
        let mut below = None;
        if !narrow {
            names = names.child(div().flex_1().min_w_0().truncate().child(item.name));
            if let Some((share, level, figure)) = bar {
                names = names.child(div().text_size(SMALL).text_color(muted).child(figure));
                below = Some(meter(share, level, cx));
            }
        }
        div()
            .id(id)
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(says.clone())
            .when(here, |line| line.aria_description(strings::THIS_PAGE))
            .relative()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py(px(7.))
            .rounded(radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .when(here, |line| line.bg(chosen))
            .when(narrow, |line| {
                line.tooltip(move |window, cx| Tooltip::new(says.clone()).build(window, cx))
            })
            .child(names)
            .children(below)
            .when(here, |line| {
                line.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(8.))
                        .bottom(px(8.))
                        .w(px(3.))
                        .rounded(px(2.))
                        .bg(accent),
                )
            })
            .map(|line| {
                if off {
                    return line.opacity(0.5);
                }
                line.track_focus(&handle)
                    .tab_index(0)
                    .focus_visible(|s| s.border_color(ring))
                    .when(!here, |line| line.hover(|s| s.bg(hovered)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go(page.clone(), window, cx);
                    }))
            })
    }

    /// Up and down go from line to line.
    fn sidebar_key(&mut self, key: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let down = match key.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return,
        };
        let lines: Vec<FocusHandle> = self
            .items(cx)
            .into_iter()
            .filter(|i| !i.off)
            .map(|i| self.handle(&i.page, cx))
            .collect();
        let Some(at) = lines.iter().position(|h| h.is_focused(window)) else {
            return;
        };
        let to = if down { at + 1 } else { at.wrapping_sub(1) };
        if let Some(handle) = lines.get(to) {
            handle.focus(window, cx);
        }
        cx.stop_propagation();
    }

    /// Ctrl+1 is all Volumes, Ctrl+2 to 9 are the Volumes, and Alt+Left goes
    /// back.
    pub(super) fn shell_key(
        &mut self,
        key: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).stage().is_some() {
            return;
        }
        let (stroke, held) = (&key.keystroke, key.keystroke.modifiers);
        if held.alt && !held.control && !held.shift && stroke.key == "left" {
            self.go_back(window, cx);
            cx.stop_propagation();
            return;
        }
        // AltGr is Ctrl and Alt together, and writes something.
        if !held.control || held.alt || held.shift {
            return;
        }
        let Some(n @ 1..=9) = stroke.key.parse::<usize>().ok() else {
            return;
        };
        let mut items = self.items(cx);
        items.pop();
        if let Some(item) = items.into_iter().nth(n - 1).filter(|i| !i.off) {
            self.go(item.page, window, cx);
            cx.stop_propagation();
        }
    }
}

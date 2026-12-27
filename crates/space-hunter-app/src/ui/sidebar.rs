//! The way to every page: all Volumes, each Volume, and the settings.

use gpui::prelude::*;
use gpui::{
    App, Context, FocusHandle, FontWeight, KeyDownEvent, Pixels, Role, SharedString, Window, div,
    px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::volume::{VolumeEntry, VolumeKind};

use super::Shell;
use super::icons::Extra;
use super::parts::{Fill, fill, meter};
use super::start::volume_name;
use super::theme::{SMALL, tint};
use super::volume::Place;
use crate::session::{VolumeState, root_of};
use crate::strings;

const WIDTH: Pixels = px(236.);
const NARROW_WIDTH: Pixels = px(48.);
/// In windows narrower than this only the icons are left.
const NARROW_BELOW: Pixels = px(960.);

fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width < NARROW_BELOW
}

/// How wide it is in this window.
pub fn width(window: &Window) -> Pixels {
    if is_narrow(window) {
        NARROW_WIDTH
    } else {
        WIDTH
    }
}

/// What the content area shows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Page {
    Volumes,
    /// The Volume with this root.
    Volume(String),
    Settings,
}

/// Where a line of the sidebar leads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Goal {
    Page(Page),
    /// Of the Volume that is open.
    Place(Place),
}

/// One line of the sidebar.
struct Item {
    goal: Goal,
    id: SharedString,
    icon: Icon,
    name: SharedString,
    /// For screen readers, and for the tooltip next to an icon alone.
    says: SharedString,
    /// A Volume's bar, and the figure next to its name.
    bar: Option<(f32, Fill, SharedString)>,
    /// How many items are chosen.
    chosen: usize,
    off: bool,
    /// Something waits there.
    mark: bool,
}

impl Item {
    fn plain(goal: Goal, id: &'static str, icon: impl Into<Icon>, name: &'static str) -> Self {
        Item {
            goal,
            id: id.into(),
            icon: icon.into(),
            name: name.into(),
            says: name.into(),
            bar: None,
            chosen: 0,
            off: false,
            mark: false,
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
            Goal::Page(Page::Volumes),
            "all-volumes",
            Extra::LayoutGrid,
            strings::ALL_VOLUMES,
        )];
        for entry in session.volumes() {
            let root = root_of(entry);
            let mut item = Item {
                goal: Goal::Page(Page::Volume(root.into())),
                id: format!("side-{root}").into(),
                icon: IconName::HardDrive.into(),
                name: volume_name(root, "").into(),
                says: SharedString::default(),
                bar: None,
                chosen: 0,
                off: true,
                mark: false,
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
            if self.shown() == Some(root) && self.view().is_some() {
                items.extend(Self::places(session.chosen_count(root)));
            }
        }
        let mut settings = Item::plain(
            Goal::Page(Page::Settings),
            "settings",
            IconName::Settings,
            strings::SETTINGS_AND_ABOUT,
        );
        if session.has_update() {
            settings.says = strings::UPDATE_WAITS.into();
            settings.mark = true;
        }
        items.push(settings);
        items
    }

    /// The pages of the open Volume.
    fn places(chosen: usize) -> impl Iterator<Item = Item> {
        Place::ALL.into_iter().map(move |place| {
            let (id, icon): (_, Icon) = match place {
                Place::Overview => ("place-overview", Extra::Gauge.into()),
                Place::Files => ("place-files", Extra::FolderTree.into()),
                Place::Find => ("place-find", IconName::Search.into()),
                Place::Growth => ("place-growth", Extra::TrendingUp.into()),
                Place::Duplicates => ("place-duplicates", IconName::Copy.into()),
                Place::Cleanup => ("place-cleanup", Extra::Clean.into()),
                // These are never listed.
                Place::Unaccounted => ("place-unaccounted", IconName::Info.into()),
                Place::Export => ("place-export", Extra::FileDown.into()),
            };
            let mut item = Item::plain(Goal::Place(place), id, icon, place.name());
            if place == Place::Cleanup {
                item.says = strings::place_cleanup(chosen).into();
                item.chosen = chosen;
            }
            item
        })
    }

    /// Keeps one handle for each line, however often the list changes.
    fn handle(&mut self, goal: &Goal, cx: &mut Context<Self>) -> FocusHandle {
        if let Some((_, handle)) = self.side.iter().find(|(g, _)| g == goal) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        self.side.push((goal.clone(), handle.clone()));
        handle
    }

    pub(super) fn sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let narrow = is_narrow(window);
        // Nothing may get in the way of a cleanup.
        let all_off = self.session.read(cx).stage().is_some();
        let items = self.items(cx);
        self.side
            .retain(|(goal, _)| items.iter().any(|i| i.goal == *goal));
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
            .w(width(window))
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
        let place = self.view().map(|view| view.read(cx).place_in_sidebar());
        // An open Volume is where the user is, but not the page.
        let (here, open) = match &item.goal {
            Goal::Page(page) => {
                let open = self.page == *page;
                let unfolded = open && matches!(page, Page::Volume(_)) && place.is_some();
                (open && !unfolded, open)
            }
            Goal::Place(p) => (place == Some(*p), place == Some(*p)),
        };
        let inside = matches!(item.goal, Goal::Place(_));
        let off = all_off || item.off;
        let handle = self.handle(&item.goal, cx);
        let theme = cx.theme();
        let (accent, ink, muted) = (theme.primary, theme.foreground, theme.muted_foreground);
        let (ring, radius) = (theme.ring, theme.radius);
        // Mica may be behind it, so the shade has to be see-through.
        let (shade, hovered) = (tint(ink, 0.09, cx), tint(ink, 0.05, cx));
        let goal = item.goal.clone();
        let Item {
            id,
            icon,
            says,
            bar,
            chosen,
            mark,
            ..
        } = item;
        let selector = id.to_string();
        let mut names = div()
            .flex()
            .items_center()
            .gap_2()
            .when(open, |names| names.font_weight(FontWeight::SEMIBOLD));
        let mut below = None;
        if let (true, Some((share, level, _))) = (narrow, &bar) {
            // The icons of two hard disks are the same; the letters are not.
            let letter = item.name.split(' ').next().unwrap_or_default().to_string();
            names = names.child(letter);
            below = Some(meter(*share, *level, cx));
        } else {
            names = names.child(icon.small().text_color(if open { ink } else { muted }));
        }
        if !narrow {
            names = names.child(div().flex_1().min_w_0().truncate().child(item.name));
            if chosen > 0 {
                names = names.child(
                    div()
                        .px_2()
                        .rounded(px(9.))
                        .bg(shade)
                        .text_size(SMALL)
                        .child(chosen.to_string()),
                );
            }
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
            .when(inside && !narrow, |line| line.ml_4().w_auto())
            .when(narrow, |line| line.px_2().items_center())
            .py(px(7.))
            .rounded(radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .when(here, |line| line.bg(shade))
            .when(narrow, |line| {
                line.tooltip(move |window, cx| Tooltip::new(says.clone()).build(window, cx))
            })
            .child(names)
            .children(below)
            .when(mark, |line| {
                line.child(
                    div()
                        .debug_selector(|| "settings-mark".into())
                        .absolute()
                        .right(px(if narrow { 6. } else { 12. }))
                        .top(px(if narrow { 6. } else { 13. }))
                        .size(px(8.))
                        .rounded(px(4.))
                        .bg(accent),
                )
            })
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
                    .on_click(cx.listener(move |this, _, window, cx| match goal.clone() {
                        Goal::Page(page) => this.go(page, window, cx),
                        Goal::Place(place) => this.go_to(place, window, cx),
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
            .map(|i| self.handle(&i.goal, cx))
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

    /// Shows another page of the open Volume.
    pub(super) fn go_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.view().cloned() {
            view.update(cx, |v, cx| v.set_place(place, window, cx));
        }
    }

    /// Ctrl+1 is all Volumes, Ctrl+2 to 9 are the Volumes, Ctrl+Tab goes
    /// through the pages of the open one, Alt+Left goes back, and Ctrl+K has
    /// a list of all that.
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
        if held.control && !held.alt && !held.shift && stroke.key == "k" {
            self.toggle_palette(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.palette.is_some() {
            return;
        }
        if held.alt && !held.control && !held.shift && stroke.key == "left" {
            self.go_back(window, cx);
            cx.stop_propagation();
            return;
        }
        if held.control && !held.alt && stroke.key == "tab" {
            if let Some(place) = self.view().map(|view| view.read(cx).place_in_sidebar()) {
                self.go_to(place.beside(held.shift), window, cx);
            }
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
        let pages = self.items(cx).into_iter().filter_map(|i| match i.goal {
            Goal::Page(page) if page != Page::Settings => Some((page, i.off)),
            Goal::Page(_) | Goal::Place(_) => None,
        });
        if let Some((page, false)) = pages.into_iter().nth(n - 1) {
            self.go(page, window, cx);
            cx.stop_propagation();
        }
    }
}

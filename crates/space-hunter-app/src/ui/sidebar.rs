//! The way to every page: all Volumes, each Volume, and the settings.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, KeyDownEvent, Pixels, Role,
    SharedString, Stateful, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Side, Sizable};
use space_hunter_core::volume::{VolumeEntry, VolumeKind};

use super::Shell;
use super::icons::Extra;
use super::parts::{Fill, InSight, card, fill, fill_colour, opens, scrolling, tag, text};
use super::ring::ring;
use super::start::{how_far, volume_name};
use super::theme::{
    BOX_CORNER, SMALL, card_edge, card_shadow, focus_ring, ground, ground_track, tint, track,
};
use super::volume::Place;
use crate::session::{VolumeState, root_of};
use crate::strings;

const WIDTH: Pixels = px(232.);
const NARROW_WIDTH: Pixels = px(64.);
/// In windows narrower than this only the icons are left.
const NARROW_BELOW: Pixels = px(960.);
/// In windows lower than this the lines are closer together, so that the
/// pages of a Volume are in sight.
const LOW_BELOW: Pixels = px(620.);

const LINE: Pixels = px(40.);
const LOW_LINE: Pixels = px(34.);
/// Of a line with a Volume that isn't open.
const VOLUME_LINE: Pixels = px(36.);

/// The rings: how large, and how thick. In a narrow sidebar the letter of
/// the Volume is inside.
const OPEN_RING: (Pixels, Pixels) = (px(34.), px(6.));
const SMALL_RING: (Pixels, Pixels) = (px(18.), px(4.));
const NARROW_RING: (Pixels, Pixels) = (px(30.), px(4.));

pub fn is_narrow(window: &Window) -> bool {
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
    /// Of a Volume that answers.
    space: Option<Space>,
    /// How many items are chosen.
    chosen: usize,
    off: bool,
    /// Something waits there.
    mark: bool,
    /// Something is wrong there.
    trouble: bool,
}

/// How full a Volume is, or how far its Scan is.
struct Space {
    share: f32,
    level: Fill,
    /// The share in words, if it is known.
    figure: Option<String>,
    scanning: bool,
    /// What there is to know about the open Volume.
    line: String,
}

impl Item {
    fn plain(goal: Goal, id: &'static str, icon: impl Into<Icon>, name: &'static str) -> Self {
        Item {
            goal,
            id: id.into(),
            icon: icon.into(),
            name: name.into(),
            says: name.into(),
            space: None,
            chosen: 0,
            off: false,
            mark: false,
            trouble: false,
        }
    }

    /// Two hard disks have the same icon, but not the same letter.
    fn letter(&self) -> Div {
        let letter = self.name.split([' ', ':']).next().unwrap_or_default();
        div()
            .text_size(SMALL)
            .font_weight(FontWeight::SEMIBOLD)
            .child(letter.to_string())
    }

    /// The ring of a Volume, blue if it is the open one or being scanned. In
    /// a narrow sidebar its letter is inside.
    fn ring(
        &self,
        (size, thickness): (Pixels, Pixels),
        open: bool,
        narrow: bool,
        cx: &App,
    ) -> Option<Stateful<Div>> {
        let space = self.space.as_ref()?;
        let theme = cx.theme();
        let normal = if open || space.scanning {
            theme.primary
        } else {
            theme.muted_foreground
        };
        let colour = fill_colour(space.level, normal, cx);
        // The line around it says how full it is.
        let left = if open { track(cx) } else { ground_track(cx) };
        let parts = vec![(space.share, colour.into())];
        let ring = ring(size, thickness, parts, left, None, cx);
        let almost_full = space.level == Fill::AlmostFull;
        let behind = if open { theme.background } else { ground(cx) };
        // Not only the colour says it.
        let sign = div()
            .debug_selector(|| "almost-full".into())
            .absolute()
            .top(px(-4.))
            .right(px(-5.))
            .rounded_full()
            .bg(behind)
            .text_color(theme.danger)
            .child(Icon::new(IconName::TriangleAlert).xsmall());
        Some(ring.when(narrow, |ring| {
            ring.child(self.letter())
                .children(almost_full.then_some(sign))
        }))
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

pub fn place_icon(place: Place) -> Icon {
    match place {
        Place::Overview => Extra::Gauge.into(),
        Place::Files => Extra::FolderTree.into(),
        Place::Find => IconName::Search.into(),
        Place::Growth => Extra::TrendingUp.into(),
        Place::Duplicates => IconName::Copy.into(),
        Place::Cleanup => Extra::Clean.into(),
        Place::Unaccounted => IconName::Info.into(),
        Place::Export => Extra::FileDown.into(),
    }
}

/// How the lines are drawn.
#[derive(Copy, Clone)]
struct Shape {
    narrow: bool,
    low: bool,
    /// Nothing can be pressed.
    off: bool,
}

/// Keeps the lines away from the sides.
fn inset(lines: Div, shape: Shape) -> Div {
    if shape.narrow {
        lines.px(px(10.))
    } else {
        lines.pl(px(14.)).pr_3()
    }
}

/// Above the Volumes that are not open.
fn others(some_open: bool, shape: Shape, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if shape.narrow {
        let line = div().h(px(1.)).mx_2().my_1().bg(theme.border);
        return line.into_any_element();
    }
    let name = if some_open {
        strings::OTHER_VOLUMES
    } else {
        strings::VOLUMES
    };
    text("other-volumes", name)
        .px_3()
        .when(!shape.low, |name| name.pt_3())
        .pb_1()
        .text_size(SMALL)
        .text_color(theme.muted_foreground)
        .into_any_element()
}

/// What is in the line of a Volume that isn't open.
fn volume_line(item: &Item, shape: Shape, cx: &App) -> Vec<AnyElement> {
    if shape.narrow {
        return vec![match item.ring(NARROW_RING, false, true, cx) {
            Some(ring) => ring.into_any_element(),
            None => item.letter().into_any_element(),
        }];
    }
    let picture = match item.ring(SMALL_RING, false, false, cx) {
        Some(ring) => ring.into_any_element(),
        None => item.icon.clone().small().into_any_element(),
    };
    let name = div().flex_1().min_w_0().truncate().child(item.name.clone());
    let mut line = vec![picture, name.into_any_element()];
    if let Some(space) = &item.space
        && let Some(figure) = &space.figure
    {
        let selector = format!("share-{}", item.id);
        let almost_full = space.level == Fill::AlmostFull;
        let colour = fill_colour(space.level, cx.theme().muted_foreground, cx);
        let figure = div()
            .debug_selector(move || selector)
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .text_size(SMALL)
            .text_color(colour)
            .when(almost_full, |figure| {
                // Not only the colour says it.
                figure
                    .font_weight(FontWeight::BOLD)
                    .child(Icon::new(IconName::TriangleAlert).xsmall())
            })
            .child(figure.clone());
        line.push(figure.into_any_element());
    }
    line
}

/// What is in the line of a page, which may be the one that is open.
fn page_line(item: &Item, here: bool, shape: Shape, cx: &App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let (blue, on_blue) = (theme.primary, theme.primary_foreground);
    let mut line = vec![
        item.icon
            .clone()
            .with_size(px(18.))
            .flex_none()
            .into_any_element(),
    ];
    if !shape.narrow {
        let name = div().flex_1().min_w_0().truncate().child(item.name.clone());
        line.push(name.into_any_element());
    }
    if item.chosen > 0 {
        let count = tag(cx)
            .text_color(theme.foreground)
            .when(here, |count| {
                count.bg(on_blue).border_color(on_blue).text_color(blue)
            })
            .when(shape.narrow, |count| {
                count.absolute().top(px(-3.)).right(px(-5.)).px_1()
            })
            .child(item.chosen.to_string());
        line.push(count.into_any_element());
    }
    if item.trouble {
        let sign =
            Icon::new(IconName::TriangleAlert).with_size(px(if shape.narrow { 12. } else { 16. }));
        let sign = div()
            .debug_selector(|| "settings-trouble".into())
            .flex_none()
            .text_color(if here { on_blue } else { theme.danger })
            .when(shape.narrow, |sign| {
                sign.absolute().bottom(px(3.)).right(px(3.))
            })
            .child(sign);
        line.push(sign.into_any_element());
    }
    if item.mark {
        let mark = div()
            .debug_selector(|| "settings-mark".into())
            .flex_none()
            .size(px(8.))
            .rounded(px(4.))
            .bg(if here { on_blue } else { blue })
            .when(shape.narrow, |mark| {
                mark.absolute().top(px(5.)).right(px(5.))
            });
        line.push(mark.into_any_element());
    }
    line
}

impl Shell {
    /// From top to bottom: the open Volume with its pages comes before the
    /// others, which keep their order.
    fn items(&self, cx: &App) -> Vec<Item> {
        let session = self.session.read(cx);
        let mut items = vec![Item::plain(
            Goal::Page(Page::Volumes),
            "all-volumes",
            Extra::LayoutGrid,
            strings::ALL_VOLUMES,
        )];
        let mut others = Vec::new();
        for entry in session.volumes() {
            let root = root_of(entry);
            let item = self.volume_item(entry, cx);
            if self.shown() != Some(root) {
                others.push(item);
                continue;
            }
            items.push(item);
            if self.view().is_some() {
                items.extend(Self::places(session.chosen_count(root)));
            }
        }
        items.extend(others);
        // The page is about the app as well, so its name says so.
        let mut settings = Item::plain(
            Goal::Page(Page::Settings),
            "settings",
            IconName::Settings,
            strings::SETTINGS_AND_ABOUT,
        );
        let (mistake, failed) = (session.has_config_problem(), session.has_update_failed());
        settings.trouble = mistake || failed;
        settings.mark = session.has_update();
        for (on, what) in [
            (mistake, strings::SETTINGS_MISTAKE),
            (failed, strings::UPDATE_FAILED),
            (settings.mark, strings::UPDATE_WAITS),
        ] {
            if on {
                settings.says = format!("{}. {what}", settings.says).into();
            }
        }
        items.push(settings);
        items
    }

    fn volume_item(&self, entry: &VolumeEntry, cx: &App) -> Item {
        let root = root_of(entry);
        let mut item = Item {
            goal: Goal::Page(Page::Volume(root.into())),
            id: format!("side-{root}").into(),
            icon: IconName::HardDrive.into(),
            name: volume_name(root, "").into(),
            says: SharedString::default(),
            space: None,
            chosen: 0,
            off: true,
            mark: false,
            trouble: false,
        };
        let VolumeEntry::Ready(v) = entry else {
            item.says = strings::on_volume(strings::NOT_ANSWERING, &item.name).into();
            return item;
        };
        let used = v.used_bytes();
        let in_use = used as f32 / v.total_bytes.max(1) as f32;
        let level = fill(used, v.total_bytes);
        let state = match self.session.read(cx).state(root) {
            VolumeState::Scanning { .. } => Some(strings::SCANNING),
            VolumeState::Queued => Some(strings::QUEUED),
            VolumeState::Failed(_) => Some(strings::SCAN_FAILED),
            VolumeState::Idle | VolumeState::Ready(_) => None,
        };
        let mut space = Space {
            share: in_use,
            level,
            figure: Some(strings::full(in_use)),
            scanning: false,
            line: match state {
                Some(state) => state.into(),
                None => strings::free_of(v.free_bytes, v.total_bytes).0,
            },
        };
        if let VolumeState::Scanning { progress, .. } = self.session.read(cx).state(root) {
            space.share = progress.fraction().unwrap_or(0.);
            space.level = Fill::Normal;
            space.figure = how_far(&progress).map(strings::full);
            space.scanning = true;
        }
        item.icon = volume_icon(v.kind);
        item.name = volume_name(root, &v.label).into();
        item.says =
            strings::volume_in_sidebar(&item.name, in_use, level == Fill::AlmostFull, state).into();
        item.space = Some(space);
        item.off = false;
        item
    }

    #[cfg(test)]
    pub(super) fn volumes_in_sidebar(&self, cx: &App) -> Vec<String> {
        let root = |item: Item| match item.goal {
            Goal::Page(Page::Volume(root)) => Some(root),
            Goal::Page(_) | Goal::Place(_) => None,
        };
        self.items(cx).into_iter().filter_map(root).collect()
    }

    /// The pages of the open Volume.
    fn places(chosen: usize) -> impl Iterator<Item = Item> {
        Place::ALL.into_iter().map(move |place| {
            let id = match place {
                Place::Overview => "place-overview",
                Place::Files => "place-files",
                Place::Find => "place-find",
                Place::Growth => "place-growth",
                Place::Duplicates => "place-duplicates",
                Place::Cleanup => "place-cleanup",
                // These are never listed.
                Place::Unaccounted => "place-unaccounted",
                Place::Export => "place-export",
            };
            let mut item = Item::plain(Goal::Place(place), id, place_icon(place), place.name());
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
        // With a handle of its own, gpui doesn't ask the line if Tab stops there.
        let handle = cx.focus_handle().tab_stop(true);
        self.side.push((goal.clone(), handle.clone()));
        handle
    }

    pub(super) fn sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let shape = Shape {
            narrow: is_narrow(window),
            low: window.viewport_size().height < LOW_BELOW,
            // Nothing may get in the way of a cleanup.
            off: self.session.read(cx).stage().is_some(),
        };
        let mut items = self.items(cx);
        self.side
            .retain(|(goal, _)| items.iter().any(|i| i.goal == *goal));
        let settings = items.pop().map(|item| self.line(item, shape, cx));
        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .pt_1()
            .pb_2()
            .map(|list| inset(list, shape));
        let open = self.shown().map(|root| Page::Volume(root.into()));
        let mut named = false;
        for item in items {
            let id = format!("in-sight-{}", item.id);
            let line = match &item.goal {
                Goal::Page(page) if Some(page) == open.as_ref() => {
                    self.open_volume(item, shape, cx).into_any_element()
                }
                Goal::Page(Page::Volume(_)) => {
                    if !named {
                        list = list.child(others(open.is_some(), shape, cx));
                        named = true;
                    }
                    self.line(item, shape, cx).into_any_element()
                }
                Goal::Page(_) | Goal::Place(_) => self.line(item, shape, cx).into_any_element(),
            };
            list = list.child(InSight::new(
                SharedString::from(id),
                &self.side_scroll,
                line,
            ));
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
            .on_key_down(cx.listener(Self::sidebar_key))
            .child(scrolling("sidebar-volumes", &self.side_scroll, list))
            .child(
                div()
                    .flex_none()
                    .pt_1()
                    .pb_3()
                    .map(|below| inset(below, shape))
                    .children(settings),
            )
    }

    /// The open Volume. Pressed, it has a list of all of them.
    fn open_volume(
        &mut self,
        item: Item,
        shape: Shape,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let handle = self.handle(&item.goal, cx);
        let ring = item.ring(OPEN_RING, true, shape.narrow, cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let selector = item.id.to_string();
        let room = div()
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .when(shape.narrow, |room| room.justify_center());
        let what = if shape.narrow {
            room.children(ring)
        } else {
            let space = item.space.as_ref();
            let line = space.map_or("", |space| &space.line).to_string();
            let almost_full = space.is_some_and(|s| s.level == Fill::AlmostFull);
            let below = div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(SMALL)
                .text_color(if almost_full { theme.danger } else { muted })
                .children(almost_full.then(|| Icon::new(IconName::TriangleAlert).xsmall()))
                .child(div().min_w_0().truncate().child(line));
            let names = div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(item.name.clone()),
                )
                .child(below);
            let more = Icon::from(Extra::ChevronsUpDown).small().text_color(muted);
            room.children(ring).child(names).child(more)
        };
        let height = if shape.narrow { px(44.) } else { px(56.) };
        let place = |line: Div| line.w_full().when(!shape.low, |line| line.my_2());
        if shape.off {
            let still = card(cx)
                .rounded(BOX_CORNER)
                .h(height)
                .when(!shape.narrow, |card| card.px_3())
                .flex()
                .items_center()
                .child(what);
            let still = still.id(item.id).debug_selector(move || selector);
            let still = still.role(Role::Label).aria_value(item.says).opacity(0.5);
            return place(div()).child(still);
        }
        let tooltip = if shape.narrow {
            item.says.clone()
        } else {
            strings::CHOOSE_VOLUME.into()
        };
        // Once it is scanned, one of its pages is the one that is open.
        let says = if self.view().is_none() {
            strings::this_page(&item.says)
        } else {
            item.says.to_string()
        };
        let button = Button::new(item.id)
            .debug_selector(move || selector)
            .ghost()
            .accessibility_label(says)
            .tooltip(tooltip)
            .track_focus(&handle)
            .w_full()
            .h(height)
            .map(|b| if shape.narrow { b.p_0() } else { b.px_3() })
            .rounded(BOX_CORNER)
            .border_1()
            .border_color(card_edge(cx))
            .bg(theme.background)
            .shadow(card_shadow(cx))
            .child(what);
        let (shell, now) = (cx.entity().downgrade(), self.page.clone());
        let volumes: Vec<Item> = {
            let entries = self.session.read(cx).volumes().iter();
            entries.map(|entry| self.volume_item(entry, cx)).collect()
        };
        let volumes: Vec<_> = volumes
            .into_iter()
            .filter_map(|v| match v.goal {
                Goal::Page(page) => Some((page, v.icon, v.name, v.off)),
                Goal::Place(_) => None,
            })
            .collect();
        let menu = opens(button).dropdown_menu(move |menu, _, _| {
            // On the left it would take the place of the icon.
            let menu = menu.min_w(WIDTH - px(26.)).scrollable(true);
            let menu = menu.check_side(Side::Right);
            volumes.iter().fold(menu, |menu, (page, icon, name, off)| {
                let (shell, to) = (shell.clone(), page.clone());
                menu.item(
                    PopupMenuItem::new(name.clone())
                        .icon(icon.clone())
                        .checked(*page == now)
                        .disabled(*off)
                        .on_click(move |_, window, cx| {
                            // It fails when the window is closed.
                            let _ = shell.update(cx, |shell, cx| {
                                // The menu was made when it opened, and the
                                // drive may be gone since.
                                if shell.is_there(&to, cx) {
                                    shell.go(to.clone(), window, cx);
                                }
                            });
                        }),
                )
            })
        });
        place(div()).child(menu)
    }

    /// Whether a page of the menu can still be shown.
    fn is_there(&self, page: &Page, cx: &App) -> bool {
        match page {
            Page::Volume(root) => self.session.read(cx).volume(root).is_some(),
            Page::Volumes | Page::Settings => true,
        }
    }

    /// A line that leads to a page or a Volume.
    fn line(&mut self, item: Item, shape: Shape, cx: &mut Context<Self>) -> Stateful<Div> {
        let place = self.view().map(|view| view.read(cx).place_in_sidebar());
        let here = match &item.goal {
            Goal::Page(page) => self.page == *page,
            Goal::Place(p) => place == Some(*p),
        };
        let off = shape.off || item.off;
        let handle = self.handle(&item.goal, cx);
        let of_volume = matches!(item.goal, Goal::Page(Page::Volume(_)));
        let theme = cx.theme();
        let (blue, on_blue) = (theme.primary, theme.primary_foreground);
        let (line, radius, muted) = (theme.ring, theme.radius, theme.muted_foreground);
        let hovered = tint(theme.foreground, 0.05, cx);
        let focus = here.then(|| focus_ring(cx));
        let height = match (of_volume, shape.narrow, shape.low) {
            (true, false, false) => VOLUME_LINE,
            (_, _, true) => LOW_LINE,
            (_, _, false) => LINE,
        };
        let what = if of_volume {
            volume_line(&item, shape, cx)
        } else {
            page_line(&item, here, shape, cx)
        };
        let Item { goal, id, says, .. } = item;
        let selector = id.to_string();
        div()
            .id(id)
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(says.clone())
            .when(here, |line| line.aria_description(strings::THIS_PAGE))
            .relative()
            .flex_none()
            .w_full()
            .h(height)
            .flex()
            .items_center()
            .when(shape.narrow, |line| {
                line.justify_center()
                    .tooltip(move |window, cx| Tooltip::new(says.clone()).build(window, cx))
            })
            .when(!shape.narrow, |line| line.gap_3().px_3())
            .rounded(radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .text_color(muted)
            .font_weight(FontWeight::MEDIUM)
            .when(here, |line| {
                line.bg(blue)
                    .text_color(on_blue)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .children(what)
            .map(|row| {
                if off {
                    return row.opacity(0.5);
                }
                row.track_focus(&handle)
                    .focus_visible(move |s| match focus {
                        Some(ring) => s.shadow(ring),
                        None => s.border_color(line),
                    })
                    .when(!here, |row| row.hover(|s| s.bg(hovered)))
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
        if self.session.read(cx).stage().is_some() || self.dialog(cx).is_some() {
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
        // In the order of the list on the page with all of them, whichever is
        // open.
        let page = match n {
            1 => Some(Page::Volumes),
            n => match self.session.read(cx).volumes().get(n - 2) {
                Some(VolumeEntry::Ready(v)) => Some(Page::Volume(v.root.clone())),
                Some(VolumeEntry::NoAnswer { .. }) | None => None,
            },
        };
        if let Some(page) = page {
            self.go(page, window, cx);
            cx.stop_propagation();
        }
    }
}

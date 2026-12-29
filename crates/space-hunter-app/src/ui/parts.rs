//! What several pages are made of.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Background, Bounds, Div, ElementId, Entity, FontWeight, Hsla, Pixels, Role,
    ScrollHandle, SharedString, Stateful, Window, div, point, px, relative,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::scroll::{ScrollableElement, Scrollbar, ScrollbarMode};
use gpui_component::{ActiveTheme, Disableable, FocusableExt, Icon, IconName, Selectable, Sizable};
use space_hunter_core::cleanup::RiskLevel;
use space_hunter_core::view::kinds::FileKind;

use super::icons::Extra;
use super::theme::{
    BODY, BOX_CORNER, CARD_CORNER, CELL_CORNER, CellLook, KEY_CORNER, NOTE, PART, PART_CORNER,
    PartLook, SMALL, TICK_CORNER, TITLE, blue_back, card_edge, card_shadow, cell_look, colour,
    current, edge, field_edge, focus_on_blue, focus_on_strip, on_blue, palette,
    quiet_button_on_blue, soft_blue, strip_look, tint, track, white_button,
};
use crate::strings;

/// Moves a part of a page that scrolls into sight. `false` if it was there.
pub fn reveal(scroll: &ScrollHandle, place: Bounds<Pixels>) -> bool {
    let seen = scroll.bounds();
    let up = (place.bottom() - seen.bottom()).max(px(0.));
    // The top matters more, if not all of it fits.
    let up = up.min(place.top() - seen.top());
    let at = scroll.offset();
    scroll.set_offset(point(at.x, at.y - up));
    up != px(0.)
}

/// Text that a screen reader finds as well; it skips plain elements.
pub fn text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(text.clone())
        .child(text)
}

pub fn heading(title: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    div()
        .id("title")
        .role(Role::Heading)
        .aria_label(title.clone())
        .text_size(TITLE)
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

/// Of a part of a page.
pub fn subheading(id: &'static str, title: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    div()
        .id(id)
        .role(Role::Heading)
        .aria_label(title.clone())
        .text_size(PART)
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

pub fn button(id: &'static str, text: &'static str) -> Button {
    Button::new(id).debug_selector(|| id.into()).label(text)
}

/// One of several, of which one can be chosen. A contrast theme has no shade
/// for that: there it is a border and a tick.
pub fn chosen(button: Button, on: bool, cx: &App) -> Button {
    let button = button.selected(on).toggled(on);
    if !on || current(cx).windows.contrast.is_none() {
        return button;
    }
    button.icon(IconName::Check).border_color(cx.theme().ring)
}

/// The same as a chip, dark while it is the one.
pub fn preset(id: &'static str, text: &'static str, on: bool, cx: &App) -> Button {
    let button = in_chip(button(id, text));
    if !on || current(cx).windows.contrast.is_some() {
        return chosen(button, on, cx);
    }
    let look = strip_look(cx);
    let dark = ButtonCustomVariant::new(cx)
        .foreground(look.text)
        .hover(look.back)
        .active(look.back);
    // gpui-component gives it a fifth of its colour.
    button.toggled(true).custom(dark).bg(look.back)
}

/// A field to type in. Nothing but its edge shows where it is.
pub fn field(state: &Entity<InputState>, cx: &App) -> Input {
    let contrast = current(cx).windows.contrast.is_some();
    Input::new(state)
        .border_color(field_edge(cx))
        // gpui-component mixes a grey for it in the dark.
        .when(contrast, |field| field.bg(cx.theme().background))
}

/// A small button that says how something is. What it leads to is added to
/// it, in the colour for that.
pub fn chip(id: &'static str, icon: impl Into<Icon>, says: &'static str) -> Button {
    in_chip(button(id, says).icon(icon.into()))
}

fn in_chip(button: Button) -> Button {
    button.h(px(32.)).px_3().text_size(NOTE)
}

/// The keys for something.
pub fn keys(keys: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px_1()
        .rounded(KEY_CORNER)
        .border_1()
        .border_color(theme.input)
        .text_size(SMALL)
        .text_color(theme.muted_foreground)
        .child(keys.into())
}

/// Something to know about a page, in one strip. What can be done about it
/// is added at its end.
pub fn notice(
    id: &'static str,
    icon: impl Into<Icon>,
    what: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(edge(theme.warning, cx))
        .bg(tint(theme.warning, 0.1, cx))
        .child(icon.into().small().flex_none().text_color(theme.warning))
        .child(
            text(id, what)
                .debug_selector(|| id.into())
                .flex_1()
                .min_w_0(),
        )
}

/// A part of a page that scrolls. The page moves to it when something in it
/// gets the focus, or a keyboard or screen reader would be on a button that
/// nobody sees, and that a screen reader could not press.
#[derive(IntoElement)]
pub struct InSight {
    id: ElementId,
    scroll: ScrollHandle,
    child: AnyElement,
}

impl InSight {
    pub fn new(id: impl Into<ElementId>, scroll: &ScrollHandle, child: impl IntoElement) -> Self {
        InSight {
            id: id.into(),
            scroll: scroll.clone(),
            child: child.into_any_element(),
        }
    }
}

impl RenderOnce for InSight {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let kept = window.use_keyed_state(self.id, cx, |_, cx| {
            (cx.focus_handle(), Rc::new(Cell::new(false)))
        });
        let (focus, had) = kept.read(cx).clone();
        let (inside, scroll) = (focus.clone(), self.scroll);
        div()
            .flex_none()
            .track_focus(&focus)
            .on_children_prepainted(move |bounds, window, cx| {
                let has = inside.contains_focused(window, cx);
                // Also when it is left, or it would come into sight only once.
                let before = had.replace(has);
                let new = has && !before;
                let Some(&place) = bounds.first().filter(|_| new) else {
                    return;
                };
                let seen = scroll.bounds();
                // What was clicked stays under the mouse.
                if !window.last_input_was_keyboard() && seen.contains(&place.center()) {
                    return;
                }
                if reveal(&scroll, place) {
                    window.on_next_frame(|window, _| window.refresh());
                }
            })
            .child(self.child)
    }
}

/// For a button that opens a menu or an explanation. The library opens them
/// on a press, and doesn't tell screen readers that the button can be used.
pub fn opens(button: Button) -> Button {
    button.on_click(|_, _, _| {})
}

/// A chip that says what is chosen, with all there is to choose from. `None`
/// in place of a choice is a hint. One that is `set` leaves something out: it
/// is blue, and what it says is the reason.
pub fn filter<T: Clone + PartialEq + 'static>(
    id: &'static str,
    name: &'static str,
    now: T,
    set: bool,
    all: Vec<(Option<T>, String)>,
    choose: impl Fn(T, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let button = in_chip(Button::new(id));
    let button = match current(cx).windows.contrast {
        _ if !set => button,
        Some(_) => button.icon(IconName::Check).border_color(cx.theme().ring),
        None => {
            let (back, ink) = (soft_blue(cx), cx.theme().link);
            let blue = ButtonCustomVariant::new(cx)
                .foreground(ink)
                .hover(back)
                .active(back);
            button.custom(blue).bg(back).border_1().border_color(ink)
        }
    };
    choices_of(button, id, name, now, all, choose)
}

/// The same on the blue card.
pub fn choices_on_blue<T: Clone + PartialEq + 'static>(
    id: &'static str,
    name: &'static str,
    now: T,
    all: Vec<(Option<T>, String)>,
    choose: impl Fn(T, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let button = quiet_on_blue_card(in_chip(Button::new(id)), cx);
    choices_of(button, id, name, now, all, choose)
}

/// What a small page says of the copies it stands for.
#[derive(Copy, Clone)]
pub enum PageOf {
    /// Blue.
    Stays,
    /// Red, with a cross.
    Goes,
    /// With a tick, and in no colour: what happens to it isn't known yet.
    Ticked,
    NotTicked,
}

/// A small page, for one copy of a file. More than a few of them are one
/// page with their `number`.
pub fn page_of(what: PageOf, number: Option<String>, cx: &App) -> Div {
    let theme = cx.theme();
    let (line, back) = match what {
        PageOf::Goes => (theme.danger, tint(theme.danger, 0.1, cx)),
        PageOf::Stays => (theme.link, soft_blue(cx)),
        PageOf::Ticked | PageOf::NotTicked => (theme.muted_foreground, theme.background),
    };
    let sign = match what {
        PageOf::Goes => Some(IconName::Close),
        PageOf::Ticked => Some(IconName::Check),
        PageOf::Stays | PageOf::NotTicked => None,
    };
    let sign = sign.map(|sign| Icon::new(sign).size(px(10.)));
    div()
        .h(px(18.))
        .min_w(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(PART_CORNER)
        .border_1()
        .border_color(line)
        .bg(back)
        .text_color(line)
        .text_size(SMALL)
        .when(number.is_some(), |page| page.px_1().gap_1())
        .children(sign)
        .children(number)
}

fn choices_of<T: Clone + PartialEq + 'static>(
    button: Button,
    id: &'static str,
    name: &'static str,
    now: T,
    all: Vec<(Option<T>, String)>,
    choose: impl Fn(T, &mut App) + 'static,
) -> AnyElement {
    let is_now = move |value: &Option<T>| value.as_ref() == Some(&now);
    let chosen = all.iter().find(|(value, _)| is_now(value));
    let label = strings::say(name, chosen.map_or("", |c| &c.1));
    let button = button
        .debug_selector(|| id.into())
        .label(label)
        .dropdown_caret(true)
        .disabled(all.len() == 1);
    let choose = Rc::new(choose);
    opens(button)
        .dropdown_menu(move |menu, _, _| {
            all.iter().fold(menu, |menu, (value, says)| {
                let Some(chosen) = value.clone() else {
                    return menu.separator().label(says.clone());
                };
                let choose = choose.clone();
                let item = PopupMenuItem::new(says.clone())
                    .checked(is_now(value))
                    .on_click(move |_, _, cx| choose(chosen.clone(), cx));
                menu.item(item)
            })
        })
        .into_any_element()
}

/// A button that says something in short, and explains it when pressed.
/// `inside` is only for tests.
pub fn explained(
    id: &'static str,
    inside: &'static str,
    says: String,
    lines: impl Fn(&App) -> Vec<String> + 'static,
) -> Popover {
    let button = explaining(id, &says).label(says);
    explained_by(button, inside, lines)
}

/// The same where what it is about stands next to it. `says` is only for
/// screen readers.
pub fn explained_beside(
    id: &'static str,
    inside: &'static str,
    says: &str,
    lines: impl Fn(&App) -> Vec<String> + 'static,
) -> Popover {
    explained_by(explaining(id, says), inside, lines)
}

fn explaining(id: &'static str, says: &str) -> Button {
    Button::new(id)
        .debug_selector(|| id.into())
        .ghost()
        .small()
        .icon(IconName::Info)
        .accessibility_label(format!("{says}. {}", strings::WHAT_IS_THIS))
}

fn explained_by(
    button: Button,
    inside: &'static str,
    lines: impl Fn(&App) -> Vec<String> + 'static,
) -> Popover {
    Popover::new(inside)
        .trigger(opens(button))
        .content(move |_, _, cx| {
            let lines = lines(cx).into_iter().enumerate();
            div()
                .debug_selector(|| inside.into())
                .flex()
                .flex_col()
                .gap_2()
                .max_w(px(420.))
                .text_size(BODY)
                .children(lines.map(|(i, line)| text(("about", i), line)))
        })
}

/// A bar of parts, each with its share of 0 to 1. A tiny one can still be
/// seen.
pub fn space_bar(height: Pixels, parts: Vec<(f32, AnyElement)>, cx: &App) -> Div {
    let parts = parts.into_iter().map(|(share, part)| {
        let width = relative(share.clamp(0., 1.));
        div().h_full().w(width).min_w(px(4.)).child(part)
    });
    div()
        .w_full()
        .h(height)
        .flex()
        .gap(px(2.))
        .rounded(cx.theme().radius_lg)
        .overflow_hidden()
        .children(parts)
}

/// A page that scrolls, with its scrollbar.
pub fn scrolling(id: &'static str, scroll: &ScrollHandle, page: impl IntoElement) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .relative()
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(page),
        )
        .vertical_scrollbar(scroll)
}

/// Shown at all times: for what is short, and must not be missed.
pub fn plain_scrollbar(scroll: &ScrollHandle) -> Div {
    let bar = Scrollbar::vertical(scroll).mode(ScrollbarMode::Always);
    div().absolute().inset_0().child(bar.viewport_from_layout())
}

/// What belongs together, white on the ground of the window.
pub fn card(cx: &App) -> Div {
    div()
        .rounded(CARD_CORNER)
        .border_1()
        .border_color(card_edge(cx))
        .bg(cx.theme().background)
        .shadow(card_shadow(cx))
}

/// The card with the one thing to do next. At most one on a page.
pub fn blue_card(cx: &App) -> Div {
    let contrast = current(cx).windows.contrast.is_some();
    div()
        .rounded(CARD_CORNER)
        .when(contrast, |card| {
            card.border_1().border_color(cx.theme().border)
        })
        .bg(blue_back(cx))
        .text_color(on_blue(cx))
}

/// The button on it.
pub fn on_blue_card(button: Button, cx: &App) -> Button {
    if current(cx).windows.contrast.is_some() {
        return button;
    }
    // gpui-component gives it a fifth of its colour.
    // Its own focus would be a blue line on blue.
    let focus = focus_on_blue(cx);
    button
        .custom(white_button(cx))
        .bg(gpui::white())
        .focus_ring(false)
        .focus_visible(move |s| s.shadow(focus))
}

/// A button there that isn't the one to press next.
pub fn quiet_on_blue_card(button: Button, cx: &App) -> Button {
    if current(cx).windows.contrast.is_some() {
        return button;
    }
    let focus = focus_on_blue(cx);
    button
        .custom(quiet_button_on_blue(cx))
        .border_1()
        .border_color(on_blue(cx))
        .focus_ring(false)
        .focus_visible(move |s| s.shadow(focus))
}

/// Something in a card that the user has to look at, in the colour for it.
pub fn set_off(colour: Hsla, cx: &App) -> Div {
    div()
        .p_3()
        .rounded(BOX_CORNER)
        .border_1()
        .border_color(edge(colour, cx))
        .bg(tint(colour, 0.1, cx))
}

/// The one figure that a page is about, and what it is. It is smaller where
/// there is little room.
pub fn figure_of(size: Pixels, what: &'static str, value: String, cx: &App) -> Stateful<Div> {
    figure_in(size, what, value, cx.theme().muted_foreground)
}

/// The same on a ground where quiet text has another colour.
pub fn figure_in(size: Pixels, what: &'static str, value: String, muted: Hsla) -> Stateful<Div> {
    div()
        .id(what)
        .debug_selector(|| "figure".into())
        .role(Role::Label)
        .aria_value(format!("{what}: {value}"))
        .child(div().text_color(muted).child(what))
        .child(
            div()
                .text_size(size)
                .font_weight(FontWeight::SEMIBOLD)
                .child(value),
        )
}

/// A word or a number about what it stands next to.
pub fn tag(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .rounded(TICK_CORNER)
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_size(SMALL)
        .font_weight(FontWeight::SEMIBOLD)
}

/// How risky it is to clean something: the word says it, the dot helps to
/// find it.
pub fn risk_tag(risk: RiskLevel, cx: &App) -> Div {
    tag(cx).child(risk_dot(risk, cx)).child(strings::risk(risk))
}

pub fn risk_dot(risk: RiskLevel, cx: &App) -> Div {
    let theme = cx.theme();
    let dot = match risk {
        RiskLevel::Safe => theme.success,
        RiskLevel::Review => theme.warning,
        RiskLevel::Expert => theme.danger,
    };
    div().size(px(6.)).flex_none().rounded(px(3.)).bg(dot)
}

/// What is chosen and what comes next, along the bottom of a page. Texts in
/// it get their colours from `strip_look`.
pub fn strip(cx: &App) -> Div {
    let look = strip_look(cx);
    let contrast = current(cx).windows.contrast.is_some();
    div()
        .flex_none()
        .w_full()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py_2()
        .rounded(CARD_CORNER)
        .when(contrast, |strip| strip.border_1().border_color(look.edge))
        .bg(look.back)
        .text_color(look.text)
        .child(Icon::new(Extra::Clean).flex_none())
}

/// A button on that strip that isn't the one to press next.
pub fn on_strip(button: Button, cx: &App) -> Button {
    if current(cx).windows.contrast.is_some() {
        return button;
    }
    let look = strip_look(cx);
    let quiet = ButtonCustomVariant::new(cx)
        .foreground(look.text)
        .hover(look.hover)
        .active(look.hover);
    seen_on_strip(button.custom(quiet).border_1().border_color(look.edge), cx)
}

/// Gives a button there a focus that can be seen.
pub fn seen_on_strip(button: Button, cx: &App) -> Button {
    let focus = focus_on_strip(cx);
    button
        .focus_ring(false)
        .focus_visible(move |s| s.shadow(focus))
}

/// The colour of a kind of file, as in the treemap.
pub fn kind_swatch(kind: FileKind, cx: &App) -> Div {
    swatch(colour(palette(cx.theme().is_dark())[kind as usize]), cx)
}

/// What an entry is, in the colour of its kind. A folder has none.
pub fn icon_tile(kind: Option<FileKind>, size: Pixels, cx: &App) -> Div {
    let icon = match kind {
        None => Icon::new(IconName::Folder),
        Some(FileKind::Video) => Icon::new(Extra::Film),
        Some(FileKind::Image) => Icon::new(Extra::Image),
        Some(FileKind::Audio) => Icon::new(Extra::Music),
        Some(FileKind::Document) => Icon::new(IconName::FileText),
        Some(FileKind::Archive) => Icon::new(Extra::Archive),
        Some(FileKind::Code) => Icon::new(Extra::Code),
        Some(FileKind::App) => Icon::new(Extra::Package),
        Some(FileKind::System) => Icon::new(IconName::Cpu),
        Some(FileKind::Other) => Icon::new(IconName::File),
    };
    let contrast = current(cx).windows.contrast.is_some();
    let look = match kind {
        None if !contrast => CellLook {
            back: track(cx),
            line: track(cx),
            ink: cx.theme().muted_foreground,
        },
        _ => cell_look(kind, None, cx),
    };
    div()
        .size(size)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(CELL_CORNER)
        .border_1()
        .border_color(look.line)
        .bg(look.back)
        .text_color(look.ink)
        .child(icon.small())
}

/// The colour of a bar for something of this kind. The one of `Other` could
/// hardly be told from what is behind it.
pub fn kind_bar(kind: Option<FileKind>, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        _ if current(cx).windows.contrast.is_some() => theme.progress_bar,
        None => theme.progress_bar,
        Some(FileKind::Other) => theme.muted_foreground,
        Some(kind) => colour(palette(theme.is_dark())[kind as usize]),
    }
}

/// A small square of a colour, next to what it stands for.
pub fn swatch(colour: Hsla, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size(px(12.))
        .flex_none()
        .rounded(px(2.))
        .border_1()
        .border_color(theme.border)
        .bg(colour)
}

/// The same for a part of a whole, as it is painted there.
pub fn part_swatch(look: PartLook) -> Div {
    div()
        .size(px(12.))
        .flex_none()
        .rounded(PART_CORNER)
        .border_1()
        .border_color(look.line)
        .bg(look.back)
}

/// A thin bar for an amount next to others, of which the largest is 1. Like
/// `meter`, it says nothing to a screen reader.
pub fn amount(share: f32, colour: Background, cx: &App) -> Div {
    div()
        .h(px(6.))
        .rounded(PART_CORNER)
        // The one shade a contrast theme has would look like a second amount.
        .map(|bar| match current(cx).windows.contrast {
            Some(_) => bar.border_1().border_color(cx.theme().foreground),
            None => bar.bg(track(cx)),
        })
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(share.clamp(0., 1.)))
                // A tiny one can still be seen.
                .when(share > 0., |bar| bar.min_w(px(4.)))
                .rounded(PART_CORNER)
                .bg(colour),
        )
}

/// How full a Volume is, in what it means for the user.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Fill {
    Normal,
    /// From 90%.
    High,
    /// From 95%.
    AlmostFull,
}

pub fn fill(used: u64, total: u64) -> Fill {
    let used = u128::from(used) * 100;
    let from = |percent: u128| total > 0 && used >= u128::from(total) * percent;
    if from(95) {
        Fill::AlmostFull
    } else if from(90) {
        Fill::High
    } else {
        Fill::Normal
    }
}

/// The colour of how full something is.
pub fn fill_colour(fill: Fill, normal: Hsla, cx: &App) -> Hsla {
    match fill {
        Fill::Normal => normal,
        Fill::High => cx.theme().warning,
        Fill::AlmostFull => cx.theme().danger,
    }
}

/// A bar for a share of 0 to 1. It says nothing to a screen reader: the
/// figure is always next to it.
pub fn meter(share: f32, fill: Fill, cx: &App) -> Div {
    let colour = fill_colour(fill, cx.theme().progress_bar, cx);
    amount(share, colour.into(), cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_changes_level_at_90_and_95() {
        assert_eq!(fill(0, 0), Fill::Normal);
        assert_eq!(fill(8999, 10_000), Fill::Normal);
        assert_eq!(fill(9000, 10_000), Fill::High);
        assert_eq!(fill(9499, 10_000), Fill::High);
        assert_eq!(fill(9500, 10_000), Fill::AlmostFull);
        assert_eq!(fill(u64::MAX, u64::MAX), Fill::AlmostFull);
    }
}

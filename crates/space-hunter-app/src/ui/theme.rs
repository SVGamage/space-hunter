//! Colours, sizes and corners, for light, dark and contrast themes.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Background, BoxShadow, Global, Hsla, Pixels, SharedString, WindowAppearance, checkerboard,
    linear_color_stop, linear_gradient, pattern_slash, px, rgb,
};
use gpui_component::button::ButtonCustomVariant;
use gpui_component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use space_hunter_core::config::ThemeSetting;
use space_hunter_core::system::{Appearance, SystemColours};
use space_hunter_core::view::kinds::FileKind;

/// Red, green and blue by `FileKind`, then for smaller items.
type Palette = [Rgb; FileKind::COUNT + 1];

/// The colours of the file kinds, in the order of `FileKind::ALL`. In a
/// map any two can meet, so every pair of them is far enough apart, also
/// for people who can't tell red from green or blue from yellow. The least
/// distance in OKLab × 100 is 17 for full colour vision and 9 otherwise.
/// Next to the kinds, smaller items have at least 9.
const LIGHT: Palette = [
    [0x63, 0x23, 0xb6],  // Video
    [0xff, 0xb5, 0x18],  // Image
    [0xd9, 0x25, 0x77],  // Audio
    [0x1f, 0x67, 0xf1],  // Document
    [0xfa, 0x70, 0x50],  // Archive
    [0x1d, 0x75, 0x57],  // Code
    [0x27, 0xb6, 0xd8],  // App
    [0x33, 0x3f, 0x4f],  // System
    [0xca, 0xcf, 0xd7],  // Other
    LIGHT_SHADES.ground, // smaller items
];
const DARK: Palette = [
    [0x7b, 0x1f, 0xc5], // Video
    [0xfa, 0xb8, 0x30], // Image
    [0xd5, 0x09, 0x66], // Audio
    [0x21, 0x62, 0xfa], // Document
    [0xff, 0x6e, 0x48], // Archive
    [0x07, 0x72, 0x3a], // Code
    [0x2b, 0xb7, 0xdf], // App
    [0x6d, 0x6c, 0x8b], // System
    [0xc9, 0xd3, 0xda], // Other
    DARK_SHADES.soft,   // smaller items
];

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

pub fn colour([r, g, b]: [u8; 3]) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

/// The first Windows 11, and the first one with fonts of its own.
const WINDOWS_11: u32 = 22000;

/// Sizes of text. Nothing else is used.
pub const SMALL: Pixels = px(12.);
pub const NOTE: Pixels = px(13.);
pub const BODY: Pixels = px(14.);
/// Of a card, or a part of a page.
pub const PART: Pixels = px(15.);
/// What a page says in one line.
pub const HEADLINE: Pixels = px(18.);
pub const TITLE: Pixels = px(26.);
/// The figure of a page where there is little room.
pub const LOW_FIGURE: Pixels = px(32.);
/// The one figure that a page is about.
pub const FIGURE: Pixels = px(52.);
/// What gpui-component measures by. Its text is an eighth smaller, which is
/// `BODY`.
const REM: Pixels = px(16.);

/// Corners, from the smallest things to the largest.
pub const KEY_CORNER: Pixels = px(5.);
/// Of a part of a bar.
pub const PART_CORNER: Pixels = px(3.);
pub const TICK_CORNER: Pixels = px(6.);
const BUTTON_CORNER: Pixels = px(10.);
/// Of a cell of the map, and of a group of them.
pub const CELL_CORNER: Pixels = px(7.);
pub const GROUP_CORNER: Pixels = px(12.);
/// Of a box in a card, or above the page.
pub const BOX_CORNER: Pixels = px(14.);
pub const CARD_CORNER: Pixels = px(18.);

/// How long a ring takes to turn once, while nobody knows how far something is.
pub const TURN: Duration = Duration::from_millis(1600);

/// What the look depends on.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Look {
    pub setting: ThemeSetting,
    pub windows: Appearance,
    /// Of Windows; 0 when it can't be told.
    pub build: u32,
}

impl Global for Look {}

/// What was applied last.
pub fn current(cx: &App) -> Look {
    cx.try_global().copied().unwrap_or_default()
}

/// The font of this Windows.
pub fn font_family(build: u32) -> &'static str {
    if build >= WINDOWS_11 {
        "Segoe UI Variable Text"
    } else {
        "Segoe UI"
    }
}

type Rgb = [u8; 3];

/// The colours of everything but files, for light or dark.
struct Shades {
    /// Behind the cards, the sidebar and the title bar.
    ground: Rgb,
    card: Rgb,
    /// Set into a card, and under the mouse.
    soft: Rgb,
    /// Between things. It is never all that shows a control.
    line: Rgb,
    /// Of a button. Its text says what it is.
    button_edge: Rgb,
    /// Of what is known by its edge alone, such as a tick box.
    edge: Rgb,
    /// Of a bar, behind what is filled.
    track: Rgb,
    /// The same on the ground, where `track` could not be seen in the light.
    ground_track: Rgb,
    ink: Rgb,
    muted: Rgb,
    /// What can be done, where one is, and amounts.
    blue: Rgb,
    /// What blue gets darker to.
    blue_end: Rgb,
    /// Behind what is chosen.
    soft_blue: Rgb,
    /// Blue that can be read as text.
    blue_text: Rgb,
    good: Rgb,
    warning: Rgb,
    danger: Rgb,
}

const LIGHT_SHADES: Shades = Shades {
    ground: [0xec, 0xed, 0xf1],
    card: [0xff, 0xff, 0xff],
    soft: [0xf4, 0xf5, 0xf8],
    line: [0xe3, 0xe5, 0xeb],
    button_edge: [0xd3, 0xd7, 0xe0],
    edge: [0x7c, 0x83, 0x94],
    track: [0xe6, 0xe8, 0xee],
    ground_track: [0xc9, 0xcd, 0xd7],
    ink: [0x0f, 0x11, 0x16],
    muted: [0x5a, 0x61, 0x70],
    blue: [0x1f, 0x4b, 0xff],
    blue_end: [0x0e, 0x2f, 0xc4],
    soft_blue: [0xe8, 0xec, 0xff],
    blue_text: [0x1f, 0x4b, 0xff],
    good: [0x0b, 0x7a, 0x54],
    warning: [0x8a, 0x52, 0x00],
    danger: [0xc4, 0x2b, 0x3a],
};
const DARK_SHADES: Shades = Shades {
    ground: [0x0b, 0x0c, 0x0f],
    card: [0x16, 0x18, 0x1d],
    soft: [0x1e, 0x21, 0x27],
    line: [0x29, 0x2c, 0x35],
    button_edge: [0x3a, 0x3f, 0x4b],
    edge: [0x6b, 0x73, 0x84],
    track: [0x2a, 0x2e, 0x37],
    ground_track: [0x2a, 0x2e, 0x37],
    ink: [0xf3, 0xf4, 0xf7],
    muted: [0xa1, 0xa8, 0xb6],
    blue: [0x3d, 0x63, 0xff],
    blue_end: [0x24, 0x42, 0xd6],
    soft_blue: [0x1d, 0x27, 0x50],
    blue_text: [0x8f, 0xa6, 0xff],
    good: [0x4c, 0xd6, 0xa0],
    warning: [0xff, 0xc5, 0x66],
    danger: [0xff, 0x74, 0x80],
};
/// Of buttons that delete, with white text.
const DELETE: Rgb = [0xc4, 0x2b, 0x3a];

fn shades(dark: bool) -> &'static Shades {
    if dark { &DARK_SHADES } else { &LIGHT_SHADES }
}

/// Behind the cards, the sidebar and the title bar.
pub fn ground(cx: &App) -> Hsla {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.window);
    }
    colour(shades(Theme::global(cx).is_dark()).ground)
}

/// Behind what is filled of a bar.
pub fn track(cx: &App) -> Hsla {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.disabled);
    }
    colour(shades(Theme::global(cx).is_dark()).track)
}

/// The same for what lies on the ground, as in the sidebar.
pub fn ground_track(cx: &App) -> Hsla {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.disabled);
    }
    colour(shades(Theme::global(cx).is_dark()).ground_track)
}

/// Of a field to type in. The one of gpui-component is that of buttons.
pub fn field_edge(cx: &App) -> Hsla {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.window_text);
    }
    colour(shades(Theme::global(cx).is_dark()).edge)
}

/// Around a card. In the light its shadow and its white are enough.
pub fn card_edge(cx: &App) -> Hsla {
    let theme = Theme::global(cx);
    if current(cx).windows.contrast.is_none() && !theme.is_dark() {
        return gpui::transparent_black();
    }
    theme.border
}

/// Around something blue that has the focus, with a gap in between: a blue
/// line right at its edge could not be seen.
pub fn focus_ring(cx: &App) -> Vec<BoxShadow> {
    let line = |colour, wide| BoxShadow::new(px(0.), px(0.), colour).spread_radius(px(wide));
    vec![line(Theme::global(cx).ring, 3.), line(ground(cx), 1.5)]
}

/// Around the white button on the blue card. White is all that can be seen
/// there, and the gap keeps it apart from the button.
pub fn focus_on_blue(cx: &App) -> Vec<BoxShadow> {
    let gap = colour(shades(Theme::global(cx).is_dark()).blue_end);
    let line = |colour, wide| BoxShadow::new(px(0.), px(0.), colour).spread_radius(px(wide));
    vec![line(gpui::white(), 4.), line(gap, 2.)]
}

/// Of the card that says what to do next, and of nothing else. A contrast
/// theme has a border there instead.
pub fn blue_back(cx: &App) -> Background {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.window).into();
    }
    let s = shades(Theme::global(cx).is_dark());
    let stop = |c, at| linear_color_stop(colour(c), at);
    linear_gradient(160., stop(s.blue, 0.), stop(s.blue_end, 1.))
}

/// All text on that card. A paler blue would be too faint in the dark.
pub fn on_blue(cx: &App) -> Hsla {
    match current(cx).windows.contrast {
        Some(c) => colour(c.window_text),
        None => gpui::white(),
    }
}

/// A button on that card, white in the light and in the dark.
pub fn white_button(cx: &App) -> ButtonCustomVariant {
    let s = &LIGHT_SHADES;
    ButtonCustomVariant::new(cx)
        .color(gpui::white())
        .foreground(colour(s.ink))
        .hover(colour(s.soft))
        .active(colour(s.track))
}

/// Another button on that card. It gets darker under the mouse, or its white
/// text would be too faint.
pub fn quiet_button_on_blue(cx: &App) -> ButtonCustomVariant {
    let darker = colour(shades(Theme::global(cx).is_dark()).blue_end);
    ButtonCustomVariant::new(cx)
        .foreground(gpui::white())
        .hover(darker)
        .active(darker)
}

/// The strip along the bottom with the Cleanup Plan: dark on a light page, and
/// light on a dark one.
#[derive(Copy, Clone)]
pub struct StripLook {
    pub back: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub danger: Hsla,
    /// Around its buttons.
    pub edge: Hsla,
    /// Of a button under the mouse.
    pub hover: Hsla,
}

pub fn strip_look(cx: &App) -> StripLook {
    let theme = Theme::global(cx);
    if current(cx).windows.contrast.is_some() {
        return StripLook {
            back: theme.background,
            text: theme.foreground,
            muted: theme.muted_foreground,
            danger: theme.danger,
            edge: theme.input,
            hover: theme.background,
        };
    }
    let (own, other) = (shades(theme.is_dark()), shades(!theme.is_dark()));
    StripLook {
        back: colour(own.ink),
        text: colour(other.ink),
        muted: colour(other.muted),
        danger: colour(other.danger),
        edge: colour(other.edge),
        hover: colour(other.track),
    }
}

/// Around a button on it that has the focus. Blue could hardly be seen there.
pub fn focus_on_strip(cx: &App) -> Vec<BoxShadow> {
    let look = strip_look(cx);
    let line = |colour, wide| BoxShadow::new(px(0.), px(0.), colour).spread_radius(px(wide));
    vec![line(look.text, 3.), line(look.back, 1.5)]
}

/// Around the one of several cards that is chosen, next to its border.
pub fn chosen_line(cx: &App) -> Vec<BoxShadow> {
    let line = BoxShadow::new(px(0.), px(0.), Theme::global(cx).ring);
    vec![line.spread_radius(px(1.))]
}

/// The three rings of the picture on that card, and what is behind them.
pub fn blue_picture() -> ([Hsla; 3], Hsla) {
    let of = |kind: FileKind| colour(LIGHT[kind as usize]);
    let rings = [gpui::white(), of(FileKind::Image), of(FileKind::App)];
    (rings, gpui::white().opacity(0.14))
}

/// The three pages of the picture on the card in Duplicates, the last one in
/// front, and the lines on them.
pub fn page_picture() -> ([Hsla; 3], Hsla) {
    let pages = [[0x8f, 0xa6, 0xff], [0xc9, 0xd4, 0xff], [0xff; 3]];
    (pages.map(colour), colour(LIGHT_SHADES.blue).opacity(0.35))
}

/// The small window that shows a theme: the ground, a card on it, and two
/// kinds of lines on that.
pub fn window_picture(dark: bool) -> [Hsla; 4] {
    let s = shades(dark);
    [s.ground, s.card, s.blue, s.edge].map(colour)
}

/// Behind an icon that leads somewhere.
pub fn soft_blue(cx: &App) -> Hsla {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.window);
    }
    colour(shades(Theme::global(cx).is_dark()).soft_blue)
}

/// What holds the space of a Volume, the most first. Blues and greys: these
/// are amounts, and the kinds of files have the other colours.
const LIGHT_RAMP: [Rgb; 7] = [
    [0x1f, 0x4b, 0xff],
    [0x5f, 0x80, 0xff],
    [0x93, 0xa9, 0xff],
    [0x0e, 0x2f, 0xa8],
    [0xb9, 0xc4, 0xde],
    [0x7d, 0x8a, 0xa8],
    [0x4a, 0x55, 0x71],
];
const DARK_RAMP: [Rgb; 7] = [
    [0x4a, 0x6d, 0xff],
    [0x7c, 0x95, 0xff],
    [0xa9, 0xb9, 0xff],
    [0x2c, 0x46, 0xb8],
    [0x5c, 0x66, 0x80],
    [0x87, 0x92, 0xad],
    [0xc3, 0xca, 0xd9],
];

/// How a part of a whole is painted, in a bar or a ring.
#[derive(Copy, Clone)]
pub struct PartLook {
    pub back: Background,
    /// Around it. A contrast theme has nothing else to tell parts by.
    pub line: Hsla,
    /// Where there is no room for a line around it, as in a ring.
    pub mark: Background,
}

/// A contrast theme has no shades, so each part has a pattern of its own.
/// None is like that of `unexplained`.
fn in_one_colour(i: usize, line: Hsla) -> Background {
    match i {
        0 => line.into(),
        1 => checkerboard(line, 4.),
        2 => pattern_slash(line, 1., 2.),
        3 => checkerboard(line, 2.),
        4 => pattern_slash(line, 4., 3.),
        _ => pattern_slash(line, 1., 9.),
    }
}

/// Of the entry with this place in the order.
pub fn part_look(i: usize, cx: &App) -> PartLook {
    if let Some(c) = current(cx).windows.contrast {
        let line = colour(c.window_text);
        let pattern = in_one_colour(i, line);
        return PartLook {
            back: pattern,
            line,
            mark: pattern,
        };
    }
    let ramp = if Theme::global(cx).is_dark() {
        &DARK_RAMP
    } else {
        &LIGHT_RAMP
    };
    let back = colour(ramp[i.min(ramp.len() - 1)]);
    PartLook {
        back: back.into(),
        line: back,
        mark: back.into(),
    }
}

/// Of the space that no file explains.
pub fn unexplained(cx: &App) -> PartLook {
    let theme = Theme::global(cx);
    let hatched = pattern_slash(theme.muted_foreground, 2., 6.);
    PartLook {
        back: hatched,
        mark: hatched,
        line: match current(cx).windows.contrast {
            Some(_) => theme.foreground,
            None => gpui::transparent_black(),
        },
    }
}

/// How a cell of the map is painted.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CellLook {
    pub back: Hsla,
    /// Around it. Most cells have it in their own colour.
    pub line: Hsla,
    pub ink: Hsla,
}

/// So many percent of its colour are left to a kind that isn't the chosen one.
const FADED: u32 = 12;

/// Of a cell of this kind, or of several items together. If a kind is chosen,
/// the others fade.
pub fn cell_look(kind: Option<FileKind>, chosen: Option<FileKind>, cx: &App) -> CellLook {
    let stands_out = chosen.is_some() && kind == chosen;
    if let Some(c) = current(cx).windows.contrast {
        let (back, ink) = match stands_out {
            true => (c.highlight, c.highlight_text),
            false => (c.window, c.window_text),
        };
        return CellLook {
            back: colour(back),
            line: colour(c.window_text),
            ink: colour(ink),
        };
    }
    let dark = Theme::global(cx).is_dark();
    let s = shades(dark);
    let own = palette(dark)[kind.map_or(FileKind::COUNT, |kind| kind as usize)];
    let faded = chosen.is_some() && !stands_out;
    let back = if faded { mix(s.soft, own, FADED) } else { own };
    let line = match kind {
        Some(_) => back,
        // It could hardly be told from the ground of its group.
        None if faded => s.button_edge,
        None => s.edge,
    };
    let ink = match kind {
        Some(_) if !faded => text_on_all(&[back]),
        _ => s.muted,
    };
    CellLook {
        back: colour(back),
        line: colour(line),
        ink: colour(ink),
    }
}

/// Behind the cells of a group, and the line around it.
pub fn group_look(cx: &App) -> (Hsla, Hsla) {
    if let Some(c) = current(cx).windows.contrast {
        return (colour(c.window), colour(c.window_text));
    }
    let soft = colour(shades(Theme::global(cx).is_dark()).soft);
    (soft, soft)
}

/// A touch of a colour, to set something off from the page. A contrast theme
/// has no such shades: there a border has to do it.
pub fn tint(colour: Hsla, strength: f32, cx: &App) -> Hsla {
    match current(cx).windows.contrast {
        Some(_) => gpui::transparent_black(),
        None => colour.opacity(strength),
    }
}

/// The border around what is set off in this colour.
pub fn edge(colour: Hsla, cx: &App) -> Hsla {
    match current(cx).windows.contrast {
        Some(_) => colour,
        None => colour.opacity(0.35),
    }
}

/// Under a card. A shadow falls on what was painted before it, so a wider one
/// would darken the card next to it. In the dark it could not be seen.
pub fn card_shadow(cx: &App) -> Vec<BoxShadow> {
    let theme = Theme::global(cx);
    if theme.is_dark() || !theme.shadow {
        return Vec::new();
    }
    let ink = colour(LIGHT_SHADES.ink).opacity(0.05);
    vec![
        BoxShadow::new(px(0.), px(1.), ink).blur_radius(px(2.)),
        BoxShadow::new(px(0.), px(2.), ink).blur_radius(px(10.)),
    ]
}

fn mode(look: Look, system: WindowAppearance) -> ThemeMode {
    if let Some(c) = look.windows.contrast {
        // The user's need comes before a setting of this app.
        let light = contrast(c.window, [0; 3]) >= contrast(c.window, [255; 3]);
        return if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
    }
    match look.setting {
        ThemeSetting::System => system.into(),
        ThemeSetting::Light => ThemeMode::Light,
        ThemeSetting::Dark => ThemeMode::Dark,
    }
}

pub fn apply(look: Look, system: WindowAppearance, cx: &mut App) {
    cx.set_global(look);
    // All animations of gpui and gpui-component ask for this.
    cx.set_reduce_motion(look.windows.still);
    let registry = ThemeRegistry::global(cx);
    let (light, dark) = (
        registry.default_light_theme(),
        registry.default_dark_theme(),
    );
    let (light, dark) = match &look.windows.contrast {
        Some(c) => (in_contrast(light, c, look), in_contrast(dark, c, look)),
        None => (
            adjusted(light, &LIGHT_SHADES, look),
            adjusted(dark, &DARK_SHADES, look),
        ),
    };
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(mode(look, system), None, cx);
    let shades = shades(Theme::global(cx).is_dark());
    let selected = colour(match look.windows.contrast {
        // What is selected has a border in the colour for that.
        Some(c) => c.window,
        None => shades.soft_blue,
    });
    let theme = Theme::global_mut(cx);
    // gpui-component makes these a fifth as strong as asked for.
    (theme.table_active, theme.list_active) = (selected, selected);
    theme.tokens.table_active = selected.into();
    theme.tokens.list_active = selected.into();
}

/// `base` in our colours. What is not set follows from the rest, such as the
/// shades for hovering and pressing.
fn adjusted(base: &Rc<ThemeConfig>, s: &Shades, look: Look) -> Rc<ThemeConfig> {
    let mut config = ThemeConfig::clone(base);
    config.font_size = Some(REM.into());
    config.radius = Some(f32::from(BUTTON_CORNER) as usize);
    config.radius_lg = Some(f32::from(CARD_CORNER) as usize);
    config.font_family = Some(font_family(look.build).into());
    // Or none would come back after a contrast theme.
    config.shadow = Some(true);
    let c = &mut config.colors;
    let set = |colour: Rgb| Some(hex(colour));
    let clear = || Some(SharedString::from("#00000000"));

    // Cards, dialogs and sheets. The window is painted with `ground`.
    c.background = set(s.card);
    c.foreground = set(s.ink);
    c.border = set(s.line);
    c.input = set(s.button_edge);
    c.muted = set(s.track);
    c.muted_foreground = set(s.muted);
    c.popover = set(s.card);
    c.popover_foreground = set(s.ink);
    c.accent = set(s.soft);
    c.accent_foreground = set(s.ink);
    c.button = set(s.card);
    c.button_hover = set(s.soft);
    c.button_active = set(s.track);
    c.secondary = set(s.card);
    c.secondary_foreground = set(s.ink);
    c.secondary_hover = set(s.soft);
    c.secondary_active = set(s.track);
    c.warning = set(s.warning);
    c.danger = set(s.danger);
    c.success = set(s.good);
    c.button_danger = set(DELETE);
    c.button_danger_foreground = set([255; 3]);
    c.button_danger_hover = set(mix(DELETE, [0; 3], 12));
    c.button_danger_active = set(mix(DELETE, [0; 3], 24));
    c.title_bar = clear();
    c.title_bar_border = clear();
    c.tab_bar = clear();
    c.tab_bar_segmented = set(s.track);
    c.tab_foreground = set(s.muted);
    c.tab_active_foreground = set(s.ink);
    c.table = set(s.card);
    c.table_even = set(s.card);
    c.table_head = set(s.card);
    c.table_head_foreground = set(s.muted);
    c.table_row_border = clear();
    c.table_hover = set(s.soft);
    c.table_active = set(s.soft_blue);
    c.table_active_border = set(s.blue);
    c.list_active = set(s.soft_blue);
    c.list_active_border = set(s.blue);
    c.progress_bar = set(s.blue);
    c.switch = set(s.edge);

    c.primary = set(s.blue);
    c.primary_foreground = set([255; 3]);
    c.primary_hover = set(mix(s.blue, s.blue_end, 50));
    c.primary_active = set(s.blue_end);
    c.ring = set(s.blue_text);
    c.link = set(s.blue_text);
    c.link_hover = set(s.blue_text);
    c.link_active = set(s.blue_text);
    Rc::new(config)
}

/// `base` in the colours of a contrast theme and no others. Every state that
/// gpui-component would mix a shade for is set.
fn in_contrast(base: &Rc<ThemeConfig>, s: &SystemColours, look: Look) -> Rc<ThemeConfig> {
    let mut config = ThemeConfig::clone(base);
    config.font_size = Some(REM.into());
    config.radius = Some(f32::from(BUTTON_CORNER) as usize);
    config.radius_lg = Some(f32::from(CARD_CORNER) as usize);
    config.font_family = Some(font_family(look.build).into());
    config.shadow = Some(false);
    let c = &mut config.colors;
    let [
        window,
        ink,
        chosen,
        on_chosen,
        button,
        on_button,
        link,
        disabled,
    ] = [
        s.window,
        s.window_text,
        s.highlight,
        s.highlight_text,
        s.button,
        s.button_text,
        s.link,
        s.disabled,
    ]
    .map(|c| Some(hex(c)));
    let clear = Some(SharedString::from("#00000000"));
    for of_page in [
        &mut c.background,
        &mut c.muted,
        &mut c.popover,
        &mut c.table,
        &mut c.table_even,
        &mut c.table_head,
        &mut c.table_hover,
        &mut c.table_active,
        &mut c.list,
        &mut c.list_active,
        &mut c.list_hover,
        &mut c.tab_bar_segmented,
        &mut c.skeleton,
        &mut c.switch_thumb,
    ] {
        of_page.clone_from(&window);
    }
    for of_text in [
        &mut c.foreground,
        &mut c.border,
        &mut c.input,
        &mut c.muted_foreground,
        &mut c.popover_foreground,
        &mut c.warning,
        &mut c.danger,
        &mut c.success,
        &mut c.info,
        &mut c.tab_foreground,
        &mut c.tab_active_foreground,
        &mut c.table_head_foreground,
        &mut c.progress_bar,
        &mut c.caret,
        &mut c.scrollbar_thumb,
        &mut c.scrollbar_thumb_hover,
    ] {
        of_text.clone_from(&ink);
    }
    for of_chosen in [
        &mut c.primary,
        &mut c.primary_hover,
        &mut c.primary_active,
        &mut c.button_danger,
        &mut c.button_danger_hover,
        &mut c.button_danger_active,
        &mut c.accent,
        &mut c.selection,
        &mut c.ring,
        &mut c.table_active_border,
        &mut c.list_active_border,
    ] {
        of_chosen.clone_from(&chosen);
    }
    for on in [
        &mut c.primary_foreground,
        &mut c.button_danger_foreground,
        &mut c.accent_foreground,
    ] {
        on.clone_from(&on_chosen);
    }
    // What is chosen of several has a border and a tick, not a shade.
    for of_button in [
        &mut c.button,
        &mut c.button_hover,
        &mut c.button_active,
        &mut c.secondary,
        &mut c.secondary_hover,
        &mut c.secondary_active,
    ] {
        of_button.clone_from(&button);
    }
    c.button_foreground.clone_from(&on_button);
    c.secondary_foreground = on_button;
    for of_link in [&mut c.link, &mut c.link_hover, &mut c.link_active] {
        of_link.clone_from(&link);
    }
    c.switch = disabled;
    for none in [
        &mut c.title_bar,
        &mut c.title_bar_border,
        &mut c.tab_bar,
        &mut c.table_row_border,
        &mut c.scrollbar,
    ] {
        none.clone_from(&clear);
    }
    Rc::new(config)
}

/// `a` with this many percent of `b` in it.
fn mix(a: Rgb, b: Rgb, percent: u32) -> Rgb {
    std::array::from_fn(|i| {
        let (a, b) = (u32::from(a[i]), u32::from(b[i]));
        ((a * (100 - percent) + b * percent) / 100) as u8
    })
}

fn hex([r, g, b]: [u8; 3]) -> SharedString {
    format!("#{r:02x}{g:02x}{b:02x}").into()
}

/// Black or white, whichever is easier to read where it is hardest.
/// On one colour that is always a contrast of at least 4.5 : 1.
pub fn text_on_all(backgrounds: &[Rgb]) -> Rgb {
    let worst = |ink: Rgb| {
        let each = backgrounds.iter().map(|&back| contrast(back, ink));
        each.fold(f32::MAX, f32::min)
    };
    if worst([0; 3]) >= worst([255; 3]) {
        [0; 3]
    } else {
        [255; 3]
    }
}

/// The WCAG contrast ratio, 1 to 21.
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let luminance = |c: [u8; 3]| {
        let [r, g, b] = c.map(|v| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn table_headings_are_readable(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for setting in [ThemeSetting::Light, ThemeSetting::Dark] {
                let look = Look {
                    setting,
                    ..Look::default()
                };
                apply(look, WindowAppearance::Light, cx);
                let theme = Theme::global(cx);
                let rgb = |c: Hsla| {
                    let c = c.to_rgb();
                    [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)
                };
                let (ink, paper) = (rgb(theme.table_head_foreground), rgb(theme.table_head));
                assert!(
                    contrast(ink, paper) >= 4.5,
                    "{setting:?}: {ink:?} on {paper:?}"
                );
            }
        });
    }

    #[test]
    fn accent_text_is_readable() {
        assert!((contrast([0; 3], [255; 3]) - 21.0).abs() < 0.01);
        for r in (0..=255).step_by(15) {
            for g in (0..=255).step_by(15) {
                for b in (0..=255).step_by(15) {
                    let c = [r as u8, g as u8, b as u8];
                    assert!(contrast(c, text_on_all(&[c])) >= 4.5, "{c:?}");
                }
            }
        }
    }

    #[gpui::test]
    fn setting_wins_over_windows(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for (setting, system, dark) in [
                (ThemeSetting::System, WindowAppearance::Dark, true),
                (ThemeSetting::System, WindowAppearance::Light, false),
                (ThemeSetting::Light, WindowAppearance::Dark, false),
                (ThemeSetting::Dark, WindowAppearance::Light, true),
            ] {
                let look = Look {
                    setting,
                    ..Look::default()
                };
                apply(look, system, cx);
                assert_eq!(Theme::global(cx).is_dark(), dark, "{setting:?}");
            }
        });
    }

    fn used(c: Hsla) -> Rgb {
        assert_eq!(c.a, 1., "{c:?} can be seen through");
        let c = c.to_rgb();
        [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)
    }

    /// Light and dark, each with its shades.
    fn in_both(cx: &mut TestAppContext, check: impl Fn(&Shades, &App)) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for (setting, s) in [
                (ThemeSetting::Light, &LIGHT_SHADES),
                (ThemeSetting::Dark, &DARK_SHADES),
            ] {
                let look = Look {
                    setting,
                    ..Look::default()
                };
                apply(look, WindowAppearance::Light, cx);
                check(s, cx);
            }
        });
    }

    #[gpui::test]
    fn blue_is_the_main_colour(cx: &mut TestAppContext) {
        in_both(cx, |s, cx| {
            let theme = Theme::global(cx);
            assert_eq!(theme.button_primary, theme.primary);
            assert_eq!(used(theme.primary), s.blue);
            assert_eq!(used(theme.primary_foreground), [255; 3]);
            assert_eq!(used(theme.link), s.blue_text);
        });
    }

    /// Dialogs and sheets are painted with the background of the theme.
    #[gpui::test]
    fn nothing_shines_through(cx: &mut TestAppContext) {
        in_both(cx, |s, cx| {
            let theme = Theme::global(cx);
            assert_eq!(theme.tokens.background, theme.background.into());
            assert_eq!(used(theme.background), s.card);
            assert_eq!(used(theme.popover), s.card);
            assert_eq!(used(ground(cx)), s.ground);
        });
    }

    #[gpui::test]
    fn shadows_stay_near_their_card(cx: &mut TestAppContext) {
        in_both(cx, |_, cx| {
            let shadows = card_shadow(cx);
            assert_eq!(shadows.is_empty(), Theme::global(cx).is_dark());
            assert!(shadows.iter().all(|s| s.blur_radius <= px(10.)));
        });
        cx.update(|cx| {
            apply(in_night(), WindowAppearance::Light, cx);
            assert!(card_shadow(cx).is_empty());
        });
    }

    /// Every colour is another one, so that a mixed one shows.
    const NIGHT: SystemColours = SystemColours {
        window: [0, 0, 0],
        window_text: [255, 255, 255],
        highlight: [0x1a, 0xeb, 0xff],
        highlight_text: [0, 0, 1],
        button: [0, 1, 0],
        button_text: [255, 255, 0],
        link: [0x75, 0xe9, 0xfc],
        disabled: [0x3f, 0xf2, 0x3f],
    };

    fn in_night() -> Look {
        Look {
            setting: ThemeSetting::Light,
            windows: Appearance {
                contrast: Some(NIGHT),
                ..Appearance::default()
            },
            build: 26100,
        }
    }

    /// There a pattern is all that tells which arc a line of the list is.
    #[gpui::test]
    fn parts_differ_in_a_contrast_theme(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            apply(in_night(), WindowAppearance::Light, cx);
            let mut marks: Vec<Background> = (0..6).map(|i| part_look(i, cx).mark).collect();
            marks.push(unexplained(cx).mark);
            for (i, mark) in marks.iter().enumerate() {
                assert!(!marks[..i].contains(mark), "number {i}");
            }
        });
    }

    #[gpui::test]
    fn contrast_theme_uses_only_system_colours(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            apply(in_night(), WindowAppearance::Light, cx);
            let t = Theme::global(cx);
            // The page is black, whatever the app is set to.
            assert!(t.is_dark() && !t.shadow);
            let s = NIGHT;
            let ours = [s.window, s.window_text, s.highlight, s.highlight_text];
            let ours = ours
                .into_iter()
                .chain([s.button, s.button_text, s.link, s.disabled]);
            let ours: Vec<Hsla> = ours.map(colour).collect();
            for (i, used) in [
                t.background,
                t.foreground,
                t.border,
                t.input,
                t.muted,
                t.muted_foreground,
                t.popover,
                t.popover_foreground,
                t.accent,
                t.accent_foreground,
                t.primary,
                t.primary_hover,
                t.primary_active,
                t.primary_foreground,
                t.button_primary,
                t.button_primary_hover,
                t.button_primary_active,
                t.button_primary_foreground,
                t.button,
                t.button_hover,
                t.button_active,
                t.button_foreground,
                t.secondary,
                t.secondary_hover,
                t.secondary_active,
                t.secondary_foreground,
                t.button_secondary,
                t.button_secondary_hover,
                t.button_secondary_active,
                t.button_secondary_foreground,
                t.button_danger,
                t.button_danger_hover,
                t.button_danger_active,
                t.button_danger_foreground,
                t.warning,
                t.danger,
                t.success,
                t.link,
                t.link_hover,
                t.link_active,
                t.table,
                t.table_even,
                t.table_head,
                t.table_head_foreground,
                t.table_hover,
                t.table_active,
                t.table_active_border,
                t.list_active,
                t.list_active_border,
                t.tab_foreground,
                t.tab_active_foreground,
                t.progress_bar,
                t.ring,
                t.scrollbar_thumb,
                ground(cx),
                track(cx),
                ground_track(cx),
                edge(t.warning, cx),
                field_edge(cx),
                card_edge(cx),
                on_blue(cx),
                soft_blue(cx),
                strip_look(cx).back,
                strip_look(cx).text,
                strip_look(cx).muted,
                strip_look(cx).danger,
                strip_look(cx).edge,
                strip_look(cx).hover,
                part_look(0, cx).line,
                unexplained(cx).line,
            ]
            .into_iter()
            .enumerate()
            {
                assert!(ours.contains(&used), "number {i}: {used:?}");
            }
            assert_eq!(blue_back(cx), colour(s.window).into());
            // Here the edge of a button is as strong as any other.
            assert_eq!(t.input, colour(s.window_text));
            // In their pairs.
            assert_eq!(t.primary_foreground, colour(s.highlight_text));
            assert_eq!(t.accent_foreground, colour(s.highlight_text));
            assert_eq!(t.secondary_foreground, colour(s.button_text));
            for button in [t.button, t.button_hover, t.button_active] {
                assert_eq!(button, colour(s.button));
            }
            assert_eq!(t.button_foreground, colour(s.button_text));
            assert_eq!(tint(t.warning, 0.1, cx).a, 0.);
            // Back to our own.
            apply(Look::default(), WindowAppearance::Light, cx);
            let t = Theme::global(cx);
            assert_eq!(t.background, colour(LIGHT_SHADES.card));
            assert!(t.shadow);
        });
    }

    #[gpui::test]
    fn dialogs_are_opaque_in_a_contrast_theme(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for system in [WindowAppearance::Light, WindowAppearance::Dark] {
                apply(in_night(), system, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.tokens.background, colour(NIGHT.window).into());
            }
        });
    }

    #[gpui::test]
    fn no_motion_when_windows_says_so(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for still in [true, false] {
                let windows = Appearance {
                    still,
                    ..Appearance::default()
                };
                let look = Look {
                    windows,
                    ..Look::default()
                };
                apply(look, WindowAppearance::Light, cx);
                assert_eq!(cx.reduce_motion(), still);
            }
        });
    }

    /// What people see who lack one of the three kinds of cones, for linear
    /// red, green and blue (Machado, Oliveira and Fernandes, "A
    /// Physiologically-based Model for Simulation of Color Vision
    /// Deficiency", 2009).
    const COLOUR_BLIND: [[[f64; 3]; 3]; 3] = [
        [
            [0.152286, 1.052583, -0.204868],
            [0.114503, 0.786281, 0.099216],
            [-0.003882, -0.048116, 1.051998],
        ],
        [
            [0.367322, 0.860646, -0.227968],
            [0.280085, 0.672501, 0.047413],
            [-0.011820, 0.042940, 0.968881],
        ],
        [
            [1.255528, -0.076749, -0.178779],
            [-0.078411, 0.930809, 0.147602],
            [0.004733, 0.691367, 0.303900],
        ],
    ];

    fn times(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
        m.map(|row| row.iter().zip(v).map(|(a, b)| a * b).sum())
    }

    /// From linear red, green and blue (Ottosson, "A perceptual color space
    /// for image processing", 2020).
    fn oklab(rgb: [f64; 3]) -> [f64; 3] {
        let cones = [
            [0.4122214708, 0.5363325363, 0.0514459929],
            [0.2119034982, 0.6806995451, 0.1073969566],
            [0.0883024619, 0.2817188376, 0.6299787005],
        ];
        let lab = [
            [0.2104542553, 0.7936177850, -0.0040720468],
            [1.9779984951, -2.4285922050, 0.4505937099],
            [0.0259040371, 0.7827717662, -0.8086757660],
        ];
        times(&lab, times(&cones, rgb).map(f64::cbrt))
    }

    fn linear(c: u8) -> f64 {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    /// How far apart two colours are, for full colour vision and for the
    /// three kinds of colour blindness.
    fn distances(a: Rgb, b: Rgb) -> (f64, [f64; 3]) {
        let far = |a: [f64; 3], b: [f64; 3]| {
            let squares = a.iter().zip(b).map(|(a, b)| (a - b) * (a - b));
            100.0 * squares.sum::<f64>().sqrt()
        };
        let (a, b) = (a.map(linear), b.map(linear));
        let blind = COLOUR_BLIND.map(|eyes| {
            let see = |c| oklab(times(&eyes, c).map(|v| v.clamp(0.0, 1.0)));
            far(see(a), see(b))
        });
        (far(oklab(a), oklab(b)), blind)
    }

    #[test]
    fn kinds_can_be_told_apart() {
        for palette in [&LIGHT, &DARK] {
            let (kinds, others) = palette.split_at(FileKind::COUNT);
            for (i, &a) in kinds.iter().enumerate() {
                for &b in &kinds[i + 1..] {
                    let (full, blind) = distances(a, b);
                    assert!(full >= 17.0, "{a:x?} and {b:x?}: {full}");
                    let least = blind.into_iter().fold(f64::MAX, f64::min);
                    assert!(least >= 9.0, "{a:x?} and {b:x?}: {blind:?}");
                }
                // Between the light kinds and white there is no room for 17.
                let (full, blind) = distances(a, others[0]);
                let least = blind.into_iter().fold(full, f64::min);
                assert!(least >= 9.0, "{a:x?} and smaller items: {least}");
            }
        }
    }

    fn assert_read(ink: Rgb, back: Rgb) {
        let ratio = contrast(back, ink);
        assert!(ratio >= 4.5, "{ink:x?} on {back:x?}: {ratio}");
    }

    #[gpui::test]
    fn text_can_be_read_on_every_surface(cx: &mut TestAppContext) {
        in_both(cx, |s, cx| {
            let t = Theme::global(cx);
            for back in [s.ground, s.card, s.soft] {
                for ink in [s.ink, s.muted, s.blue_text, s.good, s.warning, s.danger] {
                    assert_read(ink, back);
                }
            }
            // Pressed buttons, what isn't chosen of a switch, and chosen rows.
            for back in [s.track, s.soft_blue] {
                assert_read(s.ink, back);
                assert_read(s.muted, back);
            }
            // Tags and chosen things.
            for ink in [s.blue_text, s.good, s.warning, s.danger] {
                assert_read(ink, s.soft_blue);
            }
            // Notices: a touch of their colour on the card.
            for of_notice in [t.warning, t.danger] {
                let back = t.background.blend(tint(of_notice, 0.1, cx));
                assert_read(s.ink, used(back));
                assert_read(s.muted, used(back));
            }
            // The tag of a Volume that is almost full.
            let back = t.background.blend(tint(t.danger, 0.1, cx));
            assert_read(s.danger, used(back));
            // Under the mouse in the sidebar, and in the title bar.
            let hovered = ground(cx).blend(tint(t.foreground, 0.05, cx));
            assert_read(s.ink, used(hovered));
            assert_read(s.muted, used(hovered));
            // The strip with the Cleanup Plan.
            let strip = strip_look(cx);
            for ink in [strip.text, strip.muted, strip.danger] {
                assert_read(used(ink), used(strip.back));
            }
            assert_read(used(strip.text), used(strip.hover));
            assert!(contrast(used(strip.edge), used(strip.back)) >= 3.0);
            // Fields to type in.
            let field = used(t.background.blend(t.input_background()));
            assert_read(s.ink, field);
            assert_read(s.muted, field);
            // White on blue, from one end to the other, and on red.
            assert_eq!(used(on_blue(cx)), [255; 3]);
            // The focus there: its line, and the gap to the white button.
            let [line, gap] = &focus_on_blue(cx)[..] else {
                panic!("not two lines");
            };
            assert!(line.spread_radius > gap.spread_radius);
            assert!(contrast(used(gap.color), [255; 3]) >= 3.0);
            for percent in (0..=100).step_by(10) {
                let blue = mix(s.blue, s.blue_end, percent);
                assert_read([255; 3], blue);
                assert!(contrast(used(line.color), blue) >= 3.0);
            }
            for (ink, back) in [
                (t.button_primary_foreground, t.button_primary),
                (t.button_primary_foreground, t.button_primary_hover),
                (t.button_primary_foreground, t.button_primary_active),
                (t.button_danger_foreground, t.button_danger),
                (t.button_danger_foreground, t.button_danger_hover),
                (t.button_danger_foreground, t.button_danger_active),
                (t.button_foreground, t.button),
                (t.button_foreground, t.button_hover),
                (t.button_foreground, t.button_active),
                (t.secondary_foreground, t.secondary_active),
                (t.accent_foreground, t.accent),
                (t.tab_foreground, t.tab_bar_segmented),
                (t.tab_active_foreground, t.background),
                (t.foreground, t.table_active),
                (t.foreground, t.table_hover),
            ] {
                assert_read(used(ink), used(back));
            }
        });
        for back in LIGHT_RAMP.into_iter().chain(DARK_RAMP) {
            assert_read(text_on_all(&[back]), back);
        }
        for palette in [&LIGHT, &DARK] {
            for &back in palette {
                assert_read(text_on_all(&[back]), back);
            }
        }
    }

    #[gpui::test]
    fn names_can_be_read_on_every_cell(cx: &mut TestAppContext) {
        let kinds = || FileKind::ALL.into_iter().map(Some).chain([None]);
        in_both(cx, |s, cx| {
            for chosen in kinds() {
                for kind in kinds() {
                    let look = cell_look(kind, chosen, cx);
                    assert_read(used(look.ink), used(look.back));
                    if chosen.is_some() && kind == chosen {
                        assert_eq!(look, cell_look(kind, None, cx));
                    }
                }
            }
            assert_eq!(used(group_look(cx).0), s.soft);
            assert_read(s.ink, s.soft);
            // Several items together have no colour that says what they are.
            assert!(contrast(used(cell_look(None, None, cx).line), s.soft) >= 3.0);
        });
    }

    /// There the chosen kind has the colour for that, and no other has one.
    #[gpui::test]
    fn cells_have_no_kind_colours_in_a_contrast_theme(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            apply(in_night(), WindowAppearance::Light, cx);
            for kind in FileKind::ALL {
                let look = cell_look(Some(kind), None, cx);
                assert_eq!(look, cell_look(None, None, cx));
                assert_eq!(look.back, colour(NIGHT.window));
                assert_eq!(look.line, colour(NIGHT.window_text));
                let chosen = cell_look(Some(kind), Some(kind), cx);
                assert_eq!(chosen.back, colour(NIGHT.highlight));
                assert_eq!(chosen.ink, colour(NIGHT.highlight_text));
            }
        });
    }

    #[gpui::test]
    fn edges_of_controls_can_be_seen(cx: &mut TestAppContext) {
        in_both(cx, |s, cx| {
            let t = Theme::global(cx);
            for back in [s.ground, s.card, s.soft] {
                // Tick boxes have the colour of quiet text around them.
                for line in [
                    field_edge(cx),
                    t.muted_foreground,
                    t.ring,
                    t.primary,
                    t.switch,
                ] {
                    let (line, back) = (used(line), back);
                    let ratio = contrast(line, back);
                    assert!(ratio >= 3.0, "{line:x?} on {back:x?}: {ratio}");
                }
            }
            // The focus on a chosen row.
            assert!(contrast(s.blue_text, s.soft_blue) >= 3.0);
            // And on a part of a Volume, which is a line of a list on a card,
            // also while the mouse is on it.
            for back in [t.background, t.accent] {
                assert!(contrast(used(t.ring), used(back)) >= 3.0);
            }
            // How far the empty part of a ring goes.
            assert!(contrast(used(ground_track(cx)), s.ground) >= 1.3);
        });
    }

    #[test]
    fn chosen_can_be_told_from_the_rest() {
        for s in [&LIGHT_SHADES, &DARK_SHADES] {
            assert!(contrast(s.soft_blue, s.card) >= 1.12);
        }
    }
}

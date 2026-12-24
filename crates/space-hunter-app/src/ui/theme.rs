//! Light or dark, and the Windows accent colour.

use std::rc::Rc;

use gpui::{
    App, Background, Global, Hsla, Pixels, SharedString, WindowAppearance, pattern_slash, px, rgb,
};
use gpui_component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use space_hunter_core::config::ThemeSetting;
use space_hunter_core::system::{Appearance, SystemColours};
use space_hunter_core::view::paint::Palette;

/// The colours of the file kinds, in the order of `FileKind::ALL`. In a
/// treemap any two can meet, so every pair of them is far enough apart, also
/// for people who can't tell red from green or blue from yellow. The least
/// distance in OKLab × 100 is 17 for full colour vision and 9 otherwise.
const LIGHT: Palette = [
    [0x9f, 0x36, 0x88],   // Video
    [0xe2, 0xa8, 0x01],   // Image
    [0xb3, 0x97, 0xf5],   // Audio
    [0x21, 0x66, 0xc3],   // Document
    [0x80, 0x79, 0x03],   // Archive
    [0x58, 0xe1, 0x90],   // Code
    [0xea, 0x63, 0x75],   // App
    [0x0f, 0xa3, 0xaa],   // System
    [0x4d, 0x4d, 0x4d],   // Other
    [0xdd, 0xe2, 0xea],   // smaller items
    LIGHT_SHADES.track,   // headings
    LIGHT_SHADES.content, // gaps
];
/// The same but for the greys: a light one would glare here.
const DARK: Palette = [
    [0x9f, 0x36, 0x88], // Video
    [0xe2, 0xa8, 0x01], // Image
    [0xb3, 0x97, 0xf5], // Audio
    [0x21, 0x66, 0xc3], // Document
    [0x80, 0x79, 0x03], // Archive
    [0x58, 0xe1, 0x90], // Code
    [0xea, 0x63, 0x75], // App
    [0x0f, 0xa3, 0xaa], // System
    [0x50, 0x50, 0x50], // Other
    [0x20, 0x24, 0x2b], // smaller items
    DARK_SHADES.track,  // headings
    DARK_SHADES.base,   // gaps
];

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

pub fn colour([r, g, b]: [u8; 3]) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

/// The first Windows 11, and the first one with fonts of its own.
const WINDOWS_11: u32 = 22000;
/// Windows 11 22H2, the first that puts Mica behind a window when asked to.
const HAS_MICA: u32 = 22621;

/// Sizes of text. Nothing else is used.
pub const SMALL: Pixels = px(12.);
pub const BODY: Pixels = px(14.);
pub const PART: Pixels = px(16.);
pub const TITLE: Pixels = px(28.);
/// The one figure that a page is about.
pub const FIGURE: Pixels = px(40.);
/// What gpui-component measures by. Its text is an eighth smaller, which is
/// `BODY`.
const REM: Pixels = px(16.);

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

/// The neutral colours and those of states, for light or dark.
struct Shades {
    /// Behind the sidebar and the title bar, unless Mica is there.
    base: Rgb,
    content: Rgb,
    raised: Rgb,
    /// Set into the page: strips and headings inside a panel.
    sunk: Rgb,
    hover: Rgb,
    line: Rgb,
    /// Of a bar, behind what is filled.
    track: Rgb,
    ink: Rgb,
    muted: Rgb,
    warning: Rgb,
    danger: Rgb,
    success: Rgb,
}

const LIGHT_SHADES: Shades = Shades {
    base: [0xee, 0xf1, 0xf6],
    content: [0xfc, 0xfd, 0xfe],
    raised: [0xff, 0xff, 0xff],
    sunk: [0xf3, 0xf5, 0xf9],
    hover: [0xf1, 0xf3, 0xf7],
    line: [0xe3, 0xe7, 0xed],
    track: [0xdf, 0xe4, 0xec],
    ink: [0x16, 0x19, 0x1d],
    muted: [0x57, 0x61, 0x6d],
    warning: [0x8f, 0x54, 0x00],
    danger: [0xbb, 0x2d, 0x26],
    success: [0x17, 0x70, 0x3e],
};
const DARK_SHADES: Shades = Shades {
    base: [0x15, 0x17, 0x1c],
    content: [0x1c, 0x1f, 0x25],
    raised: [0x25, 0x29, 0x31],
    sunk: [0x18, 0x1b, 0x20],
    hover: [0x2a, 0x2f, 0x38],
    line: [0x30, 0x35, 0x3f],
    track: [0x34, 0x3a, 0x45],
    ink: [0xee, 0xf0, 0xf4],
    muted: [0xa3, 0xac, 0xb9],
    warning: [0xf0, 0xb1, 0x55],
    danger: [0xff, 0x8a, 0x82],
    success: [0x6f, 0xce, 0x97],
};
/// Of buttons that delete, with white text.
const DELETE: Rgb = [0xbb, 0x2d, 0x26];

fn shades(dark: bool) -> &'static Shades {
    if dark { &DARK_SHADES } else { &LIGHT_SHADES }
}

/// Behind the sidebar and the title bar where Mica can't be.
pub fn base(cx: &App) -> Hsla {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.window);
    }
    colour(shades(Theme::global(cx).is_dark()).base)
}

/// Behind what is filled of a bar.
pub fn track(cx: &App) -> Hsla {
    if let Some(c) = current(cx).windows.contrast {
        return colour(c.disabled);
    }
    colour(shades(Theme::global(cx).is_dark()).track)
}

/// What holds the space of a Volume, the most first. One colour: these are
/// amounts, and the kinds of files have the others.
const LIGHT_RAMP: [Rgb; 6] = [
    [0x27, 0x40, 0x5a],
    [0x3c, 0x5a, 0x79],
    [0x53, 0x74, 0x9a],
    [0xa9, 0xbd, 0xd2],
    [0xc8, 0xd5, 0xe2],
    [0xd6, 0xe0, 0xea],
];
const DARK_RAMP: [Rgb; 6] = [
    [0xb4, 0xcb, 0xe4],
    [0x8f, 0xb0, 0xd2],
    [0x71, 0x96, 0xbd],
    [0x45, 0x60, 0x7d],
    [0x38, 0x4e, 0x66],
    [0x2f, 0x42, 0x57],
];

/// How a part of the bar of a Volume is painted.
#[derive(Copy, Clone)]
pub struct PartLook {
    pub back: Background,
    pub ink: Hsla,
    /// Around it. A contrast theme has nothing else to tell parts by.
    pub line: Hsla,
}

/// Of the entry with this place in the order.
pub fn part_look(i: usize, cx: &App) -> PartLook {
    if let Some(c) = current(cx).windows.contrast {
        return PartLook {
            back: colour(c.window).into(),
            ink: colour(c.window_text),
            line: colour(c.window_text),
        };
    }
    let ramp = if Theme::global(cx).is_dark() {
        &DARK_RAMP
    } else {
        &LIGHT_RAMP
    };
    let back = ramp[i.min(ramp.len() - 1)];
    PartLook {
        back: colour(back).into(),
        ink: colour(text_on(back)),
        line: colour(back),
    }
}

/// Of the space that no file explains.
pub fn unexplained(cx: &App) -> PartLook {
    let theme = Theme::global(cx);
    PartLook {
        back: pattern_slash(theme.muted_foreground, 2., 6.),
        ink: theme.foreground,
        line: match current(cx).windows.contrast {
            Some(_) => theme.foreground,
            None => gpui::transparent_black(),
        },
    }
}

/// Of the space that is free.
pub fn free_look(cx: &App) -> PartLook {
    let theme = Theme::global(cx);
    let (back, line) = match current(cx).windows.contrast {
        Some(c) => (colour(c.window), colour(c.disabled)),
        None => (track(cx), track(cx)),
    };
    PartLook {
        back: back.into(),
        ink: theme.foreground,
        line,
    }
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

/// Whether Mica may show. It is as light or dark as Windows, whatever the
/// app is set to, and the text on it has to be readable.
pub fn backdrop(look: Look, system: WindowAppearance) -> bool {
    look.build >= HAS_MICA
        && look.windows.contrast.is_none()
        && mode(look, system) == ThemeMode::from(system)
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
    // The window's own background, which would hide Mica. Dialogs and sheets
    // of gpui-component are painted with it too, and need one of their own.
    let shades = shades(Theme::global(cx).is_dark());
    let selected = colour(match look.windows.contrast {
        // What is selected has a border in the colour for that.
        Some(c) => c.window,
        None => selection(look.windows.accent.unwrap_or(NO_ACCENT), shades),
    });
    let theme = Theme::global_mut(cx);
    theme.tokens.background = gpui::transparent_black().into();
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
    config.font_family = Some(font_family(look.build).into());
    // Or none would come back after a contrast theme.
    config.shadow = Some(true);
    let chosen = look.windows.accent.unwrap_or(NO_ACCENT);
    let readable = readable_accent(chosen, s);
    // A button brings its own background, so it needs help only where the
    // page is as dark as Windows' accent colours are.
    let accent = if s.is_dark() { readable } else { chosen };
    let selected = Some(hex(selection(chosen, s)));
    let c = &mut config.colors;
    let set = |colour: Rgb| Some(hex(colour));
    let clear = || Some(SharedString::from("#00000000"));

    c.background = set(s.content);
    c.foreground = set(s.ink);
    c.border = set(s.line);
    c.input = set(s.line);
    c.muted = set(s.track);
    c.muted_foreground = set(s.muted);
    c.popover = set(s.raised);
    c.popover_foreground = set(s.ink);
    c.accent = set(s.hover);
    c.accent_foreground = set(s.ink);
    c.secondary = set(s.raised);
    c.secondary_foreground = set(s.ink);
    c.secondary_hover = set(s.hover);
    c.secondary_active = set(s.track);
    c.warning = set(s.warning);
    c.danger = set(s.danger);
    c.success = set(s.success);
    c.button_danger = set(DELETE);
    c.button_danger_foreground = set([255; 3]);
    c.button_danger_hover = None;
    c.button_danger_active = None;
    c.title_bar = clear();
    c.title_bar_border = clear();
    c.tab_bar = clear();
    c.tab_bar_segmented = set(s.track);
    c.tab_foreground = set(s.muted);
    c.tab_active_foreground = set(s.ink);
    c.table = set(s.content);
    c.table_even = set(s.content);
    c.table_head = set(s.content);
    c.table_head_foreground = set(s.muted);
    c.table_row_border = clear();
    c.table_hover = set(s.hover);
    c.table_active.clone_from(&selected);
    c.table_active_border = set(accent);
    c.list_active = selected;
    c.list_active_border = set(accent);
    c.progress_bar = set(s.muted);

    c.primary = set(accent);
    c.primary_foreground = set(text_on(accent));
    c.primary_hover = None;
    c.primary_active = None;
    c.ring = set(accent);
    c.link = set(readable);
    c.link_hover = set(readable);
    c.link_active = set(readable);
    Rc::new(config)
}

/// `base` in the colours of a contrast theme and no others. Every state that
/// gpui-component would mix a shade for is set.
fn in_contrast(base: &Rc<ThemeConfig>, s: &SystemColours, look: Look) -> Rc<ThemeConfig> {
    let mut config = ThemeConfig::clone(base);
    config.font_size = Some(REM.into());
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
    for of_button in [
        &mut c.secondary,
        &mut c.secondary_hover,
        &mut c.secondary_active,
    ] {
        of_button.clone_from(&button);
    }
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

/// When Windows does not tell.
const NO_ACCENT: Rgb = [0x1f, 0x62, 0xc4];

impl Shades {
    fn is_dark(&self) -> bool {
        contrast(self.content, [255; 3]) > contrast(self.content, [0; 3])
    }

    fn surfaces(&self) -> [Rgb; 5] {
        [self.base, self.content, self.raised, self.sunk, self.hover]
    }
}

/// The accent colour, with as much white or black in it as it takes to read
/// it as text on every surface. Its hue stays.
fn readable_accent(accent: Rgb, s: &Shades) -> Rgb {
    let end: u32 = if s.is_dark() { 255 } else { 0 };
    let mixed = |percent: u32| {
        accent.map(|c| ((u32::from(c) * (100 - percent) + end * percent) / 100) as u8)
    };
    let readable = |c: &Rgb| s.surfaces().iter().all(|&back| contrast(back, *c) >= 4.5);
    (0..=100).map(mixed).find(readable).unwrap_or(s.ink)
}

/// A touch of the accent colour, as strong as all text on it allows.
fn selection(accent: Rgb, s: &Shades) -> Rgb {
    let mixed = |percent: u32| {
        std::array::from_fn(|i| {
            let (a, b) = (u32::from(accent[i]), u32::from(s.content[i]));
            ((a * percent + b * (100 - percent)) / 100) as u8
        })
    };
    let readable = |&back: &Rgb| contrast(back, s.ink).min(contrast(back, s.muted)) >= 4.5;
    let told_apart = |&back: &Rgb| contrast(back, s.content) >= 1.12;
    let tint = (1..=20).rev().map(mixed).find(readable);
    // White on white, or black on black.
    tint.filter(told_apart).unwrap_or(s.line)
}

fn hex([r, g, b]: [u8; 3]) -> SharedString {
    format!("#{r:02x}{g:02x}{b:02x}").into()
}

/// Black or white, whichever is easier to read on `background`. One of them
/// always has a contrast of at least 4.5 : 1.
pub fn text_on(background: [u8; 3]) -> [u8; 3] {
    let (black, white) = ([0; 3], [255; 3]);
    if contrast(background, black) >= contrast(background, white) {
        black
    } else {
        white
    }
}

/// Black or white, whichever is easier to read where it is hardest.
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
                    assert!(contrast(c, text_on(c)) >= 4.5, "{c:?}");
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

    #[gpui::test]
    fn accent_becomes_the_main_colour(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for setting in [ThemeSetting::Light, ThemeSetting::Dark] {
                let look = Look {
                    setting,
                    windows: Appearance {
                        accent: Some([0xff, 0, 0]),
                        ..Appearance::default()
                    },
                    ..Look::default()
                };
                apply(look, WindowAppearance::Light, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.button_primary, theme.primary);
                assert_eq!(theme.primary_foreground, gpui::black());
                let red: gpui::Hsla = gpui::rgb(0xff0000).into();
                if setting == ThemeSetting::Light {
                    assert_eq!(theme.primary, red);
                } else {
                    // Lighter, or it could not be read.
                    assert!(theme.primary.l > red.l && theme.primary.h == red.h);
                }
            }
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
                t.secondary,
                t.secondary_hover,
                t.secondary_active,
                t.secondary_foreground,
                t.button_secondary,
                t.button_secondary_hover,
                t.button_secondary_active,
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
                base(cx),
                track(cx),
                edge(t.warning, cx),
            ]
            .into_iter()
            .enumerate()
            {
                assert!(ours.contains(&used), "number {i}: {used:?}");
            }
            // In their pairs.
            assert_eq!(t.primary_foreground, colour(s.highlight_text));
            assert_eq!(t.accent_foreground, colour(s.highlight_text));
            assert_eq!(t.secondary_foreground, colour(s.button_text));
            assert_eq!(tint(t.warning, 0.1, cx).a, 0.);
            // Back to our own.
            apply(Look::default(), WindowAppearance::Light, cx);
            let t = Theme::global(cx);
            assert_eq!(t.background, colour(LIGHT_SHADES.content));
            assert!(t.shadow);
        });
    }

    #[test]
    fn no_backdrop_in_a_contrast_theme() {
        let look = in_night();
        for system in [WindowAppearance::Light, WindowAppearance::Dark] {
            assert!(!backdrop(look, system));
        }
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

    #[test]
    fn backdrop_only_when_windows_agrees() {
        use ThemeSetting::{Dark, Light, System};
        let shows = |setting, system, build| {
            let look = Look {
                setting,
                build,
                ..Look::default()
            };
            backdrop(look, system)
        };
        for build in [22621, 26100] {
            for (system, same, other) in [
                (WindowAppearance::Dark, Dark, Light),
                (WindowAppearance::Light, Light, Dark),
            ] {
                assert!(shows(System, system, build) && shows(same, system, build));
                assert!(!shows(other, system, build));
                assert!(![0, 17763, 22000].iter().any(|&b| shows(System, system, b)));
            }
        }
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

    #[test]
    fn colours_can_be_told_apart() {
        let linear = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let far = |a: [f64; 3], b: [f64; 3]| {
            let squares = a.iter().zip(b).map(|(a, b)| (a - b) * (a - b));
            100.0 * squares.sum::<f64>().sqrt()
        };
        for palette in [&LIGHT, &DARK] {
            // The kinds and the smaller items.
            let kinds = &palette[..palette.len() - 2];
            for (i, a) in kinds.iter().enumerate() {
                for b in &kinds[i + 1..] {
                    let (x, y) = (a.map(linear), b.map(linear));
                    let d = far(oklab(x), oklab(y));
                    assert!(d >= 17.0, "{a:x?} and {b:x?}: {d}");
                    for eyes in &COLOUR_BLIND {
                        let see = |c| oklab(times(eyes, c).map(|v| v.clamp(0.0, 1.0)));
                        let d = far(see(x), see(y));
                        assert!(d >= 9.0, "{a:x?} and {b:x?}: {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn text_can_be_read_on_every_surface() {
        for s in [&LIGHT_SHADES, &DARK_SHADES] {
            assert!(contrast(s.track, s.ink) >= 4.5);
            for back in s.surfaces() {
                for ink in [s.ink, s.muted, s.warning, s.danger, s.success] {
                    let ratio = contrast(back, ink);
                    assert!(ratio >= 4.5, "{ink:x?} on {back:x?}: {ratio}");
                }
            }
        }
        assert!(contrast(DELETE, [255; 3]) >= 4.5);
        for back in LIGHT_RAMP.into_iter().chain(DARK_RAMP) {
            assert!(contrast(back, text_on(back)) >= 4.5, "{back:x?}");
        }
    }

    const ACCENTS: [Rgb; 12] = [
        [0, 0, 0],
        [255, 255, 255],
        [0xff, 0xd7, 0],
        [0xc2, 0x1c, 0xd6],
        [0, 0x78, 0xd4],
        [0x7a, 0x75, 0x74],
        [0xe8, 0x11, 0x23],
        [0x10, 0x89, 0x3e],
        [0, 0, 0xff],
        [0x3a, 0, 0x5c],
        [0x4c, 0x4a, 0x48],
        [0x00, 0xb7, 0xc3],
    ];

    fn hue([r, g, b]: Rgb) -> Hsla {
        colour([r, g, b])
    }

    #[test]
    fn dark_accent_is_readable() {
        for s in [&DARK_SHADES, &LIGHT_SHADES] {
            for accent in ACCENTS {
                let c = readable_accent(accent, s);
                for back in s.surfaces() {
                    assert!(contrast(back, c) >= 4.5, "{accent:x?} on {back:x?}");
                }
                let (was, is) = (hue(accent), hue(c));
                if was.s > 0.1 && is.s > 0.1 {
                    let turned = (was.h - is.h).abs();
                    assert!(turned.min(1. - turned) < 0.02, "{accent:x?} became {c:x?}");
                }
            }
        }
    }

    #[test]
    fn accent_that_is_readable_is_not_changed() {
        for accent in [[0x5f, 0xb0, 0xee], [0xff, 0xd7, 0], [255; 3]] {
            assert_eq!(readable_accent(accent, &DARK_SHADES), accent);
        }
        assert_eq!(
            readable_accent([0, 0x5a, 0x9e], &LIGHT_SHADES),
            [0, 0x5a, 0x9e]
        );
    }

    #[test]
    fn selection_can_be_told_from_the_rest() {
        for s in [&LIGHT_SHADES, &DARK_SHADES] {
            for accent in ACCENTS {
                let back = selection(accent, s);
                assert!(contrast(back, s.ink) >= 4.5 && contrast(back, s.muted) >= 4.5);
                assert!(contrast(back, s.content) >= 1.12, "{accent:x?}");
            }
        }
    }
}

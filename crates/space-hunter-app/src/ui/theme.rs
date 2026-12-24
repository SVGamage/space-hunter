//! Light or dark, and the Windows accent colour.

use std::rc::Rc;

use gpui::{App, Global, Hsla, Pixels, SharedString, WindowAppearance, px, rgb};
use gpui_component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use space_hunter_core::config::ThemeSetting;
use space_hunter_core::view::cushion::Palette;

/// The colours of the file kinds, in the order of `FileKind::ALL`. In a
/// treemap any two can meet, so every pair of them is far enough apart, also
/// for people who can't tell red from green or blue from yellow. The least
/// distance in OKLab × 100 is 17 for full colour vision and 9 otherwise.
const LIGHT: Palette = [
    [0x9f, 0x36, 0x88], // Video
    [0xe2, 0xa8, 0x01], // Image
    [0xb3, 0x97, 0xf5], // Audio
    [0x21, 0x66, 0xc3], // Document
    [0x80, 0x79, 0x03], // Archive
    [0x58, 0xe1, 0x90], // Code
    [0xea, 0x63, 0x75], // App
    [0x0f, 0xa3, 0xaa], // System
    [0x4d, 0x4d, 0x4d], // Other
    [0xde, 0xde, 0xde], // smaller items
    LIGHT_SHADES.track, // headings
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
    [0x20, 0x20, 0x20], // smaller items
    DARK_SHADES.track,  // headings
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
pub const TITLE: Pixels = px(22.);
/// The one figure that a page is about.
pub const FIGURE: Pixels = px(28.);
/// What gpui-component measures by. Its text is an eighth smaller, which is
/// `BODY`.
const REM: Pixels = px(16.);

/// What the look depends on.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Look {
    pub setting: ThemeSetting,
    pub accent: Option<[u8; 3]>,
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
    base: [0xee, 0xf1, 0xf5],
    content: [0xfb, 0xfc, 0xfd],
    raised: [0xff, 0xff, 0xff],
    hover: [0xf0, 0xf2, 0xf5],
    line: [0xdf, 0xe3, 0xe8],
    track: [0xdc, 0xe1, 0xe7],
    ink: [0x1b, 0x1f, 0x24],
    muted: [0x5c, 0x65, 0x70],
    warning: [0x9a, 0x5b, 0x00],
    danger: [0xc0, 0x32, 0x2b],
    success: [0x1c, 0x7a, 0x45],
};
const DARK_SHADES: Shades = Shades {
    base: [0x1b, 0x1e, 0x23],
    content: [0x23, 0x27, 0x2d],
    raised: [0x2a, 0x2f, 0x36],
    hover: [0x2f, 0x34, 0x3c],
    line: [0x37, 0x3d, 0x46],
    track: [0x3a, 0x41, 0x4b],
    ink: [0xec, 0xef, 0xf3],
    muted: [0xa3, 0xad, 0xb9],
    warning: [0xf0, 0xb1, 0x55],
    danger: [0xff, 0x80, 0x78],
    success: [0x6f, 0xce, 0x97],
};
/// Of buttons that delete, with white text.
const DELETE: Rgb = [0xc0, 0x32, 0x2b];

fn shades(dark: bool) -> &'static Shades {
    if dark { &DARK_SHADES } else { &LIGHT_SHADES }
}

/// Behind the sidebar and the title bar where Mica can't be.
pub fn base(cx: &App) -> Hsla {
    colour(shades(Theme::global(cx).is_dark()).base)
}

/// Behind what is filled of a bar.
pub fn track(cx: &App) -> Hsla {
    colour(shades(Theme::global(cx).is_dark()).track)
}

/// Whether Mica may show. It is as light or dark as Windows, whatever the
/// app is set to, and the text on it has to be readable.
pub fn backdrop(look: Look, system: WindowAppearance) -> bool {
    look.build >= HAS_MICA && mode(look.setting, system) == ThemeMode::from(system)
}

fn mode(setting: ThemeSetting, system: WindowAppearance) -> ThemeMode {
    match setting {
        ThemeSetting::System => system.into(),
        ThemeSetting::Light => ThemeMode::Light,
        ThemeSetting::Dark => ThemeMode::Dark,
    }
}

pub fn apply(look: Look, system: WindowAppearance, cx: &mut App) {
    cx.set_global(look);
    let registry = ThemeRegistry::global(cx);
    let light = adjusted(registry.default_light_theme(), &LIGHT_SHADES, look);
    let dark = adjusted(registry.default_dark_theme(), &DARK_SHADES, look);
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(mode(look.setting, system), None, cx);
    // The window's own background, which would hide Mica. Dialogs and sheets
    // of gpui-component are painted with it too, and need one of their own.
    let shades = shades(Theme::global(cx).is_dark());
    let selected = colour(selection(look.accent.unwrap_or(NO_ACCENT), shades));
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
    let accent = look.accent.unwrap_or(NO_ACCENT);
    let selected = Some(hex(selection(accent, s)));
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
    Rc::new(config)
}

/// When Windows does not tell.
const NO_ACCENT: Rgb = [0x1f, 0x62, 0xc4];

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
                    accent: Some([0xff, 0, 0]),
                    ..Look::default()
                };
                apply(look, WindowAppearance::Light, cx);
                let theme = Theme::global(cx);
                let red: gpui::Hsla = gpui::rgb(0xff0000).into();
                assert_eq!(theme.primary, red);
                assert_eq!(theme.button_primary, red);
                assert_eq!(theme.primary_foreground, gpui::black());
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

    #[test]
    fn text_can_be_read_on_every_surface() {
        for s in [&LIGHT_SHADES, &DARK_SHADES] {
            assert!(contrast(s.track, s.ink) >= 4.5);
            for back in [s.base, s.content, s.raised, s.hover] {
                for ink in [s.ink, s.muted, s.warning, s.danger, s.success] {
                    let ratio = contrast(back, ink);
                    assert!(ratio >= 4.5, "{ink:x?} on {back:x?}: {ratio}");
                }
            }
        }
        assert!(contrast(DELETE, [255; 3]) >= 4.5);
    }

    #[test]
    fn selection_can_be_told_from_the_rest() {
        let accents = [
            [0, 0, 0],
            [255, 255, 255],
            [0xff, 0xd7, 0],
            [0xc2, 0x1c, 0xd6],
            [0, 0x78, 0xd4],
            [0x7a, 0x75, 0x74],
            [0xe8, 0x11, 0x23],
            [0x10, 0x89, 0x3e],
        ];
        for s in [&LIGHT_SHADES, &DARK_SHADES] {
            for accent in accents {
                let back = selection(accent, s);
                assert!(contrast(back, s.ink) >= 4.5 && contrast(back, s.muted) >= 4.5);
                assert!(contrast(back, s.content) >= 1.12, "{accent:x?}");
            }
        }
    }
}

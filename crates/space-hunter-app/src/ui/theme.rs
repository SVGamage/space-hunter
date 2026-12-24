//! Light or dark, and the Windows accent colour.

use std::rc::Rc;

use gpui::{App, Global, Hsla, SharedString, WindowAppearance, rgb};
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
];

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

pub fn colour([r, g, b]: [u8; 3]) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

/// What the look depends on.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Look {
    pub setting: ThemeSetting,
    pub accent: Option<[u8; 3]>,
}

impl Global for Look {}

/// What was applied last.
pub fn current(cx: &App) -> Look {
    cx.try_global().copied().unwrap_or_default()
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
    let light = adjusted(registry.default_light_theme(), look.accent);
    let dark = adjusted(registry.default_dark_theme(), look.accent);
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(mode(look.setting, system), None, cx);
}

/// `base` with table headings that can be read, and with its main colour
/// replaced. The shades for hovering and pressing follow from it.
fn adjusted(base: &Rc<ThemeConfig>, accent: Option<[u8; 3]>) -> Rc<ThemeConfig> {
    let mut config = ThemeConfig::clone(base);
    let colors = &mut config.colors;
    // The dark one has a contrast of 2.4 : 1. Without it they are drawn as
    // other muted text.
    colors.table_head_foreground = None;
    let Some(accent) = accent else {
        return Rc::new(config);
    };
    colors.primary = Some(hex(accent));
    colors.primary_foreground = Some(hex(text_on(accent)));
    colors.primary_hover = None;
    colors.primary_active = None;
    colors.ring = Some(hex(accent));
    Rc::new(config)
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

/// The WCAG contrast ratio, 1 to 21.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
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
                    accent: None,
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
                    accent: None,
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
}

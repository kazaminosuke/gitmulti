//! The colours of the window. Light or dark and the colour itself are two separate choices.

use crate::prefs::{Accent, Theme};
use anti_webui::prelude::Color;
use anti_webui_md3e::dynamic::{Hct, TonalPalette};
use anti_webui_md3e::{ColorScheme, SchemeOptions, SchemeVariant};

/// The colour of GitMulti.
pub const OWN: u32 = 0x2e6b5e;

/// Colours to choose from, with their names in Japanese and English.
pub const PRESETS: &[(u32, &str, &str)] = &[
    (0x3f5f90, "ブルー", "Blue"),
    (0x6750a4, "パープル", "Purple"),
    (0x8e4585, "プラム", "Plum"),
    (0xb3261e, "レッド", "Red"),
    (0x8f4c00, "オレンジ", "Orange"),
    (0x6d5e0f, "イエロー", "Yellow"),
    (0x3b6939, "グリーン", "Green"),
    (0x5f6368, "グレー", "Grey"),
    (0x000000, "ブラック", "Black"),
];

/// Nearly grey, so that it has no hue that anybody chose.
fn is_grey(hct: &Hct) -> bool {
    hct.chroma() < 8.0
}

/// The circle that stands for a colour, and what is drawn on it. The roles of a colour without a
/// hue are black or white, which would not say which one it is.
pub fn sample(seed: u32, dark: bool) -> (Color, Color) {
    let own = Color::from_rgb(seed);
    if is_grey(&Hct::from_color(own)) {
        let on = if Hct::from_color(own).tone() < 60.0 {
            0xffffff
        } else {
            0x000000
        };
        return (own, Color::from_rgb(on));
    }
    let c = scheme(seed, dark);
    (c.primary, c.on_primary)
}

/// What the desktop says about colours.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Desktop {
    pub dark: Option<bool>,
    pub accent: Option<u32>,
}

pub fn is_dark(theme: Theme, desktop: Desktop) -> bool {
    match theme {
        Theme::System => desktop.dark.unwrap_or(false),
        Theme::Light => false,
        Theme::Dark => true,
    }
}

pub fn seed(accent: Accent, desktop: Desktop) -> u32 {
    match accent {
        Accent::Own => OWN,
        Accent::System => desktop.accent.unwrap_or(OWN),
        Accent::Seed(c) => c,
    }
}

/// The colour roles of Material Design for one seed.
///
/// AntiWebUI makes them as the version of 2021 says, whose dark surfaces are rather light. The
/// version of 2025 has darker ones, so those come from there: tone and chroma as in
/// `typescript/dynamiccolor/color_spec_2025.ts` of material-color-utilities, for TonalSpot.
pub fn scheme(seed: u32, dark: bool) -> ColorScheme {
    let seed = Color::from_rgb(seed);
    let hct = Hct::from_color(seed);
    let grey = is_grey(&hct);
    let variant = if grey {
        SchemeVariant::Monochrome
    } else {
        SchemeVariant::TonalSpot
    };
    let options = SchemeOptions {
        variant,
        dark,
        ..SchemeOptions::default()
    };
    let mut c = ColorScheme::from_seed_with(seed, options);
    if !dark {
        return c;
    }
    let (hue, chroma) = (hct.hue(), if grey { 0.0 } else { NEUTRAL });
    let tone = |tone, factor| TonalPalette::from_hue_and_chroma(hue, chroma * factor).tone(tone);
    c.surface = tone(4.0, 1.0);
    c.surface_dim = tone(4.0, 1.0);
    c.surface_bright = tone(18.0, 1.7);
    c.surface_container_lowest = tone(0.0, 1.0);
    c.surface_container_low = tone(6.0, 1.25);
    c.surface_container = tone(9.0, 1.4);
    c.surface_container_high = tone(12.0, 1.5);
    c.surface_container_highest = tone(15.0, 1.7);
    if grey && hct.tone() < 10.0 {
        // Who chooses black wants a black window, which also lets the pixels of an OLED rest.
        c.surface = tone(0.0, 1.0);
        c.surface_dim = tone(0.0, 1.0);
        c.surface_container_low = tone(4.0, 1.0);
        c.surface_container = tone(6.0, 1.0);
        c.surface_container_high = tone(10.0, 1.0);
        c.surface_container_highest = tone(14.0, 1.0);
    }
    c.surface_variant = c.surface_container_highest;
    c
}

/// The chroma of the neutral palette.
const NEUTRAL: f64 = 5.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(c: Color) -> f64 {
        Hct::from_color(c).tone()
    }

    /// The contrast of two colours as WCAG defines it. The tone is the lightness L* of CIELAB.
    fn contrast(a: Color, b: Color) -> f64 {
        let light = |c| {
            let t = (tone(c) + 16.0) / 116.0;
            if t > 6.0 / 29.0 {
                t.powi(3)
            } else {
                (t - 4.0 / 29.0) * 108.0 / 841.0
            }
        };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn dark_surfaces_are_dark_and_rise_one_by_one() {
        for seed in PRESETS.iter().map(|p| p.0).chain([OWN]) {
            let c = scheme(seed, true);
            assert!(tone(c.surface) < 5.0, "{seed:06x}");
            assert!(tone(c.surface_container_lowest) <= tone(c.surface), "{seed:06x}");
            let steps = [
                c.surface,
                c.surface_container_low,
                c.surface_container,
                c.surface_container_high,
                c.surface_container_highest,
            ];
            assert!(steps.windows(2).all(|w| tone(w[0]) < tone(w[1])), "{seed:06x}");
        }
    }

    #[test]
    fn text_can_be_read_in_every_colour() {
        for seed in PRESETS.iter().map(|p| p.0).chain([OWN, 0xffffff, 0xffff00]) {
            for dark in [false, true] {
                let c = scheme(seed, dark);
                for (on, under) in [
                    (c.on_surface, c.surface),
                    (c.on_surface_variant, c.surface_container_highest),
                    (c.on_primary, c.primary),
                    (c.on_primary_container, c.primary_container),
                    (c.on_secondary_container, c.secondary_container),
                    (c.primary, c.surface_container),
                    (c.error, c.surface_container),
                ] {
                    let ratio = contrast(on, under);
                    assert!(ratio >= 4.5, "{seed:06x} dark={dark}: {ratio:.2}");
                }
            }
        }
    }

    #[test]
    fn black_is_black() {
        let (black, white) = (Color::from_rgb(0x000000), Color::from_rgb(0xffffff));
        assert_eq!(scheme(0x000000, true).surface, black);
        assert_eq!(scheme(0x000000, false).primary, black);
        for dark in [false, true] {
            assert_eq!(sample(0x000000, dark), (black, white));
            let c = scheme(0x000000, dark);
            for (r, g, b) in [c.surface, c.surface_container_high, c.primary_container].map(|c| (c.r, c.g, c.b)) {
                assert!((r - g).abs() < 0.01 && (g - b).abs() < 0.01, "a tint: {r} {g} {b}");
            }
        }
        assert_ne!(scheme(0x5f6368, true).surface, black, "grey is another choice");
    }

    #[test]
    fn theme_and_colour_do_not_depend_on_each_other() {
        let desktop = Desktop {
            dark: Some(true),
            accent: Some(0x3584e4),
        };
        assert_eq!(seed(Accent::System, desktop), 0x3584e4);
        assert_eq!(seed(Accent::System, Desktop::default()), OWN);
        assert_eq!(seed(Accent::Own, desktop), OWN);
        assert!(is_dark(Theme::System, desktop) && !is_dark(Theme::Light, desktop));
        // Grey stays grey.
        let c = scheme(0x5f6368, true);
        let (r, g, b) = (c.primary.r, c.primary.g, c.primary.b);
        assert!((r - g).abs() < 0.02 && (g - b).abs() < 0.02, "{:?}", c.primary);
    }
}

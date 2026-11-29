//! Shared visual identity: the flat glance-view palettes (day and night),
//! the ink-blue palette the 3D screensaver uses, and the vendored typefaces
//! (`Inter Display SemiBold` for glanceable figures, `Inter` for prose,
//! `Space Mono` for the split-flap clock), so every panel draws from the
//! same tokens instead of ad hoc macroquad color constants.
use crate::board_config::TransitMode;
use crate::shaders3d::ShaderBank;
use macroquad::color::Color;
use macroquad::text::Font;

/// Vendored copy of Space Mono (OFL, see `assets/fonts/OFL-SpaceMono.txt`),
/// used for every numeral-heavy element (clock, countdowns, standings
/// figures) so they read like a split-flap departure board.
pub const MONO_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/SpaceMono-Regular.ttf");

/// Vendored copy of Inter (OFL, see `assets/fonts/OFL-Inter.txt`), used for
/// prose (destinations, labels, team names).
pub const SANS_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");

/// Loads both vendored fonts. Must be called after `macroquad::main` has
/// started (same requirement `load_ttf_font_from_bytes` always has), so
/// each binary's `main` calls this once at startup rather than `theme.rs`
/// trying to load them lazily itself.
/// Vendored copy of Inter Display SemiBold (OFL, see
/// `assets/fonts/OFL-Inter.txt`), the optical size Inter ships for large
/// text. Used for the glanceable figures (clock, temperature, leave-in
/// countdowns) that must read across a room on a 224 PPI panel.
pub const DISPLAY_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/InterDisplay-SemiBold.ttf");

pub fn load_display_font() -> Result<Font, macroquad::Error> {
    macroquad::text::load_ttf_font_from_bytes(DISPLAY_FONT_BYTES)
}

pub fn load_fonts() -> Result<(Font, Font), macroquad::Error> {
    let mono = macroquad::text::load_ttf_font_from_bytes(MONO_FONT_BYTES)?;
    let sans = macroquad::text::load_ttf_font_from_bytes(SANS_FONT_BYTES)?;
    Ok((mono, sans))
}

pub mod palette {
    use macroquad::color::Color;

    pub const INK: Color = Color {
        r: 0.0549,
        g: 0.0784,
        b: 0.1255,
        a: 1.0,
    };
    pub const PANEL: Color = Color {
        r: 0.0941,
        g: 0.1294,
        b: 0.1922,
        a: 1.0,
    };
    pub const RULE: Color = Color {
        r: 0.1647,
        g: 0.2118,
        b: 0.2784,
        a: 1.0,
    };
    pub const TEXT: Color = Color {
        r: 0.9059,
        g: 0.9255,
        b: 0.9490,
        a: 1.0,
    };
    pub const MUTED: Color = Color {
        r: 0.4902,
        g: 0.5490,
        b: 0.6275,
        a: 1.0,
    };
    pub const STALE: Color = Color {
        r: 0.9412,
        g: 0.6353,
        b: 0.2392,
        a: 1.0,
    };
    pub const DOWN: Color = Color {
        r: 0.2941,
        g: 0.3333,
        b: 0.4118,
        a: 1.0,
    };
    pub const SURFACE: Color = Color {
        r: 0.1255,
        g: 0.1686,
        b: 0.2431,
        a: 1.0,
    };
    pub const ACCENT_CYAN: Color = Color {
        r: 0.2196,
        g: 0.7412,
        b: 0.9725,
        a: 1.0,
    };
    pub const OK: Color = Color {
        r: 0.2039,
        g: 0.8275,
        b: 0.6000,
        a: 1.0,
    };
    pub const URGENT: Color = Color {
        r: 0.9843,
        g: 0.5725,
        b: 0.2353,
        a: 1.0,
    };
    pub const ALERT: Color = Color {
        r: 0.9725,
        g: 0.4431,
        b: 0.4431,
        a: 1.0,
    };
    pub const GOLD: Color = Color {
        r: 0.9804,
        g: 0.8000,
        b: 0.0824,
        a: 1.0,
    };
    pub const MODE_METRO: Color = Color {
        r: 0.0000,
        g: 0.5373,
        b: 0.7922,
        a: 1.0,
    };
    pub const MODE_TRAIN: Color = Color {
        r: 0.9255,
        g: 0.3804,
        b: 0.6235,
        a: 1.0,
    };
    pub const MODE_TRAM: Color = Color {
        r: 0.8980,
        g: 0.5373,
        b: 0.1294,
        a: 1.0,
    };
    pub const MODE_BUS: Color = Color {
        r: 0.8510,
        g: 0.1804,
        b: 0.1804,
        a: 1.0,
    };
    pub const MODE_FERRY: Color = Color {
        r: 0.0784,
        g: 0.6314,
        b: 0.6196,
        a: 1.0,
    };
    pub const GLASS_HEADER: Color = Color {
        r: 0.0588,
        g: 0.0863,
        b: 0.1412,
        a: 0.84,
    };
    pub const GLASS_PANEL: Color = Color {
        r: 0.0667,
        g: 0.0980,
        b: 0.1569,
        a: 0.80,
    };
    pub const GLASS_CARD: Color = Color {
        r: 0.1137,
        g: 0.1569,
        b: 0.2314,
        a: 0.78,
    };
    pub const GLASS_ROW_ALT: Color = Color {
        r: 0.1490,
        g: 0.2039,
        b: 0.2980,
        a: 0.34,
    };
    pub const GLASS_SPECULAR: Color = Color {
        r: 0.8510,
        g: 0.9255,
        b: 1.0000,
        a: 0.22,
    };
}

pub fn mode_badge_color(mode: TransitMode) -> Color {
    match mode {
        TransitMode::Metro => palette::MODE_METRO,
        TransitMode::Train => palette::MODE_TRAIN,
        TransitMode::Tram => palette::MODE_TRAM,
        TransitMode::Bus => palette::MODE_BUS,
        TransitMode::Ferry | TransitMode::Ship => palette::MODE_FERRY,
    }
}

pub fn mode_label(mode: TransitMode) -> &'static str {
    match mode {
        TransitMode::Metro => "TUNNELBANA",
        TransitMode::Train => "PENDEL",
        TransitMode::Tram => "TVÄRBANA",
        TransitMode::Bus => "BUS",
        TransitMode::Ferry => "FERRY",
        TransitMode::Ship => "SHIP",
    }
}

pub fn status_color(is_stale: bool, is_unavailable: bool) -> Color {
    if is_unavailable {
        palette::DOWN
    } else if is_stale {
        palette::STALE
    } else {
        palette::TEXT
    }
}

pub struct Theme<'a> {
    pub mono: &'a Font,
    pub sans: &'a Font,
    pub display: &'a Font,
    pub shaders: &'a ShaderBank,
}

/// Flat, opaque color tokens for the glanceable main view. Two variants:
/// `day` (cool neutral on near-black) and `night` (dim warm tones on black,
/// used between civil dusk and civil dawn so the panel does not light up a
/// dark room). Every text/background pair is chosen for at least 4.5:1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlancePalette {
    pub background: Color,
    pub surface: Color,
    pub rule: Color,
    pub text: Color,
    pub muted: Color,
    pub warn: Color,
    pub now_fill: Color,
    pub now_text: Color,
    pub down: Color,
    pub sun: Color,
    pub twilight: Color,
    pub mode_dim: f32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
}

pub const GLANCE_DAY: GlancePalette = GlancePalette {
    background: rgb(0x0D, 0x10, 0x15),
    surface: rgb(0x17, 0x1C, 0x24),
    rule: rgb(0x2A, 0x31, 0x3D),
    text: rgb(0xF2, 0xF4, 0xF7),
    muted: rgb(0xA3, 0xAD, 0xBB),
    warn: rgb(0xFF, 0xB5, 0x47),
    now_fill: rgb(0xFF, 0xB5, 0x47),
    now_text: rgb(0x0B, 0x0D, 0x10),
    down: rgb(0xFF, 0x8A, 0x80),
    sun: rgb(0xF5, 0xC4, 0x51),
    twilight: rgb(0x4A, 0x5A, 0x78),
    mode_dim: 1.0,
};

pub const GLANCE_NIGHT: GlancePalette = GlancePalette {
    background: rgb(0x00, 0x00, 0x00),
    surface: rgb(0x0F, 0x0B, 0x08),
    rule: rgb(0x2A, 0x20, 0x18),
    text: rgb(0xE8, 0xC9, 0xA0),
    muted: rgb(0xA8, 0x8A, 0x6A),
    warn: rgb(0xF0, 0xA0, 0x50),
    now_fill: rgb(0xF0, 0xA0, 0x50),
    now_text: rgb(0x00, 0x00, 0x00),
    down: rgb(0xE0, 0x80, 0x70),
    sun: rgb(0x7A, 0x55, 0x30),
    twilight: rgb(0x3A, 0x2C, 0x20),
    mode_dim: 0.7,
};

pub fn glance_palette(night: bool) -> &'static GlancePalette {
    if night { &GLANCE_NIGHT } else { &GLANCE_DAY }
}

fn relative_luminance(color: Color) -> f32 {
    fn channel(c: f32) -> f32 {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Mode badge fill for the glance view, dimmed for the night palette.
pub fn glance_mode_color(mode: TransitMode, glance: &GlancePalette) -> Color {
    let base = mode_badge_color(mode);
    Color {
        r: base.r * glance.mode_dim,
        g: base.g * glance.mode_dim,
        b: base.b * glance.mode_dim,
        a: 1.0,
    }
}

/// Black or white label text, whichever contrasts more with `fill`.
pub fn badge_text_color(fill: Color) -> Color {
    let black = rgb(0x0B, 0x0D, 0x10);
    let white = rgb(0xFF, 0xFF, 0xFF);
    if contrast_ratio(fill, black) >= contrast_ratio(fill, white) {
        black
    } else {
        white
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glance_palettes_meet_wcag_aa_for_every_text_pair() {
        for glance in [&GLANCE_DAY, &GLANCE_NIGHT] {
            for fg in [glance.text, glance.muted, glance.warn, glance.down] {
                assert!(contrast_ratio(fg, glance.background) >= 4.5);
                assert!(contrast_ratio(fg, glance.surface) >= 4.5);
            }
            assert!(contrast_ratio(glance.now_text, glance.now_fill) >= 4.5);
        }
    }

    #[test]
    fn badge_text_color_keeps_mode_badges_at_aa_contrast() {
        for mode in [
            TransitMode::Metro,
            TransitMode::Train,
            TransitMode::Tram,
            TransitMode::Bus,
            TransitMode::Ferry,
        ] {
            let fill = glance_mode_color(mode, &GLANCE_DAY);
            assert!(
                contrast_ratio(badge_text_color(fill), fill) >= 4.5,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn glance_palette_selects_night_variant() {
        assert_eq!(glance_palette(false), &GLANCE_DAY);
        assert_eq!(glance_palette(true), &GLANCE_NIGHT);
    }

    #[test]
    fn status_color_maps_fresh_stale_and_unavailable() {
        assert_eq!(status_color(false, false), palette::TEXT);
        assert_eq!(status_color(true, false), palette::STALE);
        assert_eq!(status_color(false, true), palette::DOWN);
        assert_eq!(status_color(true, true), palette::DOWN);
    }

    #[test]
    fn mode_badge_color_maps_all_transit_modes_to_sl_palette() {
        assert_eq!(mode_badge_color(TransitMode::Metro), palette::MODE_METRO);
        assert_eq!(mode_badge_color(TransitMode::Train), palette::MODE_TRAIN);
        assert_eq!(mode_badge_color(TransitMode::Tram), palette::MODE_TRAM);
        assert_eq!(mode_badge_color(TransitMode::Bus), palette::MODE_BUS);
        assert_eq!(mode_badge_color(TransitMode::Ferry), palette::MODE_FERRY);
        assert_eq!(mode_badge_color(TransitMode::Ship), palette::MODE_FERRY);

        for token in [
            palette::SURFACE,
            palette::ACCENT_CYAN,
            palette::OK,
            palette::URGENT,
            palette::ALERT,
            palette::GOLD,
        ] {
            assert_eq!(token.a, 1.0);
        }
        assert_ne!(palette::SURFACE, palette::PANEL);
    }

    #[test]
    fn mode_label_maps_all_transit_modes_to_uppercase_labels() {
        assert_eq!(mode_label(TransitMode::Metro), "TUNNELBANA");
        assert_eq!(mode_label(TransitMode::Train), "PENDEL");
        assert_eq!(mode_label(TransitMode::Tram), "TVÄRBANA");
        assert_eq!(mode_label(TransitMode::Bus), "BUS");
        assert_eq!(mode_label(TransitMode::Ferry), "FERRY");
        assert_eq!(mode_label(TransitMode::Ship), "SHIP");
    }

    #[test]
    fn glass_palette_tokens_have_translucent_alpha_values() {
        let tokens = [
            palette::GLASS_HEADER,
            palette::GLASS_PANEL,
            palette::GLASS_CARD,
            palette::GLASS_ROW_ALT,
            palette::GLASS_SPECULAR,
        ];
        for token in tokens {
            assert!(token.a > 0.0 && token.a < 1.0);
        }
        assert!((palette::GLASS_HEADER.a - 0.84).abs() < 1e-4);
        assert!((palette::GLASS_PANEL.a - 0.80).abs() < 1e-4);
        assert!((palette::GLASS_CARD.a - 0.78).abs() < 1e-4);
        assert!((palette::GLASS_ROW_ALT.a - 0.34).abs() < 1e-4);
        assert!((palette::GLASS_SPECULAR.a - 0.22).abs() < 1e-4);
    }
}

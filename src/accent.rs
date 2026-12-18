//! Theme accent color: follow the Windows accent or use a custom color.
//!
//! One base color drives both themes. The light theme keeps mid-tone choices
//! as-is and darkens overly bright ones; the dark theme keeps mid-tone choices
//! as-is and lifts overly dark ones. The resolved pair is shown in Settings so
//! the user can see exactly what each theme will use. Text on accent-filled
//! controls picks white or dark ink from the accent's luminance.
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::Graphics::Gdi::{COLOR_HIGHLIGHT, GetSysColor};

pub const DEFAULT_CUSTOM: u32 = 0x4F8EF7;
pub const DEFAULT_HEX: &str = "#4F8EF7";
pub const PRESETS: [u32; 10] = [
    0x4F8EF7, // blue
    0x7C5CFC, // indigo
    0xC084FC, // violet
    0xF472B6, // pink
    0xEF4444, // red
    0xF97316, // orange
    0xF59E0B, // amber
    0x10B981, // emerald
    0x14B8A6, // teal
    0x06B6D4, // cyan
];

const WHITE: u32 = 0xFFFFFF;
const BLACK: u32 = 0x000000;
const DARK_INK: u32 = 0x0B1F2A;

static BASE: AtomicU32 = AtomicU32::new(0x0078D4);
static LIGHT: AtomicU32 = AtomicU32::new(0x0078D4);
static DARK: AtomicU32 = AtomicU32::new(0x4FA9F2);
static LIGHT_ON: AtomicU32 = AtomicU32::new(WHITE);
static DARK_ON: AtomicU32 = AtomicU32::new(DARK_INK);

/// Current Windows accent color as `0xRRGGBB`.
pub fn system() -> u32 {
    // COLORREF is 0x00BBGGRR; COLOR_HIGHLIGHT follows the Windows accent and
    // high-contrast themes.
    let colorref = unsafe { GetSysColor(COLOR_HIGHLIGHT) };
    let rgb = ((colorref & 0xFF) << 16) | (colorref & 0xFF00) | ((colorref >> 16) & 0xFF);
    if rgb == 0 { 0x0078D4 } else { rgb }
}

/// Update the active accent base and the resolved light/dark variants.
pub fn set_base(base: u32) {
    let base = base & 0xFFFFFF;
    let (light, dark) = resolved_pair(base);
    BASE.store(base, Ordering::Release);
    LIGHT.store(light, Ordering::Release);
    DARK.store(dark, Ordering::Release);
    LIGHT_ON.store(contrast_ink(light), Ordering::Release);
    DARK_ON.store(contrast_ink(dark), Ordering::Release);
}

pub fn base() -> u32 {
    BASE.load(Ordering::Acquire)
}

/// Resolved accent for the current theme.
pub fn accent(dark: bool) -> u32 {
    if dark {
        DARK.load(Ordering::Acquire)
    } else {
        LIGHT.load(Ordering::Acquire)
    }
}

/// Readable foreground for accent-filled controls in the current theme.
pub fn on_accent(dark: bool) -> u32 {
    if dark {
        DARK_ON.load(Ordering::Acquire)
    } else {
        LIGHT_ON.load(Ordering::Acquire)
    }
}

/// Resolved `(light, dark)` accents for a base color, without changing state.
pub fn resolved_pair(base: u32) -> (u32, u32) {
    let base = base & 0xFFFFFF;
    let y = luminance(base);
    let light = if y > 0.32 {
        mix_until(base, BLACK, 0.24, false)
    } else {
        base
    };
    let dark = if y < 0.22 {
        mix_until(base, WHITE, 0.28, true)
    } else {
        base
    };
    (light, dark)
}

/// Foreground color for text/icons drawn on top of an accent fill.
pub fn contrast_ink(accent: u32) -> u32 {
    if luminance(accent) > 0.40 {
        DARK_INK
    } else {
        WHITE
    }
}

/// Subtle opaque row-selection tint derived from the active accent.
pub fn selection(dark: bool) -> u32 {
    let surface = if dark { 0x282828 } else { WHITE };
    mix(surface, accent(dark), if dark { 0.32 } else { 0.14 })
}

pub fn hex(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xFFFFFF)
}

/// Build an `0xRRGGBB` color from hue/saturation/lightness in `0..=1`.
pub fn from_hsl(h: f32, s: f32, l: f32) -> u32 {
    let h = h.rem_euclid(1.0) * 6.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let channel = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

/// Accepts `#RRGGBB`, `RRGGBB`, and three-digit shorthand (`#abc`).
pub fn parse_hex(text: &str) -> Option<u32> {
    let raw = text.trim().trim_start_matches('#');
    let expanded = match raw.len() {
        3 if raw.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let mut out = String::with_capacity(6);
            for ch in raw.chars() {
                out.push(ch);
                out.push(ch);
            }
            out
        }
        6 if raw.bytes().all(|b| b.is_ascii_hexdigit()) => raw.to_string(),
        _ => return None,
    };
    u32::from_str_radix(&expanded, 16)
        .ok()
        .map(|value| value & 0xFFFFFF)
}

pub fn normalize_hex(text: &str) -> Option<String> {
    parse_hex(text).map(hex)
}

/// Relative sRGB luminance in `0..=1`.
pub fn luminance(rgb: u32) -> f32 {
    let r = srgb_to_linear((rgb >> 16) & 0xFF);
    let g = srgb_to_linear((rgb >> 8) & 0xFF);
    let b = srgb_to_linear(rgb & 0xFF);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn srgb_to_linear(channel: u32) -> f32 {
    let c = channel as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Blends `base` toward `target` until the luminance reaches `target_y`.
fn mix_until(base: u32, target: u32, target_y: f32, brighter: bool) -> u32 {
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        let y = luminance(mix(base, target, mid));
        if (y >= target_y) == brighter {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(base, target, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_hex_colors() {
        assert_eq!(parse_hex("#4f8ef7"), Some(0x4F8EF7));
        assert_eq!(parse_hex("4F8EF7"), Some(0x4F8EF7));
        assert_eq!(parse_hex("#abc"), Some(0xAABBCC));
        assert_eq!(parse_hex(" #0078d4 "), Some(0x0078D4));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#GGGGGG"), None);
        assert_eq!(parse_hex(""), None);
        assert_eq!(normalize_hex("4f8ef7").as_deref(), Some("#4F8EF7"));
        assert_eq!(hex(0x4F8EF7), "#4F8EF7");
    }

    #[test]
    fn hsl_round_trips_primary_hues() {
        assert_eq!(from_hsl(0.0, 1.0, 0.5), 0xFF0000);
        assert_eq!(from_hsl(1.0 / 3.0, 1.0, 0.5), 0x00FF00);
        assert_eq!(from_hsl(2.0 / 3.0, 1.0, 0.5), 0x0000FF);
        assert_eq!(from_hsl(0.6, 0.0, 0.5), 0x808080);
        assert_eq!(from_hsl(0.0, 0.0, 0.0), BLACK);
        assert_eq!(from_hsl(0.0, 0.0, 1.0), WHITE);
        // The wheel's 24 stops produce distinct, non-grey colors.
        let wheel: Vec<_> = (0..24).map(|i| from_hsl(i as f32 / 24.0, 0.72, 0.55)).collect();
        for (i, color) in wheel.iter().enumerate() {
            assert_ne!(*color, from_hsl(i as f32 / 24.0, 0.0, 0.55));
        }
    }

    #[test]
    fn keeps_midtones_and_tunes_extremes_for_each_theme() {
        let (light, dark) = resolved_pair(0x4F8EF7);
        assert_eq!(light, 0x4F8EF7);
        assert_eq!(dark, 0x4F8EF7);

        let (light, dark) = resolved_pair(0x7C5CFC);
        assert_eq!(light, 0x7C5CFC);
        assert_ne!(dark, 0x7C5CFC);
        assert!(luminance(dark) >= 0.27);

        let (light, dark) = resolved_pair(0xF59E0B);
        assert_ne!(light, 0xF59E0B);
        assert!(luminance(light) <= 0.25);
        assert_eq!(dark, 0xF59E0B);

        let (light, dark) = resolved_pair(WHITE);
        assert!(luminance(light) <= 0.25);
        assert_eq!(dark, WHITE);
        let (light, dark) = resolved_pair(BLACK);
        assert_eq!(light, BLACK);
        assert!(luminance(dark) >= 0.27);
    }

    #[test]
    fn picks_readable_ink_for_accent_fills() {
        assert_eq!(contrast_ink(0x4F8EF7), WHITE);
        assert_eq!(contrast_ink(0xF59E0B), DARK_INK);
        assert_eq!(contrast_ink(0x60CDFF), DARK_INK);
        assert_eq!(contrast_ink(0x7C5CFC), WHITE);
        assert_eq!(contrast_ink(WHITE), DARK_INK);
        assert_eq!(contrast_ink(BLACK), WHITE);
    }

    #[test]
    fn selection_tint_tracks_the_active_accent() {
        set_base(0x4F8EF7);
        let light = selection(false);
        let dark = selection(true);
        assert_ne!(light, WHITE);
        assert_ne!(dark, 0x282828);
        assert_eq!(light, mix(WHITE, 0x4F8EF7, 0.14));
        assert_eq!(dark, mix(0x282828, 0x4F8EF7, 0.32));
        assert_eq!(accent(false), 0x4F8EF7);
        assert_eq!(accent(true), 0x4F8EF7);
        assert_eq!(on_accent(false), WHITE);
        set_base(0xF59E0B);
        assert_ne!(accent(false), 0xF59E0B);
        assert_eq!(on_accent(false), WHITE);
        assert_eq!(on_accent(true), DARK_INK);
    }
}

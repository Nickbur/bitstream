//! Bitstream's one dark theme, from the visual passport: graphite body,
//! smoked-glass display and a single amber accent. Every value is a passport
//! token; views use these constants, never a colour or radius written inline.
//!
//! The palette is also written into the component library's theme, so its
//! controls (and the dark native menus) follow it.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, FontFeatures, Hsla, Pixels, px, rgb};
use std::sync::{Arc, LazyLock};

/// Title bar, Settings sidebar.
pub const STRIP: u32 = 0x101113;
/// Window background, sections, the logo tile.
pub const BODY: u32 = 0x17181B;
/// Menus, popovers, dialogs, the track-change card.
pub const PANEL: u32 = 0x1D1F23;
/// The display glass: visualization, time, scrolling title, stream info.
pub const DISPLAY: u32 = 0x0C0B0A;
/// Row and button hover.
pub const HOVER: u32 = 0x24272C;
/// Selected playlist rows.
pub const SELECTED: u32 = 0x352713;
/// Hairlines, section borders, button outlines.
pub const LINE: u32 = 0x2B2D31;
/// Input borders and the outline of slider tracks.
pub const INPUT: u32 = 0x6B6F76;
/// Body text, icons, the volume and balance fill.
pub const TEXT: u32 = 0xE3E1DC;
/// Captions, durations, stream info, idle toggles.
pub const MUTED: u32 = 0x99958E;
/// Amber: lit segments, time digits, scrolling title, seek fill, active toggles.
pub const ACCENT: u32 = 0xF2A93B;
/// Text on an accent fill.
pub const ACCENT_FG: u32 = 0x1C1406;
/// Loud level segments.
pub const LEVEL_HIGH: u32 = 0xF57F2A;
/// Peak level segments.
pub const LEVEL_TOP: u32 = 0xE04A35;
/// Errors only: a broken file, a failed stream.
pub const DANGER: u32 = 0xF0705C;
/// Unlit segments of the spectrum, the time digits and the logo; the play
/// state icon with no track.
pub const SEGMENT_OFF: u32 = 0x2A2115;

/// Zero everywhere (passport, "Corner radius"): the window, sections,
/// buttons, sliders, menus.
pub const RADIUS: Pixels = px(0.);

/// A passport token as the renderer's colour type.
pub fn hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Digits of equal width in the system font, so durations and rates line up
/// (passport, "Typography").
pub fn tabular_numbers() -> FontFeatures {
    static TNUM: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
    TNUM.clone()
}

/// Install the dark mode and the passport palette into the component library.
/// The mode is set first: changing it reloads that mode's registered theme,
/// which would overwrite colours written in the same update.
pub fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);

    let accent = hsla(ACCENT);
    Theme::update(cx, |theme| {
        theme.colors.background = hsla(BODY);
        theme.colors.foreground = hsla(TEXT);
        theme.colors.muted = hsla(HOVER);
        theme.colors.muted_foreground = hsla(MUTED);
        theme.colors.border = hsla(LINE);
        theme.colors.input = hsla(INPUT);
        theme.colors.primary = accent;
        theme.colors.primary_hover = accent;
        theme.colors.primary_active = accent;
        theme.colors.primary_foreground = hsla(ACCENT_FG);
        theme.colors.secondary = hsla(PANEL);
        theme.colors.secondary_hover = hsla(HOVER);
        theme.colors.secondary_active = hsla(SELECTED);
        theme.colors.secondary_foreground = hsla(TEXT);
        theme.colors.accent = accent;
        theme.colors.accent_foreground = hsla(ACCENT_FG);
        theme.colors.sidebar = hsla(STRIP);
        theme.colors.sidebar_border = hsla(LINE);
        theme.colors.sidebar_foreground = hsla(TEXT);
        theme.colors.sidebar_accent = accent;
        theme.colors.sidebar_accent_foreground = hsla(ACCENT_FG);
        theme.colors.list = hsla(DISPLAY);
        theme.colors.list_hover = hsla(HOVER);
        theme.colors.list_active = hsla(SELECTED);
        theme.colors.list_active_border = accent;
        theme.colors.list_even = hsla(DISPLAY);
        theme.colors.list_head = hsla(BODY);
        theme.colors.popover = hsla(PANEL);
        theme.colors.popover_foreground = hsla(TEXT);
        theme.colors.title_bar = hsla(STRIP);
        theme.colors.title_bar_border = hsla(LINE);
        theme.colors.caret = accent;
        theme.colors.selection = accent.opacity(0.18);
        theme.colors.ring = accent;
        theme.colors.link = accent;
        theme.colors.link_hover = accent;
        theme.colors.scrollbar = hsla(DISPLAY);
        theme.colors.scrollbar_thumb = hsla(LINE);
        theme.colors.scrollbar_thumb_hover = hsla(INPUT);
        theme.colors.button = hsla(BODY);
        theme.colors.button_hover = hsla(HOVER);
        theme.colors.button_active = hsla(SELECTED);
        theme.colors.button_foreground = hsla(TEXT);
        theme.colors.button_primary = accent;
        theme.colors.button_primary_hover = accent;
        theme.colors.button_primary_active = accent;
        theme.colors.button_primary_foreground = hsla(ACCENT_FG);
        // The passport has no success, warning or info colour: the player
        // shows no such state, and errors are `danger` only.
        theme.colors.success = accent;
        theme.colors.success_foreground = hsla(ACCENT_FG);
        theme.colors.warning = accent;
        theme.colors.warning_foreground = hsla(ACCENT_FG);
        theme.colors.info = accent;
        theme.colors.info_foreground = hsla(ACCENT_FG);
        theme.colors.danger = hsla(DANGER);
        theme.colors.danger_hover = hsla(DANGER);
        theme.colors.danger_active = hsla(DANGER);
        theme.colors.danger_foreground = hsla(BODY);
        theme.radius = RADIUS;
        theme.radius_lg = RADIUS;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative luminance of a `0xRRGGBB` colour.
    fn luminance(hex: u32) -> f64 {
        let channel = |shift: u32| {
            let c = f64::from((hex >> shift) & 0xFF) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (hi, lo) = {
            let (x, y) = (luminance(a), luminance(b));
            if x > y { (x, y) } else { (y, x) }
        };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn text_colours_keep_their_contrast_on_every_surface() {
        // The passport's contrast notes: text, muted, accent and danger at
        // 4.5:1 or more on the surfaces they sit on, input at 3:1.
        for surface in [STRIP, BODY, PANEL, DISPLAY, HOVER, SELECTED] {
            for (name, colour) in [
                ("text", TEXT),
                ("muted", MUTED),
                ("accent", ACCENT),
                ("danger", DANGER),
            ] {
                let ratio = contrast(colour, surface);
                assert!(ratio >= 4.5, "{name} on {surface:06X}: {ratio:.2}");
            }
        }
        for surface in [BODY, DISPLAY, PANEL] {
            assert!(contrast(INPUT, surface) >= 3.0, "input on {surface:06X}");
        }
        assert!(contrast(ACCENT_FG, ACCENT) >= 4.5);
    }
}

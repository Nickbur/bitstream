//! The tray glyph: the logo's five segmented bars drawn on the 16 grid
//! (passport, "Logo"). Drawn in code rather than loaded, so the same function
//! draws the still logo and every frame of the animated one (BS22): the bars
//! at the spectrum's levels, with a falling peak above each. Windows shows it
//! in colour; the macOS menu bar takes a one-colour template the system
//! tints.

use crate::ui::theme::{ACCENT, LEVEL_HIGH, LEVEL_TOP, TEXT};
use crate::vis;

/// Bars in the glyph, and segment rows per bar.
pub const BARS: usize = 5;
pub const ROWS: u8 = 5;

/// Lit rows per bar of the still glyph.
pub const STILL: [u8; BARS] = [3, 4, 5, 3, 2];

/// Device pixels per grid unit: the glyph is 32 px, sharp at 100% and 200%
/// display scale (Windows) and as a 16 pt @2x image in the menu bar (macOS).
pub const SCALE: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Level colours: rows 0-2 accent, row 3 loud, row 4 peak.
    Colour,
    /// Lit segments in black, for the macOS menu bar.
    Template,
}

impl Style {
    /// The style of this platform's tray.
    pub fn native() -> Style {
        if cfg!(target_os = "macos") {
            Style::Template
        } else {
            Style::Colour
        }
    }
}

pub fn row_color(row: u8) -> u32 {
    match row {
        0..=2 => ACCENT,
        3 => LEVEL_HIGH,
        _ => LEVEL_TOP,
    }
}

/// One picture of the glyph: how many rows each bar lights from the bottom,
/// and the row each bar's peak shows on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub bars: [u8; BARS],
    pub peaks: [Option<u8>; BARS],
}

impl Frame {
    /// The logo as drawn: no peaks.
    pub const STILL: Frame = Frame {
        bars: STILL,
        peaks: [None; BARS],
    };

    /// The frame for the spectrum's five band levels and their peaks, each
    /// 0..1: a level lights whole segments, a peak is one segment, as in the
    /// player's own spectrum (spec 4).
    pub fn from_levels(levels: &[f32], peaks: &[f32]) -> Frame {
        let rows = usize::from(ROWS);
        let mut frame = Frame {
            bars: [0; BARS],
            peaks: [None; BARS],
        };
        for bar in 0..BARS {
            let level = levels.get(bar).copied().unwrap_or(0.);
            let peak = peaks.get(bar).copied().unwrap_or(0.).max(level);
            frame.bars[bar] = vis::lit_rows(level, rows) as u8;
            frame.peaks[bar] = vis::peak_row(peak, rows).map(|row| row as u8);
        }
        frame
    }
}

/// The glyph's pixels as RGBA, `16 * scale` square. Unlit segments stay
/// transparent: the taskbar or menu bar shows through.
#[cfg(test)]
pub fn render(lit: [u8; BARS], scale: u32, style: Style) -> Vec<u8> {
    render_frame(
        &Frame {
            bars: lit,
            peaks: [None; BARS],
        },
        scale,
        style,
    )
}

/// A frame's pixels: the lit rows in their level colours, a peak above them
/// in `text`, light like the player's own peaks (passport, "Visualization").
pub fn render_frame(frame: &Frame, scale: u32, style: Style) -> Vec<u8> {
    let size = 16 * scale;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let mut paint = |bar: usize, row: u8, color: u32| {
        let x0 = (1 + 3 * bar as u32) * scale;
        let y0 = (13 - 3 * u32::from(row)) * scale;
        let [r, g, b] = match style {
            Style::Colour => {
                let [_, r, g, b] = color.to_be_bytes();
                [r, g, b]
            }
            Style::Template => [0, 0, 0],
        };
        for y in y0..y0 + 2 * scale {
            for x in x0..x0 + 2 * scale {
                let i = ((y * size + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
    };
    for (bar, &rows) in frame.bars.iter().enumerate() {
        for row in 0..rows.min(ROWS) {
            paint(bar, row, row_color(row));
        }
        if let Some(peak) = frame.peaks[bar].filter(|&peak| peak < ROWS && peak >= rows) {
            paint(bar, peak, TEXT);
        }
    }
    rgba
}

/// A frame as a tray icon, sharp at 100% and 200% display scale.
pub fn frame_icon(frame: &Frame) -> tray_icon::Icon {
    let size = 16 * SCALE;
    let rgba = render_frame(frame, SCALE, Style::native());
    tray_icon::Icon::from_rgba_with_scale(rgba, size, size, f64::from(SCALE))
        .expect("valid tray icon")
}

/// The still glyph as a tray icon for this platform.
pub fn tray_icon() -> tray_icon::Icon {
    frame_icon(&Frame::STILL)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(png: &[u8]) -> Vec<u8> {
        image::load_from_memory(png)
            .unwrap()
            .into_rgba8()
            .into_raw()
    }

    #[test]
    fn the_still_glyph_matches_the_drawn_assets() {
        assert_eq!(
            render(STILL, SCALE, Style::Colour),
            decode(include_bytes!("../assets/tray.png"))
        );
        assert_eq!(
            render(STILL, SCALE, Style::Template),
            decode(include_bytes!("../assets/tray-template.png"))
        );
    }

    #[test]
    fn rows_take_the_level_colours_from_the_bottom() {
        let rgba = render([5, 0, 0, 0, 0], 1, Style::Colour);
        let pixel = |x: usize, y: usize| {
            let i = (y * 16 + x) * 4;
            u32::from_be_bytes([0, rgba[i], rgba[i + 1], rgba[i + 2]])
        };
        assert_eq!(pixel(1, 14), ACCENT, "row 0");
        assert_eq!(pixel(1, 8), ACCENT, "row 2");
        assert_eq!(pixel(1, 5), LEVEL_HIGH, "row 3");
        assert_eq!(pixel(1, 2), LEVEL_TOP, "row 4");
    }

    #[test]
    fn unlit_segments_and_gaps_stay_transparent() {
        let rgba = render([1, 0, 0, 0, 0], 1, Style::Colour);
        let alpha = |x: usize, y: usize| rgba[(y * 16 + x) * 4 + 3];
        assert_eq!(alpha(1, 14), 255, "the lit segment");
        assert_eq!(alpha(1, 11), 0, "row 1 is unlit");
        assert_eq!(alpha(3, 14), 0, "the gap between bars");
        assert_eq!(alpha(4, 14), 0, "bar 1 is dark");
    }

    #[test]
    fn spectrum_levels_light_whole_segments_with_a_peak_above() {
        let frame = Frame::from_levels(&[0., 0.2, 0.6, 1., 0.5], &[0., 0.8, 0.6, 1., 0.9]);
        assert_eq!(frame.bars, [0, 1, 3, 5, 3]);
        assert_eq!(frame.peaks, [None, Some(3), Some(2), Some(4), Some(4)]);
        let short = Frame::from_levels(&[0.4], &[]);
        assert_eq!(short.bars, [2, 0, 0, 0, 0], "missing bands are silent");
        assert_eq!(short.peaks[0], Some(1), "a peak is never under its bar");
    }

    #[test]
    fn a_peak_is_one_light_segment_above_its_bar() {
        let frame = Frame {
            bars: [1, 0, 0, 0, 0],
            peaks: [Some(4), None, None, None, None],
        };
        let rgba = render_frame(&frame, 1, Style::Colour);
        let pixel = |x: usize, y: usize| {
            let i = (y * 16 + x) * 4;
            (
                u32::from_be_bytes([0, rgba[i], rgba[i + 1], rgba[i + 2]]),
                rgba[i + 3],
            )
        };
        assert_eq!(pixel(1, 14), (ACCENT, 255), "the bar's one row");
        assert_eq!(
            pixel(1, 2),
            (TEXT, 255),
            "the peak on row 4 in the light text colour"
        );
        assert_eq!(pixel(1, 8).1, 0, "rows between stay dark");
        let template = render_frame(&frame, 1, Style::Template);
        assert_eq!(&template[(2 * 16 + 1) * 4..][..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn the_still_frame_is_the_logo() {
        assert_eq!(
            render_frame(&Frame::STILL, SCALE, Style::Colour),
            render(STILL, SCALE, Style::Colour)
        );
        let silent = Frame::from_levels(&[0.; BARS], &[0.; BARS]);
        assert_eq!(silent.bars, [0; BARS]);
        assert_eq!(silent.peaks, [None; BARS]);
    }

    #[test]
    fn levels_above_the_glyph_are_capped() {
        assert_eq!(
            render([9, 9, 9, 9, 9], 1, Style::Template),
            render([5, 5, 5, 5, 5], 1, Style::Template)
        );
    }
}

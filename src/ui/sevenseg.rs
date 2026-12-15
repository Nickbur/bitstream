//! The seven-segment time digits, drawn in code (passport, "Typography"):
//! which segments a character lights, where each segment sits on the 14x24
//! digit grid, and how a clock text is laid out. The display paints the cells
//! this module hands it.

/// Segment bits: a (top), b (top right), c (bottom right), d (bottom),
/// e (bottom left), f (top left), g (middle).
pub const A: u8 = 1;
pub const B: u8 = 1 << 1;
pub const C: u8 = 1 << 2;
pub const D: u8 = 1 << 3;
pub const E: u8 = 1 << 4;
pub const F: u8 = 1 << 5;
pub const G: u8 = 1 << 6;
pub const ALL: u8 = A | B | C | D | E | F | G;

/// Each segment's rectangle on the digit grid: x, y, width, height, in the
/// order of the bits above.
pub const SEGMENTS: [(f32, f32, f32, f32); 7] = [
    (2., 0., 10., 3.),
    (11., 2., 3., 9.5),
    (11., 12.5, 3., 9.5),
    (2., 21., 10., 3.),
    (0., 12.5, 3., 9.5),
    (0., 2., 3., 9.5),
    (2., 10.5, 10., 3.),
];

/// The two squares of the colon: x, y, size.
pub const COLON: [(f32, f32, f32); 2] = [(2., 6., 3.), (2., 15., 3.)];

/// Grid height of a digit; horizontal advance of a digit and of the colon.
pub const HEIGHT: f32 = 24.;
pub const DIGIT_ADVANCE: f32 = 18.;
pub const COLON_ADVANCE: f32 = 7.;

/// The segments `ch` lights. The minus of remaining time is segment g alone.
pub fn segments(ch: char) -> u8 {
    match ch {
        '0' => A | B | C | D | E | F,
        '1' => B | C,
        '2' => A | B | G | E | D,
        '3' => A | B | G | C | D,
        '4' => F | G | B | C,
        '5' => A | F | G | C | D,
        '6' => A | F | G | E | C | D,
        '7' => A | B | C,
        '8' => ALL,
        '9' => A | B | C | D | F | G,
        '-' => G,
        _ => 0,
    }
}

/// One position of the clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cell {
    /// The sign slot: it only has segment g, lit for remaining time.
    Sign {
        lit: bool,
    },
    /// A digit cell: every segment drawn, `lit` ones in amber.
    Digit {
        lit: u8,
    },
    Colon,
}

/// Lay out a clock text (see `format::clock`): the cells and their x on the
/// grid. Every digit cell is drawn whole, so the unlit segments show through
/// like on a real display.
pub fn layout(text: &str) -> Vec<(f32, Cell)> {
    let mut x = 0.;
    let mut cells = Vec::with_capacity(text.len());
    for (i, ch) in text.chars().enumerate() {
        let cell = match ch {
            ':' => Cell::Colon,
            '-' | ' ' if i == 0 => Cell::Sign { lit: ch == '-' },
            _ => Cell::Digit { lit: segments(ch) },
        };
        cells.push((x, cell));
        x += if cell == Cell::Colon {
            COLON_ADVANCE
        } else {
            DIGIT_ADVANCE
        };
    }
    cells
}

/// The grid width of a clock text, up to the right edge of its last cell.
pub fn width(text: &str) -> f32 {
    let advance: f32 = text
        .chars()
        .map(|ch| {
            if ch == ':' {
                COLON_ADVANCE
            } else {
                DIGIT_ADVANCE
            }
        })
        .sum();
    // The last cell is narrower than its advance: 14 for a digit, 5 for the colon.
    advance - (DIGIT_ADVANCE - 14.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(bits: u8) -> u32 {
        bits.count_ones()
    }

    #[test]
    fn digits_light_the_segments_of_a_real_display() {
        let lit: Vec<u32> = "0123456789".chars().map(|c| count(segments(c))).collect();
        assert_eq!(lit, [6, 2, 5, 5, 4, 5, 6, 3, 7, 6]);
        assert_eq!(segments('1'), B | C);
        assert_eq!(segments('7'), A | B | C);
        assert_eq!(segments('0') & G, 0, "zero has no middle bar");
        assert_eq!(segments('-'), G);
        assert_eq!(segments(' '), 0);
    }

    #[test]
    fn segments_fit_the_digit_grid() {
        for (x, y, w, h) in SEGMENTS {
            assert!(x >= 0. && x + w <= 14.);
            assert!(y >= 0. && y + h <= HEIGHT);
        }
    }

    #[test]
    fn a_clock_lays_out_sign_digits_and_colon() {
        let cells = layout("-03:45");
        let xs: Vec<f32> = cells.iter().map(|(x, _)| *x).collect();
        assert_eq!(xs, [0., 18., 36., 54., 61., 79.]);
        assert_eq!(cells[0].1, Cell::Sign { lit: true });
        assert_eq!(cells[1].1, Cell::Digit { lit: segments('0') });
        assert_eq!(cells[3].1, Cell::Colon);
        assert_eq!(layout(" 03:45")[0].1, Cell::Sign { lit: false });
        assert_eq!(width("-03:45"), 93.);
    }

    #[test]
    fn a_dark_clock_shows_only_unlit_segments() {
        assert!(
            layout(" 88:88")
                .iter()
                .all(|(_, cell)| !matches!(cell, Cell::Sign { lit: true }))
        );
        assert_eq!(
            layout("  "),
            [
                (0., Cell::Sign { lit: false }),
                (18., Cell::Digit { lit: 0 })
            ]
        );
    }
}

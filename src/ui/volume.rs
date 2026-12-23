//! Volume and balance (spec 3, BS33; passport, "Volume" and "Balance"). The
//! volume is a wedge of 16 segment bars rising to the right, lit from the
//! left up to the level in the spectrum's zones, with the display's glow; the
//! balance is a needle on a tuner scale with L, C and R marks. Dragging, the
//! centre snap and the readouts in the title are the sliders' (`transport`);
//! the wheel steps the volume as Up and Down do.

use super::display::{GLOW_BLUR, Segment, paint_segments, zone_color};
use super::layout::{BALANCE, VOLUME};
use super::theme::{ACCENT, INPUT, MUTED, SEGMENT_OFF, hsla};
use super::{Drag, Player};
use crate::vis;
use gpui_kit::*;

/// The wedge's bars, the gap between them and the first bar's height, in
/// design units; the last bar takes the row's full height. Across the 173
/// units BS35 gave the wedge, a gap of 3 leaves bars 8 wide, about the
/// spectrum's thick bands to their gaps.
pub const WEDGE_BARS: usize = 16;
const WEDGE_GAP: f32 = 3.;
const WEDGE_LOWEST: f32 = 4.;

/// Trackpads and the Magic Mouse report a swipe as many small moves in
/// pixels: this many make one step.
const PIXELS_PER_STEP: f32 = 20.;
/// From silence to full volume.
const MOST_STEPS: f32 = 20.;

/// The balance scale, in design units from the row's top: the line's middle
/// and thickness, the needle's width, and the letters' size and top.
const SCALE_LINE: (f32, f32) = (6., 2.);
const NEEDLE_WIDTH: f32 = 3.;
const NEEDLE_SPAN: (f32, f32) = (0., 12.);
const LETTERS: (f32, f32) = (9., 12.);

/// A tick of the balance scale: the even steps, L and R at the ends, and C
/// in the middle, the tallest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Step,
    Side,
    Centre,
}

impl Tick {
    /// The tick's top and bottom, in design units from the row's top.
    fn span(self) -> (f32, f32) {
        match self {
            Tick::Step => (3.5, 8.5),
            Tick::Side => (2., 10.),
            Tick::Centre => (1., 11.),
        }
    }

    fn color(self) -> u32 {
        match self {
            Tick::Step => INPUT,
            Tick::Side | Tick::Centre => MUTED,
        }
    }
}

/// How far a scroll turns, in wheel notches. Windows counts a wheel in lines,
/// `lines_per_notch` of them to a notch, and a precision touchpad sends small
/// parts of one. macOS (no number given) sends one event a notch, whose size
/// its acceleration changes: a slow notch is a tenth of a line.
fn notches(delta: ScrollDelta, lines_per_notch: Option<f32>) -> f32 {
    match delta {
        ScrollDelta::Pixels(moved) => f32::from(moved.y) / PIXELS_PER_STEP,
        ScrollDelta::Lines(moved) => match lines_per_notch {
            Some(lines) => moved.y / lines,
            None if moved.y == 0. => 0.,
            None => moved.y.signum(),
        },
    }
}

/// The whole steps due once `turned` notches are added to the `pending` part
/// of one, and the part left over. A change of direction starts afresh.
fn wheel_steps(pending: f32, turned: f32) -> (i8, f32) {
    let total = if pending * turned < 0. {
        turned
    } else {
        pending + turned
    };
    // Twenty twentieths must add up to a step despite rounding.
    let steps = (total + 1e-3 * total.signum()).trunc();
    (steps.clamp(-MOST_STEPS, MOST_STEPS) as i8, total - steps)
}

/// Bar `i` of a wedge `width` by `height`: its left edge, top, width and
/// height. The bars share the width with equal gaps, stand on the bottom and
/// rise evenly from the lowest to the full height.
pub fn wedge_bar(i: usize, width: f32, height: f32) -> (f32, f32, f32, f32) {
    let last = (WEDGE_BARS - 1) as f32;
    let bar = (width - WEDGE_GAP * last) / WEDGE_BARS as f32;
    let tall = WEDGE_LOWEST + (height - WEDGE_LOWEST) * i as f32 / last;
    (i as f32 * (bar + WEDGE_GAP), height - tall, bar, tall)
}

/// How many bars a volume of 0..1 lights from the left: as the spectrum
/// lights its rows.
pub fn wedge_lit(volume: f32) -> usize {
    vis::lit_rows(volume, WEDGE_BARS)
}

/// A lit bar's colour: the spectrum's zone for its place, the first 5/8
/// `accent`, the next 2/8 `level_high`, the last 1/8 `level_top`.
pub fn wedge_color(i: usize) -> u32 {
    zone_color(vis::zone(i, WEDGE_BARS))
}

/// The scale's ticks across `width`: each tick's left edge and kind. The
/// even steps are eighths.
pub fn ticks(width: f32) -> Vec<(f32, Tick)> {
    let tick = 1.;
    (0..=8)
        .map(|step| {
            let kind = match step {
                0 | 8 => Tick::Side,
                4 => Tick::Centre,
                _ => Tick::Step,
            };
            let x = width * step as f32 / 8. - tick / 2.;
            (x.clamp(0., width - tick), kind)
        })
        .collect()
}

/// The needle's left edge for a balance of -1..1 across `width`, kept inside
/// the scale.
pub fn needle_x(balance: f32, width: f32) -> f32 {
    let middle = (balance.clamp(-1., 1.) + 1.) / 2. * width;
    (middle - NEEDLE_WIDTH / 2.).clamp(0., width - NEEDLE_WIDTH)
}

impl Player {
    /// The volume wedge: click or drag along it, or turn the wheel on it.
    pub(crate) fn volume_wedge(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (_, _, width, height) = VOLUME;
        let lit = wedge_lit(self.settings.volume);
        let segments: Vec<Segment> = (0..WEDGE_BARS)
            .map(|i| {
                let (x, y, w, h) = wedge_bar(i, width, height);
                let on = i < lit;
                Segment {
                    bounds: Bounds::new(point(self.u(x), self.u(y)), size(self.u(w), self.u(h))),
                    color: hsla(if on { wedge_color(i) } else { SEGMENT_OFF }),
                    lit: on,
                }
            })
            .collect();
        let blur = self.u(GLOW_BLUR);
        self.place(VOLUME)
            .id("volume")
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.begin_drag(Drag::Volume, event.position, cx);
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let turned = notches(event.delta, super::platform::wheel_lines_per_notch());
                let (steps, pending) = wheel_steps(this.wheel, turned);
                this.wheel = pending;
                if steps != 0 {
                    this.nudge_volume(steps, cx);
                }
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        paint_segments(bounds.origin, &segments, blur, window);
                    },
                )
                .size_full(),
            )
    }

    /// The balance scale: drag the needle; the middle snaps.
    pub(crate) fn balance_scale(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (_, _, width, _) = BALANCE;
        let rect = |x: f32, top: f32, w: f32, bottom: f32| {
            Bounds::new(
                point(self.u(x), self.u(top)),
                size(self.u(w), self.u(bottom - top)),
            )
        };
        let line_top = SCALE_LINE.0 - SCALE_LINE.1 / 2.;
        let mut marks = vec![(
            rect(0., line_top, width, line_top + SCALE_LINE.1),
            hsla(INPUT),
        )];
        for (x, kind) in ticks(width) {
            let (top, bottom) = kind.span();
            marks.push((rect(x, top, 1., bottom), hsla(kind.color())));
        }
        let needle = needle_x(self.settings.balance, width);
        marks.push((
            rect(needle, NEEDLE_SPAN.0, NEEDLE_WIDTH, NEEDLE_SPAN.1),
            hsla(ACCENT),
        ));
        let letter = |text: &'static str| {
            div()
                .text_size(self.u(LETTERS.0))
                .line_height(self.u(LETTERS.0))
                .text_color(hsla(MUTED))
                .child(text)
        };
        self.place(BALANCE)
            .id("balance")
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.begin_drag(Drag::Balance, event.position, cx);
                }),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        for (mark, color) in &marks {
                            let mark = Bounds::new(bounds.origin + mark.origin, mark.size);
                            window.paint_quad(fill(mark, *color));
                        }
                    },
                )
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(self.u(LETTERS.1))
                    .w_full()
                    .flex()
                    .justify_between()
                    .child(letter("L"))
                    .child(letter("C"))
                    .child(letter("R")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Tick, WEDGE_BARS, WEDGE_GAP, needle_x, notches, ticks, wedge_bar, wedge_color, wedge_lit,
        wheel_steps,
    };
    use crate::ui::layout::{BALANCE, VOLUME};
    use crate::ui::theme::{ACCENT, LEVEL_HIGH, LEVEL_TOP};
    use gpui_kit::{ScrollDelta, point, px};

    #[test]
    fn the_wedge_rises_from_left_to_right_across_the_whole_row() {
        let (_, _, width, height) = VOLUME;
        let first = wedge_bar(0, width, height);
        let last = wedge_bar(WEDGE_BARS - 1, width, height);
        assert_eq!((first.0, first.3), (0., 4.));
        assert_eq!(first.2, 8., "BS35: whole units at 100%");
        assert!(
            (last.0 + last.2 - width).abs() < 1e-4,
            "the last bar ends at the edge"
        );
        assert_eq!((last.1, last.3), (0., height));
        for i in 1..WEDGE_BARS {
            let (before, bar) = (wedge_bar(i - 1, width, height), wedge_bar(i, width, height));
            assert!(bar.3 > before.3, "each bar is taller");
            assert!(
                (bar.0 - (before.0 + before.2) - WEDGE_GAP).abs() < 1e-4,
                "equal gaps"
            );
            assert!((bar.1 + bar.3 - height).abs() < 1e-4, "on the bottom");
        }
    }

    #[test]
    fn the_volume_lights_bars_from_the_left_in_the_spectrum_s_zones() {
        assert_eq!(wedge_lit(0.), 0);
        assert_eq!(wedge_lit(0.5), 8);
        assert_eq!(wedge_lit(1.), 16);
        assert_eq!(wedge_lit(1.7), 16);
        let colors: Vec<u32> = (0..WEDGE_BARS).map(wedge_color).collect();
        assert!(colors[..10].iter().all(|&c| c == ACCENT), "the first 5/8");
        assert!(
            colors[10..14].iter().all(|&c| c == LEVEL_HIGH),
            "the next 2/8"
        );
        assert!(colors[14..].iter().all(|&c| c == LEVEL_TOP), "the last 1/8");
    }

    #[test]
    fn a_wheel_notch_is_a_step_and_small_moves_add_up_to_one() {
        let lines = |y| ScrollDelta::Lines(point(0., y));
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        // Windows: three lines to the notch, and a touchpad's fortieth of it.
        assert_eq!(notches(lines(3.), Some(3.)), 1.);
        assert_eq!(notches(lines(-0.075), Some(3.)), -0.025);
        // macOS: a notch is a notch however fast the wheel turns.
        assert_eq!(notches(lines(0.1), None), 1.);
        assert_eq!(notches(lines(-7.), None), -1.);
        assert_eq!(notches(lines(0.), None), 0.);
        assert_eq!(notches(pixels(5.), None), 0.25);
        assert_eq!(notches(pixels(-40.), Some(3.)), -2.);

        let mut pending = 0.;
        let mut steps = Vec::new();
        for _ in 0..20 {
            let (step, rest) = wheel_steps(pending, 0.05);
            pending = rest;
            steps.push(step);
        }
        assert_eq!(steps.iter().filter(|&&step| step != 0).count(), 1);
        assert_eq!(steps[19], 1, "on the twentieth");
        assert_eq!(wheel_steps(0.75, -0.5), (0, -0.5), "back: from nothing");
        assert_eq!(wheel_steps(-0.5, -0.5).0, -1);
        assert_eq!(wheel_steps(0.5, 0.), (0, 0.5), "sideways changes nothing");
        assert_eq!(wheel_steps(0., -5000.).0, -20, "no more than the whole way");
    }

    #[test]
    fn the_scale_has_l_c_and_r_and_steps_between_and_the_needle_stays_on_it() {
        // BS35: 64 units, a step every 8.
        assert_eq!(BALANCE.2, 64.);
        let marks = ticks(BALANCE.2);
        assert_eq!(marks.len(), 9);
        assert_eq!(marks[0], (0., Tick::Side));
        assert_eq!(marks[1], (7.5, Tick::Step));
        assert_eq!(marks[4], (31.5, Tick::Centre));
        assert_eq!(marks[8], (63., Tick::Side));
        assert!(marks[1..4].iter().all(|(_, kind)| *kind == Tick::Step));
        assert_eq!(needle_x(0., 64.), 30.5, "the middle");
        assert_eq!(needle_x(-1., 64.), 0.);
        assert_eq!(needle_x(1., 64.), 61.);
        assert_eq!(needle_x(0.5, 64.), 46.5);
    }
}

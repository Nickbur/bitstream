//! The play state icon before the clock (spec 3, BS35; passport, "Play
//! state icon"): play, pause or stop as the player is, and Previous or Next
//! for a moment after one is pressed. The shapes are the transport buttons'
//! own (`assets/icons`), on their 16 grid; lit in `accent` with the display's
//! glow, or in `segment_off` while the clock is dark.

use super::Player;
use super::display::{GLOW_BLUR, paint_glow};
use super::layout::PLAY_STATE;
use super::theme::{ACCENT, SEGMENT_OFF, hsla};
use crate::audio::Status;
use gpui_kit::*;
use std::time::{Duration, Instant};

/// How long Previous or Next shows after a press, before the play state
/// comes back.
pub const SKIP_SHOWN_FOR: Duration = Duration::from_millis(600);

/// A press that the icon shows for a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Previous,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Play,
    Pause,
    Stop,
    Previous,
    Next,
}

/// A filled part of an icon on its 16 grid, as its SVG file draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    /// x, y, width, height.
    Rect(f32, f32, f32, f32),
    Triangle([(f32, f32); 3]),
}

impl Shape {
    pub fn icon(self) -> &'static str {
        match self {
            Shape::Play => "icons/play.svg",
            Shape::Pause => "icons/pause.svg",
            Shape::Stop => "icons/stop.svg",
            Shape::Previous => "icons/previous.svg",
            Shape::Next => "icons/next.svg",
        }
    }

    fn parts(self) -> &'static [Part] {
        match self {
            Shape::Play => &[Part::Triangle([(4., 2.), (13., 8.), (4., 14.)])],
            Shape::Pause => &[Part::Rect(3., 2., 4., 12.), Part::Rect(9., 2., 4., 12.)],
            Shape::Stop => &[Part::Rect(3., 3., 10., 10.)],
            Shape::Previous => &[
                Part::Rect(3., 3., 2., 10.),
                Part::Triangle([(13., 3.), (6., 8.), (13., 13.)]),
            ],
            Shape::Next => &[
                Part::Triangle([(3., 3.), (10., 8.), (3., 13.)]),
                Part::Rect(11., 3., 2., 10.),
            ],
        }
    }
}

/// The shape the icon shows at `now`: Previous or Next for a moment after
/// its press, else the player's state.
pub fn shape(status: Status, skip: Option<(Skip, Instant)>, now: Instant) -> Shape {
    match skip {
        Some((Skip::Previous, at)) if now < at + SKIP_SHOWN_FOR => Shape::Previous,
        Some((Skip::Next, at)) if now < at + SKIP_SHOWN_FOR => Shape::Next,
        _ => match status {
            Status::Playing => Shape::Play,
            Status::Paused => Shape::Pause,
            Status::Stopped => Shape::Stop,
        },
    }
}

/// Where a horizontal line at `y` crosses a triangle: its left and right x.
fn span_at(points: &[(f32, f32); 3], y: f32) -> Option<(f32, f32)> {
    let mut span: Option<(f32, f32)> = None;
    for i in 0..3 {
        let (a, b) = (points[i], points[(i + 1) % 3]);
        let (low, high) = if a.1 <= b.1 { (a, b) } else { (b, a) };
        if low.1 == high.1 || y < low.1 || y > high.1 {
            continue;
        }
        let x = low.0 + (y - low.1) / (high.1 - low.1) * (high.0 - low.0);
        span = Some(span.map_or((x, x), |(left, right)| (left.min(x), right.max(x))));
    }
    span
}

/// The rectangles the glow is drawn from: each rectangle of the shape, and
/// a triangle cut into rows one grid unit high. A box shadow only takes a
/// rectangle; the rows' shadows add up to the triangle's.
pub fn glow_rects(shape: Shape) -> Vec<(f32, f32, f32, f32)> {
    let mut rects = Vec::new();
    for part in shape.parts() {
        match *part {
            Part::Rect(x, y, w, h) => rects.push((x, y, w, h)),
            Part::Triangle(points) => {
                let top = points.iter().map(|p| p.1).fold(f32::MAX, f32::min);
                let bottom = points.iter().map(|p| p.1).fold(f32::MIN, f32::max);
                let mut y = top;
                while y < bottom {
                    if let Some((left, right)) = span_at(&points, y + 0.5) {
                        rects.push((left, y, right - left, 1.));
                    }
                    y += 1.;
                }
            }
        }
    }
    rects
}

impl Player {
    /// The play state icon in the left glass, right before the clock.
    pub(crate) fn play_state_icon(&self) -> impl IntoElement + use<> {
        let shape = shape(self.engine.status(), self.skip_shown, Instant::now());
        let lit = !self.clock_dark();
        let color = hsla(if lit { ACCENT } else { SEGMENT_OFF });
        let glow: Vec<Bounds<Pixels>> = if lit {
            glow_rects(shape)
                .into_iter()
                .map(|(x, y, w, h)| {
                    Bounds::new(point(self.u(x), self.u(y)), size(self.u(w), self.u(h)))
                })
                .collect()
        } else {
            Vec::new()
        };
        let blur = self.u(GLOW_BLUR);
        self.place(PLAY_STATE)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        paint_glow(
                            bounds.origin,
                            glow.iter().map(|rect| (*rect, color)),
                            blur,
                            window,
                        );
                    },
                )
                .size_full(),
            )
            .child(
                svg()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .path(shape.icon())
                    .text_color(color),
            )
    }

    /// Previous or Next was pressed: the icon shows it for a moment.
    pub(crate) fn show_skip(&mut self, skip: Skip) {
        self.skip_shown = Some((skip, Instant::now()));
    }

    /// Whether a shown Previous or Next has run out: the play state comes
    /// back on the next draw.
    pub(crate) fn skip_ran_out(&mut self, now: Instant) -> bool {
        let over = self
            .skip_shown
            .is_some_and(|(_, at)| now >= at + SKIP_SHOWN_FOR);
        if over {
            self.skip_shown = None;
        }
        over
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{Part, SKIP_SHOWN_FOR, Shape, Skip, glow_rects, shape};
    use crate::assets::Assets;
    use crate::audio::Status;
    use gpui_kit::AssetSource as _;
    use std::time::{Duration, Instant};

    const SHAPES: [Shape; 5] = [
        Shape::Play,
        Shape::Pause,
        Shape::Stop,
        Shape::Previous,
        Shape::Next,
    ];

    #[test]
    fn the_icon_shows_play_pause_or_stop_as_the_player_is() {
        let now = Instant::now();
        assert_eq!(shape(Status::Playing, None, now), Shape::Play);
        assert_eq!(shape(Status::Paused, None, now), Shape::Pause);
        assert_eq!(shape(Status::Stopped, None, now), Shape::Stop);
    }

    #[test]
    fn previous_and_next_show_for_a_moment_then_the_state_comes_back() {
        let pressed = Instant::now();
        let previous = Some((Skip::Previous, pressed));
        let next = Some((Skip::Next, pressed));
        assert_eq!(shape(Status::Playing, previous, pressed), Shape::Previous);
        assert_eq!(
            shape(Status::Stopped, next, pressed + Duration::from_millis(599)),
            Shape::Next
        );
        assert_eq!(
            shape(Status::Paused, next, pressed + SKIP_SHOWN_FOR),
            Shape::Pause
        );
        assert_eq!(SKIP_SHOWN_FOR, Duration::from_millis(600));
    }

    /// The icon draws the transport buttons' own shapes (passport, "Icons"),
    /// so the glow follows exactly what the SVG files fill.
    #[test]
    fn the_shapes_are_the_transport_icons_own() {
        for shape in SHAPES {
            let svg = Assets.load(shape.icon()).unwrap().unwrap();
            let svg = std::str::from_utf8(&svg).unwrap();
            for part in shape.parts() {
                let drawn = match *part {
                    Part::Rect(x, y, w, h) => {
                        format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}"/>"#)
                    }
                    Part::Triangle([a, b, c]) => format!(
                        r#"<path d="M{} {} L{} {} L{} {} Z"/>"#,
                        a.0, a.1, b.0, b.1, c.0, c.1
                    ),
                };
                assert!(svg.contains(&drawn), "{}: {drawn}", shape.icon());
            }
        }
    }

    #[test]
    fn a_triangle_glows_row_by_row_and_a_rectangle_whole() {
        let play = glow_rects(Shape::Play);
        assert_eq!(play.len(), 12, "one row per grid unit from 2 to 14");
        assert_eq!((play[0].0, play[0].1, play[0].3), (4., 2., 1.));
        assert!((play[0].2 - 0.75).abs() < 1e-4, "narrow at the top");
        let widest = play.iter().map(|r| r.2).fold(0., f32::max);
        assert!((widest - 8.25).abs() < 1e-4, "{widest}");
        assert_eq!(
            glow_rects(Shape::Pause),
            [(3., 2., 4., 12.), (9., 2., 4., 12.)]
        );
        for shape in SHAPES {
            for (x, y, w, h) in glow_rects(shape) {
                assert!(x >= 0. && y >= 0. && x + w <= 16. && y + h <= 16.);
            }
        }
        // Previous: the bar, then the triangle's ten rows pointing left.
        let previous = glow_rects(Shape::Previous);
        assert_eq!(previous[0], (3., 3., 2., 10.));
        assert_eq!(previous.len(), 11);
        assert!(previous[1..].iter().all(|r| (r.0 + r.2 - 13.).abs() < 1e-4));
    }
}

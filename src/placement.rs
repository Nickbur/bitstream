//! Where windows go on the screens (spec 2): the window snapping to the
//! screen and taskbar edges while it is dragged, and the track-change card next
//! to the tray. Plain geometry in one coordinate space with y growing down; the
//! platform code converts its own rectangles into it.

/// A rectangle by its edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Rect {
    pub fn new(left: f64, top: f64, width: f64, height: f64) -> Rect {
        Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    fn moved(&self, dx: f64, dy: f64) -> Rect {
        Rect {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }
}

/// How close, in device-independent pixels, an edge has to come before the
/// window snaps to it. Small, so a snapped window comes off its edge with a
/// short pull (spec 2, BS41).
pub const SNAP_DISTANCE: f64 = 3.;

/// The shortest move along one axis that puts the window's near or far edge
/// on an area's matching edge within `distance`, if any.
fn nearest(near: f64, far: f64, edges: impl Iterator<Item = (f64, f64)>, distance: f64) -> f64 {
    edges
        .flat_map(|(start, end)| [start - near, end - far])
        .filter(|offset| offset.abs() <= distance)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.)
}

/// Where a window being dragged to `window` goes: an edge that comes within
/// `distance` of an area's edge from inside lies on it, as in Winamp.
/// `areas` are the screens and their work areas, so the window meets both a
/// screen's edge and the taskbar's. Only areas beside the window count: a
/// screen above it doesn't pull its left edge.
pub fn snap(window: Rect, areas: &[Rect], distance: f64) -> Rect {
    let dx = nearest(
        window.left,
        window.right,
        areas
            .iter()
            .filter(|area| window.top < area.bottom && window.bottom > area.top)
            .map(|area| (area.left, area.right)),
        distance,
    );
    let dy = nearest(
        window.top,
        window.bottom,
        areas
            .iter()
            .filter(|area| window.left < area.right && window.right > area.left)
            .map(|area| (area.top, area.bottom)),
        distance,
    );
    window.moved(dx, dy)
}

/// How far a window's rectangle reaches past the part of it that shows, on
/// each side. On Windows the rectangle a drag moves counts the invisible
/// resize borders around the visible frame.
#[cfg_attr(
    all(not(windows), not(test)),
    expect(
        dead_code,
        reason = "Windows only: its window rectangle reaches past the visible frame"
    )
)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Margins {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Margins {
    /// The margins of `window` around `shown`, the part of it that shows.
    #[cfg_attr(
        all(not(windows), not(test)),
        expect(
            dead_code,
            reason = "Windows only: its window rectangle reaches past the visible frame"
        )
    )]
    pub fn between(window: &Rect, shown: &Rect) -> Margins {
        Margins {
            left: shown.left - window.left,
            top: shown.top - window.top,
            right: window.right - shown.right,
            bottom: window.bottom - shown.bottom,
        }
    }
}

/// [`snap`] for a window whose rectangle reaches `margins` past what shows of
/// it: the edges that show go onto the areas' edges, not the invisible ones.
#[cfg_attr(
    all(not(windows), not(test)),
    expect(
        dead_code,
        reason = "Windows only: its window rectangle reaches past the visible frame"
    )
)]
pub fn snap_shown(window: Rect, margins: Margins, areas: &[Rect], distance: f64) -> Rect {
    let shown = Rect {
        left: window.left + margins.left,
        top: window.top + margins.top,
        right: window.right - margins.right,
        bottom: window.bottom - margins.bottom,
    };
    let snapped = snap(shown, areas, distance);
    window.moved(snapped.left - shown.left, snapped.top - shown.top)
}

/// How far a window moves so that it lies inside the work area `work`. One
/// larger than the area keeps its top left corner in sight, where the title
/// strip starts.
pub fn shift_inside(window: Rect, work: Rect) -> (f64, f64) {
    let along = |start: f64, end: f64, low: f64, high: f64| (high - end).min(0.).max(low - start);
    (
        along(window.left, window.right, work.left, work.right),
        along(window.top, window.bottom, work.top, work.bottom),
    )
}

/// Where a window dragged to `window` with the pointer at `pointer` goes on
/// macOS, where the menu bar covers the top of a screen: its top edge stops at
/// the bottom of the menu bar on the pointer's screen, as in a system drag,
/// unless another screen sits above that part of it, where the drag carries
/// the window on. `screens` are each screen's whole rectangle and its work
/// area.
#[cfg_attr(
    all(not(target_os = "macos"), not(test)),
    expect(
        dead_code,
        reason = "macOS only: AppKit's rule for title bars is lifted while the player drags itself"
    )
)]
pub fn below_menu_bar(window: Rect, pointer: (f64, f64), screens: &[(Rect, Rect)]) -> Rect {
    let (x, y) = pointer;
    let Some((full, work)) = screens.iter().find(|(full, _)| {
        (full.left..full.right).contains(&x) && (full.top..full.bottom).contains(&y)
    }) else {
        return window;
    };
    // The span where the window can rise past this screen's top.
    let (left, right) = (window.left.max(full.left), window.right.min(full.right));
    // Screens meet on whole points: one above ends where this one starts.
    let above = screens.iter().any(|(other, _)| {
        (other.bottom - full.top).abs() < 1. && other.left < right && other.right > left
    });
    if above || window.top >= work.top {
        return window;
    }
    window.moved(0., work.top - window.top)
}

/// The side of its screen the taskbar takes: where the work area stops
/// short of the screen. A hidden or missing taskbar counts as the bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Bottom,
    Top,
    Left,
    Right,
}

pub fn taskbar_side(screen: Rect, work: Rect) -> Side {
    if work.bottom < screen.bottom {
        Side::Bottom
    } else if work.top > screen.top {
        Side::Top
    } else if work.left > screen.left {
        Side::Left
    } else if work.right < screen.right {
        Side::Right
    } else {
        Side::Bottom
    }
}

/// The gap between the track-change card and the taskbar or screen edge.
pub const CARD_MARGIN: f64 = 12.;

/// The card's top-left corner in the work area's corner nearest the tray:
/// the right end of a horizontal taskbar, the bottom of a vertical one.
pub fn card_origin(work: Rect, side: Side, size: (f64, f64), margin: f64) -> (f64, f64) {
    let right = work.right - size.0 - margin;
    let bottom = work.bottom - size.1 - margin;
    match side {
        Side::Bottom | Side::Right => (right, bottom),
        Side::Top => (right, work.top + margin),
        Side::Left => (work.left + margin, bottom),
    }
}

/// How far the card's window moves so the part of it that shows sits
/// `margin` from the work area's edges by the tray (spec 2, BS31). Windows
/// places a window by a rectangle that reaches past its visible frame, so the
/// frame is measured once the window is there.
#[cfg_attr(
    all(not(windows), not(test)),
    expect(
        dead_code,
        reason = "Windows only: its window rectangle reaches past the visible frame"
    )
)]
pub fn card_shift(shown: Rect, screen: Rect, work: Rect, margin: f64) -> (f64, f64) {
    let size = (shown.right - shown.left, shown.bottom - shown.top);
    let (x, y) = card_origin(work, taskbar_side(screen, work), size, margin);
    (x - shown.left, y - shown.top)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1920x1080 screen with a 40-pixel taskbar at the bottom.
    const SCREEN: Rect = Rect {
        left: 0.,
        top: 0.,
        right: 1920.,
        bottom: 1080.,
    };
    const WORK: Rect = Rect {
        left: 0.,
        top: 0.,
        right: 1920.,
        bottom: 1040.,
    };

    #[test]
    fn a_window_past_the_work_area_is_moved_just_inside() {
        let work = Rect::new(0., 0., 1920., 1040.);
        let at = |left, top| shift_inside(Rect::new(left, top, 1080., 780.), work);
        assert_eq!(at(600., 100.), (0., 0.), "inside, it stays");
        assert_eq!(at(1000., 400.), (-160., -140.), "past the far edges");
        assert_eq!(at(-30., -10.), (30., 10.), "past the near ones");
        let large = Rect::new(100., 100., 2000., 1200.);
        assert_eq!(
            shift_inside(large, work),
            (-100., -100.),
            "its corner shows"
        );
    }

    #[test]
    fn an_edge_near_the_screen_edge_lies_on_it() {
        let window = Rect::new(2., 300., 450., 186.);
        let snapped = snap(window, &[SCREEN, WORK], SNAP_DISTANCE);
        assert_eq!(snapped, Rect::new(0., 300., 450., 186.));
        let right = snap(Rect::new(1468., 300., 450., 186.), &[SCREEN], SNAP_DISTANCE);
        assert_eq!(right.right, 1920.);
        assert_eq!(right.right - right.left, 450., "the window keeps its size");
    }

    #[test]
    fn the_bottom_edge_meets_the_taskbar_not_the_screen() {
        let window = Rect::new(500., 856., 450., 186.);
        let snapped = snap(window, &[SCREEN, WORK], SNAP_DISTANCE);
        assert_eq!(snapped.bottom, 1040., "the taskbar's edge is nearer");
        let lower = Rect::new(500., 892., 450., 186.);
        assert_eq!(
            snap(lower, &[SCREEN, WORK], SNAP_DISTANCE).bottom,
            1080.,
            "pushed over the taskbar it meets the screen's edge"
        );
    }

    #[test]
    fn a_window_far_from_every_edge_stays_put() {
        let window = Rect::new(400., 300., 450., 186.);
        assert_eq!(snap(window, &[SCREEN, WORK], SNAP_DISTANCE), window);
        let close = Rect::new(4., 300., 450., 186.);
        assert_eq!(snap(close, &[SCREEN], SNAP_DISTANCE), close, "4 is past 3");
    }

    #[test]
    fn the_visible_frame_snaps_not_the_invisible_borders() {
        // Windows' rectangle for the player: 7 invisible pixels left, right
        // and below the frame, none above.
        let shown = Rect::new(7., 192., 452., 637.);
        let window = Rect::new(0., 192., 466., 644.);
        let margins = Margins::between(&window, &shown);
        assert_eq!(
            margins,
            Margins {
                left: 7.,
                top: 0.,
                right: 7.,
                bottom: 7.,
            }
        );
        let near = Rect::new(-5., 192., 466., 644.);
        let snapped = snap_shown(near, margins, &[SCREEN, WORK], SNAP_DISTANCE);
        assert_eq!(snapped.left, -7., "the frame lies on the screen's edge");
        // Near the taskbar, the frame's bottom goes onto its edge.
        let low = Rect::new(300., 1040. - 637. - 2., 466., 644.);
        let snapped = snap_shown(low, margins, &[SCREEN, WORK], SNAP_DISTANCE);
        assert_eq!(snapped.bottom - margins.bottom, 1040.);
        // With no margins it is plain snapping.
        let plain = Rect::new(2., 300., 450., 186.);
        assert_eq!(
            snap_shown(plain, Margins::default(), &[SCREEN], SNAP_DISTANCE),
            snap(plain, &[SCREEN], SNAP_DISTANCE)
        );
    }

    #[test]
    fn both_axes_snap_into_a_corner() {
        let window = Rect::new(2., 1080. - 40. - 186. - 2., 450., 186.);
        let snapped = snap(window, &[SCREEN, WORK], SNAP_DISTANCE);
        assert_eq!((snapped.left, snapped.bottom), (0., 1040.));
    }

    #[test]
    fn a_screen_beside_the_window_does_not_pull_it() {
        // A second screen to the right, and lower: its top edge doesn't line
        // up with a window that sits on the first screen only.
        let second = Rect::new(1920., 1000., 1280., 1024.);
        let window = Rect::new(600., 998., 450., 186.);
        let snapped = snap(window, &[SCREEN, second], SNAP_DISTANCE);
        assert_eq!(snapped.top, 998.);
        // Its left edge does line up with a window crossing into it.
        let crossing = Rect::new(1922., 1100., 450., 186.);
        assert_eq!(snap(crossing, &[SCREEN, second], SNAP_DISTANCE).left, 1920.);
    }

    /// A Mac's built-in screen: a 40-point menu bar on top, the Dock below.
    fn macbook() -> (Rect, Rect) {
        (
            Rect::new(0., 0., 2056., 1329.),
            Rect::new(0., 40., 2056., 1233.),
        )
    }

    #[test]
    fn a_dragged_window_stops_under_the_menu_bar_with_no_screen_above() {
        let window = Rect::new(300., 20., 450., 426.);
        assert_eq!(
            below_menu_bar(window, (400., 30.), &[macbook()]),
            Rect::new(300., 40., 450., 426.)
        );
        // Grabbed by its strip, it reaches past the screen's top as far as
        // the pointer is below its own top.
        let past = Rect::new(300., -8., 450., 426.);
        assert_eq!(below_menu_bar(past, (400., 0.), &[macbook()]).top, 40.);
        let lower = Rect::new(300., 41., 450., 426.);
        assert_eq!(below_menu_bar(lower, (400., 50.), &[macbook()]), lower);
        assert_eq!(
            below_menu_bar(window, (3000., 30.), &[macbook()]),
            window,
            "no screen under the pointer"
        );
    }

    #[test]
    fn a_dragged_window_crosses_the_menu_bar_onto_a_screen_above() {
        // A wide screen above the Mac's, from x -565 to 1995, with no menu
        // bar of its own.
        let upper = Rect::new(-565., -1080., 2560., 1080.);
        let screens = [macbook(), (upper, upper)];
        let window = Rect::new(300., 20., 450., 426.);
        assert_eq!(below_menu_bar(window, (400., 30.), &screens), window);
        // Nothing is above the upper screen: its own top stops the window.
        let high = Rect::new(300., -1090., 450., 426.);
        assert_eq!(below_menu_bar(high, (400., -1080.), &screens).top, -1080.);
        // Past the upper screen's right end the menu bar stops it again.
        let aside = Rect::new(2000., 20., 450., 426.);
        assert_eq!(below_menu_bar(aside, (2030., 30.), &screens).top, 40.);
    }

    #[test]
    fn the_nearest_of_two_edges_wins() {
        // An area barely wider than the window: both its edges are in reach.
        let narrow = Rect::new(0., 0., 453., 600.);
        let window = Rect::new(1., 100., 450., 186.);
        assert_eq!(snap(window, &[narrow], SNAP_DISTANCE).left, 0., "1 beats 2");
        let window = Rect::new(2., 100., 450., 186.);
        assert_eq!(
            snap(window, &[narrow], SNAP_DISTANCE).right,
            453.,
            "1 beats 2"
        );
    }

    #[test]
    fn the_taskbar_side_is_where_the_work_area_stops_short() {
        assert_eq!(taskbar_side(SCREEN, WORK), Side::Bottom);
        assert_eq!(
            taskbar_side(SCREEN, Rect::new(0., 48., 1920., 1032.)),
            Side::Top
        );
        assert_eq!(
            taskbar_side(SCREEN, Rect::new(62., 0., 1858., 1080.)),
            Side::Left
        );
        assert_eq!(
            taskbar_side(SCREEN, Rect::new(0., 0., 1858., 1080.)),
            Side::Right
        );
        assert_eq!(taskbar_side(SCREEN, SCREEN), Side::Bottom, "auto-hidden");
    }

    #[test]
    fn the_card_sits_in_the_corner_by_the_tray() {
        let size = (300., 96.);
        assert_eq!(
            card_origin(WORK, Side::Bottom, size, CARD_MARGIN),
            (1608., 932.)
        );
        let top = Rect::new(0., 25., 1920., 1055.);
        assert_eq!(card_origin(top, Side::Top, size, CARD_MARGIN), (1608., 37.));
        let left = Rect::new(62., 0., 1858., 1080.);
        assert_eq!(
            card_origin(left, Side::Left, size, CARD_MARGIN),
            (74., 972.)
        );
        let right = Rect::new(0., 0., 1858., 1080.);
        assert_eq!(
            card_origin(right, Side::Right, size, CARD_MARGIN),
            (1546., 972.)
        );
    }

    #[test]
    fn the_cards_visible_frame_moves_to_12_px_from_the_work_area() {
        // Measured in the screen pass: the frame that showed sat 11 px from
        // the right and 15 px from the taskbar of a 2560x1080 screen.
        let screen = Rect::new(0., 0., 2560., 1080.);
        let work = Rect::new(0., 0., 2560., 1050.);
        let shown = Rect::new(2247., 942., 302., 93.);
        assert_eq!(card_shift(shown, screen, work, CARD_MARGIN), (-1., 3.));
        // A taskbar at the top: the card goes under it, right corner.
        let top = Rect::new(0., 30., 2560., 1050.);
        let moved = card_shift(shown, screen, top, CARD_MARGIN);
        assert_eq!((shown.left + moved.0, shown.top + moved.1), (2246., 42.));
        // A frame already in place stays.
        let placed = Rect::new(2246., 945., 302., 93.);
        assert_eq!(card_shift(placed, screen, work, CARD_MARGIN), (0., 0.));
    }
}

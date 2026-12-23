//! Where a window stood and where it comes back: on the same monitor, at the
//! same place and size, maximized or full screen as it was. Monitors come and
//! go between two runs, so a frame is checked against those that are there.

use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::rc::Rc;

/// So much of the title bar has to be on a monitor for the window to be moved.
const REACH: Size<Pixels> = Size {
    width: px(120.),
    height: px(24.),
};
const TITLE_BAR: Pixels = px(34.);
/// Windows parks a minimized window at -32000, -32000.
const PARKED: Pixels = px(-6000.);
/// A damaged file can hold anything.
const SMALLEST: f32 = 40.;

/// What a window covers, besides its own frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fills {
    #[default]
    Nothing,
    /// Maximized.
    Desktop,
    /// Without a title bar and a taskbar.
    Screen,
}

/// Where a window stands when it fills nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub fills: Fills,
    /// The monitor it is on. On macOS the place is counted from its corner, on
    /// Windows all monitors share one plane.
    pub monitor: Option<u64>,
}

/// How a window is opened. The system puts it on the primary monitor, unless
/// it is told which one the bounds are on.
pub struct Opening {
    pub bounds: WindowBounds,
    pub display: Option<DisplayId>,
}

struct Monitor {
    name: Option<u64>,
    whole: Bounds<Pixels>,
    /// Without the taskbar and the Dock.
    free: Bounds<Pixels>,
}

impl Monitor {
    fn of(display: &dyn PlatformDisplay) -> Monitor {
        Monitor {
            name: name_of(display),
            whole: display.bounds(),
            free: display.visible_bounds(),
        }
    }
}

/// A name that stays the same between two runs.
fn name_of(display: &dyn PlatformDisplay) -> Option<u64> {
    let (high, low) = display.uuid().ok()?.as_u64_pair();
    Some(high ^ low)
}

/// The bounds of a window that fills nothing. GPUI tells those from before it
/// was snapped to a side of the monitor, so the system is asked. They are
/// counted as GPUI does when it opens a window: the area inside, with the
/// borders shared out evenly around it.
#[cfg(windows)]
fn standing(window: &Window) -> Option<Bounds<Pixels>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect};

    let handle = HasWindowHandle::window_handle(window).ok()?.as_raw();
    let RawWindowHandle::Win32(handle) = handle else {
        return None;
    };
    let window_handle = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    let (mut outside, mut inside) = (RECT::default(), RECT::default());
    // SAFETY: both only write the rectangle they are given.
    let is_told = unsafe {
        GetWindowRect(window_handle, &mut outside) != 0
            && GetClientRect(window_handle, &mut inside) != 0
    };
    is_told.then(|| {
        let (width, height) = (inside.right, inside.bottom);
        let x = outside.left + (outside.right - outside.left - width) / 2;
        let y = outside.top + (outside.bottom - outside.top - height) / 2;
        let scale = window.scale_factor();
        let units = |pixels: i32| px(pixels as f32 / scale);
        Bounds::new(point(units(x), units(y)), size(units(width), units(height)))
    })
}

/// Elsewhere GPUI tells the bounds of the whole window, its title bar included,
/// but opens a window by the area inside it; kept whole, every start would add a
/// title bar to the height.
#[cfg(not(windows))]
fn standing(window: &Window) -> Option<Bounds<Pixels>> {
    Some(Bounds::new(window.bounds().origin, window.viewport_size()))
}

impl Frame {
    /// The frame of a window as it is now. A minimized one has none: it comes
    /// back as it was before.
    pub fn of(window: &Window, cx: &App) -> Option<Frame> {
        let now = window.bounds();
        if now.origin.x < PARKED && now.origin.y < PARKED {
            return None;
        }
        // GPUI can be late to tell that the window is on another monitor.
        let middle = |display: &Rc<dyn PlatformDisplay>| display.bounds().contains(&now.center());
        let told = window.display(cx);
        let display = told
            .clone()
            .filter(middle)
            .or_else(|| cx.displays().into_iter().find(middle))
            .or(told);
        let (bounds, fills) = match window.window_bounds() {
            WindowBounds::Windowed(bounds) => (standing(window).unwrap_or(bounds), Fills::Nothing),
            WindowBounds::Maximized(bounds) => (bounds, Fills::Desktop),
            WindowBounds::Fullscreen(bounds) => (bounds, Fills::Screen),
        };
        let monitor = display.as_deref().map(Monitor::of);
        let bounds = match &monitor {
            // Dragged to another monitor and maximized there, it would still
            // go back to the first one.
            Some(monitor) if fills != Fills::Nothing => monitor.keep(bounds),
            _ => bounds,
        };
        Some(Frame {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            fills,
            monitor: monitor.and_then(|monitor| monitor.name),
        })
    }

    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width), px(self.height)),
        )
    }

    fn is_sound(&self) -> bool {
        let numbers = [self.x, self.y, self.width, self.height];
        numbers.iter().all(|number| number.is_finite())
            && self.width >= SMALLEST
            && self.height >= SMALLEST
    }

    /// The monitor the frame comes back on, by its number, and its bounds
    /// there. The primary monitor is the first one.
    fn back(&self, monitors: &[Monitor]) -> Option<(usize, Bounds<Pixels>)> {
        if !self.is_sound() || monitors.is_empty() {
            return None;
        }
        let bounds = self.bounds();
        let own = monitors
            .iter()
            .position(|monitor| monitor.name.is_some() && monitor.name == self.monitor);
        let holds = |at: &usize| monitors[*at].whole.contains(&bounds.center());
        let around = own
            .filter(holds)
            .or_else(|| (0..monitors.len()).find(holds));
        let title = Bounds::new(bounds.origin, size(bounds.size.width, TITLE_BAR));
        let is_reachable = monitors.iter().any(|monitor| {
            let part = title.intersect(&monitor.whole);
            part.size.width >= REACH.width && part.size.height >= REACH.height
        });
        if let Some(at) = around.filter(|_| is_reachable) {
            return Some((at, bounds));
        }
        let shown = |at: &usize| {
            let part = bounds.intersect(&monitors[*at].whole);
            f32::from(part.size.width).max(0.) * f32::from(part.size.height).max(0.)
        };
        let largest = (0..monitors.len())
            .filter(|at| shown(at) > 0.)
            .max_by(|a, b| shown(a).total_cmp(&shown(b)));
        let at = own.or(around).or(largest).unwrap_or(0);
        let bounds = if shown(&at) > 0. {
            monitors[at].fit(bounds)
        } else {
            monitors[at].middle(bounds.size)
        };
        Some((at, bounds))
    }
}

impl Monitor {
    /// The bounds as they are, if their middle is on this monitor.
    fn keep(&self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        if self.whole.contains(&bounds.center()) {
            bounds
        } else {
            self.fit(bounds)
        }
    }

    /// The nearest place on this monitor where the whole window is seen.
    fn fit(&self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        let free = self.free;
        let size = bounds.size.min(&free.size);
        let last = free.bottom_right() - point(size.width, size.height);
        let origin = bounds.origin.max(&free.origin).min(&last);
        Bounds::new(origin, size)
    }

    fn middle(&self, size: Size<Pixels>) -> Bounds<Pixels> {
        let size = size.min(&self.free.size);
        let spare = self.free.size - size;
        let origin = self.free.origin + point(spare.width / 2., spare.height / 2.);
        Bounds::new(origin, size)
    }
}

impl Opening {
    /// Where the window stood, or in the middle of the primary monitor.
    pub fn new(kept: Option<Frame>, standard: Size<Pixels>, cx: &App) -> Opening {
        let mut displays = cx.displays();
        let primary = cx.primary_display().map(|display| display.id());
        displays.sort_by_key(|display| Some(display.id()) != primary);
        let monitors: Vec<Monitor> = displays
            .iter()
            .map(|display| Monitor::of(&**display))
            .collect();
        let back = kept.and_then(|frame| Some((frame, frame.back(&monitors)?)));
        let Some((frame, (at, bounds))) = back else {
            return Opening::centered(None, standard, cx);
        };
        Opening {
            bounds: match frame.fills {
                Fills::Nothing => WindowBounds::Windowed(bounds),
                Fills::Desktop => WindowBounds::Maximized(bounds),
                Fills::Screen => WindowBounds::Fullscreen(bounds),
            },
            display: Some(displays[at].id()),
        }
    }

    /// In the middle of a monitor; of the primary one if none is given.
    pub fn centered(display: Option<DisplayId>, size: Size<Pixels>, cx: &App) -> Opening {
        Opening {
            bounds: WindowBounds::centered(display, size, cx),
            display,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The glob of GPUI brings a `test` of its own along.
    use std::prelude::v1::test;

    const FRAME: Frame = Frame {
        x: 100.,
        y: 50.,
        width: 1000.,
        height: 700.,
        fills: Fills::Nothing,
        monitor: Some(1),
    };

    fn area(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    /// A monitor of 1920 x 1080 with a taskbar of 40 below.
    fn monitor(name: u64, x: f32) -> Monitor {
        Monitor {
            name: Some(name),
            whole: area(x, 0., 1920., 1080.),
            free: area(x, 0., 1920., 1040.),
        }
    }

    #[test]
    fn a_window_comes_back_on_its_own_monitor() {
        let three = [monitor(1, 0.), monitor(2, 1920.), monitor(3, -1920.)];
        let at = |x: f32| {
            let frame = Frame { x, ..FRAME };
            frame.back(&three).unwrap()
        };
        assert_eq!(at(100.), (0, area(100., 50., 1000., 700.)));
        assert_eq!(at(2500.), (1, area(2500., 50., 1000., 700.)));
        assert_eq!(at(-1500.), (2, area(-1500., 50., 1000., 700.)));
        // It stands across two monitors: the one with its middle has it.
        assert_eq!(at(1600.), (1, area(1600., 50., 1000., 700.)));
    }

    #[test]
    fn every_monitor_of_a_mac_begins_at_nought() {
        let two = [monitor(1, 0.), monitor(2, 0.)];
        let second = Frame {
            monitor: Some(2),
            ..FRAME
        };
        assert_eq!(second.back(&two).unwrap().0, 1);
        assert_eq!(FRAME.back(&two).unwrap().0, 0);
    }

    #[test]
    fn a_window_of_a_monitor_that_is_gone_moves_to_one_that_is_there() {
        let one = [monitor(1, 0.)];
        let lost = Frame {
            x: 2500.,
            monitor: Some(2),
            ..FRAME
        };
        assert_eq!(lost.back(&one), Some((0, area(460., 170., 1000., 700.))));
        let large = Frame {
            width: 2500.,
            height: 1400.,
            ..lost
        };
        assert_eq!(large.back(&one), Some((0, area(0., 0., 1920., 1040.))));
        // Most of it is off the side, or the title bar is above the screen.
        let aside = Frame { x: 1800., ..FRAME };
        assert_eq!(aside.back(&one), Some((0, area(920., 50., 1000., 700.))));
        let high = Frame { y: -300., ..FRAME };
        assert_eq!(high.back(&one), Some((0, area(100., 0., 1000., 700.))));
        assert_eq!(FRAME.back(&[]), None);
    }

    #[test]
    fn a_damaged_frame_is_not_used() {
        let one = [monitor(1, 0.)];
        for frame in [
            Frame::default(),
            Frame {
                x: f32::NAN,
                ..FRAME
            },
            Frame { width: 3., ..FRAME },
        ] {
            assert_eq!(frame.back(&one), None);
        }
    }

    #[test]
    fn a_maximized_window_goes_back_on_the_monitor_it_fills() {
        let second = monitor(2, 1920.);
        let on_it = area(2000., 50., 1000., 700.);
        assert_eq!(second.keep(on_it), on_it);
        let before = area(100., 50., 1000., 700.);
        assert_eq!(second.keep(before), area(1920., 50., 1000., 700.));
    }

    #[test]
    fn a_frame_without_a_monitor_is_read_too() {
        let text = r#"{"x":1.0,"y":2.0,"width":1280.0,"height":800.0,"fills":"Desktop"}"#;
        let frame: Frame = serde_json::from_str(text).unwrap();
        assert_eq!((frame.fills, frame.monitor), (Fills::Desktop, None));
        let kept = Frame {
            monitor: Some(u64::MAX),
            ..frame
        };
        let text = serde_json::to_string(&kept).unwrap();
        assert_eq!(serde_json::from_str::<Frame>(&text).unwrap(), kept);
    }

    /// A window that takes the options and shows nothing.
    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[test]
    fn an_open_window_tells_its_frame_and_is_opened_by_it() {
        let mut app = TestAppContext::single();
        let window = app.add_window(|_, _| Blank);
        let frame = window
            .update(&mut app, |_, window, cx| Frame::of(window, cx).unwrap())
            .unwrap();
        assert_eq!(frame.fills, Fills::Nothing);
        app.update(|cx| {
            let standard = size(px(300.), px(200.));
            let full = Frame {
                fills: Fills::Screen,
                ..FRAME
            };
            let again = Opening::new(Some(full), standard, cx);
            assert_eq!(again.bounds, WindowBounds::Fullscreen(full.bounds()));
            assert_eq!(again.display, cx.primary_display().map(|d| d.id()));
            let max = Frame {
                fills: Fills::Desktop,
                ..FRAME
            };
            let again = Opening::new(Some(max), standard, cx);
            assert!(matches!(again.bounds, WindowBounds::Maximized(_)));
            let new = Opening::new(None, standard, cx);
            assert_eq!(new.bounds.get_bounds().size, standard);
            assert!(new.display.is_none());
        });
    }
}

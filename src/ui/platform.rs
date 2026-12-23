//! Platform window handling: the square borderless frame, hiding the window to
//! the tray and bringing it back, Always on top, snapping to the screen edges
//! while the window is dragged, growing it upward from its top edge, and the
//! track-change card that takes no focus.
//!
//! Calls that make Windows send the window its messages before they return
//! (`ShowWindow`, `SetWindowPos`, the DWM attributes) run outside any GPUI
//! update: inside one, GPUI can't borrow the app, drops a frame and an input
//! event and logs "RefCell already borrowed". So they take a [`Native`]
//! captured during the update and run after it, from a foreground task.

use gpui_kit::{AnyWindowHandle, App, AppContext, Window};

/// The OS window behind a GPUI window: the Win32 handle on Windows, the
/// `NSView` on macOS.
#[derive(Clone, Copy)]
pub struct Native {
    #[cfg(windows)]
    hwnd: Option<windows_sys::Win32::Foundation::HWND>,
    #[cfg(target_os = "macos")]
    ns_view: Option<std::ptr::NonNull<std::ffi::c_void>>,
}

/// See [`Native`].
pub fn native(window: &Window) -> Native {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    // The trait's method, not `Window::window_handle`, which names the window
    // to GPUI.
    let raw = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw());
    #[cfg(windows)]
    {
        let hwnd = match raw {
            Ok(RawWindowHandle::Win32(h)) => {
                Some(h.hwnd.get() as windows_sys::Win32::Foundation::HWND)
            }
            _ => None,
        };
        Native { hwnd }
    }
    #[cfg(target_os = "macos")]
    {
        let ns_view = match raw {
            Ok(RawWindowHandle::AppKit(h)) => Some(h.ns_view),
            _ => None,
        };
        Native { ns_view }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = raw;
        Native {}
    }
}

/// Give the freshly opened window its square, frameless look (spec BS5):
/// Windows 11 stops rounding its corners and draws its one-pixel edge in the
/// passport's `line`; macOS drops the title bar and its traffic lights.
pub fn make_square(native: Native) {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        use windows_sys::Win32::Graphics::Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
            DwmSetWindowAttribute,
        };

        let corners = DWMWCP_DONOTROUND;
        // COLORREF is 0x00BBGGRR.
        let [_, r, g, b] = super::theme::LINE.to_be_bytes();
        let edge = u32::from_le_bytes([r, g, b, 0]);
        // SAFETY: both attributes read a 32-bit value from the pointer for the
        // length given. Windows 10 doesn't know them and returns an error,
        // which only means its corners are square already.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&raw const corners).cast(),
                size_of_val(&corners) as u32,
            );
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&raw const edge).cast(),
                size_of_val(&edge) as u32,
            );
        }
    }

    #[cfg(target_os = "macos")]
    if let Some(ns_view) = native.ns_view {
        use objc2::msg_send;
        use objc2::runtime::{AnyObject, Bool};

        // NSWindowStyleMaskBorderless (0) with Miniaturizable (1 << 2), so
        // Minimize and Cmd+M still work. A titled window always gets rounded
        // corners from the system; a borderless one stays square.
        const STYLE: usize = 1 << 2;
        // SAFETY: `ns_view` is the live content view of our own window.
        unsafe {
            let view = ns_view.as_ptr().cast::<AnyObject>();
            let ns_window: *mut AnyObject = msg_send![view, window];
            if !ns_window.is_null() {
                let _: () = msg_send![ns_window, setStyleMask: STYLE];
                let _: () = msg_send![ns_window, setHasShadow: Bool::YES];
            }
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = native;
}

/// Keep the window above other windows, or let it go back among them.
pub fn set_always_on_top(native: Native, on: bool) {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        };

        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: only the z-order of our own window changes.
        unsafe {
            SetWindowPos(
                hwnd,
                after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    #[cfg(target_os = "macos")]
    if let Some(ns_view) = native.ns_view {
        use objc2::msg_send;
        use objc2::runtime::AnyObject;

        // NSFloatingWindowLevel and NSNormalWindowLevel.
        let level: isize = if on { 3 } else { 0 };
        // SAFETY: `ns_view` is the live content view of our own window.
        unsafe {
            let view = ns_view.as_ptr().cast::<AnyObject>();
            let ns_window: *mut AnyObject = msg_send![view, window];
            if !ns_window.is_null() {
                let _: () = msg_send![ns_window, setLevel: level];
            }
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (native, on);
}

/// Whether the system asks apps to keep motion down: Windows' "Show
/// animations in Windows" off, macOS' Reduce motion on. The scrolling title
/// then stands still and the paused clock stops blinking (passport,
/// "Motion").
pub fn reduce_motion() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
        };

        let mut animations: windows_sys::core::BOOL = 1;
        // SAFETY: the call writes one BOOL into `animations`.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&raw mut animations).cast(),
                0,
            )
        };
        ok != 0 && animations == 0
    }

    #[cfg(target_os = "macos")]
    {
        use objc2::runtime::{AnyObject, Bool};
        use objc2::{class, msg_send};

        // SAFETY: documented NSWorkspace API, called on the main thread.
        unsafe {
            let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            let reduce: Bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
            reduce.as_bool()
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    false
}

/// How many lines Windows counts for one notch of the wheel, as set in the
/// mouse settings; None on a system that counts a notch as one event.
pub fn wheel_lines_per_notch() -> Option<f32> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SPI_GETWHEELSCROLLLINES, SystemParametersInfoW,
        };

        let mut lines: u32 = 3;
        // SAFETY: the call writes one u32 into `lines`, which keeps the
        // system's default when it fails.
        unsafe {
            SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0);
        }
        Some(lines.max(1) as f32)
    }

    #[cfg(not(windows))]
    None
}

/// Set while the window is hidden to the tray. One that starts there was never
/// shown: GPUI puts it in its place when it shows it for the first time.
#[cfg(windows)]
static HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hide the window without closing it. The tray icon is the way back.
pub fn hide_window(window: &mut Window, cx: &mut App) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};

        let _ = cx;
        if let Some(hwnd) = native(window).hwnd {
            // SAFETY: SW_HIDE only toggles visibility of our own window.
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
            }
            HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = window;
        // AppKit has no per-window hide that keeps the app in the menu bar;
        // hiding the app leaves the status item clickable.
        cx.hide();
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = cx;
        window.minimize_window();
    }
}

/// Bring the window back, restoring it if it was hidden or minimized. On
/// Windows the window comes back in [`restore`], which the caller runs with the
/// [`native`] window once the GPUI update that called this has returned.
pub fn show_window(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.activate(true);

    #[cfg(not(target_os = "macos"))]
    let _ = cx;

    window.activate_window();
}

/// The Windows half of [`show_window`]. A window hidden with `SW_HIDE` is not
/// restored by `activate_window` alone.
pub fn restore(native: Native) {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
        };

        let was_hidden = HIDDEN.swap(false, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: all of these only ask about or affect our own window.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            } else if was_hidden {
                // SW_RESTORE would take a maximized window back to its size.
                ShowWindow(hwnd, SW_SHOW);
            }
            SetForegroundWindow(hwnd);
        }
    }

    #[cfg(not(windows))]
    let _ = native;
}

/// Bring the window `handle` up: [`show_window`], then [`restore`] once the
/// update has returned. False when the window can't be reached now: the
/// system holds it while its menu is open or, on Windows, while its frame is
/// dragged, and the caller asks again at its next look.
pub fn bring_up(handle: AnyWindowHandle, cx: &mut impl AppContext) -> bool {
    match handle.update(cx, |_, window, cx| {
        show_window(window, cx);
        native(window)
    }) {
        Ok(native) => {
            restore(native);
            true
        }
        Err(e) => {
            log::debug!("the window can't be shown now: {e}");
            false
        }
    }
}

/// Whether the window is out of sight: hidden to the tray or minimized. The
/// tray icon animates and the track-change card shows only then (spec 2).
pub fn is_out_of_sight(native: Native) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};

        native.hwnd.is_none_or(|hwnd| {
            // SAFETY: both only read the state of our own window.
            unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 }
        })
    }

    #[cfg(target_os = "macos")]
    {
        use objc2::runtime::{AnyObject, Bool};
        use objc2::{class, msg_send};

        let Some(ns_view) = native.ns_view else {
            return true;
        };
        // SAFETY: `ns_view` is the live content view of our own window, and
        // NSApplication is a singleton; both are read on the main thread.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let hidden: Bool = msg_send![app, isHidden];
            let view = ns_view.as_ptr().cast::<AnyObject>();
            let ns_window: *mut AnyObject = msg_send![view, window];
            // A window opened without showing (a start in the tray) is
            // neither hidden with the app nor minimized, only not visible.
            let away = ns_window.is_null() || {
                let minimized: Bool = msg_send![ns_window, isMiniaturized];
                let visible: Bool = msg_send![ns_window, isVisible];
                minimized.as_bool() || !visible.as_bool()
            };
            hidden.as_bool() || away
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = native;
        false
    }
}

/// The track-change card takes no focus, even when clicked (spec 2): the
/// click brings the player up instead.
pub fn make_card(native: Native) {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE,
        };

        // SAFETY: only the extended style of our own window changes.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE as isize);
        }
    }

    // Closing the player hides the whole app on macOS (`hide_window`), and
    // that is when the card matters most: it stays out of the hiding.
    #[cfg(target_os = "macos")]
    mac::show_through_hide(native);

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = native;
}

/// Move the card so its visible frame sits `margin` units from the edges of
/// its screen's work area by the tray (spec 2, BS31). Windows opens it by a
/// rectangle that reaches past the frame; macOS places it where asked.
pub fn place_card(native: Native, margin: f64) {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        windows_snap::place_card(hwnd, margin);
    }

    #[cfg(not(windows))]
    let _ = (native, margin);
}

/// Move a window that reaches past its screen's work area back inside it, as
/// one resized where it stands can.
pub fn keep_in_work_area(native: Native) {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        windows_snap::keep_in_work_area(hwnd);
    }

    #[cfg(target_os = "macos")]
    if let (Some(frame), Some(visible)) = (mac::frame(native), mac::visible_frame(native)) {
        use crate::placement::{self, Rect};

        // AppKit counts y up from the bottom: turned over, as while dragged.
        let flip = |r: objc2_foundation::NSRect| {
            Rect::new(
                r.origin.x,
                -(r.origin.y + r.size.height),
                r.size.width,
                r.size.height,
            )
        };
        let (dx, dy) = placement::shift_inside(flip(frame), flip(visible));
        if (dx, dy) != (0., 0.) {
            mac::set_origin(native, frame.origin.x + dx, frame.origin.y - dy);
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = native;
}

/// The pointer's place on the screen in logical pixels, counted down, read
/// from the system: the top edge's stretch (spec 2) takes the difference of
/// two readings, which the window moving under the pointer doesn't change.
/// None without an OS window: the tests'.
pub fn pointer_y(native: Native) -> Option<f32> {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        return windows_snap::pointer_y(hwnd);
    }

    #[cfg(target_os = "macos")]
    if native.ns_view.is_some() {
        // AppKit counts y up from the bottom.
        return Some(-mac::pointer().1 as f32);
    }

    let _ = native;
    None
}

/// The tallest the window can be with its bottom where it is: its top as
/// high as the top of its screen's work area, which on macOS ends under the
/// menu bar. In logical pixels, as GPUI sizes the window.
pub fn tallest_keeping_bottom(native: Native) -> Option<f32> {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        return windows_snap::tallest_keeping_bottom(hwnd);
    }

    #[cfg(target_os = "macos")]
    if native.ns_view.is_some() {
        return mac::tallest_keeping_bottom(native).map(|height| height as f32);
    }

    let _ = native;
    None
}

/// Make the window `height` logical pixels tall with its bottom edge where it
/// is, for the top edge's stretch (spec 2): GPUI's own resize keeps the top.
/// The system tells GPUI of the new size before its call returns, so the call
/// runs after the update, as the module's notes say. False without an OS
/// window (the tests'): the caller resizes it GPUI's way.
pub fn resize_keeping_bottom(native: Native, height: f32, cx: &App) -> bool {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        cx.spawn(async move |_| windows_snap::resize_keeping_bottom(hwnd, height))
            .detach();
        return true;
    }

    #[cfg(target_os = "macos")]
    if native.ns_view.is_some() {
        cx.spawn(async move |_| mac::resize_keeping_bottom(native, f64::from(height)))
            .detach();
        return true;
    }

    let _ = (native, height, cx);
    false
}

/// The key a character is typed with in the active keyboard layout, and
/// whether it needs Shift: GPUI names a letter by what the layout types
/// ("и" for the key of B in Ukrainian), and a global hotkey needs the key.
pub fn typed_key(c: char) -> Option<(global_hotkey::hotkey::Code, bool)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW;

        let mut units = [0u16; 2];
        let [unit] = c.encode_utf16(&mut units) else {
            return None;
        };
        // SAFETY: reads the calling thread's keyboard layout only.
        let scan = unsafe { VkKeyScanW(*unit) };
        if scan == -1 {
            return None;
        }
        let [vk, shift_state] = (scan as u16).to_le_bytes();
        crate::hotkeys::code_for_vk(u16::from(vk)).map(|code| (code, shift_state & 1 != 0))
    }

    #[cfg(not(windows))]
    {
        let _ = c;
        None
    }
}

/// The window handle the Windows media flyout belongs to.
pub fn hwnd(native: Native) -> Option<*mut std::ffi::c_void> {
    #[cfg(windows)]
    {
        native.hwnd
    }

    #[cfg(not(windows))]
    {
        let _ = native;
        None
    }
}

/// Snap the window to the screen and taskbar edges while it is dragged
/// (spec 2). Windows moves the window itself through the caption hit test
/// and asks where with WM_MOVING before each step; the window's procedure
/// is wrapped to answer it. macOS moves it through [`drag_step`], which
/// AppKit's rule for title bars would hold under the menu bar on the way to
/// a screen above: the rule is lifted for the window being dragged.
pub fn snap_while_dragged(native: Native) {
    #[cfg(windows)]
    if let Some(hwnd) = native.hwnd {
        windows_snap::install(hwnd);
    }

    #[cfg(target_os = "macos")]
    mac::free_while_dragged(native);

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = native;
}

#[cfg(windows)]
mod windows_snap {
    use crate::placement::{self, Margins, Rect};
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromWindow,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, GWLP_WNDPROC, GetClientRect, GetCursorPos, GetWindowRect, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_MOVING, WNDPROC,
    };

    /// GPUI's own window procedure, which every other message goes to.
    static GPUI_PROC: AtomicIsize = AtomicIsize::new(0);

    pub fn install(hwnd: HWND) {
        let ours: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = window_proc;
        // SAFETY: replaces the procedure of our own window with one that
        // passes every message but WM_MOVING on to the one it replaced.
        let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, ours as usize as isize) };
        GPUI_PROC.store(previous, Ordering::Release);
    }

    fn rect(r: &RECT) -> Rect {
        Rect {
            left: f64::from(r.left),
            top: f64::from(r.top),
            right: f64::from(r.right),
            bottom: f64::from(r.bottom),
        }
    }

    /// Every screen and its work area (the screen less the taskbar), in
    /// physical pixels like the rectangle WM_MOVING gives.
    fn areas() -> Vec<Rect> {
        unsafe extern "system" fn each(
            monitor: HMONITOR,
            _: HDC,
            _: *mut RECT,
            data: LPARAM,
        ) -> windows_sys::core::BOOL {
            // SAFETY: `data` is the vector passed below, alive for the call.
            let areas = unsafe { &mut *(data as *mut Vec<Rect>) };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..unsafe { std::mem::zeroed() }
            };
            // SAFETY: `info` is a MONITORINFO with its size filled in.
            if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
                areas.push(rect(&info.rcMonitor));
                areas.push(rect(&info.rcWork));
            }
            1
        }

        let mut areas: Vec<Rect> = Vec::new();
        // SAFETY: the callback only runs during the call and writes into
        // `areas` through the pointer it is given.
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(each),
                (&raw mut areas) as LPARAM,
            );
        }
        areas
    }

    /// The window's rectangle and its visible frame, both in physical
    /// pixels.
    fn frames(hwnd: HWND) -> Option<(RECT, RECT)> {
        let empty = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let (mut window, mut shown) = (empty, empty);
        // SAFETY: both calls write one RECT about our own window into the
        // RECT they are given, which is sized for it.
        let read = unsafe {
            GetWindowRect(hwnd, &mut window) != 0
                && DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&raw mut shown).cast(),
                    size_of::<RECT>() as u32,
                ) == 0
        };
        read.then_some((window, shown))
    }

    /// The invisible resize borders around the window's visible frame,
    /// which the rectangle WM_MOVING gives counts in.
    fn margins(hwnd: HWND) -> Margins {
        frames(hwnd).map_or_else(Margins::default, |(window, shown)| {
            Margins::between(&rect(&window), &rect(&shown))
        })
    }

    /// The monitor our window is on.
    fn monitor(hwnd: HWND) -> Option<MONITORINFO> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: asks about the monitor our own window is on; `info` is a
        // MONITORINFO with its size filled in.
        let found = unsafe {
            GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut info)
        } != 0;
        found.then_some(info)
    }

    /// Move the window that stands at `window` by `(dx, dy)`.
    fn move_by(hwnd: HWND, window: RECT, (dx, dy): (f64, f64)) {
        // SAFETY: moves our own window; its size, order and activation stay.
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                window.left + dx.round() as i32,
                window.top + dy.round() as i32,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// See [`super::place_card`]: `margin` is in units, scaled here by the
    /// window's DPI.
    pub fn place_card(hwnd: HWND, margin: f64) {
        let Some((window, shown)) = frames(hwnd) else {
            return;
        };
        let Some(info) = monitor(hwnd) else {
            return;
        };
        // SAFETY: reads the DPI of our own window.
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let shift = placement::card_shift(
            rect(&shown),
            rect(&info.rcMonitor),
            rect(&info.rcWork),
            margin * f64::from(dpi) / 96.,
        );
        move_by(hwnd, window, shift);
    }

    /// See [`super::keep_in_work_area`].
    pub fn keep_in_work_area(hwnd: HWND) {
        if let (Some((window, shown)), Some(info)) = (frames(hwnd), monitor(hwnd)) {
            let shift = placement::shift_inside(rect(&shown), rect(&info.rcWork));
            move_by(hwnd, window, shift);
        }
    }

    /// Physical pixels per logical pixel on the window's monitor.
    fn scale(hwnd: HWND) -> f64 {
        // SAFETY: reads the DPI of our own window.
        f64::from(unsafe { GetDpiForWindow(hwnd) }.max(96)) / 96.
    }

    /// The height of the client area GPUI draws in, in physical pixels.
    fn client_height(hwnd: HWND) -> Option<i32> {
        let mut client = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: writes our own window's client rectangle into `client`.
        let read = unsafe { GetClientRect(hwnd, &mut client) } != 0;
        read.then_some(client.bottom - client.top)
    }

    /// See [`super::pointer_y`].
    pub fn pointer_y(hwnd: HWND) -> Option<f32> {
        let mut pointer = POINT { x: 0, y: 0 };
        // SAFETY: writes the pointer's place on the screen into `pointer`.
        let read = unsafe { GetCursorPos(&mut pointer) } != 0;
        read.then(|| (f64::from(pointer.y) / scale(hwnd)) as f32)
    }

    /// See [`super::tallest_keeping_bottom`]: the client area grows by as
    /// much as the visible frame's top is below the work area's.
    pub fn tallest_keeping_bottom(hwnd: HWND) -> Option<f32> {
        let (_, shown) = frames(hwnd)?;
        let info = monitor(hwnd)?;
        let tallest = client_height(hwnd)? + shown.top - info.rcWork.top;
        Some((f64::from(tallest) / scale(hwnd)) as f32)
    }

    /// See [`super::resize_keeping_bottom`]: the window's top moves by as
    /// much as its client area changes.
    pub fn resize_keeping_bottom(hwnd: HWND, height: f32) {
        let (Some((window, _)), Some(client)) = (frames(hwnd), client_height(hwnd)) else {
            return;
        };
        let grow = (f64::from(height) * scale(hwnd)).round() as i32 - client;
        if grow == 0 {
            return;
        }
        // SAFETY: moves and resizes our own window; its order and activation
        // stay.
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                window.left,
                window.top - grow,
                window.right - window.left,
                window.bottom - window.top + grow,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_MOVING && lparam != 0 {
            // SAFETY: for WM_MOVING, `lparam` points to the window's
            // proposed rectangle, which may be changed in place.
            let proposed = unsafe { &mut *(lparam as *mut RECT) };
            // SAFETY: reads the DPI of our own window.
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            let distance = placement::SNAP_DISTANCE * f64::from(dpi) / 96.;
            let snapped = placement::snap_shown(rect(proposed), margins(hwnd), &areas(), distance);
            let (dx, dy) = (
                snapped.left as i32 - proposed.left,
                snapped.top as i32 - proposed.top,
            );
            proposed.left += dx;
            proposed.right += dx;
            proposed.top += dy;
            proposed.bottom += dy;
            return 1;
        }
        // SAFETY: GPUI_PROC holds the procedure SetWindowLongPtrW replaced,
        // which an isize and a WNDPROC both hold as one pointer.
        unsafe {
            let gpui: WNDPROC = std::mem::transmute(GPUI_PROC.load(Ordering::Acquire));
            CallWindowProcW(gpui, hwnd, message, wparam, lparam)
        }
    }
}

/// A window drag on macOS, from the press on the title strip: where the
/// pointer and the window were then.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
pub struct DragStart {
    native: Native,
    pointer: (f64, f64),
    origin: (f64, f64),
}

/// The press on the title strip that starts a drag (macOS).
#[cfg(target_os = "macos")]
pub fn drag_start(native: Native) -> Option<DragStart> {
    let frame = mac::frame(native)?;
    mac::set_dragged(native);
    Some(DragStart {
        native,
        pointer: mac::pointer(),
        origin: (frame.origin.x, frame.origin.y),
    })
}

/// Move the window after the pointer, snapped to the screen edges and the
/// menu bar and Dock, and over the menu bar only onto a screen above
/// (macOS). False once the button is up: the drag is over.
#[cfg(target_os = "macos")]
pub fn drag_step(start: &DragStart) -> bool {
    use crate::placement::{self, Rect};

    let Some(frame) = mac::frame(start.native) else {
        mac::drag_over(start.native);
        return false;
    };
    let pointer = mac::pointer();
    let (x, y) = (
        start.origin.0 + pointer.0 - start.pointer.0,
        start.origin.1 + pointer.1 - start.pointer.1,
    );
    // AppKit counts y up from the bottom; the snapping counts down, so every
    // rectangle and the pointer are turned over the same way.
    let flip = |left: f64, bottom: f64, width: f64, height: f64| {
        Rect::new(left, -(bottom + height), width, height)
    };
    let window = flip(x, y, frame.size.width, frame.size.height);
    let turn =
        |r: objc2_foundation::NSRect| flip(r.origin.x, r.origin.y, r.size.width, r.size.height);
    let screens: Vec<(Rect, Rect)> = mac::screens()
        .into_iter()
        .map(|(full, visible)| (turn(full), turn(visible)))
        .collect();
    let areas: Vec<Rect> = screens
        .iter()
        .flat_map(|&(full, visible)| [full, visible])
        .collect();
    let snapped = placement::snap(window, &areas, placement::SNAP_DISTANCE);
    let placed = placement::below_menu_bar(snapped, (pointer.0, -pointer.1), &screens);
    mac::set_origin(start.native, placed.left, -placed.bottom);
    if mac::left_button_down() {
        return true;
    }
    mac::drag_over(start.native);
    false
}

#[cfg(target_os = "macos")]
mod mac {
    use super::Native;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{class, msg_send, sel};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicPtr, Ordering};

    /// The window being dragged now, if any.
    static DRAGGED: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());
    /// The class whose `constrainFrameRect:toScreen:` is AppKit's rule: the
    /// superclass of the window class the override went to.
    static RULE: OnceLock<&'static AnyClass> = OnceLock::new();

    type ConstrainFrame = extern "C-unwind" fn(&AnyObject, Sel, NSRect, *mut AnyObject) -> NSRect;

    /// AppKit runs every move of a titled window through this method, the
    /// drag's own steps included, and it keeps the title bar out from under
    /// the menu bar, which would hold the player there on its way to a screen
    /// above. The window being dragged skips the rule;
    /// `placement::below_menu_bar` stops it where no screen is above, and
    /// [`drag_over`] runs the rule once more.
    extern "C-unwind" fn constrain_frame(
        this: &AnyObject,
        _: Sel,
        frame: NSRect,
        screen: *mut AnyObject,
    ) -> NSRect {
        if std::ptr::eq(this, DRAGGED.load(Ordering::Relaxed)) {
            return frame;
        }
        let rule: &AnyClass = RULE.get().expect("set before the override is added");
        // SAFETY: `rule` is a superclass of this object's class and has the
        // method, with this signature.
        unsafe { msg_send![super(this, rule), constrainFrameRect: frame, toScreen: screen] }
    }

    /// Put [`constrain_frame`] into `class`, once per process. False when
    /// the class has a version of its own, which the runtime keeps.
    fn add_override(class: &'static AnyClass) -> bool {
        let selector = sel!(constrainFrameRect:toScreen:);
        let (Some(rule), Some(method)) = (class.superclass(), class.instance_method(selector))
        else {
            return false;
        };
        if RULE.set(rule).is_err() {
            // The player's window class is the same for the whole process.
            return true;
        }
        let ours: ConstrainFrame = constrain_frame;
        // SAFETY: the runtime calls an IMP with the receiver, the selector and
        // the method's arguments, which is the signature of `ours`, and the
        // types given are the inherited method's own.
        unsafe {
            let imp = std::mem::transmute::<ConstrainFrame, Imp>(ours);
            objc2::ffi::class_addMethod(
                std::ptr::from_ref(class).cast_mut(),
                selector,
                imp,
                objc2::ffi::method_getTypeEncoding(method),
            )
            .as_bool()
        }
    }

    /// Let the window being dragged go where the drag puts it, past
    /// AppKit's rule for title bars.
    pub fn free_while_dragged(native: Native) {
        let Some(window) = ns_window(native) else {
            return;
        };
        // SAFETY: reads the class of our own window, which lives as long as
        // the process. `class`, not the runtime's own lookup, names the
        // window's class even while a key-value observer has swapped it.
        let class: &'static AnyClass = unsafe {
            let class: *const AnyClass = msg_send![window, class];
            &*class
        };
        if !add_override(class) {
            log::warn!(
                "the dragged window stops under the menu bar: its class has its own constrainFrameRect"
            );
        }
    }

    /// The drag of the window begins: AppKit leaves it where the drag puts it.
    pub fn set_dragged(native: Native) {
        if let Some(window) = ns_window(native) {
            DRAGGED.store(window, Ordering::Relaxed);
        }
    }

    /// The drag is over: AppKit's rule places the window once, as after any
    /// move of its own, and a title bar dropped under the menu bar comes out.
    pub fn drag_over(native: Native) {
        DRAGGED.store(std::ptr::null_mut(), Ordering::Relaxed);
        if let Some(frame) = frame(native) {
            set_origin(native, frame.origin.x, frame.origin.y);
        }
    }

    fn ns_window(native: Native) -> Option<*mut AnyObject> {
        let view = native.ns_view?.as_ptr().cast::<AnyObject>();
        // SAFETY: `view` is the live content view of our own window.
        let window: *mut AnyObject = unsafe { msg_send![view, window] };
        (!window.is_null()).then_some(window)
    }

    pub fn frame(native: Native) -> Option<NSRect> {
        let window = ns_window(native)?;
        // SAFETY: reads the frame of our own window.
        Some(unsafe { msg_send![window, frame] })
    }

    /// Keep the window on screen while the app is hidden, and put it there
    /// now: one opened while the app was hidden waits for it otherwise.
    pub fn show_through_hide(native: Native) {
        if let Some(window) = ns_window(native) {
            // SAFETY: changes how our own window takes part in hiding, and
            // orders it in without making it key; on the main thread.
            unsafe {
                let _: () = msg_send![window, setCanHide: false];
                let _: () = msg_send![window, orderFrontRegardless];
            }
        }
    }

    /// The visible frame (less the menu bar and the Dock) of the screen the
    /// window is on.
    pub fn visible_frame(native: Native) -> Option<NSRect> {
        let window = ns_window(native)?;
        // SAFETY: reads the screen of our own window and that screen's frame,
        // on the main thread.
        unsafe {
            let screen: *mut AnyObject = msg_send![window, screen];
            (!screen.is_null()).then(|| msg_send![screen, visibleFrame])
        }
    }

    pub fn set_origin(native: Native, x: f64, y: f64) {
        if let Some(window) = ns_window(native) {
            // SAFETY: moves our own window, on the main thread.
            unsafe {
                let _: () = msg_send![window, setFrameOrigin: NSPoint::new(x, y)];
            }
        }
    }

    /// How much taller the window's frame is than its content, which GPUI
    /// sizes: nothing for the borderless player, a title bar's height for a
    /// titled window.
    fn frame_extra(window: *mut AnyObject, frame: NSRect) -> f64 {
        // SAFETY: asks our own window about a rectangle, on the main thread.
        let content: NSRect = unsafe { msg_send![window, contentRectForFrameRect: frame] };
        frame.size.height - content.size.height
    }

    /// See [`super::tallest_keeping_bottom`], in points.
    pub fn tallest_keeping_bottom(native: Native) -> Option<f64> {
        let window = ns_window(native)?;
        let (frame, visible) = (frame(native)?, visible_frame(native)?);
        // AppKit counts y up from the bottom: a frame's origin is its
        // bottom-left corner.
        let top = visible.origin.y + visible.size.height;
        Some(top - frame.origin.y - frame_extra(window, frame))
    }

    /// See [`super::resize_keeping_bottom`]: `height` is in points. The
    /// origin, the bottom-left corner, stays.
    pub fn resize_keeping_bottom(native: Native, height: f64) {
        let (Some(window), Some(frame)) = (ns_window(native), frame(native)) else {
            return;
        };
        let size = NSSize::new(frame.size.width, height + frame_extra(window, frame));
        // SAFETY: resizes our own window, on the main thread, outside any
        // GPUI update.
        unsafe {
            let _: () =
                msg_send![window, setFrame: NSRect::new(frame.origin, size), display: Bool::YES];
        }
    }

    /// The pointer on the screen, in AppKit's coordinates.
    pub fn pointer() -> (f64, f64) {
        // SAFETY: a class method that reads the pointer's position.
        let point: NSPoint = unsafe { msg_send![class!(NSEvent), mouseLocation] };
        (point.x, point.y)
    }

    pub fn left_button_down() -> bool {
        // SAFETY: a class method that reads which buttons are down.
        let buttons: usize = unsafe { msg_send![class!(NSEvent), pressedMouseButtons] };
        buttons & 1 != 0
    }

    /// Every screen's frame and its visible frame (less the menu bar and
    /// the Dock).
    pub fn screens() -> Vec<(NSRect, NSRect)> {
        // SAFETY: NSScreen's list and each screen's frames are read on the
        // main thread; the array outlives the loop.
        unsafe {
            let list: *mut AnyObject = msg_send![class!(NSScreen), screens];
            if list.is_null() {
                return Vec::new();
            }
            let count: usize = msg_send![list, count];
            (0..count)
                .map(|i| {
                    let screen: *mut AnyObject = msg_send![list, objectAtIndex: i];
                    let full: NSRect = msg_send![screen, frame];
                    let visible: NSRect = msg_send![screen, visibleFrame];
                    (full, visible)
                })
                .collect()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use objc2::rc::Retained;
        use objc2::runtime::ClassBuilder;
        use objc2_foundation::NSSize;

        /// The rule of a stand-in for NSWindow, which can't be made off the
        /// main thread the tests don't run on: every frame goes down to y 0.
        extern "C-unwind" fn to_the_bottom(
            _: *mut AnyObject,
            _: Sel,
            frame: NSRect,
            _: *mut AnyObject,
        ) -> NSRect {
            NSRect::new(NSPoint::new(frame.origin.x, 0.), frame.size)
        }

        #[test]
        fn only_the_dragged_window_skips_the_rule() {
            let mut rule = ClassBuilder::new(c"BitstreamTestFrameRule", class!(NSObject))
                .expect("a class of the test's own");
            let theirs: extern "C-unwind" fn(_, _, _, _) -> _ = to_the_bottom;
            // SAFETY: the function takes the receiver, the selector and the
            // method's two arguments.
            unsafe { rule.add_method(sel!(constrainFrameRect:toScreen:), theirs) };
            let rule = rule.register();
            let windows = ClassBuilder::new(c"BitstreamTestWindow", rule)
                .expect("a class of the test's own")
                .register();
            assert!(add_override(windows));

            // SAFETY: `new` on a class of plain NSObject descendants.
            let dragged: Retained<AnyObject> = unsafe { msg_send![windows, new] };
            let other: Retained<AnyObject> = unsafe { msg_send![windows, new] };
            let asked = NSRect::new(NSPoint::new(300., 1310.), NSSize::new(450., 426.));
            let placed = |window: &AnyObject| -> f64 {
                let screen: *mut AnyObject = std::ptr::null_mut();
                // SAFETY: the method the classes above define.
                let frame: NSRect =
                    unsafe { msg_send![window, constrainFrameRect: asked, toScreen: screen] };
                frame.origin.y
            };
            assert_eq!(placed(&dragged), 0., "the rule before the drag");
            DRAGGED.store(Retained::as_ptr(&dragged).cast_mut(), Ordering::Relaxed);
            assert_eq!(placed(&dragged), 1310., "where the drag puts it");
            assert_eq!(placed(&other), 0., "another window keeps the rule");
            DRAGGED.store(std::ptr::null_mut(), Ordering::Relaxed);
            assert_eq!(placed(&dragged), 0., "the rule after the drag");
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WM_MOVING, WS_OVERLAPPEDWINDOW,
    };

    /// A window of the test's own that is never shown: the system's STATIC
    /// class, without WS_VISIBLE.
    struct Hidden(HWND);

    impl Hidden {
        fn new() -> Hidden {
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: STATIC is a predefined class; every pointer argument is
            // null or the class name above, which outlives the call.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_OVERLAPPEDWINDOW,
                    100,
                    100,
                    450,
                    426,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null(), "a test window");
            Hidden(hwnd)
        }

        fn native(&self) -> Native {
            Native { hwnd: Some(self.0) }
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: the window is the test's own.
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn the_window_calls_work_on_a_window_and_do_nothing_without_one() {
        let none = Native { hwnd: None };
        let window = Hidden::new();
        for native in [none, window.native()] {
            make_square(native);
            set_always_on_top(native, true);
            set_always_on_top(native, false);
            make_card(native);
            place_card(native, 12.);
        }
        assert!(is_out_of_sight(none), "no window is out of sight");
        assert!(is_out_of_sight(window.native()), "a hidden window is");
        assert_eq!(hwnd(window.native()), Some(window.0));
        assert_eq!(hwnd(none), None);
        restore(none);
        let _ = reduce_motion();
    }

    #[test]
    fn a_dragged_window_is_snapped_and_other_messages_pass_on() {
        let window = Hidden::new();
        snap_while_dragged(Native { hwnd: None });
        snap_while_dragged(window.native());
        // A move proposed a pixel from the work area's top-left corner
        // lands on it (spec 2: within 3 px, the nearest edge wins).
        let mut proposed = RECT {
            left: 2,
            top: 1,
            right: 452,
            bottom: 427,
        };
        // SAFETY: WM_MOVING carries a pointer to the RECT, which lives
        // through the call.
        let answer = unsafe {
            SendMessageW(
                window.0,
                WM_MOVING,
                0,
                (&raw mut proposed) as windows_sys::Win32::Foundation::LPARAM,
            )
        };
        assert_eq!(answer, 1);
        assert_eq!(proposed.right - proposed.left, 450, "the size stays");
        // Any other message goes to the procedure the window had.
        // SAFETY: WM_NULL carries nothing.
        unsafe { SendMessageW(window.0, 0, 0, 0) };
    }

    #[test]
    fn typed_letters_name_their_keys() {
        use global_hotkey::hotkey::Code;
        assert_eq!(typed_key('b').map(|(code, _)| code), Some(Code::KeyB));
        assert_eq!(
            typed_key('\u{20000}'),
            None,
            "a character of two UTF-16 units"
        );
    }
}

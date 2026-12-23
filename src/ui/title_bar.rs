//! The player's own thin title strip (spec BS5): a menu, the app name,
//! Minimize and Close. The window is dragged by the strip and snaps to the
//! screen and taskbar edges (spec 2): Windows moves it through the caption
//! hit test, macOS follows the pointer itself. Along the strip's top runs the
//! window's top edge, which stretches the playlist like its bottom edge.

use super::app::{OpenSettings, Quit, ToggleAlwaysOnTop};
use super::layout::{PL_GRIP, STRIP_HEIGHT};
use super::theme::{HOVER, MUTED, STRIP, TEXT, hsla};
use super::widgets::tip;
use super::{Drag, Player};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;

#[cfg(target_os = "macos")]
const MINIMIZE_SAYS: &str = "Minimize (Cmd+M)";
#[cfg(not(target_os = "macos"))]
const MINIMIZE_SAYS: &str = "Minimize";
/// Close hides to the tray.
#[cfg(target_os = "macos")]
const CLOSE_SAYS: &str = "Close (Cmd+W)";
#[cfg(not(target_os = "macos"))]
const CLOSE_SAYS: &str = "Close (Alt+F4)";

/// Width of a strip button, and the size its 16-grid icon is drawn at.
const BUTTON_WIDTH: f32 = 32.;
const ICON_SIZE: f32 = 16.;

/// A strip button: an icon from the own set that lights the hover colour.
/// The Settings window's strip has the same Close.
pub(crate) fn strip_button(id: &'static str, icon: &'static str, scale: f32) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(BUTTON_WIDTH * scale))
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .hover(|style| style.bg(hsla(HOVER)))
        .child(
            svg()
                .path(icon)
                .size(px(ICON_SIZE * scale))
                .text_color(hsla(TEXT)),
        )
}

impl Player {
    fn strip_button(&self, id: &'static str, icon: &'static str) -> Stateful<Div> {
        strip_button(id, icon, self.scale())
    }

    /// macOS: follow the pointer from the press on the strip until the
    /// button goes up, snapping to the screen edges on the way.
    #[cfg(target_os = "macos")]
    fn drag_window(&self, window: &Window, cx: &mut Context<Self>) {
        let Some(start) = super::platform::drag_start(super::platform::native(window)) else {
            return;
        };
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(8))
                    .await;
                if !super::platform::drag_step(&start) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The title bar menu (spec 2): Always on top, Settings, Quit.
    /// A native menu, so it reaches past the small window.
    fn show_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        NativeMenu::new()
            .menu_with_check(
                "Always on top",
                self.settings.always_on_top,
                Box::new(ToggleAlwaysOnTop),
            )
            .menu("Settings...", Box::new(OpenSettings))
            .separator()
            .menu("Quit", Box::new(Quit))
            .show(point(px(0.), self.u(STRIP_HEIGHT)), window, cx);
    }

    /// The window's top edge: dragging it stretches the playlist with the
    /// window's bottom in place (spec 2). It lies over the strip's buttons and
    /// drag area and hides them from the pointer there, so a press on it
    /// never moves the window.
    fn top_edge(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("window-top-edge")
            .absolute()
            .left_0()
            .top_0()
            .w_full()
            .h(self.u(PL_GRIP))
            .occlude()
            .cursor(CursorStyle::ResizeUpDown)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let drag = Drag::TopEdge {
                        from: super::transport::screen_y(window, event.position),
                        height: this.settings.playlist_height,
                    };
                    this.begin_drag(drag, event.position, cx);
                }),
            )
    }

    pub(crate) fn title_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // Only the playlist stretches: without it the window keeps its height.
        let top_edge = self.settings.show_playlist.then(|| self.top_edge(cx));
        div()
            .id("title-strip")
            .relative()
            .w_full()
            .h(self.u(STRIP_HEIGHT))
            .flex()
            .flex_none()
            .items_center()
            .bg(hsla(STRIP))
            .child(
                self.strip_button("strip-menu", "icons/menu.svg")
                    .cursor_pointer()
                    .tooltip(tip("Menu"))
                    .on_click(cx.listener(|this, _, window, cx| this.show_menu(window, cx))),
            )
            .child(
                // The drag area: Windows moves the window through its caption
                // hit test; macOS starts the move on the first motion after
                // the press, so a click alone never moves it.
                div()
                    .id("strip-drag")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .px(self.u(6.))
                    .window_control_area(WindowControlArea::Drag)
                    .text_size(self.u(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(MUTED))
                    .child(crate::config::PRODUCT_NAME)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.strip_pressed = true),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.strip_pressed = false),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                        let pressed = event.pressed_button == Some(MouseButton::Left);
                        if pressed && this.strip_pressed {
                            #[cfg(target_os = "macos")]
                            this.drag_window(window, cx);
                            #[cfg(not(target_os = "macos"))]
                            {
                                let _ = cx;
                                window.start_window_move();
                            }
                        }
                        this.strip_pressed = false;
                    })),
            )
            .child(
                self.strip_button("strip-minimize", "icons/minimize.svg")
                    .tooltip(tip(MINIMIZE_SAYS))
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                self.strip_button("strip-close", "icons/close.svg")
                    .tooltip(tip(CLOSE_SAYS))
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .children(top_edge)
    }
}

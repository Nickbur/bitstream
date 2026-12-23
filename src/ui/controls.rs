//! The main section's controls (spec 3): the seek bar, the six transport
//! buttons, shuffle and repeat, and the EQ and PL toggles at the row's right
//! end (BS35). Square everywhere (passport, "Corner radius").

use super::layout::{self, Rect};
use super::theme::{ACCENT, BODY, HOVER, INPUT, LINE, MUTED, TEXT, hsla};
use super::widgets::tip;
use super::{Drag, Player};
use crate::audio::Status;
use crate::playlist::Repeat;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

/// Slider tracks are this tall, centred in their row; thumbs this wide.
const TRACK_HEIGHT: f32 = 6.;
const THUMB_WIDTH: f32 = 6.;
const ICON_SIZE: f32 = 16.;

/// Repeat's icon (passport, "Icons"): the loop, with a small "1" inside for
/// one track.
fn repeat_icon(repeat: Repeat) -> &'static str {
    match repeat {
        Repeat::One => "icons/repeat-one.svg",
        Repeat::Off | Repeat::All => "icons/repeat.svg",
    }
}

/// A button of the transport row at `x`.
fn row(x: f32) -> Rect {
    (x, layout::BUTTONS_Y, layout::BUTTON.0, layout::BUTTON.1)
}

/// The transport buttons, left to right (spec 3): their ids, icons, and what
/// their tooltips say (the keys of spec 7).
const BUTTONS: [(&str, &str, &str); 5] = [
    ("previous", "icons/previous.svg", "Previous (Z)"),
    ("play", "icons/play.svg", "Play (X)"),
    ("pause", "icons/pause.svg", "Pause (C)"),
    ("stop", "icons/stop.svg", "Stop (V)"),
    ("next", "icons/next.svg", "Next (B)"),
];

/// The look of the app's outlined buttons: in `line`, lit by the hover colour.
pub(super) fn outlined(button: Stateful<Div>) -> Stateful<Div> {
    button
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(hsla(LINE))
        .bg(hsla(BODY))
        .cursor_pointer()
        .hover(|style| style.bg(hsla(HOVER)))
}

/// What a slider shows: its place, the filled span as fractions of its
/// width, where the thumb sits, the fill and thumb colour (passport: `text`
/// for volume and balance, `accent` for the seek bar), and what dragging it
/// moves. An inactive slider shows its track only, takes no input and says
/// why when the pointer rests on it (`hint`, unslop 5.8).
struct Slider {
    id: &'static str,
    rect: Rect,
    fill: (f32, f32),
    thumb: f32,
    color: u32,
    drag: Drag,
    hint: Option<&'static str>,
}

impl Player {
    /// A box placed at `rect` of its section.
    pub(crate) fn place(&self, rect: Rect) -> Div {
        div()
            .absolute()
            .left(self.u(rect.0))
            .top(self.u(rect.1))
            .w(self.u(rect.2))
            .h(self.u(rect.3))
    }

    /// A slider: an outlined track with a fill and a square thumb.
    fn slider(&self, slider: Slider, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Slider {
            id,
            rect,
            fill,
            thumb,
            color,
            drag,
            hint,
        } = slider;
        let active = hint.is_none();
        let width = rect.2;
        let track_top = (rect.3 - TRACK_HEIGHT) / 2.;
        let thumb_x = (thumb * (width - THUMB_WIDTH)).clamp(0., width - THUMB_WIDTH);
        let track = div()
            .absolute()
            .left(px(0.))
            .top(self.u(track_top))
            .w(self.u(width))
            .h(self.u(TRACK_HEIGHT))
            .border_1()
            .border_color(hsla(if active { INPUT } else { LINE }));
        let slider = self.place(rect).id(id).child(track);
        if let Some(hint) = hint {
            return slider.tooltip(move |window, cx| Tooltip::new(hint).build(window, cx));
        }
        slider
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.begin_drag(drag, event.position, cx);
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(self.u(fill.0 * width))
                    .top(self.u(track_top))
                    .w(self.u(((fill.1 - fill.0) * width).max(0.)))
                    .h(self.u(TRACK_HEIGHT))
                    .bg(hsla(color)),
            )
            .child(
                div()
                    .absolute()
                    .left(self.u(thumb_x))
                    .top(px(0.))
                    .w(self.u(THUMB_WIDTH))
                    .h(self.u(rect.3))
                    .bg(hsla(color)),
            )
    }

    /// A square button at `rect` of its section.
    pub(crate) fn button(&self, id: &'static str, rect: Rect) -> Stateful<Div> {
        outlined(self.place(rect).id(id))
    }

    fn icon_button(
        &self,
        id: &'static str,
        icon: &'static str,
        x: f32,
        active: bool,
    ) -> Stateful<Div> {
        self.button(id, row(x)).child(
            svg()
                .path(icon)
                .size(self.u(ICON_SIZE))
                .text_color(hsla(if active { ACCENT } else { TEXT })),
        )
    }

    /// A text toggle: muted when off, amber when on (passport, "Palette").
    pub(crate) fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        rect: Rect,
        on: bool,
    ) -> Stateful<Div> {
        self.button(id, rect)
            .text_size(self.u(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(hsla(if on { ACCENT } else { MUTED }))
            .child(label)
    }

    /// The main section: the two glasses, volume and balance, the seek bar
    /// and the transport row, which EQ and PL close at its right end (spec
    /// 3, BS35).
    pub(crate) fn main_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let status = self.engine.status();
        let seek_hint = self.seek_hint();
        let seek_fraction = match (self.drag, self.current_duration()) {
            (Some(Drag::Seek(fraction)), _) => fraction,
            (_, Some(total)) if seek_hint.is_none() => {
                (self.position() / total).clamp(0., 1.) as f32
            }
            _ => 0.,
        };

        let mut buttons = Vec::new();
        for (i, (id, icon, says)) in BUTTONS.iter().enumerate() {
            let x = layout::PREVIOUS_X + i as f32 * (layout::BUTTON.0 + 2.);
            let active = match *id {
                "play" => status == Status::Playing,
                "pause" => status == Status::Paused,
                _ => false,
            };
            let button = self
                .icon_button(id, icon, x, active)
                .tooltip(tip(*says))
                .on_click(cx.listener(move |this, _, window, cx| match i {
                    0 => this.previous(cx),
                    1 => this.play_here(window, cx),
                    2 => this.pause(cx),
                    3 => this.stop(cx),
                    _ => this.next(cx),
                }));
            buttons.push(button);
        }

        let (shuffle, repeat) = (self.settings.shuffle, self.settings.repeat);
        div()
            .relative()
            .w_full()
            .h(self.u(layout::MAIN_HEIGHT))
            .flex_none()
            .child(self.volume_wedge(cx))
            .child(self.balance_scale(cx))
            .child(self.slider(
                Slider {
                    id: "seek",
                    rect: layout::SEEK,
                    fill: (0., seek_fraction),
                    thumb: seek_fraction,
                    color: ACCENT,
                    drag: Drag::Seek(seek_fraction),
                    hint: seek_hint,
                },
                cx,
            ))
            .children(buttons)
            .child(
                self.icon_button("open", "icons/open.svg", layout::OPEN_X, false)
                    .tooltip(tip("Open files (L)"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_files(window, cx))),
            )
            .child(
                self.icon_button("shuffle", "icons/shuffle.svg", layout::SHUFFLE_X, shuffle)
                    .tooltip(tip("Shuffle (S)"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
            )
            .child(
                self.icon_button(
                    "repeat",
                    repeat_icon(repeat),
                    layout::REPEAT_X,
                    repeat != Repeat::Off,
                )
                .tooltip(tip(format!("{} (R)", repeat.label())))
                .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat(cx))),
            )
            .child(
                self.toggle(
                    "eq",
                    "EQ",
                    row(layout::EQ_TOGGLE_X),
                    self.settings.show_equalizer,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_section(true, window, cx))),
            )
            .child(
                self.toggle(
                    "pl",
                    "PL",
                    row(layout::PL_TOGGLE_X),
                    self.settings.show_playlist,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.toggle_section(false, window, cx)),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{Repeat, repeat_icon};
    use crate::assets::Assets;
    use gpui_kit::AssetSource as _;

    #[test]
    fn repeat_one_shows_the_loop_with_a_one_and_every_icon_is_there() {
        assert_eq!(repeat_icon(Repeat::One), "icons/repeat-one.svg");
        assert_eq!(repeat_icon(Repeat::All), "icons/repeat.svg");
        assert_eq!(repeat_icon(Repeat::Off), "icons/repeat.svg");
        for icon in [
            "icons/shuffle.svg",
            "icons/repeat.svg",
            "icons/repeat-one.svg",
        ] {
            let svg = Assets.load(icon).unwrap().unwrap();
            assert!(
                std::str::from_utf8(&svg)
                    .unwrap()
                    .contains("stroke-width=\"1.5\"")
            );
        }
    }
}

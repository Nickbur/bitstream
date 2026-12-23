//! The equalizer section (spec 5): On and AUTO, the curve graph on its glass,
//! the presets menu (a native menu, BS23), the preamp and the ten band
//! sliders, -12 to +12 dB, a double click putting one back to 0. The engine
//! hears every change (`audio::equalizer` shapes the sound).

use super::layout::{
    EQ_AUTO, EQ_BAND_STEP, EQ_BAND_X, EQ_GRAPH, EQ_LABEL_HEIGHT, EQ_LABEL_TOP, EQ_ON, EQ_PREAMP_X,
    EQ_PRESETS, EQ_SCALE, EQ_SLIDER_HEIGHT, EQ_SLIDER_TOP, EQ_SLIDER_WIDTH, EQUALIZER_HEIGHT, Rect,
    SECTIONS_TOP,
};
use super::theme::{ACCENT, DISPLAY, INPUT, LINE, MUTED, SEGMENT_OFF, TEXT, hsla};
use super::transport::{EQ_THUMB, READOUT_LINGER};
use super::{Bar, Drag, Player};
use crate::eq::{self, BANDS, BUILT_IN, Equalizer, Slider};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;
use std::time::Instant;

/// A slider's track is this wide, centred under its thumb.
const TRACK_WIDTH: f32 = 6.;
/// The graph draws a dot every this many design units, this big, inside
/// this margin.
const DOT_STEP: f32 = 3.;
const DOT: f32 = 2.;
const GRAPH_MARGIN: f32 = 4.;

/// A command of the presets menu.
#[derive(Clone, Debug, PartialEq)]
pub enum PresetCommand {
    Load(String),
    Save,
    Rename(String),
    Delete(String),
    Reset,
}

/// Run a presets menu command.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = bitstream, no_json)]
pub struct PresetAction(pub PresetCommand);

/// What the title shows while a slider moves: "170 Hz +4.5 dB",
/// "Preamp -3.0 dB".
pub fn readout(slider: Slider, db: f32) -> String {
    let name = match slider {
        Slider::Preamp => "Preamp".to_string(),
        Slider::Band(band) => crate::format::band_hz(BANDS[band.min(BANDS.len() - 1)]),
    };
    format!("{name} {}", crate::format::decibels(db))
}

/// A band's label under its slider: "60", "1K", "16K".
pub fn band_label(hz: f32) -> String {
    if hz >= 1000. {
        format!("{}K", hz / 1000.)
    } else {
        format!("{hz}")
    }
}

/// A name the user typed, as a native menu is given it: Windows reads one "&"
/// as the mark of an access key, and two as the character.
fn menu_text(name: &str, windows: bool) -> String {
    if windows {
        name.replace('&', "&&")
    } else {
        name.to_string()
    }
}

fn preset_item(menu: NativeMenu, name: &str, active: bool, command: PresetCommand) -> NativeMenu {
    let label = menu_text(name, cfg!(windows));
    menu.menu_with_check(label, active, Box::new(PresetAction(command)))
}

/// The presets menu: the built-in presets, the own ones, saving, renaming,
/// deleting and the reset. The loaded preset carries a check mark.
pub fn presets_menu(eq: &Equalizer) -> NativeMenu {
    let active = eq.active.as_deref();
    let mut menu = NativeMenu::new();
    for (name, _) in BUILT_IN {
        menu = preset_item(
            menu,
            name,
            active == Some(name),
            PresetCommand::Load(name.into()),
        );
    }
    if !eq.presets.is_empty() {
        menu = menu.separator();
        for preset in &eq.presets {
            let load = PresetCommand::Load(preset.name.clone());
            menu = preset_item(
                menu,
                &preset.name,
                active == Some(preset.name.as_str()),
                load,
            );
        }
    }
    menu = menu.separator().menu(
        "Save preset...",
        Box::new(PresetAction(PresetCommand::Save)),
    );
    if eq.presets.is_empty() {
        // Shown greyed, so the commands are known before an own preset exists.
        let unused = || Box::new(PresetAction(PresetCommand::Save));
        menu = menu
            .menu_with_disabled("Rename", true, unused())
            .menu_with_disabled("Delete", true, unused());
    } else {
        let (mut rename, mut delete) = (NativeMenu::new(), NativeMenu::new());
        for preset in &eq.presets {
            let name = preset.name.clone();
            let label = menu_text(&name, cfg!(windows));
            rename = rename.menu(
                label.clone(),
                Box::new(PresetAction(PresetCommand::Rename(name.clone()))),
            );
            delete = delete.menu(label, Box::new(PresetAction(PresetCommand::Delete(name))));
        }
        menu = menu.submenu("Rename", rename).submenu("Delete", delete);
    }
    menu.separator().menu(
        "Reset to zero",
        Box::new(PresetAction(PresetCommand::Reset)),
    )
}

impl Player {
    /// The equalizer section, under the main section. Over the playlist
    /// (spec 2, BS35) the playlist's top line is its own, so it draws none
    /// (`top_line` false).
    pub(crate) fn equalizer_section(
        &mut self,
        top_line: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let naming = matches!(self.bar, Some(Bar::PresetName(_)));
        let menu_at = point(
            self.u(EQ_PRESETS.0),
            self.u(SECTIONS_TOP + EQ_PRESETS.1 + EQ_PRESETS.3),
        );
        let section = div()
            .id("equalizer")
            .relative()
            .w_full()
            .h(self.u(EQUALIZER_HEIGHT))
            .flex_none();
        let mut section = if top_line {
            section.border_t_1().border_color(hsla(LINE))
        } else {
            section
        };
        section = section
            .child(
                self.toggle("eq-on", "On", EQ_ON, self.eq.on)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.eq.on = !this.eq.on;
                        this.save_equalizer();
                        cx.notify();
                    })),
            )
            .child(
                self.toggle("eq-auto", "Auto", EQ_AUTO, self.eq.auto)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.eq.auto = !this.eq.auto;
                        this.save_equalizer();
                        cx.notify();
                    })),
            )
            .child(
                self.button("eq-presets", EQ_PRESETS)
                    .text_size(self.u(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(TEXT))
                    .child("Presets")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        presets_menu(&this.eq).show(menu_at, window, cx);
                    })),
            )
            .child(self.db_scale());
        section = if naming {
            section.child(self.typing_row(EQ_GRAPH))
        } else {
            section.child(self.eq_graph())
        };
        section = section
            .child(self.eq_slider("eq-preamp", Slider::Preamp, EQ_PREAMP_X, cx))
            .child(self.eq_label("Preamp", EQ_PREAMP_X));
        for (band, &hz) in BANDS.iter().enumerate() {
            let x = EQ_BAND_X + band as f32 * EQ_BAND_STEP;
            section = section
                .child(self.eq_slider(("eq-band", band), Slider::Band(band), x, cx))
                .child(self.eq_label(&band_label(hz), x));
        }
        section
    }

    /// A vertical slider at `x`: an outlined track, the fill from 0 dB to
    /// the value, a square thumb (passport: `text`, as volume and balance).
    fn eq_slider(
        &self,
        id: impl Into<ElementId>,
        slider: Slider,
        x: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let db = self.eq.curve.get(slider);
        let travel = EQ_SLIDER_HEIGHT - EQ_THUMB;
        let thumb = eq::fraction_of(db) * travel;
        let zero = eq::fraction_of(0.) * travel;
        let (fill_top, fill_bottom) = (thumb.min(zero), thumb.max(zero) + EQ_THUMB);
        let track_left = (EQ_SLIDER_WIDTH - TRACK_WIDTH) / 2.;
        self.place((x, EQ_SLIDER_TOP, EQ_SLIDER_WIDTH, EQ_SLIDER_HEIGHT))
            .id(id)
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .left(self.u(track_left))
                    .top(px(0.))
                    .w(self.u(TRACK_WIDTH))
                    .h_full()
                    .border_1()
                    .border_color(hsla(INPUT)),
            )
            .child(
                div()
                    .absolute()
                    .left(self.u(track_left))
                    .top(self.u(fill_top))
                    .w(self.u(TRACK_WIDTH))
                    .h(self.u(fill_bottom - fill_top))
                    .bg(hsla(TEXT)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(self.u(thumb))
                    .w_full()
                    .h(self.u(EQ_THUMB))
                    .bg(hsla(TEXT)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.begin_drag(Drag::Equalizer(slider), event.position, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    this.eq.set_slider(slider, 0.);
                    this.readout = Some((readout(slider, 0.), Instant::now() + READOUT_LINGER));
                    this.save_equalizer();
                    cx.notify();
                }
            }))
    }

    /// A label under the slider at `x`.
    fn eq_label(&self, text: &str, x: f32) -> impl IntoElement + use<> {
        let width = EQ_BAND_STEP + 8.;
        let left = x + EQ_SLIDER_WIDTH / 2. - width / 2.;
        self.place((left, EQ_LABEL_TOP, width, EQ_LABEL_HEIGHT))
            .flex()
            .justify_center()
            .items_center()
            .text_size(self.u(9.))
            .text_color(hsla(MUTED))
            .child(text.to_string())
    }

    /// The dB marks between the preamp and the bands: top, 0 and bottom.
    fn db_scale(&self) -> impl IntoElement + use<> {
        let mark = |text: &'static str| {
            div()
                .h(self.u(EQ_THUMB + 4.))
                .flex()
                .items_center()
                .justify_end()
                .child(text)
        };
        self.place(EQ_SCALE)
            .flex()
            .flex_col()
            .justify_between()
            .text_size(self.u(9.))
            .text_color(hsla(MUTED))
            .child(mark("+12 dB"))
            .child(mark("0 dB"))
            .child(mark("-12 dB"))
    }

    /// The curve (spec 5) as dots on the display glass: lit in `accent`
    /// while the equalizer is on, `muted` while it is off; the 0 dB line in
    /// unlit segments.
    fn eq_graph(&self) -> impl IntoElement + use<> {
        let (_, _, w, h) = EQ_GRAPH;
        let count = ((w - 2. * GRAPH_MARGIN - DOT) / DOT_STEP) as usize + 1;
        let values = eq::graph(&self.eq.curve, count);
        let middle = h / 2. - DOT / 2.;
        let reach = h / 2. - GRAPH_MARGIN / 2. - DOT / 2.;
        let lit = hsla(if self.eq.on { ACCENT } else { MUTED });
        let off = hsla(SEGMENT_OFF);
        let mut dots: Vec<(Bounds<Pixels>, Hsla)> = Vec::with_capacity(count * 2);
        for (i, db) in values.iter().enumerate() {
            let x = GRAPH_MARGIN + i as f32 * DOT_STEP;
            let y = middle - db / eq::MAX_DB * reach;
            let at =
                |y: f32| Bounds::new(point(self.u(x), self.u(y)), size(self.u(DOT), self.u(DOT)));
            dots.push((at(middle), off));
            dots.push((at(y), lit));
        }
        self.glass(EQ_GRAPH).child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    for (dot, color) in &dots {
                        let at = Bounds::new(bounds.origin + dot.origin, dot.size);
                        window.paint_quad(fill(at, *color));
                    }
                },
            )
            .size_full(),
        )
    }

    /// A piece of display glass at `rect` of its section.
    fn glass(&self, rect: Rect) -> Div {
        self.place(rect)
            .bg(hsla(DISPLAY))
            .border_1()
            .border_color(hsla(LINE))
    }

    /// The current track's key, for AUTO.
    fn track_key(&self) -> Option<String> {
        self.track.as_ref().map(super::Track::key)
    }

    /// Run a presets menu command.
    pub(crate) fn preset_command(
        &mut self,
        command: PresetCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.track_key();
        match command {
            PresetCommand::Load(name) => {
                self.eq.apply_preset(&name, key.as_deref());
                self.save_equalizer();
            }
            PresetCommand::Save => self.open_bar(Bar::PresetName(None), window, cx),
            PresetCommand::Rename(name) => self.open_bar(Bar::PresetName(Some(name)), window, cx),
            PresetCommand::Delete(name) => {
                self.eq.delete_preset(&name);
                self.save_equalizer();
            }
            PresetCommand::Reset => {
                self.eq.reset(key.as_deref());
                self.save_equalizer();
            }
        }
        cx.notify();
    }

    /// Enter in the preset name row: save or rename. A name that can't be
    /// used says why in the title and the row stays open.
    pub(crate) fn name_entered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name_input.read(cx).value().to_string();
        let result = match &self.bar {
            Some(Bar::PresetName(Some(old))) => {
                let old = old.clone();
                self.eq.rename_preset(&old, &typed)
            }
            _ => self.eq.save_preset(&typed).map(|()| {
                // A preset saved while a track plays is chosen for it too.
                let name = typed.trim().to_string();
                let key = self.track_key();
                self.eq.apply_preset(&name, key.as_deref());
            }),
        };
        match result {
            Ok(()) => {
                self.save_equalizer();
                self.close_bar(window, cx);
            }
            Err(error) => {
                self.show_refusal(error.reason().to_string());
                cx.notify();
            }
        }
    }

    /// Write the equalizer after a change. A failure is logged: the player
    /// keeps working with what it has.
    pub(crate) fn save_equalizer(&self) {
        if let Err(e) = self.eq.save(&self.eq_path) {
            log::warn!("cannot save the equalizer: {e:#}");
        }
    }

    /// Tell the engine the switch and the curve when they changed: a slider
    /// being dragged, a preset, AUTO at a track change, On (spec 5). Called
    /// on every redraw and tick, so no control can miss it.
    pub(crate) fn send_equalizer(&mut self) {
        let now = (self.eq.on, self.eq.curve);
        if self.eq_sent != Some(now) {
            self.engine.set_equalizer(now.0, &now.1);
            self.eq_sent = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{band_label, menu_text, presets_menu, readout};
    use crate::eq::{BANDS, Equalizer, Slider};

    #[test]
    fn readouts_name_the_slider_and_its_value() {
        assert_eq!(readout(Slider::Preamp, -3.), "Preamp -3.0 dB");
        assert_eq!(readout(Slider::Band(1), 4.5), "170 Hz +4.5 dB");
        assert_eq!(readout(Slider::Band(9), 0.), "16 kHz 0.0 dB");
    }

    #[test]
    fn an_ampersand_in_a_name_reaches_a_windows_menu_as_typed() {
        assert_eq!(menu_text("R&B & Soul", true), "R&&B && Soul");
        assert_eq!(menu_text("R&B & Soul", false), "R&B & Soul");
        assert_eq!(menu_text("Night", true), "Night");
    }

    #[test]
    fn band_labels_are_short() {
        let labels: Vec<String> = BANDS.iter().map(|&hz| band_label(hz)).collect();
        assert_eq!(
            labels,
            [
                "60", "170", "310", "600", "1K", "3K", "6K", "12K", "14K", "16K"
            ]
        );
    }

    #[test]
    fn the_presets_menu_has_items_with_or_without_own_presets() {
        let mut eq = Equalizer::default();
        assert!(!presets_menu(&eq).is_empty());
        eq.save_preset("Late night").unwrap();
        assert!(!presets_menu(&eq).is_empty());
    }
}

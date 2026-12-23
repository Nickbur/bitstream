//! The display glass (passport, "Source"): the seven-segment clock, the
//! spectrum and the oscilloscope built from segments, the scrolling title and
//! the stream info. Lit segments glow lightly (passport, "Glow"); unlit ones
//! stay faintly visible, like on a real fluorescent display.
//!
//! What to light is worked out in `render`, as a list of segments; the
//! canvases only paint that list where layout put them.

use super::layout::{self, ROW_PITCH, SEGMENT_HEIGHT, THICK, THIN, VIS};
use super::picture::TitleCover;
use super::sevenseg::{self, Cell};
use super::theme::{ACCENT, DANGER, LEVEL_HIGH, LEVEL_TOP, MUTED, SEGMENT_OFF, TEXT, hsla};
use super::transport::READOUT_LINGER;
use super::widgets::{probe, tip};
use super::{Player, vis_menu};
use crate::audio::Status;
use crate::vis::{self, Bands, Mode, ScopeStyle, Style, Zone};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::{Duration, Instant};

/// The scrolling title's speed and the gap before it comes round again, in
/// design units.
pub(crate) const SCROLL_SPEED: f32 = 28.;
pub(crate) const SCROLL_GAP: f32 = 48.;
/// The glow around a lit segment: its own colour, this strong, this soft.
const GLOW_OPACITY: f32 = 0.45;
pub(crate) const GLOW_BLUR: f32 = 3.;
/// How long a notice holds the title: long enough for a line of a hundred
/// characters to scroll past once.
pub(crate) const NOTICE_FOR: Duration = Duration::from_secs(15);
/// How long a notice or a refusal of typed text holds still before it
/// scrolls, so its start can be read (spec 3, BS31).
const TITLE_HOLD: Duration = Duration::from_millis(1500);

/// A line that holds the title for a while, ahead of the track: a slider's
/// readout (while the slider moves, then until it runs out), else a refusal
/// of typed text, else a notice, each until it runs out; with its colour.
fn passing_line(
    now: Instant,
    readout: Option<&(String, Instant)>,
    dragging: bool,
    refusal: Option<&(String, Instant, Duration)>,
    notice: Option<&(String, Instant)>,
) -> Option<(String, u32)> {
    if let Some((line, until)) = readout
        && (dragging || now < *until)
    {
        return Some((line.clone(), ACCENT));
    }
    if let Some((line, since, stays)) = refusal
        && now < *since + *stays
    {
        return Some((line.clone(), ACCENT));
    }
    notice
        .filter(|(_, until)| now < *until)
        .map(|(line, _)| (line.clone(), DANGER))
}

/// How far the title moves in `dt` seconds at `speed`: not at all while a
/// notice or a refusal holds still.
fn title_step(now: Instant, hold: Option<Instant>, dt: f32, speed: f32) -> f32 {
    if hold.is_some_and(|until| now < until) {
        0.
    } else {
        speed * dt
    }
}

/// How long a refusal of typed text stays (spec 3, BS31): one that fits as
/// long as a readout twice over; one that scrolls until, after the hold, its
/// whole text has moved past the box's left edge once. Widths and speed in
/// the same units.
fn refusal_time(line_width: f32, box_width: f32, speed: f32) -> Duration {
    let least = READOUT_LINGER * 2;
    if line_width <= box_width || speed <= 0. {
        return least;
    }
    (TITLE_HOLD + Duration::from_secs_f32(line_width / speed)).max(least)
}

/// One segment to paint, relative to its canvas, and whether it is lit.
#[derive(Clone, Copy)]
pub(crate) struct Segment {
    pub bounds: Bounds<Pixels>,
    pub color: Hsla,
    pub lit: bool,
}

/// Paint the light glow around lit shapes (passport, "Glow"): each in its
/// own colour, soft and faint.
pub(crate) fn paint_glow(
    origin: Point<Pixels>,
    lit: impl Iterator<Item = (Bounds<Pixels>, Hsla)>,
    blur: Pixels,
    window: &mut Window,
) {
    for (bounds, color) in lit {
        let shadow = BoxShadow {
            color: color.opacity(GLOW_OPACITY),
            offset: point(px(0.), px(0.)),
            blur_radius: blur,
            spread_radius: px(0.),
            inset: false,
        };
        let bounds = Bounds::new(origin + bounds.origin, bounds.size);
        window.paint_drop_shadows(bounds, Corners::default(), &[shadow]);
    }
}

/// Paint segments: the glow of the lit ones first, then every segment on
/// top, so a glow never covers a neighbour.
pub(crate) fn paint_segments(
    origin: Point<Pixels>,
    segments: &[Segment],
    blur: Pixels,
    window: &mut Window,
) {
    let lit = segments
        .iter()
        .filter(|s| s.lit)
        .map(|s| (s.bounds, s.color));
    paint_glow(origin, lit, blur, window);
    for segment in segments {
        let bounds = Bounds::new(origin + segment.bounds.origin, segment.bounds.size);
        window.paint_quad(fill(bounds, segment.color));
    }
}

/// A canvas that paints `segments`, `width` by `height` at the given place.
fn segment_canvas(segments: Vec<Segment>, blur: Pixels) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_segments(bounds.origin, &segments, blur, window),
    )
}

pub(crate) fn zone_color(zone: Zone) -> u32 {
    match zone {
        Zone::Normal => ACCENT,
        Zone::Loud => LEVEL_HIGH,
        Zone::Peak => LEVEL_TOP,
    }
}

/// The playing track's cover in the title glass (BS53): its place and side
/// in design units, how far it moves the title and the info, and the side of
/// the preview shown when the pointer rests on it.
const COVER_AT: (f32, f32) = (4., 3.);
const COVER_SIDE: f32 = 44.;
const COVER_SHIFT: f32 = 46.;
const PREVIEW_SIDE: f32 = 250.;
/// The stream info's text, and the smaller one it takes when the items don't
/// fit: beside a cover, a CD's FLAC doesn't at the first.
const INFO_TEXT: (f32, f32) = (11., 10.);
/// The space between the items: the usual one, and the least when they need
/// the room.
const INFO_GAP: (f32, f32) = (12., 4.);
/// Less room than this shows nothing of a cut item, not even its "...".
const INFO_LEAST: f32 = 12.;
/// The room left under the preview, so it never touches the window's edge.
const PREVIEW_MARGIN: f32 = 4.;

/// The preview's side in a window `window_height` tall, in design units: 250,
/// or what there is room for under the cover (with the playlist and the
/// equalizer hidden), so the window's edge never cuts it.
fn preview_side(window_height: f32) -> f32 {
    let top = layout::STRIP_HEIGHT + layout::RIGHT_GLASS.1 + COVER_AT.1 + COVER_SIDE + 4.;
    // The panel's border takes 2 units beside the picture.
    (window_height - top - 2. - PREVIEW_MARGIN).min(PREVIEW_SIDE)
}

/// How far the title and the info start from the glass's left: past the
/// cover when there is one.
pub(crate) fn cover_shift(has_cover: bool) -> f32 {
    if has_cover { COVER_SHIFT } else { 0. }
}

/// How the stream info's items share `room`: the gap between them, and the
/// first that doesn't fit whole, with the room left for it. It is cut with
/// "..." and ends the row, which never wraps or runs past the glass.
fn info_fit(widths: &[f32], room: f32) -> (f32, Option<(usize, f32)>) {
    let between = widths.len().saturating_sub(1).max(1) as f32;
    let gap = ((room - widths.iter().sum::<f32>()) / between).clamp(INFO_GAP.1, INFO_GAP.0);
    let mut used = 0.;
    for (i, width) in widths.iter().enumerate() {
        let start = if i == 0 { 0. } else { used + gap };
        // The gap is worked out from the same widths: rounding is no cut.
        if start + width > room + 0.01 {
            return (gap, Some((i, (room - start).max(0.))));
        }
        used = start + width;
    }
    (gap, None)
}

/// How often the live bitrate is read: Winamp's once a second.
const LIVE_BITRATE_EVERY: Duration = Duration::from_secs(1);

impl Player {
    /// The cover preview's side in the window as it is now, in design units.
    pub(crate) fn cover_preview_side(&self) -> f32 {
        preview_side(f32::from(self.window_size().height) / self.scale())
    }

    /// The cover the glass shows: the playing track's, decoded once. A track
    /// that changed starts reading its cover off the window's thread; until it
    /// is there, and for a track with none or a station, the glass has none.
    fn title_cover_for_glass(&mut self, cx: &mut Context<Self>) -> Option<TitleCover> {
        let file = self
            .track
            .as_ref()
            .and_then(|track| Some((track.id, track.location.file()?.to_path_buf())));
        let Some((id, file)) = file else {
            // Nothing to show again: the last cover's memory goes.
            self.title_cover = None;
            return None;
        };
        if let Some((cached, cover)) = &self.title_cover
            && *cached == id
        {
            return cover.clone();
        }
        if self.title_cover_loading != Some(id) {
            self.title_cover_loading = Some(id);
            cx.spawn(async move |this: WeakEntity<Player>, cx: &mut AsyncApp| {
                let cover = cx
                    .background_spawn(async move {
                        crate::media::cover(&file).and_then(|bytes| TitleCover::decode(&bytes))
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.title_cover_loading = None;
                    this.title_cover = Some((id, cover));
                    this.right_view.update(cx, |_, cx| cx.notify());
                });
            })
            .detach();
        }
        None
    }

    /// The window's name for the taskbar and Alt+Tab follows the track
    /// (BS54): set when it changes, not every frame.
    pub(crate) fn sync_window_title(&mut self, cx: &mut Context<Self>) {
        let state = match self.engine.status() {
            Status::Playing => "",
            Status::Paused => " [Paused]",
            Status::Stopped => " [Stopped]",
        };
        let name = self.playing_name();
        let number = self
            .track
            .as_ref()
            .and_then(|track| self.playlist.index_of(track.id))
            .map(|index| index + 1);
        let title = crate::format::window_title(
            crate::config::PRODUCT_NAME,
            name.as_deref().map(|name| (number, name)),
            state,
        );
        if title == self.window_title {
            return;
        }
        self.window_title = title.clone();
        if let Some(handle) = self.window_handle {
            let _ = handle.update(cx, |_, window, _| window.set_window_title(&title));
        }
    }

    /// The live bitrate of track `id`, once one was read for it; until then
    /// the stream info shows the file's average.
    pub(crate) fn live_kbps_of(&self, id: u64) -> Option<u32> {
        self.live_kbps
            .filter(|&(track, _)| track == id)
            .map(|(_, kbps)| kbps)
    }

    /// Read the bitrate of the second heard now while a track plays: about
    /// once a second, at once for a new track. Paused or stopped, the last
    /// value stays. True when the number changed.
    pub(crate) fn read_live_bitrate(&mut self) -> bool {
        let Some(id) = self.track.as_ref().map(|track| track.id) else {
            return false;
        };
        if self.engine.status() != Status::Playing {
            return false;
        }
        let due = self
            .live_read
            .is_none_or(|read| read.elapsed() >= LIVE_BITRATE_EVERY)
            || self.live_kbps.is_some_and(|(track, _)| track != id);
        if !due {
            return false;
        }
        self.live_read = Some(Instant::now());
        let Some(kbps) = self.engine.live_kbps() else {
            return false;
        };
        let changed = self.live_kbps != Some((id, kbps));
        self.live_kbps = Some((id, kbps));
        changed
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(self.u(x), self.u(y)), size(self.u(w), self.u(h)))
    }

    /// Whether the clock and the play state icon are dark: no track, or one
    /// that can't play (spec 3).
    pub(crate) fn clock_dark(&self) -> bool {
        self.track.is_none() || self.error.is_some()
    }

    /// The clock's text and whether its segments are lit: dark with no
    /// track or one that can't play, blinking while paused (unless motion is
    /// reduced).
    fn clock_state(&self) -> (String, bool) {
        if self.clock_dark() {
            return (" 00:00".into(), false);
        }
        let status = self.engine.status();
        let position = if status == Status::Stopped {
            0.
        } else {
            self.position()
        };
        let text = crate::format::clock(
            position,
            self.current_duration(),
            self.settings.time_remaining,
        );
        let blink_off = status == Status::Paused
            && !self.reduce_motion
            && (Instant::now().duration_since(self.epoch).as_millis() / 500) % 2 == 1;
        (text, !blink_off)
    }

    fn clock_segments(&self, text: &str, lit: bool) -> Vec<Segment> {
        let mut segments = Vec::new();
        let on = hsla(ACCENT);
        let off = hsla(SEGMENT_OFF);
        for (x, cell) in sevenseg::layout(text) {
            match cell {
                Cell::Colon => {
                    for (cx, cy, side) in sevenseg::COLON {
                        segments.push(Segment {
                            bounds: self.rect(x + cx, cy, side, side),
                            color: if lit { on } else { off },
                            lit,
                        });
                    }
                }
                Cell::Sign { lit: minus } => {
                    let (sx, sy, sw, sh) = sevenseg::SEGMENTS[6];
                    let lit = lit && minus;
                    segments.push(Segment {
                        bounds: self.rect(x + sx, sy, sw, sh),
                        color: if lit { on } else { off },
                        lit,
                    });
                }
                Cell::Digit { lit: bits } => {
                    for (i, (sx, sy, sw, sh)) in sevenseg::SEGMENTS.iter().enumerate() {
                        let lit = lit && bits & (1 << i) != 0;
                        segments.push(Segment {
                            bounds: self.rect(x + sx, *sy, *sw, *sh),
                            color: if lit { on } else { off },
                            lit,
                        });
                    }
                }
            }
        }
        segments
    }

    /// Bands and their geometry for the chosen width: x step and bar width.
    fn band_geometry(bands: Bands) -> (usize, f32, f32) {
        let (bar, gap) = match bands {
            Bands::Thick => THICK,
            Bands::Thin => THIN,
        };
        let count = ((VIS.2 + gap) / (bar + gap)) as usize;
        (count, bar + gap, bar)
    }

    /// The segment of `row` (0 at the bottom) in column `x`.
    fn vis_segment(&self, x: f32, width: f32, row: usize, color: Option<u32>) -> Segment {
        let y = VIS.3 - (row as f32 + 1.) * ROW_PITCH + (ROW_PITCH - SEGMENT_HEIGHT);
        Segment {
            bounds: self.rect(x, y, width, SEGMENT_HEIGHT),
            color: hsla(color.unwrap_or(SEGMENT_OFF)),
            lit: color.is_some(),
        }
    }

    /// Move the title on by the time since its last frame.
    pub(crate) fn advance_title(&mut self) {
        let now = Instant::now();
        let dt = self
            .last_title_frame
            .map_or(0., |last| now.duration_since(last).as_secs_f32().min(0.1));
        self.last_title_frame = Some(now);
        self.title_offset += title_step(now, self.title_hold, dt, SCROLL_SPEED);
    }

    /// Move the bars on by the time since the last frame, and read the
    /// signal. Called once per frame of the visualization.
    pub(crate) fn advance_vis(&mut self) {
        let now = Instant::now();
        let dt = self
            .last_frame
            .map_or(0., |last| now.duration_since(last).as_secs_f32().min(0.1));
        self.last_frame = Some(now);

        let settings = self.settings.vis;
        if settings.mode == Mode::Off {
            self.bars.clear();
            return;
        }
        // Once nothing plays, the tap can still hold the last of the sound (a
        // hidden window asks for no silence), and the bars would stand
        // mid-height for good, drawn every frame: silence lets them fall.
        if self.engine.status() == Status::Playing {
            self.engine.latest_samples(&mut self.samples);
        } else {
            self.samples.fill(0.);
        }
        if settings.mode == Mode::Spectrum {
            let rate = self.engine.output_rate();
            let (count, _, _) = Self::band_geometry(settings.bands);
            let levels = if rate > 0 {
                self.analyzer.levels(&self.samples, rate, count)
            } else {
                vec![0.; count]
            };
            self.bars
                .update(&levels, dt, settings.bar_falloff, settings.peak_falloff);
        }
    }

    /// Whether the visualization moves by itself right now: the music, bars
    /// still falling, a wave dying away. With it off nothing does.
    pub(crate) fn vis_moving(&self) -> bool {
        match self.settings.vis.mode {
            Mode::Off => false,
            Mode::Spectrum => self.engine.status() == Status::Playing || !self.bars.at_rest(),
            Mode::Scope => {
                self.engine.status() == Status::Playing || self.samples.iter().any(|&s| s != 0.)
            }
        }
    }

    /// Whether the clock or the play state icon change on their own: a
    /// track plays (the seconds) or is paused (the blink).
    pub(crate) fn clock_moves(&self) -> bool {
        self.engine.status() != Status::Stopped || self.skip_shown.is_some()
    }

    pub(crate) fn spectrum_segments(&self) -> Vec<Segment> {
        let settings = self.settings.vis;
        let rows = (VIS.3 / ROW_PITCH) as usize;
        let (count, step, width) = Self::band_geometry(settings.bands);
        let mut segments = Vec::with_capacity(count * rows);
        for band in 0..count {
            let x = band as f32 * step;
            let level = self.bars.levels.get(band).copied().unwrap_or(0.);
            let lit = vis::lit_rows(level, rows);
            let peak = settings
                .peaks
                .then(|| self.bars.peaks.get(band).copied().unwrap_or(0.))
                .and_then(|p| vis::peak_row(p, rows));
            let top_zone = lit.checked_sub(1).map(|top| vis::zone(top, rows));
            for row in 0..rows {
                let color = if row < lit {
                    match settings.style {
                        Style::Normal => Some(zone_color(vis::zone(row, rows))),
                        Style::Fire => top_zone.map(zone_color),
                        Style::Line => (row + 1 == lit).then_some(ACCENT),
                    }
                } else if Some(row) == peak {
                    // Light, apart from the bars' colours, as in Winamp
                    // (passport, "Visualization").
                    Some(TEXT)
                } else {
                    None
                };
                segments.push(self.vis_segment(x, width, row, color));
            }
        }
        segments
    }

    fn scope_segments(&self) -> Vec<Segment> {
        let rows = (VIS.3 / ROW_PITCH) as usize;
        let (count, step, width) = Self::band_geometry(Bands::Thin);
        // About 20 ms of signal across the width: a few periods of a bass note.
        let span = (self.engine.output_rate().max(1) as usize / 50).min(self.samples.len());
        let wave = vis::scope_rows(&self.samples[self.samples.len() - span..], count, rows);
        let middle = rows / 2;
        let mut segments = Vec::with_capacity(count * rows);
        for column in 0..count {
            let here = wave[column];
            let before = if column > 0 { wave[column - 1] } else { here };
            let (low, high) = match self.settings.vis.scope {
                ScopeStyle::Dots => (here, here),
                ScopeStyle::Lines => (here.min(before), here.max(before)),
                ScopeStyle::Solid => (here.min(middle), here.max(middle)),
            };
            for row in 0..rows {
                let lit = (low..=high).contains(&row);
                let color = lit.then_some(ACCENT);
                segments.push(self.vis_segment(column as f32 * step, width, row, color));
            }
        }
        segments
    }

    /// The unlit grid the display shows with the visualization off.
    fn dark_segments(&self) -> Vec<Segment> {
        let rows = (VIS.3 / ROW_PITCH) as usize;
        let (count, step, width) = Self::band_geometry(self.settings.vis.bands);
        (0..count)
            .flat_map(|band| (0..rows).map(move |row| (band, row)))
            .map(|(band, row)| self.vis_segment(band as f32 * step, width, row, None))
            .collect()
    }

    /// The left glass: the play state icon, the clock (click: elapsed or
    /// remaining) and the visualization (click: next mode; right click: its
    /// settings).
    pub(crate) fn left_glass(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (x, y, w, h) = layout::LEFT_GLASS;
        let (text, lit) = self.clock_state();
        let clock = self.clock_segments(&text, lit);
        let clock_width = sevenseg::width(&text);
        let vis = match self.settings.vis.mode {
            Mode::Spectrum => self.spectrum_segments(),
            Mode::Scope => self.scope_segments(),
            Mode::Off => self.dark_segments(),
        };
        let blur = self.u(GLOW_BLUR);
        div()
            .absolute()
            .left(self.u(x))
            .top(self.u(y))
            .w(self.u(w))
            .h(self.u(h))
            .bg(hsla(super::theme::DISPLAY))
            .border_1()
            .border_color(hsla(super::theme::LINE))
            .child(self.play_state_icon())
            .child(
                div()
                    .id("clock")
                    .absolute()
                    .left(self.u(layout::CLOCK.0))
                    .top(self.u(layout::CLOCK.1))
                    .w(self.u(clock_width))
                    .h(self.u(sevenseg::HEIGHT))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.time_remaining = !this.settings.time_remaining;
                        this.save_settings();
                        cx.notify();
                    }))
                    .child(segment_canvas(clock, blur).size_full()),
            )
            .child(
                div()
                    .id("visualization")
                    .absolute()
                    .left(self.u(VIS.0))
                    .top(self.u(VIS.1))
                    .w(self.u(VIS.2))
                    .h(self.u(VIS.3))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.vis.mode = this.settings.vis.mode.next();
                        this.bars.clear();
                        this.save_settings();
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            vis_menu::show(this.settings.vis, event.position, window, cx);
                        }),
                    )
                    .child(segment_canvas(vis, blur).size_full()),
            )
    }

    /// Put `line` in the title's place for a while, from its start: something
    /// went wrong away from playback.
    pub(crate) fn show_notice(&mut self, line: String) {
        let now = Instant::now();
        self.notice = Some((line, now + NOTICE_FOR));
        self.title_offset = 0.;
        self.title_hold = Some(now + TITLE_HOLD);
    }

    /// Put the refusal of typed text (an address, a preset name) in the
    /// title's place, from its start: it holds still a moment, then a long
    /// one scrolls until it has been read once (spec 3, BS31).
    pub(crate) fn show_refusal(&mut self, line: String) {
        let now = Instant::now();
        self.refusal = Some((line, now, READOUT_LINGER * 2));
        self.title_offset = 0.;
        self.title_hold = Some(now + TITLE_HOLD);
    }

    /// The stream info (spec 3): one row under the title, as wide as `room`
    /// design units. Cut short, the row's tooltip says all of it.
    fn stream_info_row(&self, room: f32, window: &mut Window, cx: &App) -> Stateful<Div> {
        let items = self
            .track
            .as_ref()
            .filter(|_| self.error.is_none())
            .map(|track| crate::format::stream_info(&track.meta, self.live_kbps_of(track.id)))
            .unwrap_or_default();
        let mut text_font = font(cx.theme().font_family.clone());
        text_font.features = super::theme::tabular_numbers();
        let widths_at = |units: f32| -> Vec<f32> {
            items
                .iter()
                .map(|item| {
                    let run = TextRun {
                        len: item.len(),
                        font: text_font.clone(),
                        color: hsla(MUTED),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(
                        item.clone().into(),
                        self.u(units),
                        &[run],
                        None,
                    );
                    f32::from(line.width) / self.scale()
                })
                .collect()
        };
        let (mut text_size, mut widths) = (INFO_TEXT.0, widths_at(INFO_TEXT.0));
        if info_fit(&widths, room).1.is_some() {
            (text_size, widths) = (INFO_TEXT.1, widths_at(INFO_TEXT.1));
        }
        let (gap, cut) = info_fit(&widths, room);
        let whole = cut.is_some().then(|| items.join(", "));
        let mut shown = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            let cell = div()
                .whitespace_nowrap()
                .children(probe(format!("stream-info {i}")));
            match cut {
                Some((at, left)) if i == at => {
                    if left >= INFO_LEAST {
                        // What is left, to the pixel.
                        shown.push(cell.flex_1().min_w_0().truncate().child(item));
                    }
                    break;
                }
                _ => shown.push(cell.flex_none().child(item)),
            }
        }
        let row = div()
            .id("stream-info")
            .children(probe("stream-info"))
            .size_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .gap(self.u(gap))
            .text_size(self.u(text_size))
            .line_height(self.u(layout::INFO.3))
            .text_color(hsla(MUTED))
            .font_features(super::theme::tabular_numbers())
            .children(shown);
        match whole {
            Some(whole) => row.tooltip(tip(whole)),
            None => row,
        }
    }

    /// The scrolling title's line, its colour and whether it may scroll: a
    /// slider's readout while it moves, a notice, a file's error, the current
    /// track, or what to do first. The two hints of an empty display stand
    /// still.
    fn title_text(&self) -> (String, u32, bool) {
        let passing = passing_line(
            Instant::now(),
            self.readout.as_ref(),
            self.drag.is_some(),
            self.refusal.as_ref(),
            self.notice.as_ref(),
        );
        if let Some((line, color)) = passing {
            return (line, color, true);
        }
        if let Some(error) = &self.error {
            return (error.clone(), DANGER, true);
        }
        match &self.track {
            Some(track) if self.link.is_some() => {
                let line = match self.link {
                    Some(super::Link::Reconnecting) => crate::format::reconnecting(&track.name()),
                    _ => crate::format::connecting(&track.name()),
                };
                (line, MUTED, true)
            }
            Some(track) => {
                let number = self.playlist.index_of(track.id).map(|index| index + 1);
                let name = self.playing_name().unwrap_or_else(|| track.name());
                let line = crate::format::title_line(number, &name, track.meta.duration);
                (line, ACCENT, true)
            }
            None if self.playlist.is_empty() => {
                ("Open files with the eject button or L".into(), MUTED, false)
            }
            None => ("Double-click a track or press X".into(), MUTED, false),
        }
    }

    /// The right glass: the scrolling title (passport: system font, amber)
    /// and the stream info.
    pub(crate) fn right_glass(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (x, y, w, h) = layout::RIGHT_GLASS;
        let cover = self.title_cover_for_glass(cx);
        // A square that is gone sends no "pointer left": the pointer is
        // forgotten with it, or the next cover's preview would pop up.
        if cover.is_none() {
            self.cover_hover = false;
        }
        // The title and the info start after the cover when there is one.
        let shift = cover_shift(cover.is_some());
        let (text, color, may_scroll) = self.title_text();
        let font_size = self.u(13.);
        let font = font(cx.theme().font_family.clone());
        let run = TextRun {
            len: text.len(),
            font,
            color: hsla(color),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.clone().into(), font_size, &[run], None);
        let box_width = self.u(layout::TITLE.2 - shift);
        let cut = line.width > box_width;
        self.title_scrolling = cut && may_scroll && !self.reduce_motion;
        // A refusal stays until its whole text has gone by once; standing
        // still, a readout's time twice over.
        let moving = self.title_scrolling;
        let speed = f32::from(self.u(SCROLL_SPEED));
        if let Some((refused, _, stays)) = self.refusal.as_mut()
            && *refused == text
        {
            *stays = if moving {
                refusal_time(f32::from(line.width), f32::from(box_width), speed)
            } else {
                READOUT_LINGER * 2
            };
        }
        let title = if self.title_scrolling {
            // The title runs round: when one copy has left, the next follows
            // after a gap.
            let period = f32::from(line.width) + f32::from(self.u(SCROLL_GAP));
            let offset = (f32::from(self.u(self.title_offset))).rem_euclid(period);
            let line_height = self.u(layout::TITLE.3);
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let mask = ContentMask { bounds };
                    window.with_content_mask(Some(mask), |window| {
                        for start in [-offset, period - offset] {
                            let origin = point(bounds.origin.x + px(start), bounds.origin.y);
                            let _ =
                                line.paint(origin, line_height, TextAlign::Left, None, window, cx);
                        }
                    });
                },
            )
            .size_full()
            .into_any_element()
        } else {
            if !(cut && may_scroll) {
                self.title_offset = 0.;
            }
            // The text in a child of its own, as in the playlist rows: a flex
            // container lays its text out at full width, so the line was
            // clipped with no ellipsis when reduce motion keeps it still.
            let still = div()
                .id("title-line")
                .size_full()
                .flex()
                .items_center()
                .text_size(font_size)
                .text_color(hsla(color))
                .child(div().flex_1().min_w_0().truncate().child(text.clone()));
            // Cut and standing still, as under reduce motion: the whole line,
            // with what to do about an error, on hover.
            if cut {
                still.tooltip(tip(text)).into_any_element()
            } else {
                still.into_any_element()
            }
        };
        let info = self.stream_info_row(layout::INFO.2 - shift, window, cx);
        let preview = (self.cover_hover).then(|| cover.clone()).flatten();
        let square = cover.map(|cover| {
            div()
                .id("title-cover")
                .absolute()
                .left(self.u(COVER_AT.0))
                .top(self.u(COVER_AT.1))
                .size(self.u(COVER_SIDE))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if this.cover_hover != *hovered {
                        this.cover_hover = *hovered;
                        this.right_view.update(cx, |_, cx| cx.notify());
                    }
                }))
                .child(
                    img(cover.square)
                        .size(self.u(COVER_SIDE))
                        .object_fit(ObjectFit::Cover),
                )
        });
        let side = self.cover_preview_side();
        let preview = preview.map(|cover| {
            // Floating beside the cover, above what lies under it.
            deferred(
                div()
                    .id("title-cover-preview")
                    .absolute()
                    .left(self.u(COVER_AT.0))
                    .top(self.u(COVER_AT.1 + COVER_SIDE + 4.))
                    .size(self.u(side + 2.))
                    .bg(hsla(super::theme::PANEL))
                    .border_1()
                    .border_color(hsla(super::theme::LINE))
                    .occlude()
                    .child(
                        img(cover.preview)
                            .size(self.u(side))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .with_priority(1)
        });
        div()
            .id("title-glass")
            .absolute()
            .left(self.u(x))
            .top(self.u(y))
            .w(self.u(w))
            .h(self.u(h))
            .bg(hsla(super::theme::DISPLAY))
            .border_1()
            .border_color(hsla(super::theme::LINE))
            // The hand where a double click has something to open.
            .when(self.playlist.current().is_some(), |glass| {
                glass.cursor_pointer()
            })
            // A double click opens File info for the playing track (BS52).
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.open_tag_window_for_playing(window, cx);
                }
            }))
            .children(square)
            .children(preview)
            .child(
                div()
                    .absolute()
                    .left(self.u(layout::TITLE.0 + shift))
                    .top(self.u(layout::TITLE.1))
                    .w(self.u(layout::TITLE.2 - shift))
                    .h(self.u(layout::TITLE.3))
                    .overflow_hidden()
                    .child(title),
            )
            .child(
                div()
                    .absolute()
                    .left(self.u(layout::INFO.0 + shift))
                    .top(self.u(layout::INFO.1))
                    .w(self.u(layout::INFO.2 - shift))
                    .h(self.u(layout::INFO.3))
                    .child(info),
            )
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{
        ACCENT, DANGER, NOTICE_FOR, PREVIEW_SIDE, READOUT_LINGER, TITLE_HOLD, info_fit,
        passing_line, preview_side, refusal_time, title_step,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn the_stream_info_closes_up_and_then_cuts_the_last_item_that_has_room() {
        let usual = [60., 50., 40., 40.];
        assert_eq!(info_fit(&usual, 234.), (12., None));
        assert_eq!(info_fit(&usual, 214.), (8., None), "closer together");
        assert_eq!(
            info_fit(&usual, 188.),
            (4., Some((3, 26.))),
            "the last is cut to what is left"
        );
        assert_eq!(info_fit(&[100., 60., 45.], 188.), (4., Some((2, 20.))));
        assert_eq!(info_fit(&[200.], 188.), (4., Some((0, 188.))));
        assert_eq!(info_fit(&[], 188.), (12., None));
    }

    #[test]
    fn the_cover_preview_is_as_large_as_the_window_has_room_for() {
        assert_eq!(preview_side(602.), PREVIEW_SIDE, "the playlist shows");
        // Playlist and equalizer hidden: the window ends 103 units under the
        // preview's top.
        assert_eq!(preview_side(186.), 97.);
        assert_eq!(preview_side(306.), 217., "only the equalizer");
    }

    #[test]
    fn a_moving_slider_goes_before_a_notice_and_a_notice_before_the_track() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let readout = ("Volume 35%".to_string(), later);
        let notice = (
            "Couldn't save Road trip.m3u8: the disk is full. Save it to another folder".to_string(),
            now + NOTICE_FOR,
        );
        assert_eq!(
            passing_line(now, Some(&readout), false, None, Some(&notice)),
            Some(("Volume 35%".to_string(), ACCENT))
        );
        assert_eq!(
            passing_line(later, Some(&readout), false, None, Some(&notice)),
            Some((notice.0.clone(), DANGER)),
            "the readout ran out"
        );
        assert_eq!(
            passing_line(later, Some(&readout), true, None, None),
            Some(("Volume 35%".to_string(), ACCENT)),
            "a slider held down keeps its readout"
        );
        assert_eq!(
            passing_line(now + NOTICE_FOR, None, false, None, Some(&notice)),
            None,
            "the track comes back"
        );
    }

    #[test]
    fn a_refusal_stands_between_a_slider_readout_and_a_notice_until_it_runs_out() {
        let now = Instant::now();
        let refusal = (
            "night jazz: not an address or a file".to_string(),
            now,
            Duration::from_secs(9),
        );
        let notice = ("Downloads: no audio files".to_string(), now + NOTICE_FOR);
        let readout = ("Volume 35%".to_string(), now + Duration::from_secs(1));
        assert_eq!(
            passing_line(now, Some(&readout), false, Some(&refusal), Some(&notice)),
            Some(("Volume 35%".to_string(), ACCENT))
        );
        let later = now + Duration::from_secs(2);
        assert_eq!(
            passing_line(later, Some(&readout), false, Some(&refusal), Some(&notice)),
            Some((refusal.0.clone(), ACCENT))
        );
        assert_eq!(
            passing_line(
                now + Duration::from_secs(9),
                None,
                false,
                Some(&refusal),
                Some(&notice)
            ),
            Some((notice.0.clone(), DANGER)),
            "the refusal ran out"
        );
    }

    #[test]
    fn a_notice_or_refusal_holds_still_for_a_moment_before_it_scrolls() {
        let now = Instant::now();
        let hold = Some(now + TITLE_HOLD);
        assert_eq!(title_step(now, hold, 0.016, 28.), 0.);
        assert_eq!(
            title_step(now + TITLE_HOLD - Duration::from_millis(1), hold, 0.1, 28.),
            0.
        );
        assert!((title_step(now + TITLE_HOLD, hold, 0.1, 28.) - 2.8).abs() < 1e-6);
        assert!(
            (title_step(now, None, 0.1, 28.) - 2.8).abs() < 1e-6,
            "a track title moves at once"
        );
        assert_eq!(TITLE_HOLD, Duration::from_millis(1500));
    }

    #[test]
    fn a_long_refusal_stays_until_its_whole_text_has_gone_by_once() {
        let least = READOUT_LINGER * 2;
        assert_eq!(refusal_time(200., 252., 28.), least, "one that fits");
        // The address refusal of the screen pass: about 470 units in a 252
        // unit box, at 28 units a second: the hold, then 470 / 28 s.
        let stays = refusal_time(470., 252., 28.);
        let expected = TITLE_HOLD + Duration::from_secs_f32(470. / 28.);
        assert!(stays.abs_diff(expected) < Duration::from_millis(1));
        assert!(stays > Duration::from_secs(18));
        // Barely longer than the box still gets at least a readout's time.
        assert_eq!(refusal_time(253., 252., 1000.), least);
    }
}

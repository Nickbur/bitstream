//! The visualization's logic (spec 4): the spectrum's bands from an FFT of
//! the playing signal, the bars' falloff and peaks, the oscilloscope's rows,
//! and which colour zone a segment row belongs to (passport,
//! "Visualization"). Drawing lives in `ui::display`; nothing here knows
//! about pixels.

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

/// Samples per analysis: about 43 ms at 48 kHz, 23 Hz per bin.
pub const FFT_SIZE: usize = 2048;

/// The spectrum's frequency range: the lowest band starts at 40 Hz and the
/// highest ends at 16 kHz, or just below half the sample rate.
const LOW_HZ: f32 = 40.;
const HIGH_HZ: f32 = 16_000.;

/// The range the bars show, in dB of a band's peak bin against a full-scale
/// sine: an empty bar at the floor, a full one at the top. Measured on real
/// music, it puts a band's typical level near the middle and lets loud
/// passages reach the top segments.
const FLOOR_DB: f32 = -42.;
const TOP_DB: f32 = -9.;
/// Music carries less energy per octave as the pitch rises; each octave above
/// 1 kHz gets this much back, so the treble bands move like the rest.
const TILT_DB_PER_OCTAVE: f32 = 3.;

/// The visualization's frame rate cap (BS47), also on displays that refresh
/// at 120 or 144 Hz.
pub const FRAME_RATE: f32 = 60.;
/// How much sooner than a whole frame the next one is asked for: it then
/// lands on the display's next refresh instead of just missing it.
const FRAME_SLACK: Duration = Duration::from_micros(1500);

/// How long to wait before the next frame is drawn, `since_start` after the
/// last one began: none when a frame's time is up already, and then the next
/// is asked for at once, on a 60 Hz display at its own refresh (BS47).
pub fn frame_delay(since_start: Duration) -> Duration {
    Duration::from_secs_f32(1. / FRAME_RATE)
        .saturating_sub(FRAME_SLACK)
        .saturating_sub(since_start)
}

/// Whether the sound is analysed at all: the window shows the visualization
/// (it is not hidden or minimized and the mode isn't off), or the tray icon
/// follows the music (BS47).
pub fn spectrum_wanted(out_of_sight: bool, mode: Mode, tray_animating: bool) -> bool {
    (!out_of_sight && mode != Mode::Off) || tray_animating
}

/// How long a peak stays at its height before it falls.
const PEAK_HOLD: f32 = 0.4;

/// Falloff speeds, in full bar heights per second, slowest first (5 steps,
/// spec 4).
const BAR_FALLOFF: [f32; 5] = [0.7, 1.2, 1.9, 3.0, 4.6];
const PEAK_FALLOFF: [f32; 5] = [0.25, 0.45, 0.8, 1.3, 2.1];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Spectrum,
    Scope,
    Off,
}

impl Mode {
    /// A click on the visualization: spectrum, oscilloscope, off, again.
    pub fn next(self) -> Mode {
        match self {
            Mode::Spectrum => Mode::Scope,
            Mode::Scope => Mode::Off,
            Mode::Off => Mode::Spectrum,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    /// Each row takes its own zone's colour.
    #[default]
    Normal,
    /// The whole bar takes the colour of the zone its top reaches.
    Fire,
    /// The LED dot mode: only the top segment of each band lights (spec
    /// BS26).
    Line,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bands {
    #[default]
    Thick,
    Thin,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScopeStyle {
    Dots,
    #[default]
    Lines,
    Solid,
}

/// Everything the right-click menu sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisSettings {
    pub mode: Mode,
    pub style: Style,
    pub bands: Bands,
    pub peaks: bool,
    /// Index into the five falloff speeds, 0 slowest.
    pub bar_falloff: u8,
    pub peak_falloff: u8,
    pub scope: ScopeStyle,
}

/// A new settings file's visualization (spec 4, BS35): the spectrum in the
/// fire style, bars falling at the fourth of the five speeds ("faster"), as
/// Winamp's own default does. A file that has
/// its own keeps it.
impl Default for VisSettings {
    fn default() -> Self {
        VisSettings {
            mode: Mode::Spectrum,
            style: Style::Fire,
            bands: Bands::Thick,
            peaks: true,
            bar_falloff: 3,
            peak_falloff: 2,
            scope: ScopeStyle::Lines,
        }
    }
}

impl VisSettings {
    /// The settings with out-of-range speeds (a hand-edited file) brought
    /// back into range.
    pub fn sanitized(mut self) -> VisSettings {
        self.bar_falloff = self.bar_falloff.min(4);
        self.peak_falloff = self.peak_falloff.min(4);
        self
    }
}

/// The colour zone of a segment row (passport): the bottom 5/8 of the area in
/// accent, the next 2/8 loud, the top 1/8 peak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Normal,
    Loud,
    Peak,
}

/// The zone of `row` (0 is the bottom) in a column of `rows`, by the row's
/// middle.
pub fn zone(row: usize, rows: usize) -> Zone {
    let middle = (row as f32 + 0.5) / rows as f32;
    if middle < 5. / 8. {
        Zone::Normal
    } else if middle < 7. / 8. {
        Zone::Loud
    } else {
        Zone::Peak
    }
}

/// How many of `rows` segments a level of 0..1 lights.
pub fn lit_rows(level: f32, rows: usize) -> usize {
    ((level.clamp(0., 1.) * rows as f32).round() as usize).min(rows)
}

/// The row a peak at `level` shows on, if it shows: a peak is one segment,
/// so a level that lights nothing has no peak.
pub fn peak_row(level: f32, rows: usize) -> Option<usize> {
    lit_rows(level, rows).checked_sub(1)
}

/// `count + 1` band edges in Hz from `low` to `high`, spaced evenly in pitch
/// (each band the same number of octaves wide).
pub fn band_edges(count: usize, low: f32, high: f32) -> Vec<f32> {
    let ratio = (high / low).ln();
    (0..=count)
        .map(|i| low * (ratio * i as f32 / count as f32).exp())
        .collect()
}

/// The FFT bins each band reads. A band narrower than one bin (the bass, with
/// many bands) reads the bin nearest to its middle, so no band is ever empty.
pub fn bin_ranges(edges: &[f32], sample_rate: u32, fft_size: usize) -> Vec<Range<usize>> {
    let hz_per_bin = sample_rate as f32 / fft_size as f32;
    let last = fft_size / 2 - 1;
    edges
        .windows(2)
        .map(|pair| {
            let start = ((pair[0] / hz_per_bin).ceil() as usize).clamp(1, last);
            let end = ((pair[1] / hz_per_bin).ceil() as usize).clamp(1, last + 1);
            if end > start {
                start..end
            } else {
                let middle = ((pair[0] * pair[1]).sqrt() / hz_per_bin).round() as usize;
                let bin = middle.clamp(1, last);
                bin..bin + 1
            }
        })
        .collect()
}

/// A band's level for the bars, 0..1, from its peak magnitude: dB against a
/// full-scale sine plus the treble tilt, over the range the bars show.
pub fn level(magnitude: f32, centre_hz: f32) -> f32 {
    // A full-scale sine through a Hann window peaks at a quarter of the
    // FFT size.
    let full_scale = FFT_SIZE as f32 / 4.;
    let db = 20. * (magnitude / full_scale).max(1e-9).log10();
    let tilt = TILT_DB_PER_OCTAVE * (centre_hz / 1000.).log2().max(0.);
    ((db + tilt - FLOOR_DB) / (TOP_DB - FLOOR_DB)).clamp(0., 1.)
}

/// The spectrum analyzer: a Hann-windowed FFT of the latest samples, read out
/// per band. The band layout is cached until the count or the rate changes.
pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buffer: Vec<Complex<f32>>,
    layout: Option<BandLayout>,
}

/// The bins and centre frequencies of `count` bands at `rate`.
struct BandLayout {
    count: usize,
    rate: u32,
    ranges: Vec<Range<usize>>,
    centres: Vec<f32>,
}

impl Default for Analyzer {
    fn default() -> Self {
        Analyzer::new()
    }
}

impl Analyzer {
    pub fn new() -> Analyzer {
        let window = (0..FFT_SIZE)
            .map(|i| {
                let phase = 2. * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();
        Analyzer {
            fft: FftPlanner::new().plan_fft_forward(FFT_SIZE),
            window,
            buffer: vec![Complex::default(); FFT_SIZE],
            layout: None,
        }
    }

    /// The level of each of `count` bands, 0..1, for `samples` (the latest
    /// [`FFT_SIZE`] samples, oldest first) played at `sample_rate`.
    pub fn levels(&mut self, samples: &[f32], sample_rate: u32, count: usize) -> Vec<f32> {
        if self
            .layout
            .as_ref()
            .is_none_or(|layout| layout.count != count || layout.rate != sample_rate)
        {
            let high = HIGH_HZ.min(sample_rate as f32 * 0.475);
            let edges = band_edges(count, LOW_HZ, high);
            let centres = edges.windows(2).map(|p| (p[0] * p[1]).sqrt()).collect();
            let ranges = bin_ranges(&edges, sample_rate, FFT_SIZE);
            self.layout = Some(BandLayout {
                count,
                rate: sample_rate,
                ranges,
                centres,
            });
        }
        for (i, slot) in self.buffer.iter_mut().enumerate() {
            let sample = samples.get(i).copied().unwrap_or(0.);
            *slot = Complex::new(sample * self.window[i], 0.);
        }
        self.fft.process(&mut self.buffer);
        let layout = self.layout.as_ref().expect("layout set above");
        layout
            .ranges
            .iter()
            .zip(&layout.centres)
            .map(|(range, &centre)| {
                let peak = self.buffer[range.clone()]
                    .iter()
                    .map(|bin| bin.norm())
                    .fold(0., f32::max);
                level(peak, centre)
            })
            .collect()
    }
}

/// The bars and their peaks between frames: a bar jumps up to a new level
/// at once and falls at the chosen speed; a peak rides on top, holds a moment
/// and then falls more slowly.
#[derive(Default)]
pub struct Bars {
    pub levels: Vec<f32>,
    pub peaks: Vec<f32>,
    hold: Vec<f32>,
}

impl Bars {
    /// Move the bars `dt` seconds towards `targets`.
    pub fn update(&mut self, targets: &[f32], dt: f32, bar_falloff: u8, peak_falloff: u8) {
        if self.levels.len() != targets.len() {
            self.levels = vec![0.; targets.len()];
            self.peaks = vec![0.; targets.len()];
            self.hold = vec![0.; targets.len()];
        }
        let bar_fall = BAR_FALLOFF[usize::from(bar_falloff.min(4))] * dt;
        let peak_fall = PEAK_FALLOFF[usize::from(peak_falloff.min(4))] * dt;
        for (i, &target) in targets.iter().enumerate() {
            let level = &mut self.levels[i];
            *level = if target >= *level {
                target
            } else {
                (*level - bar_fall).max(target)
            };
            if *level >= self.peaks[i] {
                self.peaks[i] = *level;
                self.hold[i] = PEAK_HOLD;
            } else if self.hold[i] > 0. {
                self.hold[i] -= dt;
            } else {
                self.peaks[i] = (self.peaks[i] - peak_fall).max(*level);
            }
        }
    }

    /// Every bar and peak is down: nothing moves until there is sound again.
    pub fn at_rest(&self) -> bool {
        self.levels.iter().chain(&self.peaks).all(|&v| v <= 0.)
    }

    pub fn clear(&mut self) {
        self.levels.clear();
        self.peaks.clear();
        self.hold.clear();
    }
}

/// The oscilloscope: for each of `columns`, the row (0 at the bottom of
/// `rows`) the waveform passes through, from the latest samples spread
/// across the width. Silence sits on the middle row.
pub fn scope_rows(samples: &[f32], columns: usize, rows: usize) -> Vec<usize> {
    if columns == 0 || rows == 0 {
        return Vec::new();
    }
    let step = samples.len() as f32 / columns as f32;
    (0..columns)
        .map(|column| {
            let sample = samples
                .get((column as f32 * step) as usize)
                .copied()
                .unwrap_or(0.)
                .clamp(-1., 1.);
            let position = (sample + 1.) / 2. * rows as f32;
            (position as usize).min(rows - 1)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn frames_are_paced_to_sixty_a_second() {
        use std::time::Duration;
        let target = frame_delay(Duration::ZERO);
        assert!(
            (Duration::from_millis(14)..Duration::from_millis(16)).contains(&target),
            "{target:?}"
        );
        assert_eq!(
            frame_delay(Duration::from_millis(5)),
            target - Duration::from_millis(5)
        );
        assert_eq!(frame_delay(Duration::from_millis(16)), Duration::ZERO);
        assert_eq!(frame_delay(Duration::from_secs(1)), Duration::ZERO);
        // On a 144 Hz display a frame that took 7 ms still waits: at most
        // about 60 frames come each second.
        assert!(frame_delay(Duration::from_millis(7)) > Duration::from_millis(7));
    }

    #[test]
    fn the_sound_is_analysed_only_when_something_shows_it() {
        // The window open: the visualization, unless it is off.
        assert!(spectrum_wanted(false, Mode::Spectrum, false));
        assert!(spectrum_wanted(false, Mode::Scope, false));
        assert!(!spectrum_wanted(false, Mode::Off, false));
        // Hidden or minimized: only the tray icon.
        assert!(!spectrum_wanted(true, Mode::Spectrum, false));
        assert!(spectrum_wanted(true, Mode::Spectrum, true));
        assert!(spectrum_wanted(true, Mode::Off, true));
        // The tray moving shows it with the window open as well.
        assert!(spectrum_wanted(false, Mode::Off, true));
    }

    use super::*;

    #[test]
    fn a_click_cycles_spectrum_scope_and_off() {
        assert_eq!(Mode::Spectrum.next(), Mode::Scope);
        assert_eq!(Mode::Scope.next(), Mode::Off);
        assert_eq!(Mode::Off.next(), Mode::Spectrum);
    }

    #[test]
    fn rows_split_into_the_passport_zones() {
        let zones: Vec<Zone> = (0..8).map(|row| zone(row, 8)).collect();
        assert_eq!(
            zones,
            [
                Zone::Normal,
                Zone::Normal,
                Zone::Normal,
                Zone::Normal,
                Zone::Normal,
                Zone::Loud,
                Zone::Loud,
                Zone::Peak
            ]
        );
        assert_eq!(zone(0, 12), Zone::Normal);
        assert_eq!(zone(11, 12), Zone::Peak);
    }

    #[test]
    fn levels_light_whole_segments_and_peaks_sit_on_the_top_one() {
        assert_eq!(lit_rows(0., 12), 0);
        assert_eq!(lit_rows(0.5, 12), 6);
        assert_eq!(lit_rows(1.4, 12), 12, "clamped");
        assert_eq!(peak_row(0., 12), None);
        assert_eq!(peak_row(1., 12), Some(11));
    }

    #[test]
    fn band_edges_climb_evenly_in_pitch() {
        let edges = band_edges(4, 40., 640.);
        let expected = [40., 80., 160., 320., 640.];
        for (edge, want) in edges.iter().zip(expected) {
            assert!((edge - want).abs() < 0.01, "{edge} vs {want}");
        }
    }

    #[test]
    fn every_band_reads_at_least_one_bin_in_order() {
        let edges = band_edges(51, LOW_HZ, HIGH_HZ);
        let ranges = bin_ranges(&edges, 48_000, FFT_SIZE);
        assert_eq!(ranges.len(), 51);
        for range in &ranges {
            assert!(!range.is_empty());
            assert!(range.start >= 1, "the DC bin is never shown");
            assert!(range.end <= FFT_SIZE / 2);
        }
        for pair in ranges.windows(2) {
            assert!(pair[0].start <= pair[1].start);
        }
    }

    #[test]
    fn a_tone_lights_its_own_band_most() {
        let rate = 48_000;
        let tone = 1_000.;
        let samples: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (2. * std::f32::consts::PI * tone * i as f32 / rate as f32).sin() * 0.5)
            .collect();
        let mut analyzer = Analyzer::new();
        let levels = analyzer.levels(&samples, rate, 19);
        let loudest = levels
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        let edges = band_edges(19, LOW_HZ, HIGH_HZ);
        assert!(edges[loudest] <= tone && tone < edges[loudest + 1]);
        assert!(levels[loudest] > 0.8, "a -6 dB tone is near the top");
        assert!(levels[0] < 0.2, "the bass band stays low");
    }

    #[test]
    fn levels_span_the_range_and_lift_only_the_treble() {
        let full_scale = FFT_SIZE as f32 / 4.;
        let at_db = |db: f32| full_scale * 10f32.powf(db / 20.);
        assert_eq!(level(at_db(FLOOR_DB), 1000.), 0.);
        assert!((level(at_db(TOP_DB), 1000.) - 1.).abs() < 1e-4);
        assert!((level(at_db(-25.5), 1000.) - 0.5).abs() < 1e-3);
        assert_eq!(
            level(at_db(-25.5), 100.),
            level(at_db(-25.5), 1000.),
            "the bass is not cut"
        );
        assert!(
            level(at_db(-25.5), 4000.) > level(at_db(-25.5), 1000.),
            "two octaves up gains 6 dB"
        );
    }

    #[test]
    fn silence_shows_nothing() {
        let mut analyzer = Analyzer::new();
        let levels = analyzer.levels(&[0.; FFT_SIZE], 44_100, 19);
        assert!(levels.iter().all(|&l| l == 0.));
    }

    #[test]
    fn bars_jump_up_and_fall_at_their_speed() {
        let mut bars = Bars::default();
        bars.update(&[1.], 0.016, 2, 2);
        assert_eq!(bars.levels[0], 1.);
        bars.update(&[0.], 0.1, 2, 2);
        let expected = 1. - BAR_FALLOFF[2] * 0.1;
        assert!((bars.levels[0] - expected).abs() < 1e-5);
        let mut faster = Bars::default();
        faster.update(&[1.], 0.016, 4, 2);
        faster.update(&[0.], 0.1, 4, 2);
        assert!(faster.levels[0] < bars.levels[0]);
    }

    #[test]
    fn peaks_hold_then_fall_but_never_below_the_bar() {
        let mut bars = Bars::default();
        bars.update(&[0.9], 0.016, 4, 0);
        bars.update(&[0.], 0.2, 4, 0);
        assert_eq!(bars.peaks[0], 0.9, "held");
        bars.update(&[0.], 0.3, 4, 0);
        bars.update(&[0.], 0.5, 4, 0);
        assert!(bars.peaks[0] < 0.9, "falling after the hold");
        assert!(bars.peaks[0] >= bars.levels[0]);
        for _ in 0..200 {
            bars.update(&[0.], 0.05, 4, 4);
        }
        assert!(bars.at_rest());
    }

    #[test]
    fn a_new_band_count_starts_from_zero() {
        let mut bars = Bars::default();
        bars.update(&[1.; 19], 0.016, 2, 2);
        bars.update(&[0.; 51], 0.016, 2, 2);
        assert_eq!(bars.levels.len(), 51);
        assert!(bars.at_rest());
    }

    #[test]
    fn the_scope_maps_the_wave_onto_rows() {
        assert_eq!(scope_rows(&[0.; 8], 4, 12), [6, 6, 6, 6]);
        assert_eq!(scope_rows(&[1., -1., 0.5, -0.5], 4, 12), [11, 0, 9, 3]);
        assert!(scope_rows(&[], 4, 12).iter().all(|&row| row == 6));
        assert!(scope_rows(&[0.3], 0, 12).is_empty());
    }

    #[test]
    fn settings_out_of_range_come_back_into_range() {
        let wild = VisSettings {
            bar_falloff: 9,
            peak_falloff: 7,
            ..VisSettings::default()
        };
        let fixed = wild.sanitized();
        assert_eq!((fixed.bar_falloff, fixed.peak_falloff), (4, 4));
    }

    #[test]
    fn a_new_file_has_the_spectrum_in_fire_with_faster_bars() {
        let defaults = VisSettings::default();
        assert_eq!(defaults.mode, Mode::Spectrum);
        assert_eq!(defaults.style, Style::Fire);
        assert_eq!(defaults.bar_falloff, 3, "the fourth of the five speeds");
        assert_eq!(defaults.peak_falloff, 2);
    }
}

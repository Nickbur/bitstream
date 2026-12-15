//! The equalizer's sound (spec 5): ten peaking filters at the Winamp
//! frequencies and the preamp, on every channel, run in the audio callback.
//!
//! Each band is an Audio EQ Cookbook peaking biquad (RBJ). A graphic
//! equalizer's bands overlap, so a band's own gain is not the level heard at
//! its frequency: the neighbours add to it. The Winamp frequencies sit
//! unevenly (1 kHz to 3 kHz is an octave and a half, 12, 14 and 16 kHz are
//! a fifth of an octave apart), so plain overlapping bells either pile up in
//! the close bands or leave holes in the wide gaps. The gains the filters
//! get are therefore solved from the sliders through the bands' interaction
//! matrix (the "accurate cascade graphic equalizer" method): the response
//! passes through every slider's value at its frequency, as the section's
//! graph draws it, and blends between them.
//!
//! Changes are smooth (spec 5): the sliders' values move towards the new
//! ones at a fixed rate and the filters are recomputed every few frames, so
//! a slider that jumps never clicks. Off and a flat curve change no sample:
//! once the filters have settled flat, the signal passes untouched.

use crate::eq::BANDS;

/// The bands, the preamp first: what the window sets.
pub const VALUES: usize = 1 + BANDS.len();
/// How fast a slider's value moves when it changes: a half-decibel step is
/// over in 2 ms, the whole -12 to +12 dB range in 100 ms.
const DB_PER_SECOND: f64 = 240.;
/// Frames between two recomputations of the filters while values move.
const BLOCK: usize = 32;
/// The bands' gain when the interaction matrix is measured: the middle of
/// the range a filter works in.
const PROTOTYPE_DB: f64 = 12.;
/// A band's width is this share of the wider gap to its neighbours: enough
/// overlap that a curve with every band raised stays close to level between
/// the bands, little enough that a single band stays a band.
const WIDTH_SHARE: f64 = 0.9;
/// Filter state below this is silence: settled filters are let go.
const SETTLED: f64 = 1e-9;

/// One biquad's coefficients, normalised so that a0 is 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Biquad {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Biquad {
    const IDENTITY: Biquad = Biquad {
        b0: 1.,
        b1: 0.,
        b2: 0.,
        a1: 0.,
        a2: 0.,
    };

    /// The Audio EQ Cookbook's peaking filter: `gain_db` at `frequency`,
    /// `octaves` wide between the frequencies where half the gain is reached,
    /// with the cookbook's correction of the width for the bilinear
    /// transform.
    pub fn peaking(frequency: f64, rate: f64, gain_db: f64, octaves: f64) -> Biquad {
        let a = 10f64.powf(gain_db / 40.);
        let w0 = std::f64::consts::TAU * frequency / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin * (std::f64::consts::LN_2 / 2. * octaves * w0 / sin).sinh();
        let a0 = 1. + alpha / a;
        Biquad {
            b0: (1. + alpha * a) / a0,
            b1: -2. * cos / a0,
            b2: (1. - alpha * a) / a0,
            a1: -2. * cos / a0,
            a2: (1. - alpha / a) / a0,
        }
    }

    /// The filter's gain at `frequency`, in decibels.
    pub fn response_db(&self, frequency: f64, rate: f64) -> f64 {
        let w = std::f64::consts::TAU * frequency / rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2. * w).sin_cos();
        let num_re = self.b0 + self.b1 * c1 + self.b2 * c2;
        let num_im = self.b1 * s1 + self.b2 * s2;
        let den_re = 1. + self.a1 * c1 + self.a2 * c2;
        let den_im = self.a1 * s1 + self.a2 * s2;
        10. * ((num_re * num_re + num_im * num_im) / (den_re * den_re + den_im * den_im)).log10()
    }
}

/// Each band's width in octaves: a share of the wider gap to its
/// neighbours; the outermost bands have one neighbour.
pub fn widths() -> [f64; 10] {
    let gap = |i: usize| (f64::from(BANDS[i + 1]) / f64::from(BANDS[i])).log2();
    let last = BANDS.len() - 1;
    std::array::from_fn(|i| {
        let below = if i > 0 { gap(i - 1) } else { gap(0) };
        let above = if i < last { gap(i) } else { gap(last - 1) };
        WIDTH_SHARE * below.max(above)
    })
}

/// Invert a square matrix by Gauss-Jordan elimination with partial
/// pivoting; the bands' interaction matrix is well conditioned, every
/// band's own response dominating its row.
fn invert(matrix: &[[f64; 10]; 10], size: usize) -> [[f64; 10]; 10] {
    let mut left = *matrix;
    let mut right = [[0.; 10]; 10];
    for (i, row) in right.iter_mut().enumerate().take(size) {
        row[i] = 1.;
    }
    for column in 0..size {
        let pivot = (column..size)
            .max_by(|&a, &b| left[a][column].abs().total_cmp(&left[b][column].abs()))
            .unwrap_or(column);
        left.swap(column, pivot);
        right.swap(column, pivot);
        let scale = left[column][column];
        left[column].iter_mut().for_each(|value| *value /= scale);
        right[column].iter_mut().for_each(|value| *value /= scale);
        let (pivot_left, pivot_right) = (left[column], right[column]);
        for (row, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate().take(size) {
            if row == column {
                continue;
            }
            let factor = l[column];
            for (value, pivot) in l.iter_mut().zip(&pivot_left) {
                *value -= factor * pivot;
            }
            for (value, pivot) in r.iter_mut().zip(&pivot_right) {
                *value -= factor * pivot;
            }
        }
    }
    right
}

/// The equalizer of one output stream: its rate and channels are fixed, so
/// a stream at another rate builds its own with the filters for it.
pub struct Equalizer {
    rate: f64,
    channels: usize,
    widths: [f64; 10],
    /// The bands below half the sample rate, by index; the rest are skipped
    /// (spec 5).
    bands: [usize; 10],
    count: usize,
    /// Slider values to filter gains, over the bands in use.
    solve: [[f64; 10]; 10],
    /// The preamp and the bands, in dB: where the sliders are, and where the
    /// sound is on its way there.
    target: [f64; VALUES],
    current: [f64; VALUES],
    preamp: f64,
    filters: [Biquad; 10],
    /// Two state values per band and channel.
    state: Vec<[f64; 2]>,
    /// Frames until the next step of a move.
    countdown: usize,
    /// Flat and settled: the signal passes untouched.
    bypass: bool,
}

impl Equalizer {
    /// An equalizer for a stream at `rate` with `channels`, standing at
    /// `values` (the preamp first) from the start: a new stream doesn't
    /// glide in from flat.
    pub fn new(rate: u32, channels: usize, values: [f64; VALUES]) -> Equalizer {
        let rate = f64::from(rate.max(1));
        let widths = widths();
        let mut bands = [0; 10];
        let mut count = 0;
        for (index, &frequency) in BANDS.iter().enumerate() {
            if f64::from(frequency) < rate / 2. {
                bands[count] = index;
                count += 1;
            }
        }
        let mut interaction = [[0.; 10]; 10];
        for (row, &at) in bands[..count].iter().enumerate() {
            for (column, &band) in bands[..count].iter().enumerate() {
                let filter =
                    Biquad::peaking(f64::from(BANDS[band]), rate, PROTOTYPE_DB, widths[band]);
                interaction[row][column] =
                    filter.response_db(f64::from(BANDS[at]), rate) / PROTOTYPE_DB;
            }
        }
        let mut equalizer = Equalizer {
            rate,
            channels: channels.max(1),
            widths,
            bands,
            count,
            solve: invert(&interaction, count),
            target: values,
            current: values,
            preamp: 1.,
            filters: [Biquad::IDENTITY; 10],
            state: vec![[0.; 2]; channels.max(1) * 10],
            countdown: 0,
            bypass: true,
        };
        equalizer.rebuild();
        equalizer.bypass = equalizer.is_flat();
        equalizer
    }

    /// New slider values; the sound moves to them smoothly. Off is a flat
    /// curve.
    pub fn set(&mut self, values: [f64; VALUES]) {
        self.target = values;
        if !self.is_flat() {
            self.bypass = false;
        }
    }

    /// Whether the signal passes untouched.
    pub fn is_bypassed(&self) -> bool {
        self.bypass
    }

    /// The sliders are flat and the sound has got there.
    fn is_flat(&self) -> bool {
        self.target
            .iter()
            .chain(&self.current)
            .all(|&value| value == 0.)
    }

    /// Forget the signal: a seek or a new track starts from silence.
    pub fn reset(&mut self) {
        self.state.fill([0.; 2]);
    }

    /// The filters for the current values.
    fn rebuild(&mut self) {
        self.preamp = 10f64.powf(self.current[0] / 20.);
        let bands = &self.bands[..self.count];
        for ((filter, solve), &band) in self.filters.iter_mut().zip(&self.solve).zip(bands) {
            let gain: f64 = solve
                .iter()
                .zip(bands)
                .map(|(weight, &slider)| weight * self.current[1 + slider])
                .sum();
            *filter = if gain == 0. {
                Biquad::IDENTITY
            } else {
                Biquad::peaking(f64::from(BANDS[band]), self.rate, gain, self.widths[band])
            };
        }
    }

    /// One step of a move towards the sliders, every `BLOCK` frames.
    fn step(&mut self) {
        if self.current == self.target {
            return;
        }
        let most = DB_PER_SECOND * BLOCK as f64 / self.rate;
        for (current, &target) in self.current.iter_mut().zip(&self.target) {
            *current = if (target - *current).abs() <= most {
                target
            } else {
                *current + most.copysign(target - *current)
            };
        }
        self.rebuild();
    }

    /// Run one frame of `channels` samples through the filters.
    pub fn process(&mut self, frame: &mut [f32]) {
        if self.bypass {
            return;
        }
        if self.countdown == 0 {
            self.step();
            self.countdown = BLOCK;
        }
        self.countdown -= 1;
        for (channel, sample) in frame.iter_mut().enumerate().take(self.channels) {
            let mut x = f64::from(*sample) * self.preamp;
            let state = &mut self.state[channel * 10..channel * 10 + self.count];
            for (filter, z) in self.filters[..self.count].iter().zip(state) {
                // Transposed direct form II.
                let y = filter.b0 * x + z[0];
                z[0] = filter.b1 * x - filter.a1 * y + z[1];
                z[1] = filter.b2 * x - filter.a2 * y;
                x = y;
            }
            *sample = x as f32;
        }
        // Flat filters only let their last ringing out; once it is gone,
        // the signal passes untouched again.
        if self.is_flat()
            && self
                .state
                .iter()
                .all(|z| z[0].abs() < SETTLED && z[1].abs() < SETTLED)
        {
            self.reset();
            self.bypass = true;
        }
    }

    /// The whole equalizer's gain at `frequency` as it stands, in dB.
    #[cfg(test)]
    pub fn response_db(&self, frequency: f64) -> f64 {
        20. * self.preamp.log10()
            + self.filters[..self.count]
                .iter()
                .map(|filter| filter.response_db(frequency, self.rate))
                .sum::<f64>()
    }

    /// How many bands are in use at this rate.
    #[cfg(test)]
    pub fn bands_in_use(&self) -> usize {
        self.count
    }
}

/// The values the window's equalizer asks for: the preamp and the bands in
/// dB, or flat when it is off.
pub fn values(on: bool, preamp: f32, bands: &[f32; 10]) -> [f64; VALUES] {
    let mut values = [0.; VALUES];
    if on {
        values[0] = f64::from(preamp);
        for (value, &band) in values[1..].iter_mut().zip(bands) {
            *value = f64::from(band);
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::{BUILT_IN, Curve};

    fn curve_values(curve: &Curve) -> [f64; VALUES] {
        values(true, curve.preamp, &curve.bands)
    }

    fn sine(frequency: f32, rate: u32, amplitude: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| (std::f32::consts::TAU * frequency * i as f32 / rate as f32).sin() * amplitude)
            .collect()
    }

    fn run(eq: &mut Equalizer, samples: &mut [f32]) {
        for sample in samples.iter_mut() {
            eq.process(std::slice::from_mut(sample));
        }
    }

    fn assert_close(got: f64, want: f64) {
        assert!((got - want).abs() < 1e-12, "{got} != {want}");
    }

    /// Reference values computed from the cookbook's formulas in double
    /// precision outside the player.
    #[test]
    fn peaking_coefficients_match_the_cookbook() {
        let cases = [
            (
                (1000., 48_000., 6., 1.),
                [
                    1.0315775240355287,
                    -1.9199769137945122,
                    0.9049667948629195,
                    -1.9199769137945122,
                    0.9365443188984482,
                ],
            ),
            (
                (60., 44_100., -12., 1.5),
                [
                    0.9931208875870198,
                    -1.9815541750336216,
                    0.9885056933934632,
                    -1.9815541750336216,
                    0.9816265809804828,
                ],
            ),
            (
                (16_000., 44_100., 12., 0.2),
                [
                    1.2202221114258096,
                    1.2056990667505458,
                    0.632030948427181,
                    1.2056990667505458,
                    0.8522530598529905,
                ],
            ),
        ];
        for ((frequency, rate, gain, octaves), [b0, b1, b2, a1, a2]) in cases {
            let filter = Biquad::peaking(frequency, rate, gain, octaves);
            assert_close(filter.b0, b0);
            assert_close(filter.b1, b1);
            assert_close(filter.b2, b2);
            assert_close(filter.a1, a1);
            assert_close(filter.a2, a2);
            assert!((filter.response_db(frequency, rate) - gain).abs() < 1e-9);
        }
    }

    #[test]
    fn bands_are_as_wide_as_the_wider_gap_beside_them() {
        let widths = widths();
        // 60 Hz: one neighbour, 170 Hz an octave and a half away.
        assert!((widths[0] - 0.9 * (170f64 / 60.).log2()).abs() < 1e-12);
        // 1 kHz faces the octave and a half up to 3 kHz.
        assert!((widths[4] - 0.9 * 3f64.log2()).abs() < 1e-12);
        // 14 kHz sits between two close neighbours.
        assert!(widths[8] < 0.21, "{}", widths[8]);
    }

    /// One band raised: its frequency gets the slider's value, the other
    /// bands' frequencies stay where their sliders are.
    #[test]
    fn a_raised_band_is_heard_at_its_value_and_leaves_the_others() {
        let mut values = [0.; VALUES];
        values[1 + 4] = 6.;
        let eq = Equalizer::new(48_000, 2, values);
        assert!((eq.response_db(1000.) - 6.).abs() < 0.25, "1 kHz");
        for (band, &frequency) in BANDS.iter().enumerate() {
            if band != 4 {
                let at = eq.response_db(f64::from(frequency));
                assert!(at.abs() < 0.25, "{frequency} Hz: {at}");
            }
        }
        assert!(eq.response_db(20.).abs() < 0.1, "far below the bands");
    }

    /// Every built-in preset sounds as the graph draws it at the bands.
    #[test]
    fn presets_pass_through_every_slider() {
        for (name, curve) in BUILT_IN {
            let eq = Equalizer::new(44_100, 2, curve_values(&curve));
            for (band, &frequency) in BANDS.iter().enumerate() {
                let want = f64::from(curve.preamp + curve.bands[band]);
                let got = eq.response_db(f64::from(frequency));
                assert!(
                    (got - want).abs() < 0.3,
                    "{name} {frequency} Hz: {got} vs {want}"
                );
            }
        }
    }

    /// Neighbouring bands blend: every band at +6 dB is close to +6 dB all
    /// the way from 60 Hz to 16 kHz, without a hole in the wide gaps or a
    /// pile-up where 12, 14 and 16 kHz crowd together.
    #[test]
    fn neighbouring_bands_blend_into_a_level_curve() {
        let eq = Equalizer::new(48_000, 2, values(true, 0., &[6.; 10]));
        let (mut lowest, mut highest) = (f64::MAX, f64::MIN);
        let mut frequency = 60.;
        while frequency <= 16_000. {
            let at = eq.response_db(frequency);
            lowest = lowest.min(at);
            highest = highest.max(at);
            frequency *= 2f64.powf(1. / 48.);
        }
        assert!(lowest > 4., "{lowest}");
        assert!(highest < 6.5, "{highest}");
    }

    /// A band at or above half the sample rate is skipped; at a higher rate
    /// the same sliders build it again.
    #[test]
    fn bands_past_half_the_rate_are_skipped_and_come_back_at_a_higher_rate() {
        let mut bands = [0.; 10];
        bands[7] = 6.;
        bands[9] = 9.;
        let values = values(true, 0., &bands);
        let low = Equalizer::new(32_000, 2, values);
        assert_eq!(low.bands_in_use(), 9, "16 kHz is the Nyquist frequency");
        assert!((low.response_db(12_000.) - 6.).abs() < 0.3);
        let radio = Equalizer::new(22_050, 1, values);
        assert_eq!(radio.bands_in_use(), 7, "12, 14 and 16 kHz skipped");
        let high = Equalizer::new(48_000, 2, values);
        assert_eq!(high.bands_in_use(), 10);
        assert!((high.response_db(16_000.) - 9.).abs() < 0.3);
    }

    /// A band thrown from 0 to +12 dB at once: the level rises over
    /// milliseconds, and no sample moves from the one before by more than
    /// the raised tone itself does.
    #[test]
    fn a_jumping_slider_moves_the_sound_smoothly() {
        let rate = 48_000;
        let mut eq = Equalizer::new(rate, 1, [0.; VALUES]);
        let mut samples = sine(1000., rate, 0.2, rate as usize / 5);
        let mut raised = [0.; VALUES];
        raised[1 + 4] = 12.;
        eq.set(raised);
        run(&mut eq, &mut samples);
        let steps = |s: &[f32]| s.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        let settled = &samples[samples.len() / 2..];
        let biggest = steps(settled);
        assert!(
            steps(&samples) <= biggest * 1.01,
            "{} vs {biggest}",
            steps(&samples)
        );
        // 2 ms in, the band is on its way, not there.
        let early = samples[48..144].iter().fold(0f32, |m, s| m.max(s.abs()));
        let full = settled.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(early < full * 0.6, "{early} vs {full}");
        assert!((full / 0.2 - 10f32.powf(12. / 20.)).abs() < 0.2, "{full}");
    }

    /// Off, or on with every slider at 0, the samples come out as they went
    /// in, to the bit; turned off from a preset, the sound glides back and
    /// then passes untouched again.
    #[test]
    fn off_and_flat_change_no_sample() {
        let input = sine(440., 44_100, 0.9, 4410);
        for values in [values(false, -3., &BUILT_IN[0].1.bands), [0.; VALUES]] {
            let mut eq = Equalizer::new(44_100, 1, values);
            let mut samples = input.clone();
            run(&mut eq, &mut samples);
            assert!(eq.is_bypassed());
            assert_eq!(samples, input);
        }
        let mut eq = Equalizer::new(44_100, 1, curve_values(&BUILT_IN[0].1));
        let mut gliding = sine(440., 44_100, 0.9, 44_100);
        eq.set(values(false, 0., &[0.; 10]));
        run(&mut eq, &mut gliding);
        assert!(eq.is_bypassed(), "settled within a second");
        let mut after = input.clone();
        run(&mut eq, &mut after);
        assert_eq!(after, input);
    }

    #[test]
    fn the_preamp_scales_every_frequency() {
        let eq = Equalizer::new(48_000, 2, values(true, -6., &[0.; 10]));
        for frequency in [30., 1000., 20_000.] {
            assert!((eq.response_db(frequency) + 6.).abs() < 1e-9);
        }
    }
}

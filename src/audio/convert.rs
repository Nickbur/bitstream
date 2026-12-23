//! The track's sample rate converted to the device's (spec 9, high-quality
//! resampling), with rubato's sinc resampler: 128 taps with a Blackman
//! window, the same converter running on across gapless track changes at
//! the same rate, so the hand-over adds no edge of its own.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

/// Frames the resampler takes at a time.
const CHUNK: usize = 1024;

/// Converts interleaved frames of `channels` from a track's sample rate to
/// the device's. When the rates match, the frames pass through untouched.
pub struct RateConverter {
    resampler: Option<Async<f32>>,
    channels: usize,
    /// Output frames per input frame.
    ratio: f64,
    pending: Vec<f32>,
    chunk: Vec<f32>,
}

impl RateConverter {
    pub fn new(from: u32, to: u32, channels: usize) -> RateConverter {
        let channels = channels.max(1);
        let resampler = (from != to && from > 0 && to > 0).then(|| {
            let parameters = SincInterpolationParameters::new(128, WindowFunction::Blackman2)
                .oversampling_factor(128)
                .interpolation(SincInterpolationType::Cubic);
            Async::<f32>::new_sinc(
                f64::from(to) / f64::from(from),
                1.0,
                &parameters,
                CHUNK,
                channels,
                FixedAsync::Input,
            )
            .expect("valid resampler parameters")
        });
        RateConverter {
            resampler,
            channels,
            ratio: f64::from(to) / f64::from(from.max(1)),
            pending: Vec::new(),
            chunk: Vec::new(),
        }
    }

    /// Output frames the converter holds back: what it hands out lags its
    /// input by this much.
    pub fn delay(&self) -> usize {
        self.resampler
            .as_ref()
            .map_or(0, |resampler| resampler.output_delay())
    }

    /// Feed frames; append what is ready to play to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let Some(resampler) = &mut self.resampler else {
            out.extend_from_slice(input);
            return;
        };
        self.pending.extend_from_slice(input);
        while self.pending.len() / self.channels >= resampler.input_frames_next() {
            Self::run(
                resampler,
                self.channels,
                &mut self.pending,
                &mut self.chunk,
                None,
                out,
            );
        }
    }

    /// The end of the sound at this rate: push out the frames still inside
    /// the resampler.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let channels = self.channels;
        let Some(resampler) = &mut self.resampler else {
            return;
        };
        // The last chunk is padded with silence to the resampler's size; only
        // the converted frames and the resampler's delay are kept, so a track
        // ends where its sound does.
        let left = self.pending.len() / channels;
        let before = out.len();
        let wanted = (left as f64 * self.ratio).ceil() as usize + resampler.output_delay();
        let mut partial = left;
        // A chunk's worth of output can fall short of the last frames plus
        // the delay; another chunk of silence brings the rest out.
        for _ in 0..2 {
            Self::run(
                resampler,
                channels,
                &mut self.pending,
                &mut self.chunk,
                Some(partial),
                out,
            );
            if (out.len() - before) / channels >= wanted {
                break;
            }
            self.pending.clear();
            partial = 0;
        }
        out.truncate(before + wanted.min((out.len() - before) / channels) * channels);
        self.pending.clear();
    }

    /// One resampler step over the front of `pending`; `partial` frames
    /// when fewer than a whole chunk are left.
    fn run(
        resampler: &mut Async<f32>,
        channels: usize,
        pending: &mut Vec<f32>,
        chunk: &mut Vec<f32>,
        partial: Option<usize>,
        out: &mut Vec<f32>,
    ) {
        let frames_in = resampler.input_frames_next();
        if pending.len() < frames_in * channels {
            pending.resize(frames_in * channels, 0.);
        }
        let frames_out = resampler.output_frames_next();
        chunk.resize(frames_out * channels, 0.);
        let input = InterleavedSlice::new(&pending[..], channels, frames_in).expect("sized above");
        let mut output =
            InterleavedSlice::new_mut(&mut chunk[..], channels, frames_out).expect("sized");
        let indexing = Indexing {
            partial_len: partial,
            ..Indexing::default()
        };
        let (used, made) = resampler
            .process_into_buffer(&input, &mut output, Some(&indexing))
            .expect("buffers sized to the resampler's request");
        out.extend_from_slice(&chunk[..made * channels]);
        let consumed = partial.map_or(used, |n| n.min(used)) * channels;
        pending.drain(..consumed.min(pending.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_rates_pass_through() {
        let mut converter = RateConverter::new(48_000, 48_000, 2);
        let mut out = Vec::new();
        converter.process(&[0.5, -0.5], &mut out);
        converter.finish(&mut out);
        assert_eq!(out, [0.5, -0.5]);
        assert_eq!(converter.delay(), 0);
    }

    #[test]
    fn a_second_at_44_1_khz_becomes_a_second_at_48_khz() {
        let mut converter = RateConverter::new(44_100, 48_000, 2);
        let input: Vec<f32> = (0..44_100)
            .flat_map(|i| {
                let s = (2. * std::f32::consts::PI * 440. * i as f32 / 44_100.).sin() * 0.5;
                [s, s]
            })
            .collect();
        let mut out = Vec::new();
        for piece in input.chunks(2 * 700) {
            converter.process(piece, &mut out);
        }
        converter.finish(&mut out);
        let frames = out.len() / 2;
        assert!((48_000..48_300).contains(&frames), "{frames} frames");
        let peak = out.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((0.45..0.55).contains(&peak), "the level is kept: {peak}");
        assert!(converter.delay() > 0);
    }

    /// A last piece of almost a whole chunk: the end of the sound and the
    /// converter's delay come out in full, not cut at one chunk's output.
    #[test]
    fn the_end_of_the_sound_comes_out_whole() {
        let mut converter = RateConverter::new(44_100, 48_000, 1);
        let frames_in = 3 * CHUNK + 1000;
        let mut out = Vec::new();
        converter.process(&vec![0.25; frames_in], &mut out);
        converter.finish(&mut out);
        let wanted = (frames_in as f64 * 48_000. / 44_100.).ceil() as usize + converter.delay();
        // The chunks round their output a frame or so each; one chunk's worth
        // in the end lost about 45 frames.
        assert!(
            out.len().abs_diff(wanted) <= 4,
            "{} frames out, {wanted} wanted",
            out.len()
        );
    }

    /// Six channels stay six, each with its own signal: a 5.1 file at
    /// 96 kHz on a 48 kHz device.
    #[test]
    fn every_channel_is_converted_on_its_own() {
        let mut converter = RateConverter::new(96_000, 48_000, 6);
        let input: Vec<f32> = (0..9_600)
            .flat_map(|_| [0.1, 0.2, 0.3, 0., 0.5, 0.6])
            .collect();
        let mut out = Vec::new();
        converter.process(&input, &mut out);
        converter.finish(&mut out);
        assert_eq!(out.len() % 6, 0);
        let frames = out.len() / 6;
        assert!((4_700..5_100).contains(&frames), "{frames}");
        let middle = &out[(frames / 2) * 6..(frames / 2) * 6 + 6];
        for (got, want) in middle.iter().zip([0.1, 0.2, 0.3, 0., 0.5, 0.6]) {
            assert!((got - want).abs() < 0.01, "{middle:?}");
        }
    }

    /// DSD comes out of FFmpeg at 352.8 kHz with its noise far above
    /// hearing; brought down to 48 kHz, what lies past the new Nyquist
    /// frequency is filtered out instead of folding back into the sound.
    #[test]
    fn content_above_the_device_rate_is_filtered_out() {
        let rate = 352_800f32;
        let mut converter = RateConverter::new(352_800, 48_000, 1);
        let input: Vec<f32> = (0..35_280)
            .map(|i| (2. * std::f32::consts::PI * 40_000. * i as f32 / rate).sin() * 0.5)
            .collect();
        let mut out = Vec::new();
        converter.process(&input, &mut out);
        converter.finish(&mut out);
        let settled = &out[out.len() / 4..out.len() * 3 / 4];
        let peak = settled.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak < 0.01, "a 40 kHz tone is gone at 48 kHz: {peak}");
    }
}

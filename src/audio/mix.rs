//! What the audio callback does to each frame on its way out: the player's
//! own volume and balance (spec 3) on every channel of the device, the short
//! fade on pause and stop (spec 9), and the mono signal the visualization
//! reads.

use super::layout::{Side, Speaker};

/// The fade's length: long enough that pausing never clicks, short enough
/// that it feels instant.
pub const FADE_SECONDS: f32 = 0.012;

/// Left and right gains for a volume of 0..1 and a balance of -1 (left) to 1
/// (right). The volume slider is perceptual: its middle sounds about half as
/// loud, so the gain follows its square.
pub fn gains(volume: f32, balance: f32) -> (f32, f32) {
    let gain = volume.clamp(0., 1.).powi(2);
    let balance = balance.clamp(-1., 1.);
    let left = (1. - balance).min(1.);
    let right = (1. + balance).min(1.);
    (gain * left, gain * right)
}

/// The gain of each of the device's channels: the left side's speakers take
/// the left gain, the right side's the right one, and the centre ones (the
/// centre, the LFE) the mean of both, so a balance turned to one side
/// leaves the dialogue at half.
pub fn channel_gains(volume: f32, balance: f32, sides: &[Side], out: &mut [f32]) {
    let (left, right) = gains(volume, balance);
    for (gain, side) in out.iter_mut().zip(sides) {
        *gain = match side {
            Side::Left => left,
            Side::Right => right,
            Side::Middle => (left + right) * 0.5,
        };
    }
}

/// How much of each channel the visualization's mono signal takes. Stereo
/// gives (left + right) / 2, as the spectrum was tuned on; more channels
/// share so that uncorrelated ones read as loud as stereo does; the LFE
/// stays out, a spectrum from 40 Hz to 16 kHz doesn't show it.
pub fn tap_weights(speakers: &[Speaker]) -> Vec<f32> {
    let heard = speakers.iter().filter(|s| **s != Speaker::Lfe).count();
    let weight = match heard {
        0 => 0.,
        1 => 1.,
        n => 1. / (2. * n as f32).sqrt(),
    };
    speakers
        .iter()
        .map(|s| if *s == Speaker::Lfe { 0. } else { weight })
        .collect()
}

/// A gain that moves smoothly between silence and full level, one sample at
/// a time.
pub struct Fade {
    level: f32,
    step: f32,
}

impl Fade {
    pub fn new(sample_rate: u32) -> Fade {
        Fade {
            level: 0.,
            step: 1. / (FADE_SECONDS * sample_rate as f32).max(1.),
        }
    }

    /// The gain for the next sample, moving towards full when `up`.
    pub fn next(&mut self, up: bool) -> f32 {
        self.level = if up {
            (self.level + self.step).min(1.)
        } else {
            (self.level - self.step).max(0.)
        };
        self.level
    }

    /// Fully faded out: the callback can stop reading the signal.
    pub fn is_silent(&self) -> bool {
        self.level <= 0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::layout::device_speakers;

    #[test]
    fn volume_follows_a_curve_and_balance_turns_one_side_down() {
        assert_eq!(gains(1., 0.), (1., 1.));
        assert_eq!(gains(0.5, 0.), (0.25, 0.25));
        assert_eq!(gains(0., 0.), (0., 0.));
        assert_eq!(gains(1., -1.), (1., 0.), "all left");
        assert_eq!(gains(1., 0.5), (0.5, 1.));
        assert_eq!(gains(2., 3.), (0., 1.), "out-of-range values clamp");
    }

    #[test]
    fn every_channel_takes_the_gain_of_its_side() {
        let sides: Vec<Side> = device_speakers(6).iter().map(|s| s.side()).collect();
        let mut out = [9.; 6];
        channel_gains(1., -1., &sides, &mut out);
        assert_eq!(
            out,
            [1., 0., 0.5, 0.5, 1., 0.],
            "all left: the centre at half"
        );
        channel_gains(0.5, 0., &sides[..2], &mut out[..2]);
        assert_eq!(out[..2], [0.25, 0.25]);
    }

    #[test]
    fn the_visualization_hears_stereo_as_before_and_more_channels_as_loud() {
        assert_eq!(tap_weights(&device_speakers(2)), [0.5, 0.5]);
        assert_eq!(tap_weights(&device_speakers(1)), [1.]);
        let surround = tap_weights(&device_speakers(6));
        assert_eq!(surround[3], 0., "no LFE");
        let five = 1. / 10f32.sqrt();
        assert!((surround[0] - five).abs() < 1e-6, "{surround:?}");
    }

    #[test]
    fn the_fade_takes_its_time_both_ways() {
        let mut fade = Fade::new(1000);
        assert!(fade.is_silent());
        let steps = (FADE_SECONDS * 1000.).round() as usize;
        let mut level = 0.;
        for _ in 0..steps {
            level = fade.next(true);
        }
        assert!((level - 1.).abs() < 1e-4, "full after {steps} samples");
        assert_eq!(fade.next(true), 1., "and stays there");
        // One more step than the length covers the rounding of the step.
        for _ in 0..=steps {
            fade.next(false);
        }
        assert!(fade.is_silent());
    }
}

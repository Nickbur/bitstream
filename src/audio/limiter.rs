//! Clipping protection when the equalizer raises bands (spec 5): a peak
//! limiter that looks 2 ms ahead, so it turns the level down smoothly before
//! a peak instead of cutting the peak off. Below full scale it does nothing.
//!
//! The look-ahead is a delay the signal always passes through, the
//! equalizer on or off: a delay that came and went with it would jump the
//! sound by 2 ms, a click. A delayed sample is still the same sample, so Off
//! stays bit-perfect.
//!
//! How it can't miss a peak: each frame asks for the gain that brings it to
//! the ceiling; the gain used is the smallest asked for over the look-ahead
//! window, averaged over the look-ahead. Every value in that average is at
//! most the gain a peak asked for while the peak waits in the delay, so the
//! peak leaves the delay at the ceiling or under it.

/// The ceiling: a tenth of a decibel under full scale, so converting to the
/// device's integers never rounds past it.
pub const CEILING: f32 = 0.988_553;
/// How far ahead the limiter looks.
const LOOKAHEAD_SECONDS: f64 = 0.002;
/// How fast the level comes back after a peak.
const RELEASE_SECONDS: f64 = 0.08;
/// A gain this close to 1 is 1: the limiter has let go. A step of a
/// hundredth of a percent is 80 dB down, nothing to hear.
const LET_GO: f64 = 1e-4;

pub struct Limiter {
    channels: usize,
    lookahead: usize,
    /// The frames waiting in the delay, `lookahead` of them, oldest at
    /// `next`.
    delay: Vec<f32>,
    next: usize,
    /// The smallest gain asked for over the last `lookahead + 1` frames: a
    /// ring of (frame, gain) pairs with rising gains, the front the
    /// smallest.
    window: Vec<(u64, f32)>,
    front: usize,
    len: usize,
    frame: u64,
    /// In double precision: a release in single precision stalls short of 1.
    envelope: f64,
    release: f64,
    /// The last `lookahead` envelope values, their sum, and how many of
    /// them are under 1.
    recent: Vec<f64>,
    recent_next: usize,
    sum: f64,
    under: usize,
}

impl Limiter {
    pub fn new(rate: u32, channels: usize) -> Limiter {
        let rate = f64::from(rate.max(1));
        let channels = channels.max(1);
        let lookahead = ((rate * LOOKAHEAD_SECONDS).round() as usize).max(1);
        Limiter {
            channels,
            lookahead,
            delay: vec![0.; lookahead * channels],
            next: 0,
            window: vec![(0, 1.); lookahead + 1],
            front: 0,
            len: 0,
            frame: 0,
            envelope: 1.,
            release: 1. - (-1. / (RELEASE_SECONDS * rate)).exp(),
            recent: vec![1.; lookahead],
            recent_next: 0,
            sum: lookahead as f64,
            under: 0,
        }
    }

    /// Frames the sound comes out late.
    #[cfg(test)]
    pub fn lookahead(&self) -> usize {
        self.lookahead
    }

    /// Forget the signal: a seek or a new track starts from silence.
    pub fn reset(&mut self) {
        self.delay.fill(0.);
        self.next = 0;
        self.len = 0;
        self.envelope = 1.;
        self.recent.fill(1.);
        self.sum = self.lookahead as f64;
        self.under = 0;
    }

    /// Take one frame in and give the frame `lookahead` frames older back in
    /// its place, turned down where a peak needs it. `engaged`: the
    /// equalizer is changing the sound; otherwise the limiter lets go.
    pub fn process(&mut self, frame: &mut [f32], engaged: bool) {
        let peak = frame.iter().fold(0f32, |most, s| most.max(s.abs()));
        let asked = if engaged && peak > CEILING {
            CEILING / peak
        } else {
            1.
        };
        let smallest = f64::from(self.window_min(asked));
        self.envelope = if smallest < self.envelope {
            smallest
        } else {
            let rising = self.envelope + (smallest - self.envelope) * self.release;
            if smallest - rising < LET_GO {
                smallest
            } else {
                rising
            }
        };
        let gain = self.average(self.envelope);
        let start = self.next * self.channels;
        for (sample, waiting) in frame
            .iter_mut()
            .zip(&mut self.delay[start..start + self.channels])
        {
            let out = if gain == 1. {
                *waiting
            } else {
                *waiting * gain
            };
            *waiting = *sample;
            *sample = out;
        }
        self.next = (self.next + 1) % self.lookahead;
    }

    /// Add this frame's gain to the window; the smallest in it.
    fn window_min(&mut self, asked: f32) -> f32 {
        let size = self.window.len();
        while self.len > 0 && self.window[self.front].0 + (self.lookahead as u64) < self.frame {
            self.front = (self.front + 1) % size;
            self.len -= 1;
        }
        while self.len > 0 && self.window[(self.front + self.len - 1) % size].1 >= asked {
            self.len -= 1;
        }
        self.window[(self.front + self.len) % size] = (self.frame, asked);
        self.len += 1;
        self.frame += 1;
        self.window[self.front].1
    }

    /// The mean of the last `lookahead` envelope values; exactly 1 when all
    /// of them are.
    fn average(&mut self, envelope: f64) -> f32 {
        let old = std::mem::replace(&mut self.recent[self.recent_next], envelope);
        self.recent_next = (self.recent_next + 1) % self.lookahead;
        self.sum += envelope - old;
        self.under = self.under + usize::from(envelope < 1.) - usize::from(old < 1.);
        if self.under == 0 {
            self.sum = self.lookahead as f64;
            1.
        } else {
            (self.sum / self.lookahead as f64) as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amplitude: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| (std::f32::consts::TAU * 60. * i as f32 / 48_000.).sin() * amplitude)
            .collect()
    }

    fn run(limiter: &mut Limiter, samples: &[f32], engaged: bool) -> Vec<f32> {
        samples
            .iter()
            .map(|&sample| {
                let mut frame = [sample];
                limiter.process(&mut frame, engaged);
                frame[0]
            })
            .collect()
    }

    #[test]
    fn the_look_ahead_is_two_milliseconds() {
        assert_eq!(Limiter::new(48_000, 2).lookahead(), 96);
        assert_eq!(Limiter::new(44_100, 2).lookahead(), 88);
        assert_eq!(Limiter::new(384_000, 8).lookahead(), 768);
    }

    /// Under the ceiling the sound only comes out later, sample for sample.
    #[test]
    fn a_signal_under_the_ceiling_passes_unchanged() {
        let mut limiter = Limiter::new(48_000, 1);
        let input = sine(0.95, 9600);
        let out = run(&mut limiter, &input, true);
        let late = limiter.lookahead();
        assert!(out[..late].iter().all(|&s| s == 0.));
        assert_eq!(out[late..], input[..input.len() - late]);
    }

    /// A 60 Hz tone raised 12 dB past full scale never passes the ceiling,
    /// and isn't turned down further than it has to be.
    #[test]
    fn a_raised_band_never_clips() {
        let mut limiter = Limiter::new(48_000, 2);
        let mut highest = 0f32;
        for sample in sine(3.98, 48_000) {
            let mut frame = [sample, -sample];
            limiter.process(&mut frame, true);
            highest = highest.max(frame[0].abs()).max(frame[1].abs());
        }
        // Single-precision rounding may land one step past the ceiling,
        // still far under full scale.
        assert!(highest <= CEILING + f32::EPSILON, "{highest}");
        assert!(highest > CEILING * 0.95, "{highest}");
    }

    /// One loud peak: the level dips around it and comes all the way back,
    /// after which the signal passes untouched again.
    #[test]
    fn the_level_comes_back_after_a_peak() {
        let mut limiter = Limiter::new(48_000, 1);
        let mut input = sine(0.5, 96_000);
        input[4800] = 4.;
        let out = run(&mut limiter, &input, true);
        let late = limiter.lookahead();
        assert!(out.iter().all(|s| s.abs() <= CEILING + f32::EPSILON));
        assert!(
            (out[4800 + late] - CEILING).abs() < 1e-3,
            "{}",
            out[4800 + late]
        );
        let tail = 48_000;
        assert_eq!(out[tail + late..], input[tail..input.len() - late]);
    }

    /// With the equalizer flat or off the limiter lets go: even a sample
    /// past full scale from a decoder comes out as it went in.
    #[test]
    fn let_go_it_changes_no_sample() {
        let mut limiter = Limiter::new(44_100, 1);
        let input: Vec<f32> = sine(1.05, 4410);
        let out = run(&mut limiter, &input, false);
        let late = limiter.lookahead();
        assert_eq!(out[late..], input[..input.len() - late]);
    }

    #[test]
    fn reset_forgets_the_waiting_frames() {
        let mut limiter = Limiter::new(48_000, 1);
        run(&mut limiter, &sine(3., 480), true);
        limiter.reset();
        let out = run(&mut limiter, &[0.25; 200], true);
        assert!(out[..limiter.lookahead()].iter().all(|&s| s == 0.));
        assert!(out[limiter.lookahead()..].iter().all(|&s| s == 0.25));
    }
}

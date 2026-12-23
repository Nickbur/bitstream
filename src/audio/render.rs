//! What happens to the sound on its way to the device, in the audio
//! callback or the exclusive-mode thread (spec 3, 4, 5, 9): frames taken
//! from the ring buffer, the equalizer and its clipping protection, the
//! visualization's tap after them, the fade on pause and stop, the player's
//! own volume and balance. Everything it needs is allocated up front: the
//! callback never allocates and never waits on a lock.

use super::equalizer::Equalizer;
use super::layout::{Side, device_speakers};
use super::limiter::Limiter;
use super::mix::{Fade, channel_gains, tap_weights};
use super::{Shared, Status};
use rtrb::Consumer;
use std::sync::atomic::Ordering;

pub struct Render {
    channels: usize,
    sides: Vec<Side>,
    weights: Vec<f32>,
    gains: Vec<f32>,
    fade: Fade,
    frame: Vec<f32>,
    equalizer: Equalizer,
    limiter: Limiter,
    /// The equalizer settings last taken from the window.
    eq_version: u64,
}

impl Render {
    /// The work for a stream at `rate` with `channels`, the equalizer
    /// standing where the window last set it.
    pub fn new(rate: u32, channels: usize, shared: &Shared) -> Render {
        let channels = channels.max(1);
        let speakers = device_speakers(channels);
        Render {
            channels,
            sides: speakers.iter().map(|s| s.side()).collect(),
            weights: tap_weights(&speakers),
            gains: vec![0.; channels],
            fade: Fade::new(rate),
            frame: vec![0.; channels],
            equalizer: Equalizer::new(rate, channels, shared.equalizer.values()),
            limiter: Limiter::new(rate, channels),
            eq_version: shared.equalizer.version(),
        }
    }

    /// Fill `out`, interleaved frames of the device's channels, from
    /// `consumer`.
    pub fn fill(&mut self, shared: &Shared, consumer: &mut Consumer<f32>, out: &mut [f32]) {
        if shared.flush.load(Ordering::Acquire) {
            while consumer.pop().is_ok() {}
            self.equalizer.reset();
            self.limiter.reset();
            shared.flush.store(false, Ordering::Release);
        }
        let version = shared.equalizer.version();
        if version != self.eq_version {
            self.eq_version = version;
            self.equalizer.set(shared.equalizer.values());
        }
        // A flush on its way fades out like a pause, so the sound cut off
        // doesn't click.
        let playing = shared.status() == Status::Playing && !shared.ducking.load(Ordering::Acquire);
        let tap_wanted = shared.tap_wanted.load(Ordering::Relaxed);
        channel_gains(
            shared.volume(),
            shared.balance(),
            &self.sides,
            &mut self.gains,
        );
        let mut taken = 0u64;
        for out in out.chunks_mut(self.channels) {
            let level = self.fade.next(playing);
            if self.fade.is_silent() {
                // Paused or stopped: silence, and the tap falls quiet so the
                // visualization does too. The equalizer and the limiter keep
                // their place in the sound for when it goes on.
                self.frame.fill(0.);
                if tap_wanted {
                    shared.tap.push(0.);
                }
            } else {
                if consumer.slots() >= self.channels {
                    taken += 1;
                    for sample in self.frame.iter_mut() {
                        *sample = consumer.pop().unwrap_or(0.);
                    }
                } else {
                    self.frame.fill(0.);
                }
                self.equalizer.process(&mut self.frame);
                self.limiter
                    .process(&mut self.frame, !self.equalizer.is_bypassed());
                // The visualization shows the sound after the equalizer
                // (spec 4), before the volume.
                let mono: f32 = self
                    .frame
                    .iter()
                    .zip(&self.weights)
                    .map(|(s, w)| s * w)
                    .sum();
                if tap_wanted {
                    shared.tap.push(mono * level);
                }
                for (sample, gain) in self.frame.iter_mut().zip(&self.gains) {
                    *sample *= gain * level;
                }
            }
            out.copy_from_slice(&self.frame);
        }
        shared.played.fetch_add(taken, Ordering::Relaxed);
        shared
            .audible
            .store(!self.fade.is_silent(), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::equalizer::VALUES;
    use rtrb::RingBuffer;

    fn playing(volume: f32) -> Shared {
        let shared = Shared::new(volume, 0.);
        shared.set_status(Status::Playing);
        shared
    }

    fn stereo_sine(frequency: f32, amplitude: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (std::f32::consts::TAU * frequency * i as f32 / 48_000.).sin() * amplitude;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn a_tap_nobody_reads_is_left_alone() {
        let shared = playing(1.);
        shared.tap_wanted.store(false, Ordering::Relaxed);
        render(&shared, &stereo_sine(440., 0.5, 2_000));
        let mut heard = [9.; 64];
        shared.tap.latest(&mut heard);
        assert!(heard.iter().all(|&s| s == 0.), "nothing was written");
        shared.tap_wanted.store(true, Ordering::Relaxed);
        render(&shared, &stereo_sine(440., 0.5, 2_000));
        shared.tap.latest(&mut heard);
        assert!(heard.iter().any(|&s| s.abs() > 0.1), "the tap fills again");
    }

    /// Before a flush the sound fades out as on a pause, takes nothing more
    /// from the buffer once silent, and says it is silent; after it, the new
    /// sound fades in.
    #[test]
    fn a_flush_on_its_way_fades_the_sound_out_first() {
        let shared = playing(1.);
        let input = stereo_sine(997., 0.9, 9600);
        let (mut producer, mut consumer) = RingBuffer::new(input.len());
        for &sample in &input {
            producer.push(sample).unwrap();
        }
        let mut render = Render::new(48_000, 2, &shared);
        let mut out = vec![0.; 2 * 2400];
        render.fill(&shared, &mut consumer, &mut out);
        assert!(shared.audible.load(Ordering::Relaxed));
        shared.ducking.store(true, Ordering::Relaxed);
        render.fill(&shared, &mut consumer, &mut out);
        let fade = 2 * 600;
        let steps = out[..fade].windows(2).map(|pair| (pair[1] - pair[0]).abs());
        assert!(steps.fold(0f32, f32::max) < 0.2, "no jump while it fades");
        assert!(
            out[fade..].iter().all(|&s| s == 0.),
            "silent after the fade"
        );
        assert!(!shared.audible.load(Ordering::Relaxed));
        let taken = shared.played.load(Ordering::Relaxed);
        render.fill(&shared, &mut consumer, &mut out);
        assert_eq!(
            shared.played.load(Ordering::Relaxed),
            taken,
            "nothing more taken"
        );
        shared.ducking.store(false, Ordering::Relaxed);
        render.fill(&shared, &mut consumer, &mut out);
        assert!(
            out[..8].iter().all(|s| s.abs() < 0.01),
            "the sound comes back from silence"
        );
        assert!(shared.audible.load(Ordering::Relaxed));
    }

    /// Push `input` and render as many frames, in callback-sized pieces.
    fn render(shared: &Shared, input: &[f32]) -> Vec<f32> {
        let (mut producer, mut consumer) = RingBuffer::new(input.len());
        for &sample in input {
            producer.push(sample).unwrap();
        }
        let mut render = Render::new(48_000, 2, shared);
        let mut out = vec![0.; input.len()];
        for piece in out.chunks_mut(2 * 441) {
            render.fill(shared, &mut consumer, piece);
        }
        out
    }

    /// Full volume, balance in the middle, the equalizer flat: once the
    /// fade-in at the start is over, every sample reaches the device as it
    /// left the decoder, 2 ms later.
    #[test]
    fn at_unity_the_samples_pass_untouched() {
        let shared = playing(1.);
        let input = stereo_sine(997., 0.99, 9600);
        let out = render(&shared, &input);
        let late = 2 * Limiter::new(48_000, 2).lookahead();
        let faded = 2 * 600;
        assert_eq!(out[faded + late..], input[faded..input.len() - late]);
        assert_eq!(shared.played.load(Ordering::Relaxed), 9600);
    }

    /// The tap reads the sound after the equalizer and before the volume: a
    /// band cut by 12 dB shows a quarter of the level, at any volume.
    #[test]
    fn the_visualization_reads_the_sound_after_the_equalizer() {
        let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        let input = stereo_sine(1000., 0.5, 14_400);
        let mut tapped = [0f32; 4800];
        let shared = playing(0.3);
        render(&shared, &input);
        shared.tap.latest(&mut tapped);
        let plain = rms(&tapped);
        assert!((plain - 0.5 / 2f32.sqrt()).abs() < 0.01, "{plain}");

        let shared = playing(0.3);
        let mut bands = [0.; 10];
        bands[4] = -12.;
        shared.equalizer.set(true, 0., &bands);
        render(&shared, &input);
        shared.tap.latest(&mut tapped);
        let ratio = rms(&tapped) / plain;
        let quarter = 10f32.powf(-12. / 20.);
        assert!((ratio / quarter - 1.).abs() < 0.1, "{ratio}");
    }

    /// The window turns the equalizer off: the callback takes the change at
    /// its next run.
    #[test]
    fn the_callback_follows_the_window_equalizer() {
        let shared = playing(1.);
        let mut render = Render::new(48_000, 2, &shared);
        assert!(render.equalizer.is_bypassed());
        shared.equalizer.set(true, 3., &[0.; 10]);
        let (_, mut consumer) = RingBuffer::<f32>::new(4);
        render.fill(&shared, &mut consumer, &mut [0.; 4]);
        assert!(!render.equalizer.is_bypassed());
        assert_eq!(shared.equalizer.values()[0], 3.);
        shared.equalizer.set(false, 3., &[0.; 10]);
        assert_eq!(shared.equalizer.values(), [0.; VALUES], "off is flat");
    }

    /// A seek drops what was buffered, and the 2 ms waiting in the limiter
    /// with it: no old sound after the jump.
    #[test]
    fn a_flush_forgets_the_sound_in_flight() {
        let shared = playing(1.);
        let (mut producer, mut consumer) = RingBuffer::new(4800);
        let mut render = Render::new(48_000, 2, &shared);
        for _ in 0..4800 {
            producer.push(0.5).unwrap();
        }
        render.fill(&shared, &mut consumer, &mut [0.; 2400]);
        shared.flush.store(true, Ordering::Release);
        let mut out = [1.; 200];
        render.fill(&shared, &mut consumer, &mut out);
        assert_eq!(consumer.slots(), 0);
        assert!(out.iter().all(|&s| s == 0.), "{out:?}");
    }
}

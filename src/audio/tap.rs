//! The visualization's tap: the last few thousand samples that reached the
//! speakers, mono, written by the audio callback and read by the display
//! each frame. Lock-free, so the callback never waits for the window; a frame
//! that reads while the callback writes gets a few new samples among old
//! ones, which a visualization can't show.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub struct Tap {
    samples: Box<[AtomicU32]>,
    /// How many samples were ever written; the next one goes to this index
    /// modulo the capacity.
    written: AtomicUsize,
}

impl Tap {
    pub fn new(capacity: usize) -> Tap {
        Tap {
            samples: (0..capacity).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
        }
    }

    pub fn push(&self, sample: f32) {
        let at = self.written.load(Ordering::Relaxed);
        self.samples[at % self.samples.len()].store(sample.to_bits(), Ordering::Relaxed);
        self.written.store(at.wrapping_add(1), Ordering::Release);
    }

    /// Fill `out` with the latest samples, oldest first. Before enough were
    /// written, the start is silence.
    pub fn latest(&self, out: &mut [f32]) {
        let written = self.written.load(Ordering::Acquire);
        let capacity = self.samples.len();
        let wanted = out.len().min(capacity);
        out.fill(0.);
        let available = written.min(wanted);
        let skip = out.len() - available;
        for (i, slot) in out[skip..].iter_mut().enumerate() {
            let index = (written - available + i) % capacity;
            *slot = f32::from_bits(self.samples[index].load(Ordering::Relaxed));
        }
    }

    /// Forget everything: a new track starts from silence.
    pub fn clear(&self) {
        for sample in self.samples.iter() {
            sample.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Tap;

    #[test]
    fn the_latest_samples_come_out_oldest_first() {
        let tap = Tap::new(4);
        for sample in [1., 2., 3., 4., 5., 6.] {
            tap.push(sample);
        }
        let mut out = [0.; 3];
        tap.latest(&mut out);
        assert_eq!(out, [4., 5., 6.]);
    }

    #[test]
    fn too_few_samples_start_with_silence() {
        let tap = Tap::new(8);
        tap.push(0.5);
        tap.push(-0.5);
        let mut out = [9.; 4];
        tap.latest(&mut out);
        assert_eq!(out, [0., 0., 0.5, -0.5]);
    }

    #[test]
    fn asking_for_more_than_it_holds_gives_what_it_holds() {
        let tap = Tap::new(2);
        for sample in [1., 2., 3.] {
            tap.push(sample);
        }
        let mut out = [9.; 4];
        tap.latest(&mut out);
        assert_eq!(out, [0., 0., 2., 3.]);
    }

    #[test]
    fn clearing_silences_the_tap() {
        let tap = Tap::new(4);
        tap.push(0.8);
        tap.clear();
        let mut out = [9.; 2];
        tap.latest(&mut out);
        assert_eq!(out, [0., 0.]);
    }
}

//! The bitrate a compressed file has right now (spec 3, stream info): the
//! bits of the packets that make up the last second of what is heard, as
//! Winamp shows it for variable-bitrate files. The decoder notes what each
//! decoded block cost in bytes and where in the file it lies; the window
//! asks for the value at the position the speakers have reached, not at the
//! decoder's, which runs ahead in the ring buffer.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// How much of what is heard the value averages over.
const WINDOW: f64 = 1.;
/// Less sound than this gives no value: the first block of a file carries the
/// bytes of the headers and the decoder's priming for a few milliseconds of
/// sound, which would read as thousands of kbps.
const LEAST: f64 = 0.25;
/// How much decoded sound is remembered, far more than the ring buffer holds
/// ahead of the speakers.
const KEEP: f64 = 30.;

struct Span {
    start: f64,
    secs: f64,
    bytes: u64,
}

/// Blocks of one file in order, each with the compressed bytes it came from.
#[derive(Default)]
pub struct BitrateWindow {
    spans: VecDeque<Span>,
}

impl BitrateWindow {
    /// A block of `secs` seconds that starts `start` seconds into its file
    /// and came from `bytes` bytes of packets. A block that starts before
    /// the last one is a seek or a new file: what was noted is stale.
    pub fn push(&mut self, start: f64, secs: f64, bytes: u64) {
        while self.spans.back().is_some_and(|last| last.start >= start) {
            self.spans.pop_back();
        }
        self.spans.push_back(Span { start, secs, bytes });
        while self
            .spans
            .front()
            .is_some_and(|first| first.start + first.secs < start - KEEP)
        {
            self.spans.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.spans.clear();
    }

    /// The kbps of the blocks heard in the second up to `position` seconds
    /// into the file; none when no block lies there.
    pub fn kbps_at(&self, position: f64) -> Option<u32> {
        let (mut secs, mut bytes) = (0., 0_u64);
        for span in self
            .spans
            .iter()
            .filter(|span| span.start <= position && span.start + span.secs > position - WINDOW)
        {
            secs += span.secs;
            bytes += span.bytes;
        }
        (secs >= LEAST && bytes > 0).then(|| (bytes as f64 * 8. / secs / 1000.).round() as u32)
    }
}

/// The window the decoder thread fills and the window's side reads.
#[derive(Default)]
pub struct LiveBitrate(Mutex<BitrateWindow>);

impl LiveBitrate {
    fn window(&self) -> std::sync::MutexGuard<'_, BitrateWindow> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn push(&self, start: f64, secs: f64, bytes: u64) {
        self.window().push(start, secs, bytes);
    }

    pub fn clear(&self) {
        self.window().clear();
    }

    pub fn kbps_at(&self, position: f64) -> Option<u32> {
        self.window().kbps_at(position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 26 ms blocks like MP3 frames, `bytes_of(n)` bytes for the n-th.
    fn fill(window: &mut BitrateWindow, blocks: usize, bytes_of: impl Fn(usize) -> u64) {
        for n in 0..blocks {
            window.push(n as f64 * 0.026, 0.026, bytes_of(n));
        }
    }

    #[test]
    fn a_constant_stream_stays_at_its_rate() {
        let mut window = BitrateWindow::default();
        // 104 bytes per 26 ms is 32 kbps.
        fill(&mut window, 400, |_| 104);
        for position in [0.5, 3., 9.9] {
            assert_eq!(window.kbps_at(position), Some(32));
        }
    }

    #[test]
    fn a_variable_stream_moves_with_what_is_heard() {
        let mut window = BitrateWindow::default();
        // Two seconds of 64 kbps, then two of 192 kbps.
        fill(&mut window, 154, |n| if n < 77 { 208 } else { 624 });
        assert_eq!(window.kbps_at(1.9), Some(64));
        assert_eq!(window.kbps_at(3.9), Some(192));
        let between = window.kbps_at(2.5).unwrap();
        assert!((64..192).contains(&between), "{between}");
    }

    #[test]
    fn the_window_forgets_what_is_older_than_a_second() {
        let mut window = BitrateWindow::default();
        fill(&mut window, 154, |n| if n < 77 { 208 } else { 624 });
        // A second after the change the old rate is out of the average.
        assert_eq!(window.kbps_at(3.1), Some(192));
        assert_eq!(window.kbps_at(2.), Some(64));
    }

    #[test]
    fn the_decoder_running_ahead_does_not_change_what_is_heard() {
        let mut window = BitrateWindow::default();
        fill(&mut window, 154, |n| if n < 77 { 208 } else { 624 });
        assert_eq!(window.kbps_at(1.), Some(64));
    }

    #[test]
    fn a_seek_or_a_new_file_drops_the_stale_blocks() {
        let mut window = BitrateWindow::default();
        fill(&mut window, 100, |_| 208);
        window.push(0.5, 0.026, 624);
        assert_eq!(
            window.kbps_at(2.6),
            None,
            "the blocks past the jump are gone"
        );
        window.clear();
        assert_eq!(window.kbps_at(0.5), None);
    }

    #[test]
    fn nothing_noted_or_nothing_in_reach_gives_no_value() {
        let mut window = BitrateWindow::default();
        assert_eq!(window.kbps_at(1.), None);
        window.push(10., 0.026, 0);
        assert_eq!(window.kbps_at(10.), None, "no bytes: PCM or a silent block");
        window.push(20., 0.026, 104);
        assert_eq!(window.kbps_at(5.), None, "that is not yet heard");
    }

    #[test]
    fn the_first_few_milliseconds_give_no_value() {
        let mut window = BitrateWindow::default();
        window.push(0., 0.026, 5_000);
        assert_eq!(window.kbps_at(0.), None);
        fill(&mut window, 20, |_| 104);
        assert!(window.kbps_at(0.5).is_some());
    }

    #[test]
    fn old_blocks_are_not_kept_for_ever() {
        let mut window = BitrateWindow::default();
        fill(&mut window, 4_000, |_| 104);
        assert!(window.spans.len() < 1_400, "{}", window.spans.len());
    }
}

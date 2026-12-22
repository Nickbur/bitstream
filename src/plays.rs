//! How many times each track played and when it last did (spec 9, BS61), so
//! a caller from outside can find what hasn't been heard in a while. It stays
//! on this computer, in `plays.json` of the data folder, under the track's
//! key: a track that leaves the playlist and comes back keeps its plays.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// A play counts after this much of the track, or after half of it.
const ENOUGH: f64 = 240.;
/// Two looks further apart than this had something between them that wasn't
/// listening: the computer slept.
const LOOK: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Play {
    pub count: u32,
    /// In Unix seconds.
    pub last: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Plays(BTreeMap<String, Play>);

impl Plays {
    /// The plays kept so far; none when there is no file or it can't be read.
    pub fn load(path: &Path) -> Plays {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Plays::default(),
            Err(e) => {
                log::warn!("cannot read {}: {e}", path.display());
                return Plays::default();
            }
        };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            log::warn!("cannot parse {}: {e}", path.display());
            Plays::default()
        })
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).context("serialize the plays")
    }

    pub fn add(&mut self, key: &str, now: u64) {
        let play = self.0.entry(key.to_string()).or_default();
        play.count += 1;
        play.last = now;
    }

    pub fn of(&self, key: &str) -> Option<Play> {
        self.0.get(key).copied()
    }
}

/// How much of the track playing was heard, pauses and skipped parts left
/// out.
#[derive(Debug)]
pub struct Listening {
    pub key: String,
    heard: f64,
    counted: bool,
    /// The last look, while the track was playing.
    since: Option<Instant>,
}

impl Listening {
    pub fn to(key: String) -> Listening {
        Listening {
            key,
            heard: 0.,
            counted: false,
            since: None,
        }
    }

    /// Look at the track, `length` seconds long when that is known: true
    /// once, when enough of it was heard for a play.
    pub fn hear(&mut self, playing: bool, length: Option<f64>, now: Instant) -> bool {
        if let Some(since) = self.since {
            let passed = now.saturating_duration_since(since);
            if passed <= LOOK {
                self.heard += passed.as_secs_f64();
            }
        }
        self.since = playing.then_some(now);
        let enough = length
            .filter(|length| *length > 0.)
            .map_or(ENOUGH, |length| (length / 2.).min(ENOUGH));
        if self.counted || self.heard < enough {
            return false;
        }
        self.counted = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Look every second for `secs`, playing or not: how many plays counted.
    fn listen(
        to: &mut Listening,
        playing: bool,
        length: Option<f64>,
        from: &mut Instant,
        secs: u64,
    ) -> usize {
        (0..secs)
            .filter(|_| {
                *from += Duration::from_secs(1);
                to.hear(playing, length, *from)
            })
            .count()
    }

    #[test]
    fn half_of_a_track_counts_once() {
        let mut now = Instant::now();
        let mut track = Listening::to("a".into());
        track.hear(true, Some(60.), now);
        assert_eq!(listen(&mut track, true, Some(60.), &mut now, 29), 0);
        assert_eq!(listen(&mut track, true, Some(60.), &mut now, 31), 1);
    }

    #[test]
    fn four_minutes_are_enough_of_a_long_track_or_of_one_with_no_length() {
        for length in [Some(3600.), None, Some(0.)] {
            let mut now = Instant::now();
            let mut track = Listening::to("a".into());
            track.hear(true, length, now);
            assert_eq!(listen(&mut track, true, length, &mut now, 239), 0);
            assert_eq!(listen(&mut track, true, length, &mut now, 1), 1);
        }
    }

    #[test]
    fn a_pause_and_a_computer_that_slept_are_not_listening() {
        let mut now = Instant::now();
        let mut track = Listening::to("a".into());
        track.hear(true, Some(60.), now);
        assert_eq!(listen(&mut track, true, Some(60.), &mut now, 20), 0);
        track.hear(false, Some(60.), now);
        assert_eq!(listen(&mut track, false, Some(60.), &mut now, 500), 0);
        track.hear(true, Some(60.), now);
        now += Duration::from_secs(8 * 3600);
        assert!(!track.hear(true, Some(60.), now));
        assert_eq!(listen(&mut track, true, Some(60.), &mut now, 9), 0);
        assert_eq!(listen(&mut track, true, Some(60.), &mut now, 1), 1);
    }

    #[test]
    fn plays_add_up_and_come_back_from_their_file() {
        let path =
            std::env::temp_dir().join(format!("bitstream-plays-{}.json", std::process::id()));
        assert_eq!(Plays::load(&path), Plays::default());
        let mut plays = Plays::default();
        plays.add("D:/Music/Gloria.flac#2", 1_000);
        plays.add("D:/Music/Gloria.flac#2", 2_000);
        plays.add("D:/Music/Obijmy.mp3", 1_500);
        std::fs::write(&path, plays.to_json().expect("plain data")).expect("a temp file");
        let back = Plays::load(&path);
        assert_eq!(back, plays);
        assert_eq!(
            back.of("D:/Music/Gloria.flac#2"),
            Some(Play {
                count: 2,
                last: 2_000
            })
        );
        assert_eq!(back.of("D:/Music/Vesna.mp3"), None);
        std::fs::write(&path, "[1, 2").expect("a temp file");
        assert_eq!(Plays::load(&path), Plays::default());
        let _ = std::fs::remove_file(&path);
    }
}

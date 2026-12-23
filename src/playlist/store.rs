//! The playlist kept between launches (spec 6): `playlist.json` in the data
//! folder, with each track's tags and length, so a long list opens at once
//! without reading every file again.
//!
//! The window turns the list into text when it changes and writes it off its
//! thread; a missing or broken file means an empty playlist, never a player
//! that doesn't start. A broken one is kept aside.

use super::{Entry, Location, Round, Span};
use crate::media::TrackMeta;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Serialize, Deserialize)]
struct Saved {
    entries: Vec<SavedEntry>,
    /// The shuffle round, by position in `entries` (spec 3, BS32).
    #[serde(default, skip_serializing_if = "Round::is_empty")]
    round: Round,
}

#[derive(Serialize, Deserialize)]
struct SavedEntry {
    location: Location,
    #[serde(default)]
    meta: TrackMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    span: Option<Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sheet: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    song: Option<u32>,
    /// Its tags were not read when the list was saved: the next run reads
    /// them (BS49).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unread: bool,
}

/// The playlist and its shuffle round as the text of its file.
pub fn to_json(entries: &[Entry], round: &Round) -> Result<String> {
    let saved = Saved {
        round: round.clone(),
        entries: entries
            .iter()
            .map(|entry| SavedEntry {
                location: entry.location.clone(),
                meta: entry.meta.clone(),
                span: entry.span,
                sheet: entry.sheet.clone(),
                song: entry.song,
                unread: entry.unread,
            })
            .collect(),
    };
    serde_json::to_string(&saved).context("serialize the playlist")
}

/// Writes the playlist's file from any thread, one write at a time and never
/// an older list over a newer one.
#[derive(Clone, Default)]
pub struct Writer(Arc<Order>);

#[derive(Default)]
struct Order {
    /// The number of the newest list handed out to be written.
    taken: AtomicU64,
    /// The number of the newest list on the disk; held while writing.
    written: Mutex<u64>,
}

impl Writer {
    /// The number of a list about to be written, taken as it is turned into
    /// text.
    pub fn number(&self) -> u64 {
        self.0.taken.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn write(&self, number: u64, path: &Path, json: &str) -> Result<()> {
        let mut written = self
            .0
            .written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if number > *written {
            crate::config::write_atomic(path, json)?;
            *written = number;
        }
        Ok(())
    }

    /// Whether the newest list is not on the disk. Waits for a write that is
    /// under way.
    pub fn behind(&self) -> bool {
        let written = self
            .0
            .written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *written < self.0.taken.load(Ordering::Relaxed)
    }
}

/// The saved playlist and its shuffle round, or none when there is no file
/// yet or it can't be read.
pub fn load_with_round(path: &Path) -> (Vec<Entry>, Round) {
    let Some(saved) = crate::config::read_data(path, |text| serde_json::from_str::<Saved>(text))
    else {
        return Default::default();
    };
    let entries = saved
        .entries
        .into_iter()
        .map(|saved| {
            let mut entry = Entry::new(saved.location, saved.meta);
            entry.span = saved.span;
            entry.sheet = saved.sheet;
            entry.song = saved.song;
            entry.unread = saved.unread;
            entry
        })
        .collect();
    (entries, saved.round)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::write_atomic as write;
    use crate::media::{About, Format};
    use std::path::PathBuf;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "bitstream-store-{name}-{}.json",
            std::process::id()
        ))
    }

    #[test]
    fn a_saved_playlist_comes_back_with_its_tags_and_spans() {
        let mut cue = Entry::new(
            Location::File(PathBuf::from("D:/Rips/Gloria.flac")),
            TrackMeta {
                artist: Some("Okean Elzy".into()),
                title: Some("Druh".into()),
                album: Some("Gloria".into()),
                track: Some(2),
                duration: Some(211.2),
                kbps: Some(912),
                sample_rate: Some(44_100),
                bit_depth: Some(16),
                channels: Some(2),
                format: Some(Format::Flac),
                about: Some(About {
                    genre: Some("Rock".into()),
                    year: Some("2003".into()),
                    bpm: Some(92),
                }),
            },
        );
        cue.span = Some(Span {
            start: 240.2,
            end: Some(451.4),
            number: 2,
        });
        cue.sheet = Some(PathBuf::from("D:/Rips/Gloria.cue"));
        let opus = Entry::new(
            Location::File(PathBuf::from("D:/Music/dq.opus")),
            TrackMeta {
                format: Some(Format::Other("Opus")),
                ..TrackMeta::default()
            },
        );
        let radio = crate::playlist::scan::stream(
            "http://radio.example.com/jazz".into(),
            Some("Jazz FM".into()),
        );
        let mut song = Entry::new(
            Location::File(PathBuf::from("D:/Games/Steppe Run.nsf")),
            TrackMeta {
                title: Some("Kurgan".into()),
                format: Some(Format::Other("NSF")),
                ..TrackMeta::default()
            },
        );
        song.song = Some(1);
        let path = temp_file("round-trip");
        write(
            &path,
            &to_json(&[cue, opus, radio, song], &Round::default()).unwrap(),
        )
        .unwrap();
        let back = load_with_round(&path).0;
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.len(), 4);
        assert_eq!(back[0].meta.title.as_deref(), Some("Druh"));
        assert_eq!(back[0].meta.format, Some(Format::Flac));
        assert_eq!(
            back[0].meta.about.as_ref().and_then(|about| about.bpm),
            Some(92)
        );
        assert_eq!(back[1].meta.about, None, "a file never asked");
        assert_eq!(back[0].span.unwrap().number, 2);
        assert_eq!(back[0].sheet, Some(PathBuf::from("D:/Rips/Gloria.cue")));
        assert_eq!(back[1].meta.format, Some(Format::Other("Opus")));
        assert_eq!(back[1].span, None);
        assert_eq!(back[2].name(), "Jazz FM");
        assert_eq!(back[1].song, None);
        assert_eq!(back[3].song, Some(1), "a song keeps its place in its file");
        assert_eq!(back[3].meta.format, Some(Format::Other("NSF")));
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn no_file_or_a_broken_one_means_an_empty_playlist() {
        assert!(load_with_round(&temp_file("missing")).0.is_empty());
        let path = temp_file("broken");
        std::fs::write(&path, "{ entries: [").unwrap();
        let back = load_with_round(&path).0;
        let aside = path.with_extension("json.damaged");
        assert!(back.is_empty());
        // The next save doesn't destroy the list that couldn't be read.
        write(&path, &to_json(&[], &Round::default()).unwrap()).unwrap();
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ entries: [");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(aside);
    }

    #[test]
    fn a_failed_write_stays_behind_and_an_older_list_never_wins() {
        let path = temp_file("writer");
        let temp = temp_file("writer").with_extension("json.tmp");
        std::fs::create_dir_all(&temp).unwrap();
        let writer = Writer::default();
        assert!(!writer.behind());
        let old = writer.number();
        assert!(writer.write(old, &path, "old").is_err());
        assert!(writer.behind(), "Quit has to write it");
        std::fs::remove_dir(&temp).unwrap();
        let new = writer.number();
        writer.write(new, &path, "new").unwrap();
        assert!(!writer.behind());
        // A background write that runs late.
        writer.write(old, &path, "old").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_shuffle_round_is_kept_with_the_list() {
        let round = Round {
            played: vec![0, 2],
            history: vec![2],
            forward: vec![1],
        };
        let entries = crate::playlist::test_entries(3);
        let json = to_json(&entries, &round).unwrap();
        let path = temp_file("round");
        write(&path, &json).unwrap();
        let (back, back_round) = load_with_round(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.len(), 3);
        assert_eq!(back_round, round);
        // No round, no key: a list saved before BS32 reads the same.
        let plain = to_json(&entries, &Round::default()).unwrap();
        assert!(!plain.contains("round"));
        let path = temp_file("no-round");
        write(&path, &plain).unwrap();
        let (_, none) = load_with_round(&path);
        let _ = std::fs::remove_file(&path);
        assert!(none.is_empty());
    }

    #[test]
    fn a_half_read_playlist_keeps_which_tracks_are_still_unread() {
        let mut read = Entry::new(
            Location::File(PathBuf::from("D:/Music/a.mp3")),
            TrackMeta {
                title: Some("Obijmy".into()),
                duration: Some(252.),
                ..TrackMeta::default()
            },
        );
        read.unread = false;
        let mut unread = Entry::new(
            Location::File(PathBuf::from("D:/Music/b.mp3")),
            TrackMeta::default(),
        );
        unread.unread = true;
        let json = to_json(&[read, unread], &Round::default()).unwrap();
        assert_eq!(json.matches("unread").count(), 1, "only where it is true");
        let path = temp_file("half-read");
        write(&path, &json).unwrap();
        let (back, _) = load_with_round(&path);
        let _ = std::fs::remove_file(&path);
        assert!(!back[0].unread && back[1].unread);
        assert_eq!(back[0].meta.title.as_deref(), Some("Obijmy"));
        // A list saved before BS49 reads as fully read.
        let old = r#"{"entries":[{"location":{"File":"D:\\a.mp3"}}]}"#;
        std::fs::write(&path, old).unwrap();
        let (back, _) = load_with_round(&path);
        let _ = std::fs::remove_file(&path);
        assert!(!back[0].unread);
    }
}

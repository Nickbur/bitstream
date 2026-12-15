//! Resume (spec 9): the track that was playing and where, kept in
//! `resume.json` in the data folder, so the next launch opens there, paused.
//! The track is named by its key (path, plus the number of a CUE track), as
//! the equalizer's AUTO names it, and found in the playlist again by it.

use crate::playlist::Entry;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    /// The track's key ([`crate::playlist::track_key`]).
    pub track: String,
    /// Seconds into the track.
    pub position: f64,
}

/// The remembered track, or none when there is none or the file can't be
/// read; a position that isn't a number starts the track from its start.
pub fn load(path: &Path) -> Option<Resume> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Resume>(&text) {
        Ok(mut resume) => {
            if !resume.position.is_finite() || resume.position < 0. {
                resume.position = 0.;
            }
            Some(resume)
        }
        Err(e) => {
            log::warn!("cannot read {}: {e}", path.display());
            None
        }
    }
}

/// Write the track and position through a temporary file.
pub fn save(path: &Path, resume: &Resume) -> Result<()> {
    let text = serde_json::to_string(resume).context("serialize the resume point")?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).with_context(|| format!("cannot write {}", temp.display()))?;
    std::fs::rename(&temp, path).with_context(|| format!("cannot replace {}", path.display()))
}

/// Forget the track: nothing played, or Resume is off.
pub fn clear(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot remove {}: {e}", path.display());
    }
}

/// Where the remembered track is in the playlist: the first entry with its
/// key. None when it was taken out.
pub fn find(entries: &[Entry], resume: &Resume) -> Option<usize> {
    entries.iter().position(|entry| entry.key() == resume.track)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::TrackMeta;
    use crate::playlist::{Location, Span};
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "bitstream-resume-{name}-{}.json",
            std::process::id()
        ))
    }

    #[test]
    fn the_track_and_position_come_back() {
        let path = temp("round-trip");
        let resume = Resume {
            track: r"D:\Rips\Gloria.flac#2".into(),
            position: 83.25,
        };
        save(&path, &resume).unwrap();
        assert_eq!(load(&path), Some(resume));
        clear(&path);
        assert_eq!(load(&path), None);
        clear(&path);
    }

    #[test]
    fn a_broken_file_or_position_is_harmless() {
        let path = temp("broken");
        std::fs::write(&path, "{\"track\": ").unwrap();
        assert_eq!(load(&path), None);
        std::fs::write(&path, r#"{"track": "a.mp3", "position": -4}"#).unwrap();
        assert_eq!(load(&path).unwrap().position, 0.);
        clear(&path);
    }

    #[test]
    fn the_track_is_found_by_its_key_cue_number_included() {
        let file =
            |path: &str| Entry::new(Location::File(PathBuf::from(path)), TrackMeta::default());
        let mut first = file("D:/Rips/Gloria.flac");
        first.span = Some(Span {
            start: 0.,
            end: Some(240.2),
            number: 1,
        });
        let mut second = file("D:/Rips/Gloria.flac");
        second.span = Some(Span {
            start: 240.2,
            end: None,
            number: 2,
        });
        let entries = [file("D:/Music/a.mp3"), first, second];
        let resume = |track: &str| Resume {
            track: track.into(),
            position: 1.,
        };
        assert_eq!(find(&entries, &resume("D:/Rips/Gloria.flac#2")), Some(2));
        assert_eq!(find(&entries, &resume("D:/Music/a.mp3")), Some(0));
        assert_eq!(find(&entries, &resume("D:/Music/gone.mp3")), None);
    }
}

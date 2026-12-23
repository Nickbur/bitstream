//! CUE sheets (spec 6, BS21): an album kept as one FLAC or APE file next to
//! a `.cue` shows as separate tracks, each a span of that file.
//!
//! A track starts at its `INDEX 01` and ends where the next track of the same
//! file starts; the last one runs to the end of the file. The pregap
//! (`INDEX 00`) stays with the track before it, as most players do.

use super::Span;
use std::path::{Path, PathBuf};

/// CUE times are minutes, seconds and frames, 75 frames a second.
const FRAMES_PER_SECOND: f64 = 75.;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub performer: Option<String>,
    pub title: Option<String>,
    pub files: Vec<CueFile>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CueFile {
    /// The file name as the sheet gives it.
    pub name: String,
    pub tracks: Vec<CueTrack>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CueTrack {
    pub number: u32,
    pub title: Option<String>,
    pub performer: Option<String>,
    /// Seconds from the start of the file; a track without `INDEX 01` is
    /// left out.
    pub start: f64,
}

/// "MM:SS:FF" as seconds.
fn time(text: &str) -> Option<f64> {
    let mut parts = text.trim().split(':').map(|p| p.parse::<u32>().ok());
    let (minutes, seconds, frames) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || seconds >= 60 || frames >= 75 {
        return None;
    }
    Some(f64::from(minutes) * 60. + f64::from(seconds) + f64::from(frames) / FRAMES_PER_SECOND)
}

/// A value that may be quoted: `"Okean Elzy"` or `Okean`.
fn value(rest: &str) -> String {
    let rest = rest.trim();
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or("").to_string(),
        None => rest.to_string(),
    }
}

/// The file name of a `FILE "name" WAVE` line: quoted, or everything but the
/// last word (the file type).
fn file_name(rest: &str) -> String {
    let rest = rest.trim();
    if rest.starts_with('"') {
        return value(rest);
    }
    match rest.rsplit_once(char::is_whitespace) {
        Some((name, _kind)) => name.trim().to_string(),
        None => rest.to_string(),
    }
}

pub fn parse(text: &str) -> Sheet {
    let mut sheet = Sheet::default();
    // The track being read, with whether it got its INDEX 01.
    let mut track: Option<(CueTrack, bool)> = None;
    let finish = |sheet: &mut Sheet, track: &mut Option<(CueTrack, bool)>| {
        if let Some((done, true)) = track.take()
            && let Some(file) = sheet.files.last_mut()
        {
            file.tracks.push(done);
        }
    };
    for line in text.lines() {
        let line = line.trim();
        let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match command.to_ascii_uppercase().as_str() {
            "FILE" => {
                // EAC's per-track rips open a track (TRACK, INDEX 00) at the
                // end of one file and start it (INDEX 01) in the next.
                if track.as_ref().is_some_and(|(_, has_start)| *has_start) {
                    finish(&mut sheet, &mut track);
                }
                sheet.files.push(CueFile {
                    name: file_name(rest),
                    tracks: Vec::new(),
                });
            }
            "TRACK" => {
                finish(&mut sheet, &mut track);
                let number = rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                track = Some((
                    CueTrack {
                        number,
                        ..CueTrack::default()
                    },
                    false,
                ));
            }
            "INDEX" => {
                let mut words = rest.split_whitespace();
                let is_start = words.next().and_then(|n| n.parse::<u32>().ok()) == Some(1);
                if let (true, Some((current, has_start)), Some(start)) =
                    (is_start, &mut track, words.next().and_then(time))
                {
                    current.start = start;
                    *has_start = true;
                }
            }
            "TITLE" | "PERFORMER" => {
                let text = Some(value(rest)).filter(|v| !v.is_empty());
                let upper = command.to_ascii_uppercase();
                match (&mut track, upper.as_str()) {
                    (Some((current, _)), "TITLE") => current.title = text,
                    (Some((current, _)), _) => current.performer = text,
                    (None, "TITLE") => sheet.title = text,
                    (None, _) => sheet.performer = text,
                }
            }
            _ => {}
        }
    }
    finish(&mut sheet, &mut track);
    sheet
}

/// Each track's span of its file: from its start to the next one's.
pub fn spans(file: &CueFile) -> Vec<Span> {
    file.tracks
        .iter()
        .enumerate()
        .map(|(i, track)| Span {
            start: track.start,
            end: file.tracks.get(i + 1).map(|next| next.start),
            number: track.number,
        })
        .collect()
}

/// The length of a span, given the whole file's length.
pub fn span_length(span: &Span, file_duration: Option<f64>) -> Option<f64> {
    let end = span.end.or(file_duration)?;
    Some((end - span.start).max(0.))
}

/// The audio file a sheet's `FILE` line means, in the sheet's folder `dir`.
/// Rips often name a file that was converted later ("CDImage.wav" next to
/// "CDImage.flac"), so a missing file is looked for under the same name with
/// another audio extension, then under the sheet's own name.
pub fn resolve(
    dir: &Path,
    sheet_stem: &str,
    name: &str,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let named = dir.join(name);
    if exists(&named) {
        return Some(named);
    }
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    [stem.as_str(), sheet_stem]
        .into_iter()
        .filter(|stem| !stem.is_empty())
        .flat_map(|stem| {
            super::scan::CUE_AUDIO
                .iter()
                .map(move |extension| dir.join(format!("{stem}.{extension}")))
        })
        .find(|candidate| exists(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"REM GENRE Rock
REM DATE 2005
PERFORMER "Okean Elzy"
TITLE "Gloria"
FILE "Okean Elzy - Gloria.wav" WAVE
  TRACK 01 AUDIO
    TITLE "Vidpusty"
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    TITLE "Druh"
    PERFORMER "Okean Elzy feat. Guests"
    INDEX 00 03:58:40
    INDEX 01 04:00:15
  TRACK 03 AUDIO
    TITLE "Silence"
  TRACK 04 AUDIO
    TITLE "Ne tvoya viyna"
    INDEX 01 07:31:00
"#;

    #[test]
    fn a_sheet_gives_its_album_files_and_tracks() {
        let sheet = parse(SHEET);
        assert_eq!(sheet.performer.as_deref(), Some("Okean Elzy"));
        assert_eq!(sheet.title.as_deref(), Some("Gloria"));
        assert_eq!(sheet.files.len(), 1);
        let file = &sheet.files[0];
        assert_eq!(file.name, "Okean Elzy - Gloria.wav");
        let numbers: Vec<u32> = file.tracks.iter().map(|t| t.number).collect();
        assert_eq!(numbers, [1, 2, 4], "a track with no INDEX 01 is left out");
        assert_eq!(file.tracks[1].title.as_deref(), Some("Druh"));
        assert_eq!(
            file.tracks[1].performer.as_deref(),
            Some("Okean Elzy feat. Guests")
        );
        assert_eq!(file.tracks[0].performer, None, "the album's performer");
        assert!(
            close(file.tracks[1].start, 240.2),
            "INDEX 01, not the pregap"
        );
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn each_track_runs_to_the_next_one() {
        let sheet = parse(SHEET);
        let spans = spans(&sheet.files[0]);
        assert_eq!((spans[0].start, spans[0].number), (0., 1));
        assert!(close(spans[0].end.unwrap(), 240.2));
        assert_eq!(spans[1].end, Some(451.));
        assert_eq!(spans[2].end, None, "the last runs to the end of the file");
        assert!(close(span_length(&spans[0], Some(600.)).unwrap(), 240.2));
        assert_eq!(span_length(&spans[2], Some(600.)), Some(149.));
        assert_eq!(span_length(&spans[2], None), None);
    }

    #[test]
    fn times_are_minutes_seconds_and_frames() {
        assert_eq!(time("00:00:00"), Some(0.));
        assert_eq!(time("74:59:74"), Some(74. * 60. + 59. + 74. / 75.));
        assert_eq!(time("01:60:00"), None);
        assert_eq!(time("01:02"), None);
        assert_eq!(time("01:02:03:04"), None);
    }

    #[test]
    fn unquoted_names_and_several_files() {
        let sheet = parse(
            "FILE disc1.flac WAVE\nTRACK 1 AUDIO\nINDEX 01 00:00:00\n\
             FILE \"disc 2.flac\" WAVE\nTRACK 2 AUDIO\nTITLE Intro\nINDEX 01 00:00:00\n",
        );
        assert_eq!(sheet.files[0].name, "disc1.flac");
        assert_eq!(sheet.files[1].name, "disc 2.flac");
        assert_eq!(sheet.files[1].tracks[0].title.as_deref(), Some("Intro"));
        assert_eq!(sheet.title, None);
    }

    #[test]
    fn a_track_begun_in_one_file_and_started_in_the_next_is_kept() {
        let sheet = parse(
            "FILE \"01.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
             TRACK 02 AUDIO\nTITLE Two\nINDEX 00 03:00:00\n\
             FILE \"02.wav\" WAVE\nINDEX 01 00:00:00\n\
             TRACK 03 AUDIO\nINDEX 00 02:00:00\n\
             FILE \"03.wav\" WAVE\nINDEX 01 00:00:00\n",
        );
        let numbers: Vec<Vec<u32>> = sheet
            .files
            .iter()
            .map(|file| file.tracks.iter().map(|t| t.number).collect())
            .collect();
        assert_eq!(numbers, [[1], [2], [3]]);
        assert_eq!(sheet.files[1].tracks[0].title.as_deref(), Some("Two"));
    }

    #[test]
    fn a_converted_rip_is_found_by_its_other_extension() {
        let dir = Path::new("D:/Rips/Gloria");
        let on_disk = [dir.join("CDImage.flac"), dir.join("Gloria.ape")];
        let exists = |path: &Path| on_disk.iter().any(|p| p == path);
        assert_eq!(
            resolve(dir, "Gloria", "CDImage.wav", exists),
            Some(dir.join("CDImage.flac"))
        );
        assert_eq!(
            resolve(dir, "Gloria", "Range.wav", exists),
            Some(dir.join("Gloria.ape")),
            "then under the sheet's own name"
        );
        assert_eq!(resolve(dir, "Other", "Range.wav", exists), None);
        assert_eq!(
            resolve(dir, "Gloria", "CDImage.flac", exists),
            Some(dir.join("CDImage.flac"))
        );
    }
}

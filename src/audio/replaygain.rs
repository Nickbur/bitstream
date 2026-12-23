//! ReplayGain (spec 9): the loudness tags a tagger wrote into a file, and
//! the gain the player takes from them. Off, by track, or by album (the
//! default is by track). A track of a CUE sheet takes its album file's tags
//! in both modes (E2-G1); a station gets none.
//!
//! The tags come in several spellings, read case-blind from what FFmpeg
//! finds in the file: `REPLAYGAIN_TRACK_GAIN` and its kin in ID3v2 `TXXX`
//! frames, Vorbis comments, APEv2 tags and MP4 freeform atoms; Opus files
//! carry `R128_TRACK_GAIN` / `R128_ALBUM_GAIN` instead.

use serde::{Deserialize, Serialize};

/// Which loudness tag evens out the volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplayGain {
    Off,
    #[default]
    Track,
    Album,
}

impl ReplayGain {
    pub const ALL: [ReplayGain; 3] = [ReplayGain::Off, ReplayGain::Track, ReplayGain::Album];

    pub fn label(self) -> &'static str {
        match self {
            ReplayGain::Off => "Off",
            ReplayGain::Track => "Track",
            ReplayGain::Album => "Album",
        }
    }

    /// The mode a label names; an unknown label is the default.
    pub fn from_label(label: &str) -> ReplayGain {
        ReplayGain::ALL
            .into_iter()
            .find(|mode| mode.label() == label)
            .unwrap_or_default()
    }
}

/// One gain tag: decibels, and the loudest sample's level when the file
/// says it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gain {
    pub db: f32,
    pub peak: Option<f32>,
}

/// A file's loudness tags.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Loudness {
    pub track: Option<Gain>,
    pub album: Option<Gain>,
}

/// Opus's R128 gains aim at -23 LUFS, ReplayGain's at -18 LUFS: a ReplayGain
/// player adds 5 dB to them.
const R128_TO_REPLAYGAIN: f32 = 5.;
/// A gain past this is a broken tag, not a quiet recording.
const MOST_DB: f32 = 60.;

/// "-6.48 dB", "+2.1 dB", "-6,48" (a decimal comma), "-6.48".
fn decibels(text: &str) -> Option<f32> {
    let text = text.trim();
    let number = text
        .strip_suffix("dB")
        .or_else(|| text.strip_suffix("db"))
        .or_else(|| text.strip_suffix("DB"))
        .unwrap_or(text)
        .trim()
        .replace(',', ".");
    let db: f32 = number.parse().ok()?;
    (db.is_finite() && db.abs() <= MOST_DB).then_some(db)
}

/// "0.988525"; a zero peak is what some taggers write for "unknown".
fn peak(text: &str) -> Option<f32> {
    let peak: f32 = text.trim().replace(',', ".").parse().ok()?;
    (peak.is_finite() && peak > 0.).then_some(peak)
}

/// An Opus R128 gain: a whole number of 1/256 dB.
fn r128(text: &str) -> Option<f32> {
    let steps: i32 = text.trim().parse().ok()?;
    Some(steps as f32 / 256. + R128_TO_REPLAYGAIN)
}

/// The ReplayGain in every tag of a file, as lofty reads them. FFmpeg reads
/// no APEv2 tag at the end of an MP3, where MP3Gain and foobar2000 write it
/// (spec 9: "in any container"), so a file FFmpeg finds nothing in is asked
/// again. Only the tags are read, not the sound.
pub fn of_file(path: &std::path::Path) -> Loudness {
    use lofty::config::ParseOptions;
    use lofty::file::TaggedFileExt as _;
    use lofty::tag::ItemKey;

    let Ok(probe) = lofty::probe::Probe::open(path) else {
        return Loudness::default();
    };
    let Ok(file) = probe
        .options(ParseOptions::new().read_properties(false))
        .read()
    else {
        return Loudness::default();
    };
    let keys = [
        (ItemKey::ReplayGainTrackGain, "replaygain_track_gain"),
        (ItemKey::ReplayGainTrackPeak, "replaygain_track_peak"),
        (ItemKey::ReplayGainAlbumGain, "replaygain_album_gain"),
        (ItemKey::ReplayGainAlbumPeak, "replaygain_album_peak"),
    ];
    let found: Vec<(&str, String)> = file
        .tags()
        .iter()
        .flat_map(|tag| {
            keys.iter().filter_map(|(key, name)| {
                tag.get_string(*key).map(|value| (*name, value.to_string()))
            })
        })
        .collect();
    read(found.iter().map(|(key, value)| (*key, value.as_str())))
}

/// The loudness tags among a file's tags, by any spelling of their names.
pub fn read<'a>(tags: impl IntoIterator<Item = (&'a str, &'a str)>) -> Loudness {
    let (mut track, mut track_peak, mut album, mut album_peak) = (None, None, None, None);
    let (mut track_r128, mut album_r128) = (None, None);
    for (key, value) in tags {
        match key.to_ascii_lowercase().as_str() {
            "replaygain_track_gain" => track = decibels(value),
            "replaygain_track_peak" => track_peak = peak(value),
            "replaygain_album_gain" => album = decibels(value),
            "replaygain_album_peak" => album_peak = peak(value),
            "r128_track_gain" => track_r128 = r128(value),
            "r128_album_gain" => album_r128 = r128(value),
            _ => {}
        }
    }
    // An Opus file's own tags win: its ReplayGain tags, if any, aren't
    // relative to the gain its header already applies.
    let gain = |r128: Option<f32>, db: Option<f32>, peak: Option<f32>| match r128 {
        Some(db) => Some(Gain { db, peak: None }),
        None => db.map(|db| Gain { db, peak }),
    };
    Loudness {
        track: gain(track_r128, track, track_peak),
        album: gain(album_r128, album, album_peak),
    }
}

/// The factor the samples are multiplied by: the mode's gain (by track, or
/// by album, each falling back to the other when the file has only one),
/// held down so the loudest sample stays under full scale. A file without a
/// peak tag counts its loudest sample as full scale: it is turned down as
/// tagged but never raised. No tag, or Off, is exactly 1.
pub fn factor(loudness: &Loudness, mode: ReplayGain) -> f32 {
    let gain = match mode {
        ReplayGain::Off => None,
        ReplayGain::Track => loudness.track.or(loudness.album),
        ReplayGain::Album => loudness.album.or(loudness.track),
    };
    let Some(gain) = gain else {
        return 1.;
    };
    let wanted = 10f32.powf(gain.db / 20.);
    wanted.min(1. / gain.peak.unwrap_or(1.))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loudness(tags: &[(&str, &str)]) -> Loudness {
        read(tags.iter().copied())
    }

    #[test]
    fn modes_read_back_from_their_labels() {
        for mode in ReplayGain::ALL {
            assert_eq!(ReplayGain::from_label(mode.label()), mode);
        }
        assert_eq!(ReplayGain::from_label("Loud"), ReplayGain::Track);
    }

    /// ID3v2 TXXX frames (foobar2000 writes the names in capitals), Vorbis
    /// comments (lower case, from most taggers), APEv2 and MP4 freeform
    /// atoms (mixed case): one set of names, any case.
    #[test]
    fn every_spelling_of_the_tags_is_read() {
        let want = Loudness {
            track: Some(Gain {
                db: -7.25,
                peak: Some(0.988525),
            }),
            album: Some(Gain {
                db: -6.5,
                peak: Some(1.0219),
            }),
        };
        for (track_gain, track_peak, album_gain, album_peak) in [
            (
                "REPLAYGAIN_TRACK_GAIN",
                "REPLAYGAIN_TRACK_PEAK",
                "REPLAYGAIN_ALBUM_GAIN",
                "REPLAYGAIN_ALBUM_PEAK",
            ),
            (
                "replaygain_track_gain",
                "replaygain_track_peak",
                "replaygain_album_gain",
                "replaygain_album_peak",
            ),
            (
                "Replaygain_Track_Gain",
                "Replaygain_Track_Peak",
                "Replaygain_Album_Gain",
                "Replaygain_Album_Peak",
            ),
        ] {
            let read = loudness(&[
                ("TITLE", "Obijmy"),
                (track_gain, "-7.25 dB"),
                (track_peak, "0.988525"),
                (album_gain, "-6.50 dB"),
                (album_peak, "1.021900"),
            ]);
            assert_eq!(read, want, "{track_gain}");
        }
    }

    /// Opus: R128 gains in 1/256 dB against -23 LUFS, so -1280 is -5 dB
    /// there and 0 dB on ReplayGain's scale. They win over ReplayGain tags.
    #[test]
    fn opus_r128_gains_are_moved_to_the_replaygain_scale() {
        let read = loudness(&[
            ("R128_TRACK_GAIN", "-1280"),
            ("r128_album_gain", "-2048"),
            ("REPLAYGAIN_TRACK_GAIN", "-9 dB"),
        ]);
        assert_eq!(read.track, Some(Gain { db: 0., peak: None }));
        assert_eq!(
            read.album,
            Some(Gain {
                db: -3.,
                peak: None
            })
        );
    }

    #[test]
    fn values_are_read_in_the_forms_taggers_write() {
        assert_eq!(decibels("-6.48 dB"), Some(-6.48));
        assert_eq!(decibels("+2.10 dB"), Some(2.1));
        assert_eq!(decibels("  -3.5db"), Some(-3.5));
        assert_eq!(decibels("-6,48 dB"), Some(-6.48), "a decimal comma");
        assert_eq!(decibels("-4"), Some(-4.));
        assert_eq!(decibels("loud"), None);
        assert_eq!(decibels("-640 dB"), None, "a broken tag");
        assert_eq!(peak("0.000000"), None, "unknown");
        assert_eq!(peak("1.05"), Some(1.05));
        assert_eq!(r128("x"), None);
    }

    #[test]
    fn a_file_without_tags_or_with_the_mode_off_plays_unchanged() {
        assert_eq!(factor(&Loudness::default(), ReplayGain::Track), 1.);
        let tagged = loudness(&[("REPLAYGAIN_TRACK_GAIN", "-6 dB")]);
        assert_eq!(factor(&tagged, ReplayGain::Off), 1.);
        let zero = loudness(&[("REPLAYGAIN_TRACK_GAIN", "0.00 dB")]);
        assert_eq!(factor(&zero, ReplayGain::Track), 1., "exactly");
    }

    #[test]
    fn each_mode_takes_its_gain_and_falls_back_to_the_other() {
        let both = loudness(&[
            ("REPLAYGAIN_TRACK_GAIN", "-6.0206 dB"),
            ("REPLAYGAIN_ALBUM_GAIN", "-12.0412 dB"),
        ]);
        assert!((factor(&both, ReplayGain::Track) - 0.5).abs() < 1e-4);
        assert!((factor(&both, ReplayGain::Album) - 0.25).abs() < 1e-4);
        let album_only = loudness(&[("REPLAYGAIN_ALBUM_GAIN", "-6.0206 dB")]);
        assert!((factor(&album_only, ReplayGain::Track) - 0.5).abs() < 1e-4);
        let track_only = loudness(&[("REPLAYGAIN_TRACK_GAIN", "-6.0206 dB")]);
        assert!((factor(&track_only, ReplayGain::Album) - 0.5).abs() < 1e-4);
    }

    /// A quiet track asks for +6 dB, but its loudest sample is at 0.8:
    /// doubled, it would clip, so the raise stops at 1.25, where that sample
    /// reaches full scale.
    #[test]
    fn the_peak_keeps_a_raise_from_clipping() {
        let quiet = loudness(&[
            ("REPLAYGAIN_TRACK_GAIN", "+6.0206 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.8"),
        ]);
        assert!((factor(&quiet, ReplayGain::Track) - 1.25).abs() < 1e-6);
        let room = loudness(&[
            ("REPLAYGAIN_TRACK_GAIN", "+6.0206 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.4"),
        ]);
        assert!((factor(&room, ReplayGain::Track) - 2.).abs() < 1e-3);
        // A peak past full scale (a lossy file's overshoot) turns it down
        // even under a small cut.
        let hot = loudness(&[
            ("REPLAYGAIN_TRACK_GAIN", "-0.5 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "1.25"),
        ]);
        assert!((factor(&hot, ReplayGain::Track) - 0.8).abs() < 1e-6);
        // No peak tag: turned down as tagged, never raised.
        let unknown = loudness(&[("REPLAYGAIN_TRACK_GAIN", "+3 dB")]);
        assert_eq!(factor(&unknown, ReplayGain::Track), 1.);
        let cut = loudness(&[("REPLAYGAIN_TRACK_GAIN", "-6.0206 dB")]);
        assert!((factor(&cut, ReplayGain::Track) - 0.5).abs() < 1e-4);
    }
}

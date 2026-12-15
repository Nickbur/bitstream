//! Which decoder plays a file (spec 10), decided by its extension: FFmpeg
//! for the formats it reads, libopenmpt for tracker modules,
//! Game_Music_Emu for chip and console music, vgmstream for game audio,
//! FluidSynth for MIDI. A file picked by hand that FFmpeg can't read gets a
//! second try with vgmstream, which knows hundreds of game formats by their
//! contents. SID tunes are not played (spec 10: their decoder is GPL).
//!
//! Every decoder hands out the same blocks of interleaved `f32` with their
//! speakers, so the chain after it (gapless, ReplayGain, the equalizer, the
//! visualization, exclusive mode) works the same for all.

use super::chip::Chip;
use super::game::Game;
use super::midi::Midi;
use super::replaygain::Loudness;
use super::source::{self, Block, Input, LoadError, Source, StreamInfo};
use super::tracker::Tracker;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// What FFmpeg plays (spec 10): what "Add folder" picks up besides the
/// lists below.
pub const FFMPEG: [&str; 27] = [
    "mp3", "mp2", "m4a", "m4b", "mp4", "aac", "flac", "ogg", "oga", "opus", "wma", "ape", "wv",
    "mpc", "tta", "wav", "aif", "aiff", "dsf", "dff", "ac3", "eac3", "dts", "thd", "mka", "mkv",
    "webm",
];

/// Tracker modules: every extension libopenmpt 0.8 reads.
pub const TRACKER: [&str; 68] = [
    "mptm", "mod", "s3m", "xm", "it", "667", "669", "amf", "ams", "c67", "cba", "dbm", "digi",
    "dmf", "dsm", "dsym", "dtm", "etx", "far", "fc", "fc13", "fc14", "fmt", "fst", "ftm", "imf",
    "ims", "ice", "j2b", "m15", "mdl", "med", "mms", "mt2", "mtm", "mus", "nst", "okt", "plm",
    "psm", "pt36", "ptm", "puma", "rtm", "sfx", "sfx2", "smod", "st26", "stk", "stm", "stx", "stp",
    "symmod", "tcb", "gmc", "gtk", "gt2", "ult", "unic", "wow", "xmf", "gdm", "mo3", "oxm", "umx",
    "xpk", "ppm", "mmcmp",
];

/// Chip and console music: every type Game_Music_Emu 0.6 reads.
pub const CHIP: [&str; 12] = [
    "ay", "gbs", "gym", "hes", "kss", "nsf", "nsfe", "sap", "sp2", "spc", "vgm", "vgz",
];

/// Game audio by vgmstream: the well-known formats out of the 700 or so it
/// reads. Names as general as "bin", "raw" or "str" stay out, so adding a
/// game's folder doesn't bring in every data file; picked by hand, such a
/// file still plays when FFmpeg can't read it.
pub const GAME: [&str; 57] = [
    "adx",
    "ahx",
    "aax",
    "aix",
    "hca",
    "acb",
    "awb",
    "adp",
    "ads",
    "afc",
    "ast",
    "at3",
    "at9",
    "bcstm",
    "bcwav",
    "bfstm",
    "bfwav",
    "bwav",
    "brstm",
    "brwav",
    "bnsf",
    "bnk",
    "cks",
    "csmp",
    "dsp",
    "fsb",
    "genh",
    "hps",
    "idsp",
    "ktss",
    "kvs",
    "lopus",
    "mca",
    "mib",
    "msf",
    "nub",
    "nus3audio",
    "nus3bank",
    "rsd",
    "rws",
    "sab",
    "scd",
    "sgd",
    "ss2",
    "strm",
    "swav",
    "txtp",
    "vag",
    "vgs",
    "vpk",
    "wem",
    "xa",
    "xma",
    "xvag",
    "xwav",
    "xwb",
    "xwm",
];

pub const MIDI: [&str; 4] = ["mid", "midi", "kar", "rmi"];

/// Commodore 64 SID tunes: known, and refused (spec 10).
pub const SID: [&str; 3] = ["sid", "psid", "rsid"];

/// Every extension the player plays: what "Add folder" picks up, the file
/// dialog shows and the installer registers (spec 6, 8).
pub fn extensions() -> impl Iterator<Item = &'static str> {
    FFMPEG
        .iter()
        .chain(&TRACKER)
        .chain(&CHIP)
        .chain(&GAME)
        .chain(&MIDI)
        .copied()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ffmpeg,
    Tracker,
    Chip,
    Game,
    Midi,
    Sid,
}

impl Kind {
    /// The decoder for a file, by its extension; FFmpeg for the rest.
    pub fn of(path: &Path) -> Kind {
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let extension = extension.as_str();
        if TRACKER.contains(&extension) {
            Kind::Tracker
        } else if CHIP.contains(&extension) {
            Kind::Chip
        } else if GAME.contains(&extension) {
            Kind::Game
        } else if MIDI.contains(&extension) {
            Kind::Midi
        } else if SID.contains(&extension) {
            Kind::Sid
        } else {
            Kind::Ffmpeg
        }
    }
}

/// One input open for decoding, by whichever decoder plays it.
pub enum Decoder {
    Ffmpeg(Box<Source>),
    Tracker(Tracker),
    Chip(Chip),
    Game(Game),
    Midi(Midi),
}

impl Decoder {
    /// Open `input`; synthesized music (trackers, chips, MIDI) renders at
    /// `rate`, the output device's, so nothing is resampled. `cancel` stops
    /// the opening and reading of a station.
    pub fn open(
        input: &Input,
        cancel: Option<Arc<AtomicBool>>,
        rate: u32,
    ) -> Result<Decoder, LoadError> {
        let (path, song) = match input {
            Input::Stream(_) => return Ok(Decoder::Ffmpeg(Box::new(Source::open(input, cancel)?))),
            Input::File(path) => (path, None),
            Input::Song(path, song) => (path, Some(*song as usize)),
        };
        source::check_readable(path)?;
        match Kind::of(path) {
            Kind::Sid => Err(LoadError::Unsupported),
            Kind::Tracker => Tracker::open(path, song.unwrap_or(0), rate).map(Decoder::Tracker),
            Kind::Chip => Chip::open(path, song.unwrap_or(0), rate).map(Decoder::Chip),
            Kind::Game => Game::open(path, song).map(Decoder::Game),
            Kind::Midi => Midi::open(path, rate).map(Decoder::Midi),
            Kind::Ffmpeg => match Source::open(input, cancel) {
                Ok(source) => Ok(Decoder::Ffmpeg(Box::new(source))),
                // A game's file under a name FFmpeg doesn't know.
                Err(error @ (LoadError::Damaged | LoadError::Unreadable(_))) => {
                    Game::open(path, song).map(Decoder::Game).map_err(|_| error)
                }
                Err(error) => Err(error),
            },
        }
    }

    pub fn info(&self) -> &StreamInfo {
        match self {
            Decoder::Ffmpeg(source) => source.info(),
            Decoder::Tracker(tracker) => tracker.info(),
            Decoder::Chip(chip) => chip.info(),
            Decoder::Game(game) => game.info(),
            Decoder::Midi(midi) => midi.info(),
        }
    }

    /// ReplayGain tags: only FFmpeg's formats carry them (spec 9).
    pub fn loudness(&self) -> Loudness {
        match self {
            Decoder::Ffmpeg(source) => *source.loudness(),
            _ => Loudness::default(),
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self, Decoder::Ffmpeg(source) if source.is_live())
    }

    /// The bytes of compressed packets behind the blocks since the last
    /// call; 0 for decoders that make their sound (spec 3, live bitrate).
    pub fn take_packet_bytes(&mut self) -> u64 {
        match self {
            Decoder::Ffmpeg(source) => source.take_packet_bytes(),
            _ => 0,
        }
    }

    pub fn take_title(&mut self) -> Option<String> {
        match self {
            Decoder::Ffmpeg(source) => source.take_title(),
            _ => None,
        }
    }

    /// The next decoded frames; `Ok(None)` at the end.
    pub fn next(&mut self) -> Result<Option<Block<'_>>, LoadError> {
        match self {
            Decoder::Ffmpeg(source) => source.next(),
            Decoder::Tracker(tracker) => Ok(tracker.next()),
            Decoder::Chip(chip) => Ok(chip.next()),
            Decoder::Game(game) => game.next(),
            Decoder::Midi(midi) => Ok(midi.next()),
        }
    }

    /// Jump to `secs` from the start; where playback goes on.
    pub fn seek(&mut self, secs: f64) -> Option<f64> {
        match self {
            Decoder::Ffmpeg(source) => source.seek(secs),
            Decoder::Tracker(tracker) => Some(tracker.seek(secs)),
            Decoder::Chip(chip) => Some(chip.seek(secs)),
            Decoder::Game(game) => Some(game.seek(secs)),
            Decoder::Midi(midi) => Some(midi.seek(secs)),
        }
    }
}

/// One song of a file as the playlist lists it: its tags and stream, read
/// by the decoder that plays it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SongTags {
    /// The song's place in its file (from 0) when the file holds several.
    pub song: Option<u32>,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// The game for console music.
    pub album: Option<String>,
    pub year: Option<String>,
    pub comment: Option<String>,
    pub info: StreamInfo,
}

/// The songs of a file that FFmpeg doesn't play, with their tags; none for
/// FFmpeg's files (lofty and FFmpeg read those) and for a file that can't
/// be read.
pub fn describe(path: &Path) -> Option<Vec<SongTags>> {
    match Kind::of(path) {
        Kind::Tracker => super::tracker::describe(path),
        Kind::Chip => super::chip::describe(path),
        Kind::Game => super::game::describe(path),
        Kind::Midi => super::midi::describe(path),
        Kind::Ffmpeg | Kind::Sid => None,
    }
}

/// The songs of a file whose type FFmpeg doesn't know, described by
/// vgmstream when it can read it: a game's file picked by hand.
pub fn describe_by_contents(path: &Path) -> Option<Vec<SongTags>> {
    super::game::describe(path)
}

/// The year in a text like "1994 Kalyna Soft" or "(c) 2003".
pub fn year(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let not_digit = |at: Option<&u8>| at.is_none_or(|b| !b.is_ascii_digit());
    bytes.windows(4).enumerate().find_map(|(at, word)| {
        let starts = at == 0 || not_digit(bytes.get(at - 1));
        (word.iter().all(u8::is_ascii_digit)
            && (word.starts_with(b"19") || word.starts_with(b"20"))
            && starts
            && not_digit(bytes.get(at + 4)))
        .then(|| String::from_utf8_lossy(word).into_owned())
    })
}

/// A text a file gives as bytes, in UTF-8 when `utf8` says so, else
/// whatever legacy code page it reads best in (spec 6); none when blank.
pub fn text(bytes: &[u8], utf8: bool) -> Option<String> {
    let text = if utf8 {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        crate::text::decode(bytes)
    };
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Every format name the four decoders give, for the test that checks each
/// is a format the playlist saves and reads back.
#[cfg(test)]
pub(crate) fn format_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = ["mod", "xm", "s3m", "it", "mptm", "669"]
        .into_iter()
        .map(|kind| super::tracker::format_name(Some(kind)))
        .collect();
    names.extend(CHIP.map(|kind| super::chip::format_name(&kind.to_ascii_uppercase())));
    names.extend(
        [
            "a.adx", "a.hca", "a.brstm", "a.bcstm", "a.bfstm", "a.fsb", "a.wem", "a.vag",
        ]
        .map(|file| super::game::format_name(Path::new(file), "")),
    );
    names.push("MIDI");
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_pick_the_decoder() {
        assert_eq!(Kind::of(Path::new("D:/Chip/Kyiv.XM")), Kind::Tracker);
        assert_eq!(Kind::of(Path::new("D:/Chip/tune.mo3")), Kind::Tracker);
        assert_eq!(Kind::of(Path::new("D:/Games/zelda.spc")), Kind::Chip);
        assert_eq!(Kind::of(Path::new("D:/Games/sonic.vgz")), Kind::Chip);
        assert_eq!(Kind::of(Path::new("D:/Games/bgm01.ADX")), Kind::Game);
        assert_eq!(Kind::of(Path::new("D:/Games/music.wem")), Kind::Game);
        assert_eq!(Kind::of(Path::new("D:/Midi/song.kar")), Kind::Midi);
        assert_eq!(Kind::of(Path::new("D:/Midi/song.rmi")), Kind::Midi);
        assert_eq!(Kind::of(Path::new("D:/C64/Commando.sid")), Kind::Sid);
        assert_eq!(Kind::of(Path::new("D:/Music/a.opus")), Kind::Ffmpeg);
        assert_eq!(Kind::of(Path::new("D:/Games/data.bin")), Kind::Ffmpeg);
        assert_eq!(Kind::of(Path::new("D:/Music/README")), Kind::Ffmpeg);
    }

    /// Each list goes to one decoder: no extension is in two lists, and
    /// every one is in the library's own list (the libraries say so at run
    /// time).
    #[test]
    fn the_lists_match_what_each_library_reads() {
        let all: Vec<&str> = extensions().chain(SID).collect();
        let mut seen = std::collections::HashSet::new();
        for extension in &all {
            assert!(seen.insert(extension), "{extension} is in two lists");
        }
        let openmpt = super::super::ffi::openmpt::extensions();
        for extension in TRACKER {
            assert!(
                openmpt.iter().any(|e| e == extension),
                "libopenmpt: {extension}"
            );
        }
        let vgmstream = super::super::ffi::vgmstream::extensions();
        let common = super::super::ffi::vgmstream::common_extensions();
        for extension in GAME {
            assert!(
                vgmstream.iter().any(|e| e == extension),
                "vgmstream: {extension}"
            );
            assert!(
                !common.iter().any(|e| e == extension),
                "{extension} is FFmpeg's"
            );
        }
    }

    #[test]
    fn a_year_is_found_in_a_copyright_line() {
        assert_eq!(year("1994 Kalyna Soft").as_deref(), Some("1994"));
        assert_eq!(year("(c) 2003 Steppe Games").as_deref(), Some("2003"));
        assert_eq!(year("Kalyna Soft, 1987-1989").as_deref(), Some("1987"));
        assert_eq!(year("Track 12345"), None, "part of a longer number");
        assert_eq!(year("3000 Ukrainian folk songs"), None);
        assert_eq!(year(""), None);
    }

    #[test]
    fn texts_read_in_their_encoding_and_blanks_are_none() {
        assert_eq!(text(b"  Kobza ", false).as_deref(), Some("Kobza"));
        assert_eq!(text("Кобза".as_bytes(), true).as_deref(), Some("Кобза"));
        // Windows-1251 bytes read as Cyrillic.
        assert_eq!(
            text(&[0xCA, 0xEE, 0xE1, 0xE7, 0xE0], false).as_deref(),
            Some("Кобза")
        );
        assert_eq!(text(b"   ", true), None);
    }
}

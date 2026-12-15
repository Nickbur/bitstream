//! Game audio (ADX, HCA, BRSTM, FSB, Wwise and the hundreds of other formats
//! vgmstream reads; spec 10) as a source of decoded frames, at the file's
//! own rate and channels. A looping stream plays its loop twice, then fades
//! for 10 s (owner's choice E3-G3); one that doesn't loop plays to its end.
//! A bank of streams (an FSB, an AWB, a Wwise BNK) lists each as a track of
//! its own (spec 6), named by the bank or by a `!tags.m3u` beside it.

use super::decoder::SongTags;
use super::ffi::vgmstream::{self, Ending, Format, Stream};
use super::layout::{Speaker, device_speakers};
use super::source::{Block, LoadError, StreamInfo};
use std::path::Path;

/// How every looping stream ends (E3-G3).
const ENDING: Ending = Ending {
    loops: 2.,
    fade: 10.,
};

/// The speakers of the WAVE channel mask bits, lowest bit first.
const MASK_SPEAKERS: [Speaker; 18] = [
    Speaker::FrontLeft,
    Speaker::FrontRight,
    Speaker::FrontCenter,
    Speaker::Lfe,
    Speaker::BackLeft,
    Speaker::BackRight,
    Speaker::FrontLeftOfCenter,
    Speaker::FrontRightOfCenter,
    Speaker::BackCenter,
    Speaker::SideLeft,
    Speaker::SideRight,
    Speaker::TopCenter,
    Speaker::TopFrontLeft,
    Speaker::TopFrontCenter,
    Speaker::TopFrontRight,
    Speaker::TopBackLeft,
    Speaker::TopBackCenter,
    Speaker::TopBackRight,
];

/// The speaker of each channel: by the stream's WAVE mask when it names one
/// speaker per channel, else the usual layout for the count.
fn speakers(channels: usize, mask: u32) -> Vec<Speaker> {
    let named: Vec<Speaker> = MASK_SPEAKERS
        .iter()
        .enumerate()
        .filter(|(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, &speaker)| speaker)
        .collect();
    if named.len() == channels {
        named
    } else {
        device_speakers(channels)
    }
}

/// The stream info's name for a file: the formats people know by name,
/// "Game audio" for the rest.
pub(super) fn format_name(path: &Path, meta: &str) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "adx" | "ahx" | "aax" => "ADX",
        "hca" => "HCA",
        "brstm" => "BRSTM",
        "bcstm" => "BCSTM",
        "bfstm" => "BFSTM",
        "fsb" => "FSB",
        "wem" | "bnk" => "Wwise",
        _ if meta.contains("Wwise") => "Wwise",
        _ => "Game audio",
    }
}

fn stream_info(path: &Path, format: &Format) -> StreamInfo {
    StreamInfo {
        format: Some(format_name(path, &format.meta)),
        kbps: format.kbps,
        sample_rate: Some(format.rate).filter(|&r| r > 0),
        channels: u8::try_from(format.channels).ok().filter(|&c| c > 0),
        duration: (format.rate > 0).then(|| format.frames as f64 / f64::from(format.rate)),
        ..StreamInfo::default()
    }
}

pub struct Game {
    stream: Stream,
    info: StreamInfo,
    rate: u32,
    samples: Vec<f32>,
    speakers: Vec<Speaker>,
}

impl Game {
    /// Open stream `song` (from 0) of a file, or its first.
    pub fn open(path: &Path, song: Option<usize>) -> Result<Game, LoadError> {
        super::ffi::log_version_once(super::ffi::Library::Vgmstream);
        let stream =
            Stream::open(path, song.map_or(0, |song| song + 1), ENDING).map_err(|why| {
                log::info!("vgmstream can't read {}: {why}", path.display());
                LoadError::Damaged
            })?;
        let format = stream.format().clone();
        if format.channels == 0 || format.rate == 0 {
            return Err(LoadError::Damaged);
        }
        Ok(Game {
            info: stream_info(path, &format),
            rate: format.rate,
            speakers: speakers(format.channels, format.layout),
            stream,
            samples: Vec::new(),
        })
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    pub fn next(&mut self) -> Result<Option<Block<'_>>, LoadError> {
        let decoded = self.stream.render().map_err(|why| {
            log::info!("{why}");
            LoadError::Damaged
        })?;
        if decoded.is_empty() {
            return Ok(None);
        }
        self.samples.clear();
        self.samples.extend_from_slice(decoded);
        Ok(Some(Block {
            samples: &self.samples,
            speakers: &self.speakers,
            rate: self.rate,
        }))
    }

    pub fn seek(&mut self, secs: f64) -> f64 {
        let frame = (secs.max(0.) * f64::from(self.rate)).round() as u64;
        self.stream.seek(frame) as f64 / f64::from(self.rate)
    }
}

/// The tags `!tags.m3u` beside a file gives it.
fn file_tags(path: &Path) -> Vec<(String, String)> {
    match (path.parent(), path.file_name().and_then(|n| n.to_str())) {
        (Some(folder), Some(name)) => vgmstream::tags(folder, name),
        _ => Vec::new(),
    }
}

/// A file's streams: one entry, or one per stream of a bank.
pub fn describe(path: &Path) -> Option<Vec<SongTags>> {
    let first = Stream::open(path, 0, ENDING).ok()?;
    let count = first.format().songs;
    let tags = file_tags(path);
    let tag = |key: &str| {
        tags.iter()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value.clone())
    };
    // A bank's streams are named by the bank; a single stream by the tags.
    let entry = |song: Option<u32>, format: &Format| SongTags {
        song,
        title: match song {
            Some(_) => Some(format.name.clone()).filter(|name| !name.is_empty()),
            None => tag("TITLE").or_else(|| Some(format.name.clone()).filter(|n| !n.is_empty())),
        },
        artist: tag("ARTIST"),
        album: tag("ALBUM"),
        year: tag("DATE").or_else(|| tag("YEAR")),
        comment: tag("COMMENT"),
        info: stream_info(path, format),
    };
    if count <= 1 {
        return Some(vec![entry(None, first.format())]);
    }
    let songs = (1..=count)
        .filter_map(|index| {
            let format = if index == 1 {
                first.format().clone()
            } else {
                Stream::open(path, index, ENDING).ok()?.format().clone()
            };
            Some(entry(Some(index as u32 - 1), &format))
        })
        .collect();
    Some(songs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tunes;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("bitstream-game-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_bank_lists_its_streams_and_a_loop_plays_twice_then_fades() {
        let dir = folder("bank");
        let path = tunes::txth(&dir, "tram.vgmt", 2);
        let songs = describe(&path).unwrap();
        assert_eq!(songs.len(), 2);
        assert_eq!((songs[0].song, songs[1].song), (Some(0), Some(1)));
        assert_eq!(songs[0].info.sample_rate, Some(22_050));
        assert_eq!(songs[0].info.channels, Some(2));
        assert_eq!(songs[0].info.format, Some("Game audio"));
        // Half a second, the 0.5 s loop twice, then 10 s of fade.
        let expected = 1.5 + 10.;
        assert!((songs[0].info.duration.unwrap() - expected).abs() < 1e-9);
        let mut game = Game::open(&path, Some(1)).unwrap();
        let mut frames = 0;
        let mut first = Vec::new();
        while let Some(block) = game.next().unwrap() {
            assert_eq!(block.speakers, [Speaker::FrontLeft, Speaker::FrontRight]);
            if first.is_empty() {
                first = block.samples.to_vec();
            }
            frames += block.samples.len() / 2;
        }
        assert_eq!(frames, (expected * 22_050.) as usize, "to the frame");
        assert!(
            first.iter().any(|s| s.abs() > 0.2),
            "the 660 Hz tone sounds"
        );
        assert!((game.seek(0.75) - 0.75).abs() < 1e-4);
        assert!(game.next().unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tags_beside_a_file_name_it() {
        let dir = folder("tags");
        let path = tunes::txth(&dir, "tram.vgmt", 1);
        std::fs::write(
            dir.join("!tags.m3u"),
            "# @ALBUM    Night Shift\n# @ARTIST   Pixel Kozak\n# %TITLE    Hum of the Tram\ntram.vgmt\n",
        )
        .unwrap();
        let songs = describe(&path).unwrap();
        assert_eq!(songs[0].title.as_deref(), Some("Hum of the Tram"));
        assert_eq!(songs[0].album.as_deref(), Some("Night Shift"));
        assert_eq!(songs[0].artist.as_deref(), Some(tunes::ARTIST));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_vgmstream_doesnt_know_reads_as_damaged() {
        let dir = folder("junk");
        let path = dir.join("junk.adx");
        std::fs::write(&path, b"nothing a game would play").unwrap();
        assert_eq!(Game::open(&path, None).err(), Some(LoadError::Damaged));
        assert_eq!(describe(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn channel_masks_name_the_speakers() {
        assert_eq!(speakers(2, 0), [Speaker::FrontLeft, Speaker::FrontRight]);
        assert_eq!(speakers(1, 0x4), [Speaker::FrontCenter]);
        assert_eq!(
            speakers(6, 0x60F),
            [
                Speaker::FrontLeft,
                Speaker::FrontRight,
                Speaker::FrontCenter,
                Speaker::Lfe,
                Speaker::SideLeft,
                Speaker::SideRight
            ]
        );
        assert_eq!(
            speakers(4, 0x3),
            device_speakers(4),
            "a mask that doesn't fit"
        );
        assert_eq!(format_name(Path::new("a.HCA"), ""), "HCA");
        assert_eq!(format_name(Path::new("a.bnk"), ""), "Wwise");
        assert_eq!(
            format_name(Path::new("a.bin"), "Audiokinetic Wwise RIFF header"),
            "Wwise"
        );
        assert_eq!(
            format_name(Path::new("a.vag"), "Sony VAG header"),
            "Game audio"
        );
    }
}

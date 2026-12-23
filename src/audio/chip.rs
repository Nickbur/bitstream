//! Chip and console music (NSF, NSFE, SPC, SP2, GBS, VGM, VGZ, HES, KSS, AY,
//! GYM, SAP; spec 10) through Game_Music_Emu, as a source of decoded frames.
//! A file with several songs lists each as a track of its own (spec 6), its
//! titles from the file or from a NEZplug `.m3u` beside it.
//!
//! This music loops forever, so the player gives each song an end (owner's
//! choice E3-G3): the looped part twice, then a 10 s fade; a file that says
//! how long a song is plays that long, then fades; one that says nothing
//! plays 2:30, then fades. A song that ends by itself just ends.

use super::decoder::{SongTags, text, year};
use super::ffi::gme::{Emu, TrackInfo};
use super::layout::Speaker;
use super::source::{Block, LoadError, StreamInfo};
use std::io::Read;
use std::path::Path;

/// Milliseconds a song plays when its file says nothing of its length.
const UNKNOWN_LENGTH: u32 = 150_000;
/// Milliseconds of fade unless the file sets its own.
const FADE: u32 = 10_000;
/// Times the looped part plays.
const LOOPS: u32 = 2;
/// Frames rendered per call.
const BLOCK: usize = 2048;
/// The rate songs are described at: lengths don't depend on it.
const DESCRIBE_RATE: u32 = 44_100;

/// Where a song starts to fade and how long the fade lasts, in
/// milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    pub fade_at: u32,
    pub fade: u32,
}

impl End {
    /// The end of a song, from what its file says (E3-G3).
    pub fn of(info: &TrackInfo) -> End {
        let fade = info.fade.unwrap_or(FADE);
        match (info.length, info.intro, info.looped) {
            (_, intro, Some(looped)) => End {
                fade_at: intro.unwrap_or(0) + LOOPS * looped,
                fade,
            },
            // GME marks a song that doesn't loop (a VGM without a loop
            // point) by giving its length as the intro too.
            (Some(length), Some(intro), None) if intro == length => End {
                fade_at: length,
                fade: 0,
            },
            (Some(length), _, None) => End {
                fade_at: length,
                fade,
            },
            (None, _, None) => End {
                fade_at: UNKNOWN_LENGTH,
                fade,
            },
        }
    }

    /// The whole length in milliseconds.
    pub fn total(self) -> u32 {
        self.fade_at + self.fade
    }
}

/// A file's bytes; a VGZ file is a gzip-compressed VGM, unpacked here.
fn read(path: &Path) -> Result<Vec<u8>, LoadError> {
    let file = std::fs::File::open(path).map_err(|e| LoadError::Unreadable(e.to_string()))?;
    let data = at_most(file, LARGEST)?;
    if !data.starts_with(&[0x1F, 0x8B]) {
        return Ok(data);
    }
    at_most(flate2::read::GzDecoder::new(data.as_slice()), LARGEST)
}

/// The largest chip music file, unpacked: the biggest VGMs, with their
/// sampled drums, stay far below it. A few kilobytes of gzip can unpack to
/// gigabytes, and a file named like chip music may be anything.
const LARGEST: u64 = 64 << 20;

/// All of `reader`, or Damaged when it holds more than `limit` bytes.
fn at_most(reader: impl Read, limit: u64) -> Result<Vec<u8>, LoadError> {
    let mut data = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|_| LoadError::Damaged)?;
    if data.len() as u64 > limit {
        return Err(LoadError::Damaged);
    }
    Ok(data)
}

/// Load a file with the titles and lengths of the NEZplug `.m3u` of the same
/// name, when there is one ("Game.nsf" and "Game.m3u"). An ordinary playlist
/// of that name is left alone.
fn load(path: &Path, rate: u32) -> Result<Emu, LoadError> {
    let data = read(path)?;
    let mut emu = Emu::load(&data, rate).map_err(|why| {
        log::info!("Game_Music_Emu can't read {}: {why}", path.display());
        LoadError::Damaged
    })?;
    if let Ok(list) = std::fs::read(path.with_extension("m3u"))
        && list.windows(2).any(|pair| pair == b"::")
        && let Err(why) = emu.load_m3u(&list)
    {
        log::info!("the song list beside {} wasn't read: {why}", path.display());
    }
    Ok(emu)
}

/// The stream info's name for the file type GME reports.
pub(super) fn format_name(kind: &str) -> &'static str {
    match kind {
        "AY" => "AY",
        "GBS" => "GBS",
        "GYM" => "GYM",
        "HES" => "HES",
        "KSS" => "KSS",
        "NSF" => "NSF",
        "NSFE" => "NSFE",
        "SAP" => "SAP",
        "SP2" => "SP2",
        "SPC" => "SPC",
        _ => "VGM",
    }
}

pub struct Chip {
    emu: Emu,
    end: End,
    rate: u32,
    /// Frames handed out since the song's start.
    frame: u64,
    total: u64,
    info: StreamInfo,
    pcm: Vec<i16>,
    samples: Vec<f32>,
    speakers: [Speaker; 2],
}

fn frames(milliseconds: u32, rate: u32) -> u64 {
    u64::from(milliseconds) * u64::from(rate) / 1000
}

impl Chip {
    /// Open song `song` (from 0) of a file, rendering at `rate`.
    pub fn open(path: &Path, song: usize, rate: u32) -> Result<Chip, LoadError> {
        let mut emu = load(path, rate)?;
        if song >= emu.tracks() {
            return Err(LoadError::Unreadable("the file has no such song".into()));
        }
        let track = emu.info(song).map_err(|_| LoadError::Damaged)?;
        let end = End::of(&track);
        emu.start(song, end.fade_at, end.fade).map_err(|why| {
            log::info!("song {song} of {} didn't start: {why}", path.display());
            LoadError::Damaged
        })?;
        let info = StreamInfo {
            format: Some(format_name(&emu.kind())),
            sample_rate: Some(rate),
            channels: Some(2),
            duration: Some(f64::from(end.total()) / 1000.),
            ..StreamInfo::default()
        };
        Ok(Chip {
            emu,
            end,
            rate,
            frame: 0,
            total: frames(end.total(), rate),
            info,
            pcm: Vec::new(),
            samples: Vec::new(),
            speakers: [Speaker::FrontLeft, Speaker::FrontRight],
        })
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// The next frames, to exactly the length the playlist shows. A song
    /// that stops before its fade (one that ends by itself, or a jingle
    /// GME hears fall silent) ends there; once the fade has begun, what
    /// GME leaves of it plays out as silence.
    pub fn next(&mut self) -> Option<Block<'_>> {
        let left = self.total.saturating_sub(self.frame);
        let fading = self.frame >= frames(self.end.fade_at, self.rate);
        if left == 0 || (self.emu.ended() && !fading) {
            return None;
        }
        let count = usize::try_from(left).unwrap_or(BLOCK).min(BLOCK);
        self.pcm.resize(count * 2, 0);
        if let Err(why) = self.emu.play(&mut self.pcm) {
            log::info!("the emulator stopped: {why}");
            return None;
        }
        self.samples.clear();
        self.samples
            .extend(self.pcm.iter().map(|&s| f32::from(s) / 32_768.));
        self.frame += count as u64;
        Some(Block {
            samples: &self.samples,
            speakers: &self.speakers,
            rate: self.rate,
        })
    }

    /// Jump to `secs`; the emulator runs there from the song's start when
    /// it goes back.
    pub fn seek(&mut self, secs: f64) -> f64 {
        let total_ms = self.end.total();
        let ms = ((secs.max(0.) * 1000.) as u32).min(total_ms);
        if let Err(why) = self.emu.seek(ms, self.end.fade_at, self.end.fade) {
            log::info!("seek failed: {why}");
        }
        self.frame = frames(ms, self.rate);
        f64::from(ms) / 1000.
    }
}

/// A file's songs with their titles and lengths.
pub fn describe(path: &Path) -> Option<Vec<SongTags>> {
    let emu = load(path, DESCRIBE_RATE).ok()?;
    let count = emu.tracks();
    let format = format_name(&emu.kind());
    let songs = (0..count)
        .filter_map(|song| {
            let info = emu.info(song).ok()?;
            let copyright = text(&info.copyright, info.utf8);
            Some(SongTags {
                song: (count > 1).then_some(song as u32),
                title: text(&info.song, info.utf8),
                artist: text(&info.author, info.utf8),
                album: text(&info.game, info.utf8),
                year: copyright.as_deref().and_then(year),
                comment: text(&info.comment, info.utf8),
                info: StreamInfo {
                    format: Some(format),
                    channels: Some(2),
                    duration: Some(f64::from(End::of(&info).total()) / 1000.),
                    ..StreamInfo::default()
                },
            })
        })
        .collect();
    Some(songs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tunes;

    fn info(
        length: Option<u32>,
        intro: Option<u32>,
        looped: Option<u32>,
        fade: Option<u32>,
    ) -> TrackInfo {
        TrackInfo {
            length,
            intro,
            looped,
            fade,
            ..TrackInfo::default()
        }
    }

    #[test]
    fn looping_music_plays_the_loop_twice_then_fades() {
        // A VGM with a 0.5 s intro and a 1 s loop.
        assert_eq!(
            End::of(&info(None, Some(500), Some(1000), None)),
            End {
                fade_at: 2_500,
                fade: 10_000
            }
        );
        // A length the file gives (SPC tag, NSFE time, NEZplug list), and
        // its own fade.
        assert_eq!(
            End::of(&info(Some(95_000), None, None, Some(4_000))),
            End {
                fade_at: 95_000,
                fade: 4_000
            }
        );
        // Nothing known: 2:30, then the fade.
        let unknown = End::of(&info(None, None, None, None));
        assert_eq!(unknown.fade_at, 150_000);
        assert_eq!(unknown.total(), 160_000);
        // A song that doesn't loop ends at its length, with no fade.
        assert_eq!(
            End::of(&info(Some(3_000), Some(3_000), None, None)),
            End {
                fade_at: 3_000,
                fade: 0
            }
        );
    }

    fn write(name: &str, data: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("bitstream-chip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    #[test]
    fn nsfe_songs_have_their_titles_and_lengths() {
        let path = write(
            "dawn.nsfe",
            &tunes::nsfe(&[("Dawn", 1_000), ("Dusk", 2_000), ("", 0)]),
        );
        let songs = describe(&path).unwrap();
        assert_eq!(songs.len(), 3);
        assert_eq!(songs[0].song, Some(0));
        assert_eq!(songs[0].title.as_deref(), Some("Dawn"));
        assert_eq!(songs[1].title.as_deref(), Some("Dusk"));
        assert_eq!(songs[2].title, None);
        assert_eq!(songs[0].album.as_deref(), Some(tunes::GAME));
        assert_eq!(songs[0].artist.as_deref(), Some(tunes::ARTIST));
        assert_eq!(songs[0].year.as_deref(), Some("1994"));
        assert_eq!(songs[0].info.format, Some("NSFE"));
        assert_eq!(songs[0].info.duration, Some(11.), "1 s, then the 10 s fade");
        assert_eq!(
            songs[2].info.duration,
            Some(160.),
            "no time: 2:30 and the fade"
        );
    }

    #[test]
    fn a_song_sounds_then_fades_and_ends_where_its_length_says() {
        let path = write("dusk.nsfe", &tunes::nsfe(&[("Dawn", 1_000), ("Dusk", 500)]));
        let mut chip = Chip::open(&path, 1, 48_000).unwrap();
        assert_eq!(chip.info().duration, Some(10.5));
        let mut samples = Vec::new();
        while let Some(block) = chip.next() {
            assert_eq!(block.rate, 48_000);
            samples.extend_from_slice(block.samples);
        }
        assert_eq!(
            samples.len() / 2,
            10 * 48_000 + 24_000,
            "10.5 s, to the frame"
        );
        let level = |from: f64, to: f64| {
            let part = &samples[(from * 96_000.) as usize..(to * 96_000.) as usize];
            part.iter().fold(0f32, |m, s| m.max(s.abs()))
        };
        assert!(level(0.1, 0.4) > 0.05, "the tone sounds");
        assert!(
            level(10.3, 10.5) < level(0.1, 0.4) / 4.,
            "faded out by the end"
        );
        let landed = chip.seek(2.0);
        assert_eq!(landed, 2.0);
        assert!(chip.next().is_some());
        assert!(Chip::open(&path, 2, 48_000).is_err(), "no third song");
    }

    #[test]
    fn a_vgm_loops_twice_and_its_gd3_tags_are_read() {
        let vgm = tunes::vgm(22_050, 44_100, "Night Tram");
        let path = write("tram.vgm", &vgm);
        let songs = describe(&path).unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].song, None, "one song: no number");
        assert_eq!(songs[0].title.as_deref(), Some("Night Tram"));
        assert_eq!(songs[0].album.as_deref(), Some(tunes::GAME));
        assert_eq!(songs[0].info.format, Some("VGM"));
        assert_eq!(
            songs[0].info.duration,
            Some(12.5),
            "0.5 + 2 x 1 s, then 10 s"
        );
        // The same file gzip-compressed, as VGZ.
        let mut packed = Vec::new();
        {
            use std::io::Write;
            let mut encoder =
                flate2::write::GzEncoder::new(&mut packed, flate2::Compression::default());
            encoder.write_all(&vgm).unwrap();
            encoder.finish().unwrap();
        }
        let path = write("tram.vgz", &packed);
        let mut chip = Chip::open(&path, 0, 44_100).unwrap();
        assert_eq!(chip.info().format, Some("VGM"));
        assert!(
            chip.next()
                .is_some_and(|b| b.samples.iter().any(|s| s.abs() > 0.05))
        );
    }

    #[test]
    fn a_nezplug_list_beside_the_file_names_its_songs() {
        let path = write("Steppe Run.nsf", &tunes::nsf(3));
        assert_eq!(
            describe(&path).unwrap()[1].title,
            None,
            "a plain NSF has none"
        );
        std::fs::write(
            path.with_extension("m3u"),
            "Steppe Run.nsf::NSF,1,Morning Market,0:40,,5\n\
             Steppe Run.nsf::NSF,2,Kurgan,1:05,,5\n\
             Steppe Run.nsf::NSF,3,Last Train,0:20,,5\n",
        )
        .unwrap();
        let songs = describe(&path).unwrap();
        let titles: Vec<_> = songs
            .iter()
            .map(|s| s.title.clone().unwrap_or_default())
            .collect();
        assert_eq!(titles, ["Morning Market", "Kurgan", "Last Train"]);
        assert_eq!(songs[1].info.duration, Some(70.), "1:05, then its 5 s fade");
        // An ordinary playlist of the same name is not a song list.
        std::fs::write(path.with_extension("m3u"), "#EXTM3U\nSteppe Run.nsf\n").unwrap();
        assert_eq!(describe(&path).unwrap().len(), 3);
    }

    #[test]
    fn what_isnt_chip_music_reads_as_damaged() {
        let path = write("junk.spc", b"SNES-SPC700 Sound File Data, nothing after");
        assert_eq!(Chip::open(&path, 0, 48_000).err(), Some(LoadError::Damaged));
        assert_eq!(describe(&path), None);
        let path = write("junk.vgz", &[0x1F, 0x8B, 1, 2, 3]);
        assert_eq!(Chip::open(&path, 0, 48_000).err(), Some(LoadError::Damaged));
    }

    #[test]
    fn a_file_is_read_whole_only_up_to_the_largest_chip_music() {
        assert_eq!(at_most(&[7u8; 10][..], 10), Ok(vec![7; 10]));
        assert_eq!(at_most(&[7u8; 11][..], 10), Err(LoadError::Damaged));
        // A gzip of zeros that unpacks past the limit is refused unread.
        let mut packed = Vec::new();
        let mut encoder =
            flate2::write::GzEncoder::new(&mut packed, flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &vec![0u8; 1 << 16]).unwrap();
        encoder.finish().unwrap();
        let reader = flate2::read::GzDecoder::new(packed.as_slice());
        assert_eq!(at_most(reader, 1 << 10), Err(LoadError::Damaged));
    }
}

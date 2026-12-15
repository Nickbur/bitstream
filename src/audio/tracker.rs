//! Tracker modules (MOD, XM, S3M, IT, MPTM and the other formats libopenmpt
//! reads; spec 10) as a source of decoded frames. A module plays once, to
//! its song's own end, with libopenmpt's own resampling and stereo
//! separation; a module with several songs lists each as a track of its
//! own (spec 6).

use super::decoder::SongTags;
use super::ffi::openmpt::Module;
use super::layout::Speaker;
use super::source::{Block, LoadError, StreamInfo};
use std::path::Path;

/// Frames rendered per call.
const BLOCK: usize = 2048;

/// The stream info's name for a module type libopenmpt reports.
pub(super) fn format_name(kind: Option<&str>) -> &'static str {
    match kind.map(str::to_ascii_lowercase).as_deref() {
        Some("mod") => "MOD",
        Some("xm") => "XM",
        Some("s3m") => "S3M",
        Some("it") => "IT",
        Some("mptm") => "MPTM",
        _ => "Module",
    }
}

fn load(path: &Path) -> Result<Module, LoadError> {
    let data = std::fs::read(path).map_err(|e| LoadError::Unreadable(e.to_string()))?;
    Module::load(&data).map_err(|why| {
        log::info!("libopenmpt can't read {}: {why}", path.display());
        LoadError::Damaged
    })
}

pub struct Tracker {
    module: Module,
    rate: u32,
    info: StreamInfo,
    samples: Vec<f32>,
    speakers: [Speaker; 2],
}

impl Tracker {
    /// Open song `song` (from 0) of a module, rendering at `rate`.
    pub fn open(path: &Path, song: usize, rate: u32) -> Result<Tracker, LoadError> {
        super::ffi::log_version_once(super::ffi::Library::Openmpt);
        let mut module = load(path)?;
        if song >= module.songs() || !module.select(song) {
            return Err(LoadError::Unreadable("the module has no such song".into()));
        }
        let info = StreamInfo {
            format: Some(format_name(module.metadata("type").as_deref())),
            sample_rate: Some(rate),
            channels: Some(2),
            duration: Some(module.duration()).filter(|d| *d > 0.),
            ..StreamInfo::default()
        };
        Ok(Tracker {
            module,
            rate,
            info,
            samples: Vec::new(),
            speakers: [Speaker::FrontLeft, Speaker::FrontRight],
        })
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    pub fn next(&mut self) -> Option<Block<'_>> {
        self.samples.resize(BLOCK * 2, 0.);
        let frames = self.module.render(self.rate, &mut self.samples);
        if frames == 0 {
            return None;
        }
        self.samples.truncate(frames * 2);
        Some(Block {
            samples: &self.samples,
            speakers: &self.speakers,
            rate: self.rate,
        })
    }

    pub fn seek(&mut self, secs: f64) -> f64 {
        self.module.seek(secs.max(0.))
    }
}

/// A module's songs with their names: one entry, or one per song when it
/// holds several. The module's title names the first song with no name of
/// its own.
pub fn describe(path: &Path) -> Option<Vec<SongTags>> {
    let mut module = load(path).ok()?;
    let count = module.songs();
    let title = module.metadata("title");
    let base = SongTags {
        artist: module.metadata("artist"),
        year: module
            .metadata("date")
            .and_then(|date| super::decoder::year(&date)),
        comment: module.metadata("message"),
        info: StreamInfo {
            format: Some(format_name(module.metadata("type").as_deref())),
            channels: Some(2),
            ..StreamInfo::default()
        },
        ..SongTags::default()
    };
    let songs = (0..count)
        .map(|song| {
            module.select(song);
            let mut tags = base.clone();
            tags.song = (count > 1).then_some(song as u32);
            tags.title = module
                .song_name(song)
                .or_else(|| title.clone().filter(|_| song == 0));
            tags.info.duration = Some(module.duration()).filter(|d| *d > 0.);
            tags
        })
        .collect();
    Some(songs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tunes;

    fn write(name: &str, data: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("bitstream-{}-{name}", std::process::id()));
        std::fs::write(&path, data).unwrap();
        path
    }

    #[test]
    fn a_module_with_two_songs_lists_both() {
        let path = write("two-songs.mod", &tunes::module());
        let songs = describe(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].song, Some(0));
        assert_eq!(songs[1].song, Some(1));
        assert_eq!(
            songs[0].title.as_deref(),
            Some(tunes::GAME),
            "the module's title"
        );
        assert_eq!(songs[1].title, None, "no name of its own");
        assert_eq!(songs[0].info.format, Some("MOD"));
        // 32 and 64 rows at speed 6 and 125 BPM, 0.12 s a row.
        let lengths: Vec<f64> = songs.iter().map(|s| s.info.duration.unwrap()).collect();
        assert!((lengths[0] - 3.84).abs() < 0.01, "{lengths:?}");
        assert!((lengths[1] - 7.68).abs() < 0.01, "{lengths:?}");
    }

    #[test]
    fn a_song_plays_to_its_end_and_seeks() {
        let path = write("play.mod", &tunes::module());
        let mut tracker = Tracker::open(&path, 1, 48_000).unwrap();
        assert_eq!(tracker.info().sample_rate, Some(48_000));
        let mut frames = 0;
        let mut loudest = 0f32;
        while let Some(block) = tracker.next() {
            assert_eq!(block.speakers, [Speaker::FrontLeft, Speaker::FrontRight]);
            loudest = block.samples.iter().fold(loudest, |m, s| m.max(s.abs()));
            frames += block.samples.len() / 2;
        }
        // Played once: about its 7.68 s, not on into a loop.
        let seconds = frames as f64 / 48_000.;
        assert!((7.6..8.0).contains(&seconds), "{seconds}");
        assert!(loudest > 0.05, "the square wave sounds");
        let landed = tracker.seek(2.0);
        assert!((landed - 2.0).abs() < 0.13, "to the row: {landed}");
        assert!(tracker.next().is_some(), "plays again after a seek");
        assert!(Tracker::open(&path, 2, 48_000).is_err(), "no third song");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_file_that_isnt_a_module_reads_as_damaged() {
        let path = write("junk.xm", b"Extended Module: nothing else");
        let opened = Tracker::open(&path, 0, 48_000).err();
        let described = describe(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(opened, Some(LoadError::Damaged));
        assert_eq!(described, None);
    }

    #[test]
    fn module_types_have_short_names() {
        assert_eq!(format_name(Some("it")), "IT");
        assert_eq!(format_name(Some("XM")), "XM");
        assert_eq!(format_name(Some("669")), "Module");
        assert_eq!(format_name(None), "Module");
    }
}

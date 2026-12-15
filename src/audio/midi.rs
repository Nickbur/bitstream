//! MIDI files (MID, MIDI, KAR, RMI; spec 10) played by FluidSynth with the
//! General MIDI SoundFont that ships with the player (GeneralUser GS 2.0.3,
//! owner's choice E3-G2, its samples stored as Ogg Vorbis in an SF3 file,
//! E4-G4). The file is read here ([`super::smf`]) and its events reach the
//! synthesizer at their exact frame; a seek resets the
//! synthesizer and sends again every program, controller and bend before
//! the target, so the instruments are right where playback goes on.

use super::decoder::{SongTags, text};
use super::ffi::fluidsynth::Synth;
use super::layout::Speaker;
use super::smf::{self, Song};
use super::source::{Block, LoadError, StreamInfo};
use std::path::{Path, PathBuf};

/// The SoundFont file beside the player (spec 16).
pub const SOUNDFONT: &str = "GeneralUser-GS.sf3";
/// Seconds played after the last message, for the notes' release and the
/// reverb.
const TAIL: f64 = 2.;
/// FluidSynth's own 0.2 plays General MIDI files far quieter than mastered
/// music; not tuned by ear yet.
const GAIN: f64 = 0.5;
/// Frames rendered per call.
const BLOCK: u64 = 1024;

/// Where the SoundFont is: beside the binary (Windows, `cargo run`), in the
/// app bundle's Resources (macOS), or a few folders up (`cargo test` runs
/// its binaries from folders under target/<profile>, where build.rs puts
/// it).
pub fn soundfont() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .take(5)
        .flat_map(|folder| {
            [
                folder.join(SOUNDFONT),
                folder.join("../Resources").join(SOUNDFONT),
            ]
        })
        .find(|path| path.is_file())
}

fn parse(path: &Path) -> Result<Song, LoadError> {
    let data = std::fs::read(path).map_err(|e| LoadError::Unreadable(e.to_string()))?;
    smf::parse(&data).ok_or(LoadError::Damaged)
}

pub struct Midi {
    synth: Synth,
    song: Song,
    /// The first event not sent yet.
    next: usize,
    /// The frame the next rendered frame is, from the start.
    frame: u64,
    end: u64,
    rate: u32,
    info: StreamInfo,
    samples: Vec<f32>,
    speakers: [Speaker; 2],
}

impl Midi {
    /// Open a MIDI file, rendering at `rate` with the player's SoundFont.
    pub fn open(path: &Path, rate: u32) -> Result<Midi, LoadError> {
        super::ffi::log_version_once(super::ffi::Library::FluidSynth);
        let soundfont = soundfont().ok_or_else(|| {
            LoadError::Unreadable(format!(
                "the MIDI sound bank {SOUNDFONT} is missing. Reinstall Bitstream"
            ))
        })?;
        Midi::with_soundfont(path, rate, &soundfont)
    }

    pub fn with_soundfont(path: &Path, rate: u32, soundfont: &Path) -> Result<Midi, LoadError> {
        let song = parse(path)?;
        let synth = Synth::new(rate, GAIN, soundfont).map_err(|why| {
            log::warn!("{why}");
            LoadError::Unreadable(format!(
                "the MIDI sound bank {SOUNDFONT} didn't load. Reinstall Bitstream"
            ))
        })?;
        let length = song.length + TAIL;
        Ok(Midi {
            synth,
            end: (length * f64::from(rate)).round() as u64,
            next: 0,
            frame: 0,
            rate,
            info: StreamInfo {
                format: Some("MIDI"),
                sample_rate: Some(rate),
                channels: Some(2),
                duration: Some(length),
                ..StreamInfo::default()
            },
            song,
            samples: Vec::new(),
            speakers: [Speaker::FrontLeft, Speaker::FrontRight],
        })
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    fn frame_of(&self, seconds: f64) -> u64 {
        (seconds * f64::from(self.rate)).round() as u64
    }

    /// The next frames: every event sent at its own frame, the sound
    /// between them rendered.
    pub fn next(&mut self) -> Option<Block<'_>> {
        if self.frame >= self.end {
            return None;
        }
        let stop = (self.frame + BLOCK).min(self.end);
        self.samples.clear();
        while self.frame < stop {
            while let Some(event) = self.song.events.get(self.next)
                && self.frame_of(event.at) <= self.frame
            {
                self.synth.send(&event.message);
                self.next += 1;
            }
            let until = self.song.events.get(self.next).map_or(stop, |event| {
                self.frame_of(event.at).clamp(self.frame + 1, stop)
            });
            let start = self.samples.len();
            self.samples
                .resize(start + (until - self.frame) as usize * 2, 0.);
            self.synth.render(&mut self.samples[start..]);
            self.frame = until;
        }
        Some(Block {
            samples: &self.samples,
            speakers: &self.speakers,
            rate: self.rate,
        })
    }

    /// Jump to `secs`: the synthesizer starts over and gets every message
    /// but the notes from before the target.
    pub fn seek(&mut self, secs: f64) -> f64 {
        let secs = secs.clamp(0., self.end as f64 / f64::from(self.rate));
        self.synth.reset();
        self.next = 0;
        while let Some(event) = self.song.events.get(self.next)
            && event.at < secs
        {
            if !event.message.is_note() {
                self.synth.send(&event.message);
            }
            self.next += 1;
        }
        self.frame = self.frame_of(secs);
        secs
    }
}

/// A MIDI file's one song: its title (a karaoke file's, else the first
/// track's name), artist and copyright, and its length.
pub fn describe(path: &Path) -> Option<Vec<SongTags>> {
    let song = parse(path).ok()?;
    let read = |bytes: &Option<Vec<u8>>| bytes.as_deref().and_then(|b| text(b, false));
    Some(vec![SongTags {
        song: None,
        title: read(&song.title),
        artist: read(&song.artist),
        comment: read(&song.copyright),
        info: StreamInfo {
            format: Some("MIDI"),
            channels: Some(2),
            duration: Some(song.length + TAIL),
            ..StreamInfo::default()
        },
        ..SongTags::default()
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tunes;

    /// A MIDI file and the test SoundFont in a folder with a Cyrillic name,
    /// as the owner's are.
    fn files(name: &str, notes: &[(f64, f64, u8)]) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("bitstream-midi-Кобза-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let midi = dir.join(name);
        std::fs::write(&midi, tunes::midi(notes, "Vesna")).unwrap();
        let soundfont = dir.join("tone.sf2");
        std::fs::write(&soundfont, tunes::soundfont()).unwrap();
        (midi, soundfont)
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn notes_sound_at_their_time_and_the_song_ends_after_its_tail() {
        let (midi, soundfont) = files("notes.mid", &[(0.25, 0.25, 69), (0.75, 0.25, 72)]);
        let mut player = Midi::with_soundfont(&midi, 48_000, &soundfont).unwrap();
        assert_eq!(player.info().duration, Some(1.0 + TAIL));
        let mut samples = Vec::new();
        while let Some(block) = player.next() {
            assert_eq!(block.speakers, [Speaker::FrontLeft, Speaker::FrontRight]);
            samples.extend_from_slice(block.samples);
        }
        assert_eq!(
            samples.len() / 2,
            3 * 48_000,
            "1 s of notes and the 2 s tail"
        );
        let at =
            |from: f64, to: f64| peak(&samples[(from * 96_000.) as usize..(to * 96_000.) as usize]);
        assert_eq!(
            at(0., 0.249),
            0.,
            "silent before the first note, to the frame"
        );
        assert!(at(0.26, 0.45) > 0.01, "the first note sounds");
        assert!(at(2.5, 3.0) < at(0.26, 0.45) / 10., "released by the end");
    }

    #[test]
    fn a_seek_lands_on_its_second_and_plays_on() {
        let (midi, soundfont) = files("seek.mid", &[(0., 2., 69)]);
        let mut player = Midi::with_soundfont(&midi, 44_100, &soundfont).unwrap();
        assert_eq!(player.seek(1.5), 1.5);
        let block = player.next().unwrap();
        // The note began before the target, so it isn't heard again.
        assert_eq!(peak(block.samples), 0.);
        assert_eq!(player.seek(99.), 4., "past the end: the end");
        assert!(player.next().is_none());
        assert_eq!(player.seek(0.), 0.);
        assert!(
            peak(player.next().unwrap().samples) > 0.01,
            "from the start, the note"
        );
    }

    #[test]
    fn a_midi_file_describes_its_title_and_length() {
        let (midi, _) = files("tags.mid", &[(0., 0.5, 60)]);
        let songs = describe(&midi).unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].title.as_deref(), Some("Vesna"));
        assert_eq!(songs[0].info.format, Some("MIDI"));
        assert_eq!(songs[0].info.duration, Some(0.5 + TAIL));
        let junk = midi.with_file_name("junk.mid");
        std::fs::write(&junk, b"RIFF....WAVE").unwrap();
        assert_eq!(describe(&junk), None);
        assert_eq!(
            Midi::with_soundfont(&junk, 48_000, &midi).err(),
            Some(LoadError::Damaged)
        );
    }

    #[test]
    fn the_players_soundfont_is_found_and_plays() {
        // The shipped bank is SF3: FluidSynth decodes its Ogg Vorbis samples
        // through libsndfile, which this test needs to find in the build.
        let soundfont = soundfont().expect("build.rs puts the SoundFont beside the binaries");
        assert_eq!(soundfont.extension().and_then(|e| e.to_str()), Some("sf3"));
        let (midi, _) = files("general.mid", &[(0., 0.3, 60)]);
        let mut player = Midi::with_soundfont(&midi, 48_000, &soundfont).unwrap();
        let first = player.next().unwrap();
        assert!(
            peak(first.samples) > 0.001,
            "a piano note from GeneralUser GS"
        );
    }
}

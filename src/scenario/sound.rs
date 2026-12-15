//! The music the scenarios play: generated, so a scenario needs no file of
//! the owner's and nothing copyrighted. Each song is drums, bass, chords and
//! a melody drawn from its seed, so the spectrum moves the way it does on a
//! real track and every song sounds a little different.
//!
//! A song is two short sections (without and with the melody) played in
//! turn to its full length: only those sections are synthesized, so a five
//! minute track costs about twenty seconds of synthesis.

use std::f32::consts::TAU;
use std::path::Path;

/// The generated files' sample rate: mono, 16 bit. Enough for the spectrum
/// up to 11 kHz at a third of a CD's size.
pub const RATE: u32 = 22_050;

/// Chord roots of a progression, in semitones above the key.
const PROGRESSIONS: [[i32; 4]; 4] = [[0, 7, 9, 5], [0, 5, 7, 5], [9, 5, 0, 7], [0, 3, 8, 10]];
/// The melody's notes: a pentatonic scale over two octaves.
const SCALE: [i32; 10] = [0, 2, 4, 7, 9, 12, 14, 16, 19, 21];
/// The mix goes through a soft saturation this hard, as mastered music is
/// made loud: the bars of the spectrum stand as tall as on a real track.
const DRIVE: f32 = 2.5;

/// One song's make-up.
#[derive(Clone, Debug, PartialEq)]
struct Score {
    /// Seconds per beat.
    beat: f32,
    /// The bass root in Hz.
    root: f32,
    progression: [i32; 4],
    /// The melody: a scale step per half beat of the four bars.
    melody: Vec<usize>,
    seed: u64,
}

fn hz(semitones: i32, base: f32) -> f32 {
    base * 2f32.powf(semitones as f32 / 12.)
}

impl Score {
    fn new(seed: u64) -> Score {
        let mut rng = fastrand::Rng::with_seed(seed);
        let bpm = rng.u32(84..=132) as f32;
        let root = hz(rng.i32(0..8), 65.41);
        let progression = PROGRESSIONS[rng.usize(..PROGRESSIONS.len())];
        let melody = (0..32).map(|_| rng.usize(..SCALE.len())).collect();
        Score {
            beat: 60. / bpm,
            root,
            progression,
            melody,
            seed,
        }
    }

    /// Four bars: one turn of the chord progression.
    fn section_seconds(&self) -> f32 {
        self.beat * 16.
    }

    /// One section, `lead` with the melody: samples from -1 to 1.
    fn section(&self, lead: bool) -> Vec<f32> {
        let frames = (self.section_seconds() * RATE as f32) as usize;
        let mut noise = fastrand::Rng::with_seed(self.seed ^ u64::from(lead));
        let mut last_noise = 0.;
        (0..frames)
            .map(|frame| {
                let t = frame as f32 / RATE as f32;
                let white = noise.f32() * 2. - 1.;
                // The difference of two noise samples keeps the highs: a hi-hat.
                let bright = white - last_noise;
                last_noise = white;
                (self.sample(t, lead, white, bright) * DRIVE).tanh()
            })
            .collect()
    }

    fn sample(&self, t: f32, lead: bool, white: f32, bright: f32) -> f32 {
        let beat_index = (t / self.beat) as usize;
        let in_beat = t % self.beat;
        let bar = beat_index / 4;
        let chord = self.progression[bar % 4];

        // Kick on every beat: a falling sine.
        let kick_phase = TAU * (48. * in_beat + 3. * (1. - (-30. * in_beat).exp()));
        let kick = kick_phase.sin() * (-14. * in_beat).exp() * 0.8;
        // Snare on beats two and four.
        let snare = if beat_index % 2 == 1 {
            let envelope = (-22. * in_beat).exp();
            (white * 0.3 + (TAU * 190. * in_beat).sin() * 0.15) * envelope
        } else {
            0.
        };
        // Hi-hat on every half beat.
        let half = self.beat / 2.;
        let hat = bright * (-70. * (t % half)).exp() * 0.12;
        // Bass: the chord's root with two overtones, plucked on each beat.
        let bass_hz = hz(chord, self.root);
        let bass_phase = TAU * bass_hz * t;
        let bass = (bass_phase.sin() + (2. * bass_phase).sin() / 2. + (3. * bass_phase).sin() / 3.)
            * (0.55 + 0.45 * (-5. * in_beat).exp())
            * 0.22;
        // Chords: a triad two octaves up, swelling over each bar.
        let swell = 0.6 + 0.4 * (TAU * t / (self.beat * 4.)).sin();
        let third = if self.progression[3] == 10 { 3 } else { 4 };
        let pad: f32 = [0, third, 7]
            .iter()
            .map(|&step| (TAU * hz(chord + step + 24, self.root) * t).sin())
            .sum::<f32>()
            * swell
            * 0.06;
        let melody = if lead {
            let step = ((t / half) as usize) % self.melody.len();
            let note = SCALE[self.melody[step]] + 36;
            let vibrato = 1. + 0.004 * (TAU * 5.5 * t).sin();
            let phase = TAU * hz(note, self.root) * vibrato * t;
            (phase.sin() + 0.3 * (2. * phase).sin()) * (-3. * (t % half)).exp() * 0.14
        } else {
            0.
        };
        kick + snare + hat + bass + pad + melody
    }
}

/// A song of `seconds`: sections without and with the melody in turn, a
/// short fade at each end, peaks at 0.8 of full scale.
pub fn render(seed: u64, seconds: f32) -> Vec<i16> {
    let score = Score::new(seed);
    let plain = score.section(false);
    let lead = score.section(true);
    let frames = (seconds * RATE as f32) as usize;
    let peak = plain
        .iter()
        .chain(&lead)
        .fold(0f32, |peak, s| peak.max(s.abs()))
        .max(f32::EPSILON);
    let gain = 0.8 / peak;
    let fade_in = RATE as usize / 2;
    let fade_out = RATE as usize * 3;
    // Verse, verse, chorus, chorus, verse, chorus... by section.
    let order = [false, false, true, true, false, true];
    (0..frames)
        .map(|frame| {
            let section = frame / plain.len();
            let source = if order[section % order.len()] {
                &lead
            } else {
                &plain
            };
            let mut s = source[frame % source.len()] * gain;
            if frame < fade_in {
                s *= frame as f32 / fade_in as f32;
            }
            if frames - frame < fade_out {
                s *= (frames - frame) as f32 / fade_out as f32;
            }
            (s.clamp(-1., 1.) * f32::from(i16::MAX)) as i16
        })
        .collect()
}

/// A mono 16-bit WAV file of `samples` at [`RATE`].
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// A generated song as a radio station sends it: a 44-byte WAV header with
/// no length (the stream has no end), then the song's sound, which the
/// station repeats. None when `wav` holds no sound chunk.
pub fn endless_wav(wav: &[u8]) -> Option<Vec<u8>> {
    let mut at = 12;
    while at + 8 <= wav.len() {
        let size = u32::from_le_bytes(wav[at + 4..at + 8].try_into().ok()?) as usize;
        if &wav[at..at + 4] == b"data" {
            let sound = wav.get(at + 8..at + 8 + size)?;
            let mut stream = wav_bytes(&[]);
            stream[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
            stream[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
            stream.extend_from_slice(sound);
            return Some(stream);
        }
        at += 8 + size + size % 2;
    }
    None
}

/// Write a song of `seconds` to `path`, unless a file of that size is
/// already there from an earlier run.
pub fn write(path: &Path, seed: u64, seconds: f32) -> std::io::Result<()> {
    let size = 44 + 2 * (seconds * RATE as f32) as u64;
    if std::fs::metadata(path).is_ok_and(|m| m.len() >= size) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("wav.tmp");
    std::fs::write(&temp, wav_bytes(&render(seed, seconds)))?;
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: &[i16]) -> f32 {
        let sum: f32 = samples
            .iter()
            .map(|&s| (f32::from(s) / f32::from(i16::MAX)).powi(2))
            .sum();
        (sum / samples.len() as f32).sqrt()
    }

    #[test]
    fn a_song_has_its_length_and_never_clips() {
        let song = render(7, 4.);
        assert_eq!(song.len(), 4 * RATE as usize);
        let peak = song.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak <= (0.81 * f32::from(i16::MAX)) as u16, "{peak}");
        let level = rms(&song[RATE as usize..3 * RATE as usize]);
        assert!((0.08..0.5).contains(&level), "{level}");
    }

    #[test]
    fn a_song_fades_in_and_out() {
        let song = render(3, 6.);
        assert_eq!(song[0], 0);
        assert!(rms(&song[..200]) < rms(&song[RATE as usize..2 * RATE as usize]) / 4.);
        assert!(song.last().unwrap().unsigned_abs() < 200);
    }

    #[test]
    fn the_same_seed_gives_the_same_song_and_others_differ() {
        assert_eq!(render(11, 1.), render(11, 1.));
        assert_ne!(render(11, 1.), render(12, 1.));
        assert_ne!(Score::new(1), Score::new(2));
    }

    #[test]
    fn the_melody_comes_and_goes_by_section() {
        let score = Score::new(5);
        let plain = score.section(false);
        let lead = score.section(true);
        assert_eq!(plain.len(), lead.len());
        assert_ne!(plain, lead);
        let tempo = 60. / score.beat;
        assert!((84. ..=132.).contains(&tempo.round()), "{tempo}");
    }

    #[test]
    fn the_wav_header_says_mono_16_bit_at_the_rate() {
        let bytes = wav_bytes(&[0, 1000, -1000]);
        assert_eq!(bytes.len(), 44 + 6);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 1, "channels");
        assert_eq!(
            u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
            RATE
        );
        assert_eq!(
            u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]),
            6
        );
    }

    #[test]
    fn a_song_streams_as_an_endless_wav() {
        let mut wav = wav_bytes(&[1, -1, 2]);
        // A tag chunk after the sound, as lofty writes one.
        wav.extend_from_slice(b"id3 \x03\x00\x00\x00abc\x00");
        let stream = endless_wav(&wav).unwrap();
        assert_eq!(&stream[..4], b"RIFF");
        assert_eq!(&stream[4..8], &u32::MAX.to_le_bytes());
        assert_eq!(&stream[36..40], b"data");
        assert_eq!(&stream[40..44], &u32::MAX.to_le_bytes());
        assert_eq!(stream.len(), 44 + 6, "the sound only, not the tag");
        assert_eq!(endless_wav(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn a_written_song_decodes_and_is_kept_for_the_next_run() {
        let dir = std::env::temp_dir().join(format!("bitstream-sound-{}", std::process::id()));
        let path = dir.join("song.wav");
        write(&path, 9, 1.5).unwrap();
        let input = crate::audio::Input::File(path.clone());
        let mut source = crate::audio::Source::open(&input, None).unwrap();
        let mut frames = 0;
        while let Some(block) = source.next().unwrap() {
            assert_eq!(block.rate, RATE);
            frames += block.samples.len();
        }
        assert_eq!(frames, (1.5 * RATE as f32) as usize);
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        write(&path, 9, 1.5).unwrap();
        let again = std::fs::metadata(&path).unwrap().modified().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(written, again, "not written twice");
    }
}

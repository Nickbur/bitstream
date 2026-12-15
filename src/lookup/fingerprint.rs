//! A track's Chromaprint fingerprint (spec 6.1, BS44), the sound's short
//! signature AcoustID recognises: the first two minutes of the file go
//! through the player's own decoder, so every format the player plays can be
//! recognised, and `rusty-chromaprint` turns the samples into the compressed
//! text AcoustID takes. Only that text and the track's length leave the
//! computer.

use crate::audio::{Decoder, Input};
use rusty_chromaprint::{Configuration, FingerprintCompressor, Fingerprinter};
use std::fmt;
use std::path::Path;

/// How much of the track is listened to, in seconds: AcoustID recognises a
/// track from its first two minutes.
pub const LISTEN_SECONDS: f64 = 120.;
/// A track shorter than this is too short to recognise.
pub const MIN_SECONDS: f64 = 10.;
/// The rate the synthesized formats (trackers, chips, MIDI) render at; the
/// fingerprinter resamples whatever it gets to its own 11025 Hz.
const RENDER_RATE: u32 = 44_100;

/// What AcoustID is asked: the fingerprint text and the whole track's
/// length in seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    pub encoded: String,
    pub seconds: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Under [`MIN_SECONDS`] of sound.
    TooShort,
    /// The file can't be decoded, or the fingerprinter can't take its sound.
    Unreadable(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::TooShort => f.write_str("the track is too short to recognise"),
            Error::Unreadable(why) => write!(f, "the track can't be listened to: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// The fingerprint of `samples` (mono, 16-bit, at `rate`). `length` is the
/// whole track's length when the decoder knows it, else what was heard.
pub fn from_samples(rate: u32, samples: &[i16], length: Option<f64>) -> Result<Fingerprint, Error> {
    let heard = samples.len() as f64 / f64::from(rate.max(1));
    if heard < MIN_SECONDS {
        return Err(Error::TooShort);
    }
    let config = Configuration::preset_test2();
    let mut printer = Fingerprinter::new(&config);
    printer
        .start(rate, 1)
        .map_err(|e| Error::Unreadable(format!("{e:?}")))?;
    printer.consume(samples);
    printer.finish();
    let bytes = FingerprintCompressor::from(&config).compress(printer.fingerprint());
    Ok(Fingerprint {
        encoded: base64_url(&bytes),
        seconds: length.unwrap_or(heard).round() as u32,
    })
}

/// The fingerprint of the file at `path`: the first [`LISTEN_SECONDS`] of
/// what the player plays, mixed down to one channel.
pub fn of_file(path: &Path) -> Result<Fingerprint, Error> {
    let mut decoder = Decoder::open(&Input::File(path.to_path_buf()), None, RENDER_RATE)
        .map_err(|e| Error::Unreadable(e.reason()))?;
    let length = decoder.info().duration;
    let mut mono: Vec<i16> = Vec::new();
    let mut rate = 0;
    loop {
        let block = match decoder.next() {
            Ok(Some(block)) => block,
            Ok(None) => break,
            Err(_) if !mono.is_empty() => break,
            Err(e) => return Err(Error::Unreadable(e.reason())),
        };
        rate = block.rate;
        let channels = block.speakers.len().max(1);
        mono.extend(block.samples.chunks_exact(channels).map(|frame| {
            let mean = frame.iter().sum::<f32>() / channels as f32;
            (mean.clamp(-1., 1.) * f32::from(i16::MAX)) as i16
        }));
        if mono.len() as f64 >= LISTEN_SECONDS * f64::from(rate) {
            break;
        }
    }
    mono.truncate((LISTEN_SECONDS * f64::from(rate)) as usize);
    from_samples(rate, &mono, length)
}

/// URL-safe base64 without padding, the form AcoustID takes.
fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::with_capacity(bytes.len() * 4 / 3 + 2);
    for chunk in bytes.chunks(3) {
        let group = chunk.iter().enumerate().fold(0u32, |group, (i, &byte)| {
            group | u32::from(byte) << (16 - 8 * i)
        });
        // A chunk of n bytes makes n + 1 characters.
        for i in 0..=chunk.len() {
            text.push(ALPHABET[(group >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::fixtures;

    /// A sound that doesn't repeat: a tone sweeping from `start` Hz, with
    /// noise from a fixed seed, so the same call makes the same samples.
    fn sound(rate: u32, seconds: f64, start: f32) -> Vec<i16> {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        (0..(f64::from(rate) * seconds) as usize)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let tone = (2. * std::f32::consts::PI * (start + 300. * t) * t).sin() * 0.4;
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let noise = (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                ((tone + noise * 0.1) * f32::from(i16::MAX)) as i16
            })
            .collect()
    }

    #[test]
    fn the_same_sound_gives_the_same_fingerprint() {
        let first = from_samples(44_100, &sound(44_100, 15., 200.), None).unwrap();
        let again = from_samples(44_100, &sound(44_100, 15., 200.), None).unwrap();
        assert_eq!(first, again);
        assert!(!first.encoded.is_empty());
        assert_eq!(first.seconds, 15, "the length is what was heard");
    }

    #[test]
    fn a_different_sound_gives_a_different_fingerprint() {
        let first = from_samples(44_100, &sound(44_100, 15., 200.), None).unwrap();
        let other = from_samples(44_100, &sound(44_100, 15., 900.), None).unwrap();
        assert_ne!(first.encoded, other.encoded);
    }

    #[test]
    fn under_ten_seconds_is_refused() {
        assert_eq!(
            from_samples(44_100, &sound(44_100, 9.5, 200.), None),
            Err(Error::TooShort)
        );
        assert!(from_samples(44_100, &sound(44_100, 10., 200.), None).is_ok());
    }

    #[test]
    fn the_whole_length_is_what_the_decoder_says() {
        let print = from_samples(44_100, &sound(44_100, 12., 200.), Some(215.4)).unwrap();
        assert_eq!(print.seconds, 215);
    }

    #[test]
    fn a_file_is_listened_to_through_the_players_decoder() {
        let path = fixtures::reference("fingerprint-reference.wav", 44_100, 44_100 * 14);
        let first = of_file(&path).unwrap();
        assert_eq!(
            of_file(&path).unwrap(),
            first,
            "the same file, the same print"
        );
        assert_eq!(first.seconds, 14);
        let short = fixtures::reference("fingerprint-short.wav", 44_100, 44_100 * 4);
        assert_eq!(of_file(&short), Err(Error::TooShort));
    }

    #[test]
    fn only_the_first_two_minutes_are_listened_to() {
        let long = fixtures::reference("fingerprint-long.wav", 8_000, 8_000 * 150);
        let print = of_file(&long).unwrap();
        assert_eq!(print.seconds, 150, "the whole length is still told");
        let head = fixtures::reference("fingerprint-head.wav", 8_000, 8_000 * 120);
        assert_eq!(
            print.encoded,
            of_file(&head).unwrap().encoded,
            "what follows the first two minutes is not heard"
        );
    }

    #[test]
    fn a_file_that_is_no_sound_is_unreadable() {
        let path = std::env::temp_dir().join("bitstream-fingerprint-not-audio.mp3");
        std::fs::write(&path, b"this is not an mp3").unwrap();
        assert!(matches!(of_file(&path), Err(Error::Unreadable(_))));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn base64_is_url_safe_and_unpadded() {
        assert_eq!(base64_url(b""), "");
        assert_eq!(base64_url(b"f"), "Zg");
        assert_eq!(base64_url(b"fo"), "Zm8");
        assert_eq!(base64_url(b"foo"), "Zm9v");
        assert_eq!(base64_url(&[0xfb, 0xff, 0xfe]), "-__-");
    }
}

//! Test files made by a general-purpose FFmpeg, the `ffmpeg` program in
//! `native/ffmpeg-tools/bin` (BUILD.md): the FFmpeg the player ships only
//! decodes (E4), so the encoders the tests need come from there, and the
//! repository carries no audio. DSD files, which FFmpeg can't write, are put
//! together here byte by byte.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// The machine's output device, for one test at a time: exclusive mode
/// takes it from every other stream, so tests that play on it take turns.
pub fn device() -> MutexGuard<'static, ()> {
    static DEVICE: Mutex<()> = Mutex::new(());
    DEVICE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folder this test run writes its files into.
fn folder() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("bitstream-fixtures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp folder");
        dir
    })
}

fn ffmpeg_program() -> PathBuf {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("native/ffmpeg-tools/bin")
        .join(name)
}

/// A file `name` made by `ffmpeg <args> <path>`, once per run: tests that
/// ask for the same name share it.
pub fn make(name: &str, args: &[&str]) -> PathBuf {
    static MADE: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let made = MADE.get_or_init(Default::default);
    let mut made = made
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(path) = made.get(name) {
        return path.clone();
    }
    let path = folder().join(name);
    let output = Command::new(ffmpeg_program())
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .arg(&path)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", ffmpeg_program().display()));
    assert!(
        output.status.success(),
        "ffmpeg {args:?} {name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    made.insert(name.to_string(), path.clone());
    path
}

/// `seconds` of a 440 Hz tone at `rate`, mono, as FFmpeg's input arguments.
pub fn tone(rate: u32, seconds: f64) -> Vec<String> {
    vec![
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("sine=frequency=440:sample_rate={rate}:duration={seconds}"),
    ]
}

/// Exactly `frames` frames at `rate` of a sound that never repeats (a rising
/// tone with noise), stereo, as a 32-bit float WAV: the reference the
/// gapless tests cut into parts and put back together.
pub fn reference(name: &str, rate: u32, frames: usize) -> PathBuf {
    let path = folder().join(name);
    let mut samples = Vec::with_capacity(frames * 2);
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let tone = (2. * std::f32::consts::PI * (200. + 400. * t) * t).sin() * 0.4;
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let noise = (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
        samples.push(tone + noise * 0.1);
        samples.push(tone - noise * 0.1);
    }
    write_float_wav(&path, rate, 2, &samples);
    path
}

/// A 32-bit float WAV file.
pub fn write_float_wav(path: &Path, rate: u32, channels: u16, samples: &[f32]) {
    let data = (samples.len() * 4) as u32;
    let mut bytes = Vec::with_capacity(44 + data as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * u32::from(channels) * 4).to_le_bytes());
    bytes.extend_from_slice(&(channels * 4).to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).expect("the fixture is written");
}

/// The DSD idle pattern: a run of these bytes decodes to silence.
const DSD_SILENCE: u8 = 0x69;

/// A DSF file (Sony's DSD stream file): stereo DSD64 of `seconds`.
pub fn dsf(name: &str, seconds: f64) -> PathBuf {
    const BLOCK: usize = 4096;
    let rate = 2_822_400u32;
    let bits = (f64::from(rate) * seconds) as u64;
    let bytes_per_channel = bits.div_ceil(8) as usize;
    let blocks = bytes_per_channel.div_ceil(BLOCK);
    let data_len = blocks * BLOCK * 2;
    let total = 28 + 52 + 12 + data_len as u64;
    let mut file = Vec::with_capacity(total as usize);
    file.extend_from_slice(b"DSD ");
    file.extend_from_slice(&28u64.to_le_bytes());
    file.extend_from_slice(&total.to_le_bytes());
    file.extend_from_slice(&0u64.to_le_bytes());
    file.extend_from_slice(b"fmt ");
    file.extend_from_slice(&52u64.to_le_bytes());
    for field in [1u32, 0, 2, 2, rate, 1] {
        file.extend_from_slice(&field.to_le_bytes());
    }
    file.extend_from_slice(&bits.to_le_bytes());
    file.extend_from_slice(&(BLOCK as u32).to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&(12 + data_len as u64).to_le_bytes());
    file.resize(file.len() + data_len, DSD_SILENCE);
    let path = folder().join(name);
    std::fs::write(&path, file).expect("the fixture is written");
    path
}

/// A DSDIFF file (.dff, Philips' DSD interchange format): stereo DSD64 of
/// `seconds`, uncompressed.
pub fn dff(name: &str, seconds: f64) -> PathBuf {
    let rate = 2_822_400u32;
    let data_len = (f64::from(rate) * seconds / 8.) as u64 * 2;
    let chunk = |id: &[u8], body: &[u8]| {
        let mut out = id.to_vec();
        out.extend_from_slice(&(body.len() as u64).to_be_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    };
    let mut channels = 2u16.to_be_bytes().to_vec();
    channels.extend_from_slice(b"SLFTSRGT");
    let mut compression = b"DSD ".to_vec();
    let label = b"not compressed";
    compression.push(label.len() as u8);
    compression.extend_from_slice(label);
    let mut properties = b"SND ".to_vec();
    properties.extend(chunk(b"FS  ", &rate.to_be_bytes()));
    properties.extend(chunk(b"CHNL", &channels));
    properties.extend(chunk(b"CMPR", &compression));
    let mut form = b"DSD ".to_vec();
    form.extend(chunk(b"FVER", &0x0105_0000u32.to_be_bytes()));
    form.extend(chunk(b"PROP", &properties));
    form.extend(chunk(b"DSD ", &vec![DSD_SILENCE; data_len as usize]));
    let path = folder().join(name);
    std::fs::write(&path, chunk(b"FRM8", &form)).expect("the fixture is written");
    path
}

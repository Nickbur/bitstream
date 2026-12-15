//! Tiny music files of each kind libopenmpt, Game_Music_Emu, vgmstream and
//! FluidSynth play, written byte by byte for the tests (the repository
//! carries no music): a tracker module with two songs, NSF and NSFE files
//! with a few bytes of 6502 code that hold a tone, a VGM file with a loop
//! and GD3 tags, a TXTH header over raw PCM for vgmstream, a MIDI file, and
//! a SoundFont with one sine instrument.

use std::path::{Path, PathBuf};

/// Every name and text the files carry is a made-up one (unslop 4.7).
pub const ARTIST: &str = "Pixel Kozak";
pub const GAME: &str = "Steppe Run";

fn pad(text: &str, size: usize) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(size, 0);
    bytes
}

/// A ProTracker module with two songs: order 0 plays pattern 0 (32 rows,
/// 3.84 s) and jumps back to itself; order 1, which it never reaches, plays
/// pattern 1 (64 rows, 7.68 s). libopenmpt finds the second as a subsong.
pub fn module() -> Vec<u8> {
    let mut data = pad("Steppe Run", 20);
    for sample in 0..31 {
        let mut header = pad(if sample == 0 { "square" } else { "" }, 22);
        if sample == 0 {
            // 16 words long, no finetune, full volume, looped whole.
            header.extend_from_slice(&[0, 16, 0, 64, 0, 0, 0, 16]);
        } else {
            header.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        }
        data.extend_from_slice(&header);
    }
    data.push(2); // song length: two orders
    data.push(127); // no restart position
    let mut orders = [0u8; 128];
    orders[1] = 1;
    data.extend_from_slice(&orders);
    data.extend_from_slice(b"M.K.");
    // A cell: sample high nibble and period, period low, sample low nibble
    // and effect, parameter.
    let cell = |sample: u8, period: u16, effect: u8, parameter: u8| {
        [
            (sample & 0xF0) | ((period >> 8) as u8 & 0x0F),
            period as u8,
            ((sample & 0x0F) << 4) | effect,
            parameter,
        ]
    };
    let mut first = vec![0u8; 1024];
    first[..4].copy_from_slice(&cell(1, 214, 0, 0));
    // Row 31, channel 2: B00, back to order 0.
    let at = 31 * 16 + 4;
    first[at..at + 4].copy_from_slice(&cell(0, 0, 0x0B, 0));
    let mut second = vec![0u8; 1024];
    second[..4].copy_from_slice(&cell(1, 428, 0, 0));
    data.extend_from_slice(&first);
    data.extend_from_slice(&second);
    for i in 0..32 {
        data.push(if i < 16 { 64 } else { 192 });
    }
    data
}

/// 6502 code loaded at $8000: init ($8000) holds a square tone on the first
/// pulse channel, its pitch set by the song number; play ($801A) returns.
fn nes_code() -> Vec<u8> {
    vec![
        0x0A, 0x0A, 0x0A, 0x0A, // ASL A x4: song * 16
        0x18, 0x69, 0x80, // CLC; ADC #$80
        0x8D, 0x02, 0x40, // STA $4002: period, low byte
        0xA9, 0x0F, 0x8D, 0x15, 0x40, // enable the channels
        0xA9, 0xBF, 0x8D, 0x00, 0x40, // 50% duty, constant volume 15
        0xA9, 0x00, 0x8D, 0x03, 0x40, // period high bits, start
        0x60, // RTS
        0x60, // play: RTS
    ]
}

const NES_LOAD: u16 = 0x8000;
const NES_INIT: u16 = 0x8000;
const NES_PLAY: u16 = 0x801A;

/// An NSF file of `songs` songs with no lengths: each plays the default.
pub fn nsf(songs: u8) -> Vec<u8> {
    let mut data = b"NESM\x1A".to_vec();
    data.push(1);
    data.push(songs);
    data.push(1);
    for address in [NES_LOAD, NES_INIT, NES_PLAY] {
        data.extend_from_slice(&address.to_le_bytes());
    }
    data.extend_from_slice(&pad(GAME, 32));
    data.extend_from_slice(&pad(ARTIST, 32));
    data.extend_from_slice(&pad("1994 Kalyna Soft", 32));
    data.extend_from_slice(&16_666u16.to_le_bytes());
    data.extend_from_slice(&[0; 8]);
    data.extend_from_slice(&20_000u16.to_le_bytes());
    data.extend_from_slice(&[0; 6]);
    assert_eq!(data.len(), 0x80);
    data.extend_from_slice(&nes_code());
    data
}

fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(id);
    out.extend_from_slice(body);
    out
}

/// An NSFE file whose songs have these titles and lengths (milliseconds).
pub fn nsfe(songs: &[(&str, u32)]) -> Vec<u8> {
    let mut info = Vec::new();
    for address in [NES_LOAD, NES_INIT, NES_PLAY] {
        info.extend_from_slice(&address.to_le_bytes());
    }
    info.extend_from_slice(&[0, 0, songs.len() as u8, 0]);
    let mut auth = Vec::new();
    for text in [GAME, ARTIST, "1994 Kalyna Soft", "Olena"] {
        auth.extend_from_slice(text.as_bytes());
        auth.push(0);
    }
    let mut labels = Vec::new();
    let mut times = Vec::new();
    for (title, length) in songs {
        labels.extend_from_slice(title.as_bytes());
        labels.push(0);
        times.extend_from_slice(&length.to_le_bytes());
    }
    let mut data = b"NSFE".to_vec();
    data.extend(chunk(b"INFO", &info));
    data.extend(chunk(b"DATA", &nes_code()));
    data.extend(chunk(b"auth", &auth));
    data.extend(chunk(b"tlbl", &labels));
    data.extend(chunk(b"time", &times));
    data.extend(chunk(b"NEND", &[]));
    data
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// A VGM file for the SN76489: a tone for `intro` samples (at VGM's 44.1
/// kHz), then a looped part of `looped` samples at another pitch, with GD3
/// tags.
pub fn vgm(intro: u32, looped: u32, title: &str) -> Vec<u8> {
    let mut header = vec![0u8; 0x80];
    header[..4].copy_from_slice(b"Vgm ");
    header[0x08..0x0C].copy_from_slice(&0x151u32.to_le_bytes());
    header[0x0C..0x10].copy_from_slice(&3_579_545u32.to_le_bytes());
    header[0x18..0x1C].copy_from_slice(&(intro + looped).to_le_bytes());
    header[0x20..0x24].copy_from_slice(&looped.to_le_bytes());
    header[0x24..0x28].copy_from_slice(&60u32.to_le_bytes());
    header[0x28..0x2A].copy_from_slice(&9u16.to_le_bytes());
    header[0x2A] = 16;
    header[0x34..0x38].copy_from_slice(&(0x80u32 - 0x34).to_le_bytes());
    let wait = |out: &mut Vec<u8>, mut samples: u32| {
        while samples > 0 {
            let step = samples.min(0xFFFF);
            out.push(0x61);
            out.extend_from_slice(&(step as u16).to_le_bytes());
            samples -= step;
        }
    };
    let mut data = header;
    // Tone 0: period 0x0FE (about 440 Hz), loud.
    data.extend_from_slice(&[0x50, 0x8E, 0x50, 0x0F, 0x50, 0x90]);
    wait(&mut data, intro);
    let loop_at = data.len() as u32;
    data.extend_from_slice(&[0x50, 0x8A, 0x50, 0x0A]);
    wait(&mut data, looped);
    data.push(0x66);
    let gd3_at = data.len() as u32;
    let mut texts = Vec::new();
    for text in [
        title,
        "",
        GAME,
        "",
        "Sega Master System",
        "",
        ARTIST,
        "",
        "1994",
        "Olena",
        "",
    ] {
        texts.extend(utf16(text));
    }
    data.extend_from_slice(b"Gd3 ");
    data.extend_from_slice(&0x100u32.to_le_bytes());
    data.extend_from_slice(&(texts.len() as u32).to_le_bytes());
    data.extend_from_slice(&texts);
    let end = data.len() as u32;
    data[0x04..0x08].copy_from_slice(&(end - 4).to_le_bytes());
    data[0x14..0x18].copy_from_slice(&(gd3_at - 0x14).to_le_bytes());
    data[0x1C..0x20].copy_from_slice(&(loop_at - 0x1C).to_le_bytes());
    data
}

/// Raw 16-bit stereo PCM at 22,050 Hz in `folder` with a TXTH header beside
/// it, which vgmstream reads: `songs` subsongs (one or two) of one second
/// each, looped from 0.5 s to the end. The file's name is `name`.
pub fn txth(folder: &Path, name: &str, songs: u32) -> PathBuf {
    const RATE: u32 = 22_050;
    let mut pcm = Vec::new();
    for song in 0..songs {
        let hz = if song == 0 { 440. } else { 660. };
        for i in 0..RATE {
            let value = (f64::sin(std::f64::consts::TAU * hz * f64::from(i) / f64::from(RATE))
                * 12_000.) as i16;
            pcm.extend_from_slice(&value.to_le_bytes());
            pcm.extend_from_slice(&value.to_le_bytes());
        }
    }
    let path = folder.join(name);
    std::fs::write(&path, &pcm).expect("the PCM file");
    let header = format!(
        "codec = PCM16LE\nchannels = 2\ninterleave = 0x02\nsample_rate = {RATE}\n\
         start_offset = 0\nnum_samples = {RATE}\nloop_start_sample = {}\n\
         loop_end_sample = {RATE}\nsubsong_count = {songs}\nsubsong_spacing = {}\n",
        RATE / 2,
        RATE * 4,
    );
    std::fs::write(folder.join(format!("{name}.txth")), header).expect("the TXTH file");
    path
}

/// A type 0 MIDI file at 120 BPM (480 ticks a quarter): program 0 on
/// channel 1, and these notes, each `(start, length, key)` in seconds.
pub fn midi(notes: &[(f64, f64, u8)], title: &str) -> Vec<u8> {
    let tick = |seconds: f64| (seconds * 960.).round() as u64;
    let mut events: Vec<(u64, Vec<u8>)> = vec![(0, vec![0xC0, 0])];
    for &(start, length, key) in notes {
        events.push((tick(start), vec![0x90, key, 100]));
        events.push((tick(start + length), vec![0x80, key, 0]));
    }
    events.sort_by_key(|(at, _)| *at);
    let number = |out: &mut Vec<u8>, value: u64| {
        let mut groups = vec![(value & 0x7F) as u8];
        let mut rest = value >> 7;
        while rest > 0 {
            groups.push((rest & 0x7F) as u8 | 0x80);
            rest >>= 7;
        }
        out.extend(groups.into_iter().rev());
    };
    let mut track = vec![0x00, 0xFF, 0x03, title.len() as u8];
    track.extend_from_slice(title.as_bytes());
    let mut last = 0;
    for (at, bytes) in events {
        number(&mut track, at - last);
        last = at;
        track.extend(bytes);
    }
    track.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);
    let mut data = b"MThd".to_vec();
    data.extend_from_slice(&6u32.to_be_bytes());
    data.extend_from_slice(&[0, 0, 0, 1]);
    data.extend_from_slice(&480u16.to_be_bytes());
    data.extend_from_slice(b"MTrk");
    data.extend_from_slice(&(track.len() as u32).to_be_bytes());
    data.extend(track);
    data
}

fn riff_chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn list(kind: &[u8; 4], chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut body = kind.to_vec();
    for chunk in chunks {
        body.extend_from_slice(chunk);
    }
    riff_chunk(b"LIST", &body)
}

/// A SoundFont 2 with one preset (bank 0, program 0) on every key: a looped
/// sine at 441 Hz, 44 cycles of it.
pub fn soundfont() -> Vec<u8> {
    const RATE: u32 = 44_100;
    const FRAMES: u32 = 4_400;
    let mut samples = Vec::new();
    for i in 0..FRAMES {
        let value = (f64::sin(std::f64::consts::TAU * 441. * f64::from(i) / f64::from(RATE))
            * 16_000.) as i16;
        samples.extend_from_slice(&value.to_le_bytes());
    }
    // Every sample is followed by 46 zero points.
    samples.extend_from_slice(&[0; 92]);
    let info = list(
        b"INFO",
        &[
            riff_chunk(b"ifil", &[2, 0, 1, 0]),
            riff_chunk(b"isng", b"EMU8000\0"),
            riff_chunk(b"INAM", b"Tone\0\0"),
        ],
    );
    let sdta = list(b"sdta", &[riff_chunk(b"smpl", &samples)]);
    let u16s =
        |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let mut phdr = pad("Tone", 20);
    phdr.extend(u16s(&[0, 0, 0]));
    phdr.extend_from_slice(&[0; 12]);
    phdr.extend(pad("EOP", 20));
    phdr.extend(u16s(&[0, 0, 1]));
    phdr.extend_from_slice(&[0; 12]);
    let mut inst = pad("Tone", 20);
    inst.extend(u16s(&[0]));
    inst.extend(pad("EOI", 20));
    inst.extend(u16s(&[1]));
    let mut shdr = pad("sine", 20);
    for value in [0, FRAMES, 100, FRAMES, RATE] {
        shdr.extend_from_slice(&value.to_le_bytes());
    }
    // Original key A4 (69), no correction, no link, mono.
    shdr.extend_from_slice(&[69, 0]);
    shdr.extend(u16s(&[0, 1]));
    shdr.extend(pad("EOS", 46));
    let pdta = list(
        b"pdta",
        &[
            riff_chunk(b"phdr", &phdr),
            riff_chunk(b"pbag", &u16s(&[0, 0, 1, 0])),
            riff_chunk(b"pmod", &[0; 10]),
            // Generator 41: the instrument; then the terminal record.
            riff_chunk(b"pgen", &u16s(&[41, 0, 0, 0])),
            riff_chunk(b"inst", &inst),
            riff_chunk(b"ibag", &u16s(&[0, 0, 2, 0])),
            riff_chunk(b"imod", &[0; 10]),
            // Generator 54: loop continuously; 53: the sample (always last).
            riff_chunk(b"igen", &u16s(&[54, 1, 53, 0, 0, 0])),
            riff_chunk(b"shdr", &shdr),
        ],
    );
    let mut body = b"sfbk".to_vec();
    body.extend(info);
    body.extend(sdta);
    body.extend(pdta);
    riff_chunk(b"RIFF", &body)
}

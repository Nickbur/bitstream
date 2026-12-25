//! The engine against real files: every format family of spec 10 decoded
//! from files the bundled FFmpeg makes, gapless hand-overs sample for
//! sample, the edges encoders add trimmed, a surround file laid out on the
//! device, and internet radio from a station on this machine.

use super::chain::{Chain, Decoded, News};
#[cfg(windows)]
use super::exclusive;
use super::fixtures::{self, make, tone};
use super::layout::device_speakers;
use super::replaygain::{Gain, Loudness};
use super::station::{Programme, Station};
use super::tunes;
use super::*;
use lofty::config::WriteOptions;
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst};
use lofty::tag::TagExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

fn file(path: &Path) -> Input {
    Input::File(path.to_path_buf())
}

fn track(path: &Path, start: f64, end: Option<f64>, token: u64) -> Track {
    Track {
        input: file(path),
        range: Range { start, end },
        token,
    }
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

/// `make` with owned arguments.
fn encode(name: &str, input: Vec<String>, output: &[&str]) -> std::path::PathBuf {
    let mut all = input;
    all.extend(args(output));
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    make(name, &all)
}

/// Every sample of a file, as FFmpeg decodes it: interleaved, its channel
/// count and rate.
fn decode_all(path: &Path) -> (Vec<f32>, usize, u32) {
    let mut source = Source::open(&file(path), None).unwrap();
    let (mut samples, mut channels, mut rate) = (Vec::new(), 0, 0);
    while let Some(block) = source.next().unwrap() {
        channels = block.speakers.len();
        rate = block.rate;
        samples.extend_from_slice(block.samples);
    }
    (samples, channels, rate)
}

/// Play a chain to its end; the sound and the output frames where each
/// hand-over happened.
fn play_out(chain: &mut Chain) -> (Vec<f32>, Vec<(u64, usize)>) {
    let mut out = Vec::new();
    let mut crossings = Vec::new();
    loop {
        let before = out.len() / chain.channels();
        match chain.decode(&mut out) {
            Decoded::Sound => {}
            Decoded::Crossed { track, at, .. } => crossings.push((track.token, before + at)),
            Decoded::Ended => return (out, crossings),
            Decoded::Waiting => panic!("a file never waits"),
        }
    }
}

fn stereo_chain(rate: u32) -> Chain {
    Chain::new(rate, device_speakers(2), Arc::new(AtomicBool::new(false)))
}

#[test]
fn status_survives_the_round_trip_through_an_atomic() {
    for status in [Status::Stopped, Status::Playing, Status::Paused] {
        assert_eq!(Status::from_u8(status.as_u8()), status);
    }
    assert_eq!(Status::from_u8(9), Status::Stopped);
}

/// One file of each format family FFmpeg can write, opened and decoded,
/// with the stream info the display shows (spec 3, spec 10).
#[test]
fn every_format_family_decodes_with_its_stream_info() {
    let cases: [(&str, &[&str], &str, Option<u8>); 15] = [
        (
            "tone.mp3",
            &["-c:a", "libmp3lame", "-b:a", "128k"],
            "MP3",
            None,
        ),
        ("tone.m4a", &["-c:a", "aac"], "AAC", None),
        (
            "tone.flac",
            &["-sample_fmt", "s32", "-c:a", "flac"],
            "FLAC",
            Some(24),
        ),
        ("alac.m4a", &["-c:a", "alac"], "ALAC", Some(16)),
        ("tone.ogg", &["-c:a", "libvorbis"], "Vorbis", None),
        ("tone.opus", &["-c:a", "libopus"], "Opus", None),
        ("tone.wma", &["-c:a", "wmav2"], "WMA", None),
        ("tone.wv", &["-c:a", "wavpack"], "WavPack", Some(16)),
        ("tone.tta", &["-c:a", "tta"], "TTA", Some(16)),
        ("tone.wav", &["-c:a", "pcm_s24le"], "WAV", Some(24)),
        ("tone.aiff", &["-c:a", "pcm_s16be"], "AIFF", Some(16)),
        ("tone.eac3", &["-c:a", "eac3"], "E-AC3", None),
        ("tone.dts", &["-strict", "-2", "-c:a", "dca"], "DTS", None),
        (
            "truehd.mka",
            &["-strict", "-2", "-c:a", "truehd"],
            "TrueHD",
            None,
        ),
        ("tone.mp2", &["-c:a", "mp2"], "MP2", None),
    ];
    for (name, output, format, bits) in cases {
        let path = encode(name, tone(48_000, 1.), output);
        let source = Source::open(&file(&path), None).unwrap();
        let info = source.info().clone();
        assert_eq!(info.format, Some(format), "{name}");
        assert_eq!(info.sample_rate, Some(48_000), "{name}");
        assert_eq!(info.channels, Some(1), "{name}");
        if let Some(bits) = bits {
            assert_eq!(info.bit_depth, Some(bits), "{name}");
        }
        let duration = info.duration.unwrap_or_else(|| panic!("{name}: no length"));
        assert!((0.9..1.2).contains(&duration), "{name}: {duration}");
        let (samples, channels, rate) = decode_all(&path);
        assert_eq!((channels, rate), (1, 48_000), "{name}");
        let frames = samples.len();
        assert!(
            (47_000..50_000).contains(&frames),
            "{name}: {frames} frames"
        );
        let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.05, "{name}: it is sound, not silence ({peak})");
    }
}

/// The audio of a video file plays (spec 10): FFmpeg picks the audio
/// stream and leaves the picture.
#[test]
fn the_sound_of_a_video_file_plays() {
    let mut input = args(&["-f", "lavfi", "-i", "testsrc=size=64x48:rate=10:duration=1"]);
    input.extend(tone(44_100, 1.));
    for (name, codecs, format) in [
        ("film.mkv", ["-c:v", "mpeg4", "-c:a", "libvorbis"], "Vorbis"),
        ("film.mp4", ["-c:v", "mpeg4", "-c:a", "aac"], "AAC"),
    ] {
        let path = encode(name, input.clone(), &codecs);
        let source = Source::open(&file(&path), None).unwrap();
        assert_eq!(source.info().format, Some(format), "{name}");
        if name.ends_with(".mp4") {
            assert!(
                source.info().kbps.is_some(),
                "{name}: the sound's own bitrate"
            );
        }
        let (samples, channels, _) = decode_all(&path);
        assert_eq!(channels, 1, "{name}");
        assert!(samples.len() > 40_000, "{name}: {}", samples.len());
    }
}

/// DSD (DSF and DFF) is converted to PCM by FFmpeg (spec 10); the stream
/// info names the DSD rate, not the PCM one.
#[test]
fn dsd_files_play_as_pcm_and_show_their_own_rate() {
    for path in [
        fixtures::dsf("idle.dsf", 0.5),
        fixtures::dff("idle.dff", 0.5),
    ] {
        let source = Source::open(&file(&path), None).unwrap();
        let info = source.info().clone();
        assert_eq!(info.format, Some("DSD"), "{}", path.display());
        assert_eq!(info.sample_rate, Some(2_822_400));
        assert_eq!(info.channels, Some(2));
        assert_eq!(info.bit_depth, None, "no bit depth for one-bit sound");
        let (samples, channels, rate) = decode_all(&path);
        assert_eq!((channels, rate), (2, 352_800), "{}", path.display());
        let frames = samples.len() / 2;
        assert!((170_000..185_000).contains(&frames), "{frames}");
    }
}

/// The formats FFmpeg reads but can't write: no test file can be made
/// here, so the decoder and the reader of each must be in the build.
#[test]
fn the_formats_ffmpeg_cannot_write_have_their_decoders() {
    use rsmpeg::avcodec::AVCodec;
    use rsmpeg::avformat::AVInputFormat;
    ffmpeg::init();
    for codec in [
        rsmpeg::ffi::AV_CODEC_ID_APE,
        rsmpeg::ffi::AV_CODEC_ID_MUSEPACK7,
        rsmpeg::ffi::AV_CODEC_ID_MUSEPACK8,
        rsmpeg::ffi::AV_CODEC_ID_WMAPRO,
        rsmpeg::ffi::AV_CODEC_ID_WMALOSSLESS,
        rsmpeg::ffi::AV_CODEC_ID_DTS,
        rsmpeg::ffi::AV_CODEC_ID_TRUEHD,
    ] {
        assert!(AVCodec::find_decoder(codec).is_some(), "decoder {codec}");
    }
    for format in [
        c"ape", c"mpc", c"mpc8", c"asf", c"dts", c"truehd", c"dsf", c"iff", c"hls",
    ] {
        assert!(AVInputFormat::find(format).is_some(), "{format:?}");
    }
}

/// The encoder's delay and padding are trimmed (spec 9): a file of N
/// frames decodes to N frames, whatever the codec added at either end.
#[test]
fn encoder_delay_and_padding_are_trimmed() {
    // FFmpeg's AAC encoder writes an MP4 edit list exact to the sample
    // for whole seconds; FFmpeg's reader drops the delay it names, and the
    // player the padding after the length it gives.
    for (name, frames, output) in [
        (
            "exact.mp3",
            44_100 + 123,
            ["-c:a", "libmp3lame", "-b:a", "160k"],
        ),
        ("exact.m4a", 88_200, ["-c:a", "aac", "-b:a", "160k"]),
    ] {
        let cut = format!("atrim=end_sample={frames}");
        let mut out = args(&["-af", &cut]);
        out.extend(args(&output));
        let out: Vec<&str> = out.iter().map(String::as_str).collect();
        let path = encode(name, tone(44_100, 3.), &out);
        let (samples, _, _) = decode_all(&path);
        assert_eq!(samples.len(), frames, "{name}");
        // The end stays where it is after a seek into the file.
        let mut source = Source::open(&file(&path), None).unwrap();
        source.seek(0.5).unwrap();
        let mut after = 0;
        while let Some(block) = source.next().unwrap() {
            after += block.samples.len();
        }
        assert_eq!(after, frames - 22_050, "{name} after a seek");
    }
    // Opus runs at 48 kHz; its pre-skip comes off the front.
    let frames = 48_000 + 77;
    let cut = format!("atrim=end_sample={frames}");
    let path = encode(
        "exact.opus",
        tone(48_000, 2.),
        &["-af", &cut, "-c:a", "libopus"],
    );
    assert_eq!(decode_all(&path).0.len(), frames, "Opus");
}

/// An Ogg Vorbis file plays to its last sample (spec 9, gapless). FFmpeg's
/// own end trim is 128 samples early (it dates the first, silent packet as
/// the first 128 samples), on files from the reference oggenc as on this
/// one; the player cuts at the stream's length instead (BS-01).
#[test]
fn vorbis_keeps_its_last_samples() {
    let frames = 44_100 + 123;
    let cut = format!("atrim=end_sample={frames}");
    let path = encode(
        "exact.ogg",
        tone(44_100, 3.),
        &["-af", &cut, "-c:a", "libvorbis", "-q:a", "6"],
    );
    let reference = encode("exact-vorbis.wav", tone(44_100, 3.), &["-af", &cut]);
    let (played, _, _) = decode_all(&path);
    let (expected, _, _) = decode_all(&reference);
    assert_eq!(played.len(), frames, "Vorbis keeps every sample");
    let tail = |samples: &[f32]| samples[samples.len() - 128..].to_vec();
    let error: f32 = tail(&played)
        .iter()
        .zip(tail(&expected))
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f32>()
        / 128.;
    assert!(
        error < 1e-3,
        "the last 128 samples are the sound's own: {error}"
    );
    let mut source = Source::open(&file(&path), None).unwrap();
    source.seek(1.).unwrap();
    let mut after = 0;
    while let Some(block) = source.next().unwrap() {
        after += block.samples.len();
    }
    assert_eq!(after, frames - 44_100, "and after a seek too");
}

/// An iTunes AAC file without an edit list keeps its gapless numbers in
/// the iTunSMPB tag: the delay at the front and the true length.
#[test]
fn the_itunes_gapless_tag_trims_an_aac_file() {
    let frames = 44_100 + 345;
    let cut = format!("atrim=end_sample={frames}");
    let plain = encode(
        "itunes-plain.m4a",
        tone(44_100, 2.),
        &["-af", &cut, "-c:a", "aac", "-use_editlist", "0"],
    );
    let untrimmed = decode_all(&plain).0.len();
    assert!(untrimmed > frames, "the codec's own edges: {untrimmed}");
    let smpb = format!(" 00000000 00000400 00000000 {frames:016X} 00000000 00000000");
    let tagged = encode(
        "itunes-tagged.m4a",
        tone(44_100, 2.),
        &[
            "-af",
            &cut,
            "-c:a",
            "aac",
            "-use_editlist",
            "0",
            "-movflags",
            "+use_metadata_tags",
            "-metadata",
            &format!("iTunSMPB={smpb}"),
        ],
    );
    assert_eq!(decode_all(&tagged).0.len(), frames);
}

/// Two files cut from one sound play back as that sound, sample for
/// sample (spec 9, gapless): nothing lost or doubled at the hand-over.
#[test]
fn two_files_in_a_row_play_back_as_the_whole() {
    let total = 44_100 * 2 + 777;
    let split = 44_100 + 333;
    let reference = fixtures::reference("gapless.wav", 44_100, total);
    let source = |name: &str, filter: String| {
        let path = reference.to_string_lossy().into_owned();
        make(
            name,
            &[
                "-i",
                &path,
                "-af",
                &filter,
                "-sample_fmt",
                "s32",
                "-c:a",
                "flac",
            ],
        )
    };
    let whole = source("whole.flac", "anull".into());
    let first = source("first.flac", format!("atrim=end_sample={split}"));
    let second = source("second.flac", format!("atrim=start_sample={split}"));
    let expected = decode_all(&whole).0;
    assert_eq!(expected.len(), total * 2);

    let mut chain = stereo_chain(44_100);
    chain.load(track(&first, 0., None, 1)).unwrap();
    chain.set_upcoming(Some(track(&second, 0., None, 2)));
    let (played, crossings) = play_out(&mut chain);
    assert_eq!(crossings, [(2, split)], "the hand-over is where the cut is");
    assert_eq!(played.len(), expected.len());
    assert!(played == expected, "the two parts are the whole");
}

/// The tracks of a CUE sheet in one file hand over without reopening it
/// (spec 6): the decoder runs on, and the sound is the file's own.
#[test]
fn cue_tracks_of_one_file_hand_over_without_a_seam() {
    let total = 44_100 * 2 + 500;
    let reference = fixtures::reference("cue.wav", 44_100, total);
    let path = reference.to_string_lossy().into_owned();
    let album = make("album.flac", &["-i", &path, "-c:a", "flac"]);
    let expected = decode_all(&album).0;
    // A CUE frame is 1/75 s: 588 samples at 44.1 kHz.
    let split_frames = 588 * 40;
    let split = split_frames as f64 / 44_100.;

    let mut chain = stereo_chain(44_100);
    chain.load(track(&album, 0., Some(split), 1)).unwrap();
    chain.set_upcoming(Some(track(&album, split, None, 2)));
    let (played, crossings) = play_out(&mut chain);
    assert_eq!(crossings, [(2, split_frames)]);
    assert!(
        played == expected,
        "{} of {} samples",
        played.len(),
        expected.len()
    );

    // A CUE track in the middle starts and ends where its sheet says.
    let mut chain = stereo_chain(44_100);
    chain
        .load(track(&album, split, Some(split * 2.), 3))
        .unwrap();
    let (played, _) = play_out(&mut chain);
    assert!(played == expected[split_frames * 2..split_frames * 4]);
}

/// A track at another rate hands over without a gap: the resampler gives
/// up what it holds for the first one, then starts on the second.
#[test]
fn a_hand_over_to_another_rate_leaves_no_gap() {
    let a = encode("rate-a.flac", tone(44_100, 1.), &["-c:a", "flac"]);
    let b = encode("rate-b.flac", tone(32_000, 1.), &["-c:a", "flac"]);
    let mut chain = stereo_chain(48_000);
    chain.load(track(&a, 0., None, 1)).unwrap();
    chain.set_upcoming(Some(track(&b, 0., None, 2)));
    let (played, crossings) = play_out(&mut chain);
    let frames = played.len() / 2;
    assert!(
        (95_500..96_500).contains(&frames),
        "two seconds at 48 kHz: {frames}"
    );
    assert_eq!(crossings.len(), 1);
    let quiet = played
        .chunks(2 * 480)
        .skip(2)
        .take(frames / 480 - 4)
        .filter(|window| window.iter().all(|s| s.abs() < 1e-3))
        .count();
    assert_eq!(quiet, 0, "no silent 10 ms anywhere in the middle");
}

/// A 5.1 file on a stereo device comes out as stereo, on a 5.1 device as
/// six channels (E1-G2).
#[test]
fn surround_files_take_the_device_layout() {
    let surround = encode(
        "surround.ac3",
        tone(48_000, 1.),
        &[
            "-af",
            "pan=5.1|FL=c0|FR=0.5*c0|FC=c0|LFE=c0|BL=c0|BR=c0",
            "-c:a",
            "ac3",
        ],
    );
    let source = Source::open(&file(&surround), None).unwrap();
    assert_eq!(source.info().channels, Some(6));
    assert_eq!(source.info().format, Some("AC3"));
    let mut stereo = stereo_chain(48_000);
    stereo.load(track(&surround, 0., None, 1)).unwrap();
    let (played, _) = play_out(&mut stereo);
    assert!(played.len() / 2 > 40_000);
    let peak = |channel: usize, of: usize, samples: &[f32]| {
        samples
            .iter()
            .skip(channel)
            .step_by(of)
            .fold(0f32, |m, s| m.max(s.abs()))
    };
    let (left, right) = (peak(0, 2, &played), peak(1, 2, &played));
    assert!(left > right && right > 0.01, "left {left}, right {right}");
    assert!(left <= 1., "the downmix doesn't clip: {left}");

    let mut six = Chain::new(48_000, device_speakers(6), Arc::new(AtomicBool::new(false)));
    six.load(track(&surround, 0., None, 1)).unwrap();
    let (played, _) = play_out(&mut six);
    assert!(peak(3, 6, &played) > 0.01, "the LFE keeps its speaker");
    assert!(peak(4, 6, &played) > 0.01, "so do the surrounds");
}

#[test]
fn seeking_lands_where_asked_in_any_format() {
    for (name, output) in [
        ("seek.flac", ["-c:a", "flac", "-b:a", "0"]),
        ("seek.mp3", ["-c:a", "libmp3lame", "-b:a", "128k"]),
    ] {
        let path = encode(name, tone(44_100, 2.), &output);
        let mut source = Source::open(&file(&path), None).unwrap();
        assert_eq!(source.seek(1.5), Some(1.5));
        let mut frames = 0;
        while let Some(block) = source.next().unwrap() {
            frames += block.samples.len() / block.speakers.len();
        }
        assert!(
            (22_000..22_150).contains(&frames),
            "{name}: {frames} frames after 1.5 s"
        );
    }
}

#[test]
fn files_that_cannot_play_say_why() {
    let dir = std::env::temp_dir();
    let broken = dir.join(format!("bitstream-broken-{}.flac", std::process::id()));
    std::fs::write(&broken, b"fLaC and then the bytes stop making sense").unwrap();
    assert_eq!(
        Source::open(&file(&broken), None).err(),
        Some(LoadError::Damaged)
    );
    let _ = std::fs::remove_file(&broken);
    let gone = dir.join("bitstream-no-such-file.mp3");
    assert_eq!(
        Source::open(&file(&gone), None).err(),
        Some(LoadError::Missing)
    );
    let module = dir.join(format!("bitstream-{}.xm", std::process::id()));
    std::fs::write(&module, b"Extended Module: ").unwrap();
    assert_eq!(
        Decoder::open(&file(&module), None, 48_000).err(),
        Some(LoadError::Damaged),
        "libopenmpt's verdict on a broken module"
    );
    let _ = std::fs::remove_file(&module);
    let sid = dir.join(format!("bitstream-{}.sid", std::process::id()));
    std::fs::write(&sid, b"PSID").unwrap();
    assert_eq!(
        Decoder::open(&file(&sid), None, 48_000).err(),
        Some(LoadError::Unsupported),
        "SID is refused (spec 10)"
    );
    let _ = std::fs::remove_file(&sid);
    assert_eq!(
        Decoder::open(&file(&dir.join("bitstream-no-such-song.nsf")), None, 48_000).err(),
        Some(LoadError::Missing)
    );
    let picture = encode(
        "picture.mkv",
        args(&["-f", "lavfi", "-i", "testsrc=size=32x32:rate=5:duration=1"]),
        &["-c:v", "mpeg4"],
    );
    assert_eq!(
        Source::open(&file(&picture), None).err(),
        Some(LoadError::Unreadable("it has no audio".into()))
    );
}

/// What lofty can't read, FFmpeg can: tags and stream properties of a WMA
/// file and of a Matroska file for the playlist (spec 6).
#[test]
fn ffmpeg_reads_tags_lofty_cannot() {
    let path = encode(
        "tagged.wma",
        tone(44_100, 1.),
        &[
            "-c:a",
            "wmav2",
            "-metadata",
            "title=Obijmy",
            "-metadata",
            "artist=Okean Elzy",
        ],
    );
    let probe = probe(&path).unwrap();
    assert!(
        probe.tags.contains(&("title".into(), "Obijmy".into())),
        "{:?}",
        probe.tags
    );
    assert!(probe.tags.contains(&("artist".into(), "Okean Elzy".into())));
    assert_eq!(probe.info.format, Some("WMA"));
    assert!(probe.info.duration.is_some_and(|d| (d - 1.).abs() < 0.1));
    assert!(super::probe(Path::new("D:/no/such/file.wma")).is_none());
}

/// A station of a few seconds of MP3, served from this machine.
fn station(drop_first_after: Option<usize>, down_for: Duration) -> Station {
    let mp3 = encode(
        "station.mp3",
        tone(44_100, 3.),
        &["-c:a", "libmp3lame", "-b:a", "128k", "-write_xing", "0"],
    );
    Station::start(Programme {
        audio: std::fs::read(mp3).unwrap(),
        head: 0,
        content_type: "audio/mpeg",
        name: "Night Jazz".into(),
        kbps: 128,
        titles: vec![
            "Kalyna Drift - Late Trams".into(),
            "Sea of Reeds - Tern".into(),
        ],
        title_every: 64 * 1024,
        drop_first_after,
        down_for,
    })
    .unwrap()
}

fn station_track(station: &Station) -> Track {
    Track {
        input: Input::Stream(station.address().into()),
        range: Range::default(),
        token: 9,
    }
}

/// Internet radio (spec 3, 6): the station's name and bitrate from its
/// headers, the sound, and its titles as they change.
#[test]
fn a_station_plays_with_its_name_bitrate_and_titles() {
    let station = station(None, Duration::ZERO);
    let mut chain = stereo_chain(44_100);
    let info = chain.load(station_track(&station)).unwrap();
    assert_eq!(info.station.as_deref(), Some("Night Jazz"));
    assert_eq!(info.kbps, Some(128));
    assert_eq!(info.format, Some("MP3"));
    assert_eq!(info.duration, None, "a station has no end");
    let mut out = Vec::new();
    let mut titles: Vec<String> = Vec::new();
    while titles.len() < 3 {
        assert_eq!(chain.decode(&mut out), Decoded::Sound);
        for news in chain.take_news() {
            if let News::Title(title) = news {
                titles.push(title);
            }
        }
    }
    assert_eq!(titles[0], "Kalyna Drift - Late Trams");
    assert_eq!(titles[1], "Sea of Reeds - Tern");
    assert!(
        titles.windows(2).all(|pair| pair[0] != pair[1]),
        "a title is told once, when it changes: {titles:?}"
    );
    assert!(out.iter().any(|s| s.abs() > 0.1));
}

/// A dropped connection is made again (spec 3). FFmpeg tries by itself
/// for about a second; when the station is still down then, the player
/// tries again after a moment, and the window hears of both.
#[test]
fn a_dropped_station_reconnects() {
    let station = station(Some(40_000), Duration::from_millis(1_500));
    let mut chain = stereo_chain(44_100);
    chain.load(station_track(&station)).unwrap();
    let mut out = Vec::new();
    let mut news = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut sound_after = 0;
    while Instant::now() < deadline && sound_after < 10 {
        match chain.decode(&mut out) {
            Decoded::Sound if news.iter().any(|n| matches!(n, News::Reconnected(_))) => {
                sound_after += 1;
            }
            Decoded::Waiting => std::thread::sleep(Duration::from_millis(20)),
            _ => {}
        }
        news.extend(chain.take_news());
    }
    assert!(news.contains(&News::Reconnecting), "{news:?}");
    assert!(sound_after >= 10, "the sound came back: {news:?}");
    assert!(station.connections() >= 3, "{}", station.connections());
}

/// HLS (spec 3, "where FFmpeg handles it"): a playlist of AAC segments over
/// HTTP plays through to its end, its length known from the playlist.
#[test]
fn an_hls_playlist_plays_from_its_segments() {
    let playlist = encode(
        "hls.m3u8",
        tone(44_100, 3.),
        &[
            "-c:a",
            "aac",
            "-f",
            "hls",
            "-hls_time",
            "1",
            "-hls_list_size",
            "0",
        ],
    );
    let folder = playlist.parent().unwrap().to_path_buf();
    let address = super::station::serve_folder(folder, "hls.m3u8").unwrap();
    let mut chain = stereo_chain(44_100);
    let info = chain
        .load(Track {
            input: Input::Stream(address),
            range: Range::default(),
            token: 4,
        })
        .unwrap();
    assert_eq!(info.format, Some("AAC"));
    assert!(
        info.duration.is_some_and(|d| (d - 3.).abs() < 0.2),
        "{info:?}"
    );
    let (played, _) = play_out(&mut chain);
    let frames = played.len() / 2;
    assert!(
        (130_000..135_000).contains(&frames),
        "three seconds: {frames}"
    );
}

/// A station that isn't there says so, without the network: nothing
/// listens on this port.
#[test]
fn an_unreachable_station_says_so() {
    let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let address = format!("http://127.0.0.1:{port}/live");
    let result = Source::open(&Input::Stream(address), None);
    assert_eq!(result.err(), Some(LoadError::Unreachable));
}

/// Two tracks chosen one after the other while the first is a station that
/// never answers: the decoder doesn't sit out the connection's timeout
/// before it opens the second (a double click on one station, then on
/// another, while the first connects).
#[test]
fn a_track_chosen_while_a_station_connects_does_not_wait_for_it() {
    let silent = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = silent.local_addr().unwrap().port();
    // Takes the connection and says nothing.
    std::thread::spawn(move || {
        let held: Vec<_> = silent.incoming().take(2).collect();
        std::thread::sleep(Duration::from_secs(15));
        drop(held);
    });
    let engine = Engine::start(0., 0., None);
    let station = Track {
        input: Input::Stream(format!("http://127.0.0.1:{port}/live")),
        range: Range::default(),
        token: 1,
    };
    let wav = test_wav(8_000, 1, 0.5);
    let begun = Instant::now();
    engine.load(station, false);
    engine.load(track(&wav, 0., None, 2), false);
    let events = wait_for(&engine, |events, _| {
        events.iter().any(|event| matches!(event, Event::Loaded(_)))
    });
    let _ = std::fs::remove_file(&wav);
    assert!(
        events.iter().any(|event| matches!(event, Event::Loaded(_))),
        "{events:?}"
    );
    assert!(
        begun.elapsed() < Duration::from_secs(3),
        "waited {:?} for the station",
        begun.elapsed()
    );
}

/// The whole engine on the machine's real output, when it has one: a
/// short file loads, plays to its end and reports it. Without a device (a
/// build server) it still loads and reports a missing file.
#[test]
fn a_file_plays_to_its_end_or_fails_with_a_reason() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let missing = Path::new("D:/no/such/file.mp3");
    engine.load(track(missing, 0., None, 1), true);
    let wav = test_wav(44_100, 2, 0.2);
    engine.load(track(&wav, 0., None, 2), true);
    let events = wait_within(&engine, plays_out_within(), |events, engine| {
        events.contains(&Event::Finished) || (engine.output_rate() == 0 && events.len() >= 2)
    });
    let _ = std::fs::remove_file(&wav);
    assert_eq!(events[0], Event::Failed(file(missing), LoadError::Missing));
    assert!(matches!(events[1], Event::Loaded(_)), "{events:?}");
    if engine.output_rate() > 0 {
        assert_eq!(events.last(), Some(&Event::Finished), "{events:?}");
        assert_eq!(engine.status(), Status::Stopped);
        assert!(engine.position() >= 0.19, "{}", engine.position());
    }
}

/// Events until `done` says so, or five seconds.
fn wait_for(engine: &Engine, done: impl Fn(&[Event], &Engine) -> bool) -> Vec<Event> {
    wait_within(engine, Duration::from_secs(5), done)
}

/// Events until the track has played out. That takes real time: the output
/// opens and the last of the sound goes through the device, which on a loaded
/// build machine has taken longer than five seconds. A machine without an
/// output device never plays it out and waits as long as for any event.
fn wait_until_finished(engine: &Engine) -> Vec<Event> {
    wait_within(engine, plays_out_within(), |events, _| {
        events.contains(&Event::Finished)
    })
}

fn plays_out_within() -> Duration {
    if super::devices::list().is_empty() {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(20)
    }
}

/// Events until `done` says so, or `limit`. `NoOutput` is left out: a
/// machine without an output device (a build server) gets it once a track
/// should play, and the tests run on both kinds of machine.
fn wait_within(
    engine: &Engine,
    limit: Duration,
    done: impl Fn(&[Event], &Engine) -> bool,
) -> Vec<Event> {
    let deadline = Instant::now() + limit;
    let mut events = Vec::new();
    while Instant::now() < deadline {
        events.extend(
            engine
                .events()
                .into_iter()
                .filter(|event| *event != Event::NoOutput),
        );
        if done(&events, engine) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    events
}

/// A CUE track: the engine starts inside the file and reports the end
/// where the range ends, not where the file does.
#[test]
fn a_range_of_a_file_plays_from_its_start_to_its_end() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let wav = test_wav(8_000, 1, 2.0);
    engine.load(track(&wav, 0.5, Some(0.8), 1), false);
    let events = wait_for(&engine, |events, _| !events.is_empty());
    assert!(matches!(events[..], [Event::Loaded(_)]), "{events:?}");
    let start = engine.position();
    assert!((start - 0.5).abs() < 0.01, "starts at the range: {start}");
    engine.play();
    let begun = Instant::now();
    let events = wait_until_finished(&engine);
    let _ = std::fs::remove_file(&wav);
    if engine.output_rate() > 0 {
        assert!(events.contains(&Event::Finished), "{events:?}");
        assert!(
            begun.elapsed() < Duration::from_millis(1200),
            "the rest of the file was not played"
        );
        let end = engine.position();
        assert!((0.75..0.9).contains(&end), "ends with the range: {end}");
    }
}

/// The next track takes over when the first ends, and the window hears of
/// it when it reaches the speakers, not when it was decoded.
#[test]
fn the_next_track_takes_over_and_the_window_hears_when() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let first = test_wav(8_000, 1, 0.6);
    let second = test_wav(8_000, 1, 0.6);
    engine.load(track(&first, 0., None, 1), true);
    engine.set_next(Some(track(&second, 0., None, 2)));
    let started = Instant::now();
    let events = wait_for(&engine, |events, engine| {
        events.contains(&Event::Finished) || engine.output_rate() == 0
    });
    let _ = std::fs::remove_file(&first);
    let _ = std::fs::remove_file(&second);
    if engine.output_rate() > 0 {
        let advanced = events
            .iter()
            .position(|e| matches!(e, Event::Advanced(2, _)))
            .unwrap_or_else(|| panic!("{events:?}"));
        assert_eq!(events.last(), Some(&Event::Finished));
        assert!(advanced < events.len() - 1);
        assert!(
            started.elapsed() >= Duration::from_millis(1100),
            "both tracks played in full"
        );
    }
}

/// Resume (spec 9): the track opens paused where it was, and plays on
/// from there.
#[test]
fn a_cued_track_waits_paused_at_its_position() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let wav = test_wav(8_000, 1, 2.0);
    engine.cue(track(&wav, 0., None, 1), 1.25);
    let events = wait_for(&engine, |events, _| !events.is_empty());
    assert!(matches!(events[..], [Event::Loaded(_)]), "{events:?}");
    assert_eq!(engine.status(), Status::Paused);
    let at = engine.position();
    assert!((at - 1.25).abs() < 0.01, "{at}");
    std::thread::sleep(Duration::from_millis(150));
    assert!(
        (engine.position() - at).abs() < 1e-9,
        "paused: no time passes"
    );
    engine.play();
    let events = wait_until_finished(&engine);
    let _ = std::fs::remove_file(&wav);
    if engine.output_rate() > 0 {
        assert!(events.contains(&Event::Finished), "{events:?}");
    }
}

/// Another device mid-track (spec 9): the track goes on from where it
/// was, not from the start, and plays to its end.
#[test]
fn a_new_output_device_takes_over_where_the_old_one_was() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let wav = test_wav(8_000, 1, 1.5);
    engine.load(track(&wav, 0., None, 1), true);
    let events = wait_for(&engine, |events, _| !events.is_empty());
    assert!(matches!(events[..], [Event::Loaded(_)]), "{events:?}");
    std::thread::sleep(Duration::from_millis(400));
    let before = engine.position();
    // A device by its id where the machine has one, the default otherwise.
    engine.set_device(devices::list().first().map(|device| device.id.clone()));
    std::thread::sleep(Duration::from_millis(100));
    let after = engine.position();
    let events = wait_until_finished(&engine);
    let _ = std::fs::remove_file(&wav);
    if engine.output_rate() > 0 {
        assert!(before > 0.2, "{before}");
        assert!(after >= before - 0.05, "{before} then {after}");
        assert!(events.contains(&Event::Finished), "{events:?}");
    }
}

/// Another device in a track's last moment, when the decoder has already
/// reached its end and the rest waits in the old stream's buffer: the rest
/// still plays on the new device before the end is reported. (A build once
/// saw Finished at 0.072 s of a 0.2 s track while the system device was
/// being switched by hand: the switch dropped the buffered tail.)
#[test]
fn a_device_switch_after_the_decoder_reached_the_end_keeps_the_tail() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let wav = test_wav(8_000, 1, 0.6);
    engine.load(track(&wav, 0., None, 1), true);
    let events = wait_for(&engine, |events, _| !events.is_empty());
    assert!(matches!(events[..], [Event::Loaded(_)]), "{events:?}");
    // The buffer holds 0.25 s: wait until the track sits at 0.45 s, with
    // everything decoded and the tail in the buffer. The position, not a
    // sleep: on a loaded machine the Loaded event can arrive late while
    // the sound already plays.
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.position() < 0.45 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let before = engine.position();
    engine.set_device(devices::list().first().map(|device| device.id.clone()));
    let events = wait_until_finished(&engine);
    let _ = std::fs::remove_file(&wav);
    if engine.output_rate() > 0 {
        assert!(events.contains(&Event::Finished), "{events:?}");
        assert!(before < 0.55, "switched before the end: {before}");
        let end = engine.position();
        assert!(end >= 0.57, "the tail played: {before} then {end}");
    }
}

/// Waits until the track sits at `secs`: by then a 0.6 s track is decoded
/// to its end and its tail waits in the buffer.
fn wait_until_position(engine: &Engine, secs: f64) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.position() < secs && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A seek in the last moments of the last track, after the decoder has let
/// the track go: it plays from there to its end and stops, instead of
/// standing still as playing.
#[test]
fn a_seek_after_the_decoder_reached_the_end_plays_out_and_stops() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let wav = test_wav(8_000, 1, 0.6);
    engine.load(track(&wav, 0., None, 1), true);
    let events = wait_for(&engine, |events, _| !events.is_empty());
    assert!(matches!(events[..], [Event::Loaded(_)]), "{events:?}");
    wait_until_position(&engine, 0.45);
    engine.seek(0.5);
    let events = wait_until_finished(&engine);
    let _ = std::fs::remove_file(&wav);
    if engine.output_rate() > 0 {
        assert!(events.contains(&Event::Finished), "{events:?}");
        assert_eq!(engine.status(), Status::Stopped);
    }
}

/// Paused after the decoder let the track go: Play still plays the rest and
/// the end is reported.
#[test]
fn play_after_a_pause_in_the_last_moments_plays_the_rest() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let wav = test_wav(8_000, 1, 0.6);
    engine.load(track(&wav, 0., None, 1), true);
    let events = wait_for(&engine, |events, _| !events.is_empty());
    assert!(matches!(events[..], [Event::Loaded(_)]), "{events:?}");
    wait_until_position(&engine, 0.45);
    engine.pause();
    std::thread::sleep(Duration::from_millis(100));
    engine.play();
    let events = wait_until_finished(&engine);
    let _ = std::fs::remove_file(&wav);
    if engine.output_rate() > 0 {
        assert!(events.contains(&Event::Finished), "{events:?}");
        assert!(
            engine.position() >= 0.57,
            "the tail played: {}",
            engine.position()
        );
    }
}

/// A player that only waits holds no device, since an open output keeps the
/// system from sleeping: nothing is open before the first Play, and a
/// paused track lets the device go after a while. Play opens it again and
/// the track goes on from where it stood.
#[test]
fn the_output_is_let_go_while_nothing_plays_and_comes_back_at_play() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    std::thread::sleep(Duration::from_millis(100));
    assert!(!engine.holds_output(), "nothing has played yet");
    let wav = test_wav(8_000, 1, 1.0);
    engine.load(track(&wav, 0., None, 1), true);
    let events = wait_for(&engine, |events, _| !events.is_empty());
    assert!(matches!(events[..], [Event::Loaded(_)]), "{events:?}");
    if engine.output_rate() == 0 {
        // No device here (a build server): nothing to hold or let go.
        let _ = std::fs::remove_file(&wav);
        return;
    }
    std::thread::sleep(Duration::from_millis(300));
    engine.pause();
    std::thread::sleep(Duration::from_millis(100));
    let at = engine.position();
    assert!(engine.holds_output(), "held for a short pause");
    let deadline = Instant::now() + RELEASE_AFTER + Duration::from_secs(1);
    while engine.holds_output() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!engine.holds_output(), "let go while paused");
    assert!(
        (engine.position() - at).abs() < 1e-9,
        "paused: no time passes"
    );
    let resumed = Instant::now();
    engine.play();
    let events = wait_until_finished(&engine);
    let _ = std::fs::remove_file(&wav);
    assert!(events.contains(&Event::Finished), "{events:?}");
    let left = 1.0 - at;
    let took = resumed.elapsed().as_secs_f64();
    assert!(
        (left - 0.1..left + 0.6).contains(&took),
        "went on from {at} s: {took} s for the {left} s left"
    );
}

/// A station through the whole engine: it loads with its name, its title
/// reaches the window, and Stop lets it go. A station decodes on a machine
/// with an audio output; on a build server without one the title never
/// comes, so it is checked only where it can (as a_file_plays_to_its_end
/// checks Finish).
#[test]
fn a_station_plays_through_the_engine() {
    let station = station(None, Duration::ZERO);
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    engine.load(station_track(&station), true);
    let events = wait_for(&engine, |events, engine| {
        !events.is_empty()
            && (engine.output_rate() == 0 || matches!(events.last(), Some(&Event::StreamTitle(_))))
    });
    assert!(
        matches!(&events[0], Event::Loaded(info) if info.station.as_deref() == Some("Night Jazz")),
        "{events:?}"
    );
    if engine.output_rate() > 0 {
        assert!(events.contains(&Event::StreamTitle("Kalyna Drift - Late Trams".into())));
    }
    engine.stop();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(engine.status(), Status::Stopped);
}

/// The ReplayGain tags the decoder finds in a file.
fn loudness_of(input: &Input) -> Loudness {
    *Source::open(input, None).unwrap().loudness()
}

const TRACK_TAGS: [&str; 8] = [
    "-metadata",
    "REPLAYGAIN_TRACK_GAIN=-6.02 dB",
    "-metadata",
    "REPLAYGAIN_TRACK_PEAK=0.5",
    "-metadata",
    "REPLAYGAIN_ALBUM_GAIN=-7.50 dB",
    "-metadata",
    "REPLAYGAIN_ALBUM_PEAK=0.75",
];

/// Spec 9's tags in every kind of file that carries them: Vorbis comments
/// in FLAC, ID3v2 TXXX frames in MP3, an APEv2 tag in WavPack, freeform
/// atoms in MP4, R128 gains in Opus.
#[test]
fn replaygain_tags_are_read_from_every_kind_of_file() {
    let track = Some(Gain {
        db: -6.02,
        peak: Some(0.5),
    });
    let album = Some(Gain {
        db: -7.5,
        peak: Some(0.75),
    });
    for (name, codec) in [
        ("rg.flac", "flac"),
        ("rg.mp3", "libmp3lame"),
        ("rg.wv", "wavpack"),
    ] {
        let mut output = vec!["-c:a", codec];
        output.extend(TRACK_TAGS);
        let path = encode(name, tone(44_100, 0.5), &output);
        let loudness = loudness_of(&file(&path));
        assert_eq!(loudness.track, track, "{name}");
        assert_eq!(loudness.album, album, "{name}");
    }

    // MP3Gain and foobar2000 write an APEv2 tag at the end of an MP3.
    let mp3 = encode("rg-ape.mp3", tone(44_100, 0.5), &["-c:a", "libmp3lame"]);
    let mut ape = lofty::ape::ApeTag::new();
    for (name, value) in [
        ("REPLAYGAIN_TRACK_GAIN", "-6.02 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.500000"),
    ] {
        ape.insert(
            lofty::ape::ApeItem::new(name.into(), lofty::tag::ItemValue::Text(value.into()))
                .unwrap(),
        );
    }
    ape.save_to_path(&mp3, WriteOptions::default()).unwrap();
    assert_eq!(loudness_of(&file(&mp3)).track, track, "rg-ape.mp3");

    let m4a = encode("rg.m4a", tone(44_100, 0.5), &["-c:a", "aac"]);
    let mut ilst = Ilst::default();
    for (name, value) in [
        ("replaygain_track_gain", "-6.02 dB"),
        ("replaygain_track_peak", "0.500000"),
    ] {
        ilst.insert(Atom::new(
            AtomIdent::Freeform {
                mean: "com.apple.iTunes".into(),
                name: name.into(),
            },
            AtomData::UTF8(value.into()),
        ));
    }
    ilst.save_to_path(&m4a, WriteOptions::default()).unwrap();
    assert_eq!(loudness_of(&file(&m4a)).track, track, "rg.m4a");

    let opus = encode(
        "rg.opus",
        tone(48_000, 0.5),
        &["-c:a", "libopus", "-metadata", "R128_TRACK_GAIN=-1280"],
    );
    assert_eq!(
        loudness_of(&file(&opus)).track,
        Some(Gain { db: 0., peak: None }),
        "-5 dB against R128's -23 LUFS"
    );

    let plain = encode("rg-none.flac", tone(44_100, 0.5), &["-c:a", "flac"]);
    assert_eq!(loudness_of(&file(&plain)), Loudness::default());
}

/// A station gets no ReplayGain (spec 9), even one whose stream starts with
/// the tags.
#[test]
fn a_station_gets_no_replaygain() {
    let mut output = vec!["-c:a", "libmp3lame", "-b:a", "128k"];
    output.extend(TRACK_TAGS);
    let mp3 = encode("rg-station.mp3", tone(44_100, 3.), &output);
    assert!(loudness_of(&file(&mp3)).track.is_some(), "as a file");
    let station = Station::start(Programme {
        audio: std::fs::read(&mp3).unwrap(),
        head: 0,
        content_type: "audio/mpeg",
        name: "Night Jazz".into(),
        kbps: 128,
        titles: Vec::new(),
        title_every: 64 * 1024,
        drop_first_after: None,
        down_for: Duration::ZERO,
    })
    .unwrap();
    let input = station_track(&station).input;
    assert_eq!(loudness_of(&input), Loudness::default());
}

/// Every sample of a file through a chain with a ReplayGain mode.
fn play_with(mode: ReplayGain, tracks: &[Track]) -> Vec<f32> {
    let mut chain = stereo_chain(44_100);
    chain.set_replay_gain(mode);
    chain.load(tracks[0].clone()).unwrap();
    chain.set_upcoming(tracks.get(1).cloned());
    play_out(&mut chain).0
}

/// By track the samples take the track gain, by album the album gain, Off
/// leaves them as they are; both tracks of a CUE sheet in one file take
/// the file's album gain (spec 9, E2-G1).
#[test]
fn replaygain_turns_a_track_to_its_tagged_level() {
    let path = encode(
        "rg-level.flac",
        tone(44_100, 1.),
        &[
            "-c:a",
            "flac",
            "-metadata",
            "REPLAYGAIN_TRACK_GAIN=-6.0206 dB",
            "-metadata",
            "REPLAYGAIN_TRACK_PEAK=0.125",
            "-metadata",
            "REPLAYGAIN_ALBUM_GAIN=-12.0412 dB",
        ],
    );
    let whole = [track(&path, 0., None, 1)];
    let off = play_with(ReplayGain::Off, &whole);
    let scaled = |played: &[f32], factor: f32| {
        played.len() == off.len()
            && played
                .iter()
                .zip(&off)
                .all(|(p, o)| (p - o * factor).abs() < 1e-6)
    };
    assert!(scaled(&play_with(ReplayGain::Track, &whole), 0.5));
    assert!(scaled(&play_with(ReplayGain::Album, &whole), 0.25));
    let mut plain = decode_all(&path).0;
    plain = plain.iter().flat_map(|&s| [s, s]).collect();
    assert!(off == plain, "Off changes no sample");

    let sheet = [track(&path, 0., Some(0.4), 1), track(&path, 0.4, None, 2)];
    assert!(scaled(&play_with(ReplayGain::Album, &sheet), 0.25));
    assert!(scaled(&play_with(ReplayGain::Track, &sheet), 0.5));
}

/// The setting changed while a track plays: the level glides to the new
/// gain over 10 ms instead of jumping.
#[test]
fn a_changed_replaygain_setting_glides_in() {
    let path = encode(
        "rg-glide.flac",
        tone(44_100, 1.),
        &[
            "-c:a",
            "flac",
            "-metadata",
            "REPLAYGAIN_TRACK_GAIN=-6.0206 dB",
        ],
    );
    let off = play_with(ReplayGain::Off, &[track(&path, 0., None, 1)]);
    let mut chain = stereo_chain(44_100);
    chain.set_replay_gain(ReplayGain::Off);
    chain.load(track(&path, 0., None, 1)).unwrap();
    let mut out = Vec::new();
    while out.len() < 44_100 {
        chain.decode(&mut out);
    }
    let changed = out.len() / 2;
    chain.set_replay_gain(ReplayGain::Track);
    while out.len() < 88_200 {
        chain.decode(&mut out);
    }
    let ratio = |frame: usize| out[frame * 2] / off[frame * 2];
    let audible = |frame: &usize| off[frame * 2].abs() > 0.01;
    let ratios: Vec<f32> = (changed..changed + 600)
        .filter(audible)
        .map(ratio)
        .collect();
    assert!(ratios[0] > 0.99, "{}", ratios[0]);
    assert!((ratios[ratios.len() - 1] - 0.5).abs() < 1e-5);
    let most = ratios
        .windows(2)
        .fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
    assert!(most < 0.02, "no jump: {most}");
    let glide = ratios.iter().filter(|&&r| r > 0.501).count();
    assert!(glide > 100, "{glide} frames on the way");
}

/// Two tracks through the engine in exclusive mode on `device` (none: the
/// default): the events, and every output rate seen while they played.
#[cfg(windows)]
fn play_exclusive(device: Option<String>) -> (Vec<Event>, Vec<u32>, u32) {
    let engine = Engine::start(0., 0., device);
    engine.set_exclusive(true);
    let first = test_wav(44_100, 2, 0.3);
    let second = test_wav(48_000, 2, 0.3);
    engine.load(track(&first, 0., None, 1), true);
    engine.set_next(Some(track(&second, 0., None, 2)));
    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut events, mut rates) = (Vec::new(), Vec::new());
    while Instant::now() < deadline && !events.contains(&Event::Finished) {
        events.extend(engine.events());
        rates.push(engine.output_rate());
        std::thread::sleep(Duration::from_millis(5));
    }
    // Playback over, the device goes back to the mixer.
    std::thread::sleep(Duration::from_millis(100));
    let _ = std::fs::remove_file(&first);
    let _ = std::fs::remove_file(&second);
    rates.dedup();
    (events, rates, engine.output_rate())
}

/// The rate exclusive mode opens `device` at for a CD track of `rate`.
#[cfg(windows)]
fn exclusive_rate(device: Option<&str>, rate: u32) -> Option<u32> {
    exclusive::open(
        device,
        rate,
        Some(16),
        Arc::new(Shared::new(0., 0.)),
        ring_capacity,
    )
    .ok()
    .map(|(stream, _, _)| stream.format.rate)
}

/// Exclusive mode through the engine on this machine's devices (spec 9),
/// silent (the volume is 0). On a device that keeps it up, a 44.1 kHz track
/// opens the device at its own rate when the device takes it, a 48 kHz
/// track after it reopens it and still follows on, and the device goes back
/// to the mixer when playback ends. A device that refuses, or takes the
/// stream and then stops asking for sound (this machine's default is a
/// sound enhancer's virtual device that does), plays through the mixer, and
/// the window hears why.
#[cfg(windows)]
#[test]
fn exclusive_mode_follows_each_track_rate_or_falls_back() {
    let _device = fixtures::device();
    let mixer = devices::open(None)
        .and_then(|(device, _)| output::format(&device))
        .map(|(rate, _)| rate);
    if mixer.is_none() {
        return;
    }
    let default = devices::open(None)
        .and_then(|(device, _)| cpal::traits::DeviceTrait::id(&device).ok())
        .map(|id| id.to_string());
    let other = devices::list()
        .into_iter()
        .map(|device| device.id)
        .find(|id| Some(id) != default.as_ref());
    for device in [None, other] {
        let rates_wanted = [
            exclusive_rate(device.as_deref(), 44_100),
            exclusive_rate(device.as_deref(), 48_000),
        ];
        let (events, rates, after) = play_exclusive(device.clone());
        assert!(
            events.contains(&Event::Finished),
            "{device:?}: {events:?} {rates:?}"
        );
        assert!(
            events.iter().any(|e| matches!(e, Event::Advanced(2, _))),
            "{device:?}: {events:?}"
        );
        let refused = events
            .iter()
            .any(|e| matches!(e, Event::ExclusiveRefused(_)));
        if !refused {
            for rate in rates_wanted.into_iter().flatten() {
                assert!(rates.contains(&rate), "{device:?}: {rate} in {rates:?}");
            }
            assert_ne!(rates.len(), 1, "{device:?}: {rates:?}");
        }
        if device.is_none() {
            assert_eq!(Some(after), mixer, "the mixer again");
        }
    }
}

/// Bit-perfect (spec 9): a 16-bit file through the chain with ReplayGain
/// off, the callback's work at full volume with the balance in the middle
/// and the equalizer flat, and the conversion to the device's 16-bit
/// integers gives back the file's own integers, once the fade-in at the
/// start is over (2 ms later, the limiter's look-ahead).
#[cfg(windows)]
#[test]
fn unity_playback_reaches_the_device_bit_for_bit() {
    let wav = test_wav(44_100, 2, 0.5);
    let bytes = std::fs::read(&wav).unwrap();
    let file_ints: Vec<i16> = bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    let mut chain = stereo_chain(44_100);
    chain.set_replay_gain(ReplayGain::Off);
    chain.load(track(&wav, 0., None, 1)).unwrap();
    let decoded = play_out(&mut chain).0;
    let _ = std::fs::remove_file(&wav);
    assert_eq!(decoded.len(), file_ints.len());

    let shared = Shared::new(1., 0.);
    shared.set_status(Status::Playing);
    let (mut producer, mut consumer) = RingBuffer::new(decoded.len());
    for &sample in &decoded {
        producer.push(sample).unwrap();
    }
    let mut render = render::Render::new(44_100, 2, &shared);
    let mut rendered = vec![0f32; decoded.len()];
    for piece in rendered.chunks_mut(2 * 441) {
        render.fill(&shared, &mut consumer, piece);
    }
    let cd = exclusive::Format {
        rate: 44_100,
        container: 16,
        valid: 16,
        float: false,
    };
    let mut device = vec![0u8; rendered.len() * 2];
    exclusive::write(cd, &rendered, &mut device);
    let device_ints: Vec<i16> = device
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    let (faded, late) = (2 * 600, 2 * 88);
    assert!(device_ints[faded + late..] == file_ints[faded..file_ints.len() - late]);
}

/// Each file goes to the decoder that plays it, a song of a file to that
/// song, and a game's file under a name FFmpeg doesn't know gets a second
/// try with vgmstream (spec 10).
#[test]
fn files_go_to_their_decoder() {
    let dir = std::env::temp_dir().join(format!("bitstream-route-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let module = dir.join("two.mod");
    std::fs::write(&module, tunes::module()).unwrap();
    let decoder = Decoder::open(&Input::Song(module.clone(), 1), None, 44_100).unwrap();
    assert!(matches!(decoder, Decoder::Tracker(_)));
    assert_eq!(decoder.info().format, Some("MOD"));
    assert!(
        (decoder.info().duration.unwrap() - 7.68).abs() < 0.01,
        "the second song"
    );
    let nsfe = dir.join("dawn.nsfe");
    std::fs::write(&nsfe, tunes::nsfe(&[("Dawn", 1_000), ("Dusk", 2_000)])).unwrap();
    let decoder = Decoder::open(&Input::Song(nsfe, 1), None, 44_100).unwrap();
    assert!(matches!(decoder, Decoder::Chip(_)));
    assert_eq!(
        decoder.info().duration,
        Some(12.),
        "2 s, then the 10 s fade"
    );
    assert_eq!(decoder.loudness(), Loudness::default(), "no ReplayGain");
    // Silent PCM with a TXTH header under a name FFmpeg doesn't know: FFmpeg
    // can't make sense of the zeros, vgmstream reads them by the header.
    let game = tunes::txth(&dir, "silence.raw16", 1);
    std::fs::write(&game, vec![0u8; 88_200]).unwrap();
    let decoder = Decoder::open(&file(&game), None, 44_100).unwrap();
    assert!(matches!(decoder, Decoder::Game(_)));
    assert_eq!(decoder.info().sample_rate, Some(22_050));
    let tram = tunes::txth(&dir, "tram.vag", 1);
    assert!(matches!(
        Decoder::open(&file(&tram), None, 44_100).unwrap(),
        Decoder::Game(_)
    ));
    let midi = dir.join("vesna.mid");
    std::fs::write(&midi, tunes::midi(&[(0., 0.5, 60)], "Vesna")).unwrap();
    let decoder = Decoder::open(&file(&midi), None, 44_100).unwrap();
    assert!(matches!(decoder, Decoder::Midi(_)));
    assert_eq!(decoder.info().format, Some("MIDI"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The chain plays a module's song into a chip song and on into a game
/// file without a gap, resampling the game file's 22.05 kHz to the device's
/// rate; the synthesized songs render at the device's rate already.
#[test]
fn new_decoders_hand_over_without_a_gap() {
    let dir = std::env::temp_dir().join(format!("bitstream-gapless-e3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let module = dir.join("two.mod");
    std::fs::write(&module, tunes::module()).unwrap();
    let nsfe = dir.join("short.nsfe");
    std::fs::write(&nsfe, tunes::nsfe(&[("Blip", 100)])).unwrap();
    let game = tunes::txth(&dir, "tram.vag", 1);
    let track = |input: Input, token| Track {
        input,
        range: Range::default(),
        token,
    };
    let mut chain = stereo_chain(48_000);
    let first = chain.load(track(Input::Song(module, 0), 1)).unwrap();
    assert_eq!(first.sample_rate, Some(48_000));
    chain.set_upcoming(Some(track(file(&nsfe), 2)));
    let mut out = Vec::new();
    let mut crossings = Vec::new();
    loop {
        let before = out.len() / 2;
        match chain.decode(&mut out) {
            Decoded::Sound => {}
            Decoded::Crossed { track, at, .. } => {
                crossings.push((track.token, before + at));
                if track.token == 2 {
                    chain.set_upcoming(Some(Track {
                        input: file(&game),
                        range: Range::default(),
                        token: 3,
                    }));
                }
            }
            Decoded::Ended => break,
            Decoded::Waiting => panic!("a file never waits"),
        }
    }
    let tokens: Vec<u64> = crossings.iter().map(|(token, _)| *token).collect();
    assert_eq!(tokens, [2, 3]);
    // The module plays its 3.84 s and its own end; the NSFE song 10.1 s.
    let module_end = crossings[0].1 as f64 / 48_000.;
    assert!((3.8..4.0).contains(&module_end), "{module_end}");
    let chip_frames = crossings[1].1 - crossings[0].1;
    assert_eq!(chip_frames, 48_000 * 101 / 10, "the chip song to the frame");
    let game_seconds = (out.len() / 2 - crossings[1].1) as f64 / 48_000.;
    assert!(
        (game_seconds - 11.5).abs() < 0.01,
        "resampled to 48 kHz: {game_seconds}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The live bitrate read at every half second of a file played through a
/// chain: `(position, kbps)`.
fn live_values(path: &Path) -> Vec<(f64, u32)> {
    let live = Arc::new(live_bitrate::LiveBitrate::default());
    let mut chain = stereo_chain(44_100).with_live(live.clone());
    chain.load(track(path, 0., None, 1)).unwrap();
    let (mut out, mut values, mut next_look) = (Vec::new(), Vec::new(), 0.);
    loop {
        match chain.decode(&mut out) {
            Decoded::Sound => {}
            Decoded::Ended => return values,
            other => panic!("unexpected {other:?}"),
        }
        let position = (out.len() / chain.channels()) as f64 / 44_100.;
        if position >= next_look {
            next_look += 0.5;
            if let Some(kbps) = live.kbps_at(position) {
                values.push((position, kbps));
            }
        }
    }
}

/// A variable-bitrate MP3 reads a moving bitrate while it plays, whose
/// average is the file's; a constant-bitrate one reads a steady number
/// (spec 3, live bitrate).
#[test]
fn a_variable_bitrate_file_shows_a_live_bitrate_that_moves() {
    let mut input = args(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=44100:duration=4",
    ]);
    input.extend(args(&["-f", "lavfi", "-i", "anoisesrc=d=4:a=0.4:r=44100"]));
    input.extend(args(&["-filter_complex", "[0:a][1:a]concat=n=2:v=0:a=1"]));
    let vbr = encode("live-vbr.mp3", input, &["-c:a", "libmp3lame", "-q:a", "2"]);
    let average = f64::from(
        Source::open(&file(&vbr), None)
            .unwrap()
            .info()
            .kbps
            .unwrap(),
    );
    let values = live_values(&vbr);
    assert!(values.len() >= 12, "{values:?}");
    let lowest = values.iter().map(|&(_, kbps)| kbps).min().unwrap();
    let highest = values.iter().map(|&(_, kbps)| kbps).max().unwrap();
    assert!(
        highest > lowest * 2,
        "the tone and the noise differ: {lowest}..{highest}"
    );
    let mean = values.iter().map(|&(_, kbps)| f64::from(kbps)).sum::<f64>() / values.len() as f64;
    assert!(
        (mean - average).abs() < average * 0.2,
        "the live values average {mean}, the file {average}"
    );

    let cbr = encode(
        "live-cbr.mp3",
        tone(44_100, 4.),
        &["-c:a", "libmp3lame", "-b:a", "128k"],
    );
    for (position, kbps) in live_values(&cbr) {
        assert!(
            (125..=131).contains(&kbps),
            "{kbps} kbps at {position}: constant stays steady"
        );
    }
}

/// Uncompressed sound keeps the bitrate its header gives: nothing is read
/// live for it.
#[test]
fn uncompressed_sound_reads_no_live_bitrate() {
    let wav = encode("live.wav", tone(44_100, 2.), &["-c:a", "pcm_s16le"]);
    assert!(live_values(&wav).is_empty());
}

/// Whether a DLL is loaded in this process.
#[cfg(windows)]
fn loaded(dll: &str) -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let name: Vec<u16> = dll.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `name` is a NUL-terminated wide string that lives through the call.
    unsafe { !GetModuleHandleW(name.as_ptr()).is_null() }
}

/// The part of the delay-load test that runs in a process of its own: the
/// other tests of this binary may have loaded a library already.
#[cfg(windows)]
#[test]
fn delay_loaded_libraries_probe() {
    if std::env::var_os("BITSTREAM_DELAY_LOAD_PROBE").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("bitstream-delay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rate = 44_100;
    let cases: [(&str, std::path::PathBuf); 4] = [
        ("libopenmpt.dll", {
            let path = dir.join("two.mod");
            std::fs::write(&path, tunes::module()).unwrap();
            path
        }),
        ("gme.dll", {
            let path = dir.join("dawn.nsfe");
            std::fs::write(&path, tunes::nsfe(&[("Dawn", 1_000)])).unwrap();
            path
        }),
        ("libvgmstream.dll", {
            let path = tunes::txth(&dir, "silence.raw16", 1);
            std::fs::write(&path, vec![0u8; 88_200]).unwrap();
            path
        }),
        ("libfluidsynth-3.dll", {
            let path = dir.join("tune.mid");
            std::fs::write(&path, tunes::midi(&[(0., 0.5, 60)], "Vesna")).unwrap();
            path
        }),
    ];
    // Nothing of the four is loaded at start, FFmpeg's DLLs are.
    for (dll, _) in &cases {
        assert!(!loaded(dll), "{dll} was loaded before any file needed it");
    }
    assert!(
        loaded("avcodec-62.dll") || loaded("avformat-62.dll") || {
            // FFmpeg's DLL names carry its major version.
            std::fs::read_dir(std::env::current_exe().unwrap().parent().unwrap())
                .unwrap()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with("avcodec-") && n.ends_with(".dll"))
                .any(|n| loaded(&n))
        }
    );
    for (dll, path) in &cases {
        Decoder::open(&Input::File(path.clone()), None, rate)
            .unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
        assert!(loaded(dll), "{dll} is loaded once a file needs it");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// BS47: the tracker, chip, game and MIDI libraries load when the first file
/// that needs one is opened, not at start.
#[cfg(windows)]
#[test]
fn the_decoder_libraries_load_on_first_use() {
    if std::env::var_os("BITSTREAM_DELAY_LOAD_PROBE").is_some() {
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "audio::tests::delay_loaded_libraries_probe",
            "--nocapture",
        ])
        .env("BITSTREAM_DELAY_LOAD_PROBE", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// BS51: each seek gets a number, and the position is reported with the
/// last seek the decoder has carried out, so a position from before a seek
/// can be told from one after it.
#[test]
fn a_seek_is_numbered_and_reported_once_carried_out() {
    let _device = fixtures::device();
    let engine = Engine::start(0., 0., None);
    let wav = test_wav(8_000, 1, 2.0);
    engine.load(track(&wav, 0., None, 1), false);
    wait_for(&engine, |events, _| !events.is_empty());
    assert_eq!(engine.position_report().1, 0);
    let first = engine.seek(0.5);
    let second = engine.seek(1.5);
    assert_eq!((first, second), (1, 2), "numbered in order");
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.position_report().1 < second && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let (position, applied) = engine.position_report();
    let _ = std::fs::remove_file(&wav);
    assert_eq!(applied, second, "the last seek is the one carried out");
    assert!(
        (position - 1.5).abs() < 0.05,
        "and the position is there: {position}"
    );
}

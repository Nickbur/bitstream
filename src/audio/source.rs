//! One input decoded with FFmpeg (spec 10): a file of any format FFmpeg
//! reads, the audio of a video file, or an internet radio station over
//! http, https or HLS. Decoded frames come out as interleaved `f32` with the
//! speaker of each channel. FFmpeg trims what encoders add at the edges
//! (LAME/Xing delay and padding, MP4 edit lists, Opus pre-skip); the
//! iTunes gapless tag (iTunSMPB) is read here for the end it leaves.

use super::icy;
use super::layout::Speaker;
use super::replaygain::{self, Loudness};
use rsmpeg::avcodec::{AVCodecContext, AVPacket};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::AVFrame;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use std::ffi::{CStr, CString, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Packets read between two looks at a station's ICY title.
const TITLE_EVERY: u32 = 16;

/// What to play: a file, one song of a file that holds several (spec 6), or
/// an internet radio address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    File(PathBuf),
    /// The song's place in its file, from 0.
    Song(PathBuf, u32),
    Stream(String),
}

impl std::fmt::Display for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Input::File(path) => write!(f, "{}", path.display()),
            Input::Song(path, song) => write!(f, "{} (song {})", path.display(), song + 1),
            Input::Stream(url) => f.write_str(url),
        }
    }
}

/// Why something doesn't play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// A format the player doesn't play: SID tunes (spec 10).
    Unsupported,
    /// The file is no longer on the disk.
    Missing,
    /// The system doesn't let the player read the file.
    NoAccess,
    /// FFmpeg can't make sense of the file.
    Damaged,
    /// The station's server can't be reached.
    Unreachable,
    /// The server answers, but has no stream at that address.
    Gone,
    /// The station played, then the connection was lost and didn't come
    /// back.
    Dropped,
    /// Another command took over while the station was being opened.
    Cancelled,
    /// Anything else, in words that follow "can't be played: ".
    Unreadable(String),
}

impl LoadError {
    /// The words the display shows after the file name or the station:
    /// what happened and, where the user can do something about it, what
    /// (unslop 5.8).
    pub fn reason(&self) -> String {
        match self {
            LoadError::Unsupported => "SID tunes aren't supported".into(),
            LoadError::Missing => {
                "the file is gone. Remove > Missing files clears such tracks from the list".into()
            }
            LoadError::NoAccess => {
                "no permission to read the file. Copy it to a folder of yours and add the copy"
                    .into()
            }
            LoadError::Damaged => {
                "the file is damaged or isn't what its name says. Replace it with a good copy"
                    .into()
            }
            LoadError::Unreachable => {
                "can't connect to the station. Check the address and the internet connection".into()
            }
            LoadError::Gone => "no stream at this address. Check it with the station".into(),
            LoadError::Dropped => {
                "the connection was lost and didn't come back. Press Play to try again".into()
            }
            LoadError::Cancelled => "stopped while connecting".into(),
            LoadError::Unreadable(why) => format!("can't be played: {why}"),
        }
    }
}

/// What the decoder sees in an input: the stream info of spec 3.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamInfo {
    /// The format's name as the stream info shows it ("FLAC", "E-AC3").
    pub format: Option<&'static str>,
    /// The bits per sample of a lossless stream.
    pub bit_depth: Option<u8>,
    pub kbps: Option<u32>,
    /// The rate of the stream itself: a DSD file's 2.8224 MHz, not the PCM
    /// rate FFmpeg converts it to.
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    /// Seconds, when the input has an end.
    pub duration: Option<f64>,
    /// A station's own name (`icy-name`).
    pub station: Option<String>,
}

/// Decoded frames: interleaved samples of `speakers.len()` channels.
pub struct Block<'a> {
    pub samples: &'a [f32],
    pub speakers: &'a [Speaker],
    pub rate: u32,
}

pub struct Source {
    input: AVFormatContextInput,
    decoder: AVCodecContext,
    stream: usize,
    time_base: ffi::AVRational,
    info: StreamInfo,
    /// The file's ReplayGain tags (spec 9); none for a station.
    loudness: Loudness,
    live: bool,
    /// The decoder was told the input has ended and is giving up the
    /// frames it holds.
    draining: bool,
    samples: Vec<f32>,
    speakers: Vec<Speaker>,
    /// The layout `speakers` was made from, to tell a change.
    layout: (i64, i32, u64),
    rate: u32,
    /// After a seek: the time to start at, on the container's clock, and
    /// the same time from the start of the sound. A container seeks to the
    /// packet that holds that time, so the samples before it are dropped.
    skip_to: Option<f64>,
    sought: f64,
    /// Seconds of real sound in an MP4 file (its iTunes gapless tag or edit
    /// list) or an Ogg Vorbis file (its last granule position): decoding
    /// stops there, before the encoder's padding (spec 9, gapless).
    valid: Option<f64>,
    /// FFmpeg's own end trim comes off the last packet, and `valid` cuts
    /// instead: FFmpeg's trim of an Ogg Vorbis file is 128 samples early.
    own_end: bool,
    /// Frames handed out since the start, for `valid`.
    handed: u64,
    packets: u32,
    /// Bytes of the stream's packets given to the decoder since the last
    /// block came out, for the live bitrate (spec 3); not counted for a
    /// station or uncompressed PCM, whose bitrate stays as it is.
    packet_bytes: u64,
    measure_bitrate: bool,
    icy_block: Vec<u8>,
    title: Option<String>,
    /// Kept alive for FFmpeg's interrupt callback, which reads it.
    _cancel: Option<Arc<AtomicBool>>,
}

/// FFmpeg asks this while it waits on the network: a true flag stops the
/// wait, so a new command never sits behind a station that doesn't answer.
unsafe extern "C" fn interrupted(flag: *mut c_void) -> c_int {
    let flag = unsafe { &*(flag as *const AtomicBool) };
    c_int::from(flag.load(Ordering::Acquire))
}

impl Source {
    /// Open `input` and its best audio stream. `cancel` stops the opening
    /// and the reading of a station when it turns true.
    pub fn open(input: &Input, cancel: Option<Arc<AtomicBool>>) -> Result<Source, LoadError> {
        super::ffmpeg::init();
        let url = match input {
            Input::File(path) | Input::Song(path, _) => {
                check_readable(path)?;
                let text = path
                    .to_str()
                    .ok_or_else(|| LoadError::Unreadable("its name isn't valid text".into()))?;
                // The protocol prefix keeps a name like "c:" or "http:" a
                // file name.
                format!("file:{text}")
            }
            Input::Stream(url) => url.clone(),
        };
        let live_input = matches!(input, Input::Stream(_));
        let context = open_input(&url, live_input, cancel.as_deref())
            .map_err(|code| open_error(code, input))?;
        let (stream, codec) = match context.find_best_stream(ffi::AVMEDIA_TYPE_AUDIO) {
            Ok(Some(found)) => found,
            Ok(None) => return Err(LoadError::Unreadable("it has no audio".into())),
            Err(e) => {
                let code = e.raw_error().unwrap_or(ffi::AVERROR_DECODER_NOT_FOUND);
                return Err(if code == ffi::AVERROR_DECODER_NOT_FOUND {
                    LoadError::Unreadable("FFmpeg has no decoder for its audio".into())
                } else {
                    open_error(code, input)
                });
            }
        };
        let av_stream = unsafe { &**context.streams.add(stream) };
        let mut decoder = AVCodecContext::new(&codec);
        decoder
            .apply_codecpar(&context.streams()[stream].codecpar())
            .map_err(|_| LoadError::Damaged)?;
        decoder.set_pkt_timebase(av_stream.time_base);
        decoder.open(None).map_err(|e| {
            log::info!("cannot open the decoder of {input}: {e}");
            LoadError::Damaged
        })?;
        let mut info = describe(&context, stream, Some(&decoder));
        let headers = icy_option(&context, c"icy_metadata_headers");
        if let Some(headers) = headers.as_deref().map(String::from_utf8_lossy) {
            info.station = icy::header(&headers, "icy-name");
            info.kbps = icy::bitrate(&headers).or(info.kbps);
        }
        let vorbis = ogg_vorbis_length(&context, stream);
        let own_end = vorbis.is_some();
        let valid = mp4_length(&context, stream).or(vorbis);
        let loudness = if live_input {
            Loudness::default()
        } else {
            let tags = metadata(&context, stream);
            let found = replaygain::read(tags.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            match input {
                Input::File(path) | Input::Song(path, _)
                    if found.track.is_none() && found.album.is_none() =>
                {
                    replaygain::of_file(path)
                }
                _ => found,
            }
        };
        let codec_id = unsafe { (*av_stream.codecpar).codec_id };
        let live = live_input && info.duration.is_none();
        Ok(Source {
            time_base: av_stream.time_base,
            live,
            input: context,
            decoder,
            stream,
            info,
            loudness,
            draining: false,
            samples: Vec::new(),
            speakers: Vec::new(),
            layout: (-1, 0, 0),
            rate: 0,
            skip_to: None,
            sought: 0.,
            valid,
            own_end,
            handed: 0,
            packets: 0,
            packet_bytes: 0,
            measure_bitrate: !live && !is_pcm(codec_id) && !is_dsd(codec_id),
            icy_block: Vec::new(),
            title: None,
            _cancel: cancel,
        })
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    pub fn loudness(&self) -> &Loudness {
        &self.loudness
    }

    /// The bytes of packets the blocks since the last call came from.
    pub fn take_packet_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.packet_bytes)
    }

    /// A station with no end: when it stops, the player connects again.
    pub fn is_live(&self) -> bool {
        self.live
    }

    /// The station's title since the last look, when it changed.
    pub fn take_title(&mut self) -> Option<String> {
        self.title.take()
    }

    /// Decode the next frames. `Ok(None)` at the end of the input. A damaged
    /// packet is skipped, as players do; a station whose connection fails
    /// is `Dropped`.
    pub fn next(&mut self) -> Result<Option<Block<'_>>, LoadError> {
        loop {
            match self.decoder.receive_frame() {
                Ok(frame) => {
                    if self.take(&frame) {
                        return Ok(Some(Block {
                            samples: &self.samples,
                            speakers: &self.speakers,
                            rate: self.rate,
                        }));
                    }
                    continue;
                }
                Err(RsmpegError::DecoderFlushedError) => return Ok(None),
                Err(RsmpegError::DecoderDrainError) => {}
                Err(e) => {
                    log::debug!("skipped a frame that didn't decode: {e}");
                    if self.draining {
                        return Ok(None);
                    }
                }
            }
            if self.draining {
                return Ok(None);
            }
            self.feed()?;
        }
    }

    /// Give the decoder the next packet of its stream, or tell it the input
    /// ended.
    fn feed(&mut self) -> Result<(), LoadError> {
        match self.input.read_packet() {
            Ok(Some(mut packet)) => {
                self.packets = self.packets.wrapping_add(1);
                if self.live && self.packets.is_multiple_of(TITLE_EVERY) {
                    self.look_for_title();
                }
                if packet.stream_index as usize != self.stream {
                    return Ok(());
                }
                if self.measure_bitrate {
                    self.packet_bytes += u64::try_from(packet.size).unwrap_or(0);
                }
                if self.own_end {
                    keep_end(&mut packet);
                }
                if let Err(e) = self.decoder.send_packet(Some(&packet)) {
                    log::debug!("skipped a packet that didn't decode: {e}");
                }
                Ok(())
            }
            Ok(None) => self.drain(),
            Err(e) => {
                let code = e.raw_error().unwrap_or(ffi::AVERROR_EOF);
                if code == ffi::AVERROR_EXIT {
                    return Err(LoadError::Cancelled);
                }
                if self.live {
                    log::info!(
                        "the station's stream failed: {}",
                        super::ffmpeg::describe(code)
                    );
                    return Err(LoadError::Dropped);
                }
                // A file cut short ends where its readable part does.
                log::info!("reading stopped: {}", super::ffmpeg::describe(code));
                self.drain()
            }
        }
    }

    fn drain(&mut self) -> Result<(), LoadError> {
        self.draining = true;
        if let Err(e) = self.decoder.send_packet(None) {
            log::debug!("the decoder was already drained: {e}");
        }
        Ok(())
    }

    /// Take a decoded frame into `samples`; false when nothing of it plays
    /// (all before a seek's target, or past the file's real end).
    fn take(&mut self, frame: &AVFrame) -> bool {
        let channels = usize::try_from(frame.ch_layout.nb_channels).unwrap_or(0);
        let frames = usize::try_from(frame.nb_samples).unwrap_or(0);
        if channels == 0 || frames == 0 {
            return false;
        }
        let layout_key = (
            // The order is a C enum: signed with MSVC, unsigned with clang.
            i64::from(frame.ch_layout.order),
            frame.ch_layout.nb_channels,
            unsafe { frame.ch_layout.u.mask },
        );
        if layout_key != self.layout || self.speakers.len() != channels {
            self.speakers = speakers(&frame.ch_layout);
            self.layout = layout_key;
        }
        self.rate = u32::try_from(frame.sample_rate).unwrap_or(0);
        let mut first = 0;
        if let Some(target) = self.skip_to.take() {
            let pts = if frame.best_effort_timestamp != ffi::AV_NOPTS_VALUE {
                frame.best_effort_timestamp
            } else {
                frame.pts
            };
            // How many of this frame's samples lie before the target; fewer
            // than none when the frame starts after it.
            let mut early = 0.;
            if pts != ffi::AV_NOPTS_VALUE {
                let start = pts as f64 * f64::from(self.time_base.num)
                    / f64::from(self.time_base.den.max(1));
                early = ((target - start) * f64::from(self.rate)).round();
                if early >= frames as f64 {
                    self.skip_to = Some(target);
                    return false;
                }
                first = early.max(0.) as usize;
            }
            // Where this frame's first sample is in the sound, for `valid`.
            let sought = (self.sought * f64::from(self.rate)).round();
            self.handed = (sought - early).max(0.) as u64;
        }
        let mut last = frames;
        if let Some(valid) = self.valid {
            let valid = (valid * f64::from(self.rate)).round() as u64;
            let left = valid.saturating_sub(self.handed);
            last = last.min(usize::try_from(left).unwrap_or(usize::MAX));
        }
        self.handed += frames as u64;
        if first >= last {
            return false;
        }
        unsafe { interleave(frame, channels, frames, &mut self.samples) };
        self.samples.truncate(last * channels);
        self.samples.drain(..first * channels);
        true
    }

    /// Jump to `secs` from the start; the time where playback goes on, or
    /// none when the input can't seek (a station).
    pub fn seek(&mut self, secs: f64) -> Option<f64> {
        if self.live {
            return None;
        }
        let secs = secs.max(0.);
        let target = (secs * f64::from(self.time_base.den) / f64::from(self.time_base.num.max(1)))
            .floor() as i64;
        // A container that starts its clock later than zero (MPEG-TS) is
        // sought on its own clock; an encoder delay before zero is trimmed
        // by FFmpeg, so zero stays the first sample heard.
        let start = unsafe { (**self.input.streams.add(self.stream)).start_time };
        let start = if start != ffi::AV_NOPTS_VALUE {
            start.max(0)
        } else {
            0
        };
        let target = target + start;
        if let Err(e) =
            self.input
                .seek(self.stream as i32, target, ffi::AVSEEK_FLAG_BACKWARD as i32)
        {
            log::warn!("seek failed: {e}");
            return None;
        }
        self.decoder.flush_buffers();
        self.draining = false;
        let start =
            start as f64 * f64::from(self.time_base.num) / f64::from(self.time_base.den.max(1));
        self.skip_to = Some(secs + start);
        self.sought = secs;
        Some(secs)
    }

    /// Read the latest ICY block of a station and keep its title when it
    /// changed.
    fn look_for_title(&mut self) {
        let Some(block) = icy_option(&self.input, c"icy_metadata_packet") else {
            return;
        };
        if block == self.icy_block {
            return;
        }
        self.icy_block = block;
        if let Some(title) = icy::stream_title(&self.icy_block) {
            self.title = Some(title);
        }
    }
}

/// A file that is gone or locked says so before FFmpeg tries it: its own
/// errors don't tell these apart on every system.
pub(super) fn check_readable(path: &Path) -> Result<(), LoadError> {
    match std::fs::File::open(path) {
        Ok(_) => Ok(()),
        Err(e) => match e.kind() {
            std::io::ErrorKind::NotFound => Err(LoadError::Missing),
            std::io::ErrorKind::PermissionDenied => Err(LoadError::NoAccess),
            _ => Err(LoadError::Unreadable(e.to_string())),
        },
    }
}

/// Open an input with FFmpeg. A station gets the options that keep it
/// playing: reconnecting after a short drop, a timeout on a server that
/// stops answering, the ICY metadata, and `cancel` as the way out of a
/// wait.
fn open_input(
    url: &str,
    station: bool,
    cancel: Option<&AtomicBool>,
) -> Result<AVFormatContextInput, c_int> {
    let url = CString::new(url).map_err(|_| ffi::AVERROR_INVALIDDATA)?;
    let mut options: *mut ffi::AVDictionary = ptr::null_mut();
    if station {
        let user_agent = format!("Bitstream/{}", env!("CARGO_PKG_VERSION"));
        for (key, value) in [
            ("reconnect", "1"),
            ("reconnect_streamed", "1"),
            ("reconnect_on_network_error", "1"),
            // FFmpeg's own tries last about a second; then the player's
            // take over, which the window shows (chain::RECONNECT_WAITS).
            ("reconnect_delay_max", "2"),
            ("rw_timeout", "10000000"),
            ("icy", "1"),
            ("user_agent", user_agent.as_str()),
        ] {
            let key = CString::new(key).expect("no NUL");
            let value = CString::new(value).expect("no NUL");
            unsafe { ffi::av_dict_set(&mut options, key.as_ptr(), value.as_ptr(), 0) };
        }
    }
    unsafe {
        let mut context = ffi::avformat_alloc_context();
        if context.is_null() {
            ffi::av_dict_free(&mut options);
            return Err(ffi::AVERROR(ffi::ENOMEM));
        }
        if let Some(flag) = cancel {
            (*context).interrupt_callback = ffi::AVIOInterruptCB {
                callback: Some(interrupted),
                opaque: ptr::from_ref(flag) as *mut c_void,
            };
        }
        let opened =
            ffi::avformat_open_input(&mut context, url.as_ptr(), ptr::null(), &mut options);
        ffi::av_dict_free(&mut options);
        if opened < 0 {
            // avformat_open_input frees the context when it fails.
            return Err(opened);
        }
        let context =
            AVFormatContextInput::from_raw(NonNull::new(context).ok_or(ffi::AVERROR_BUG)?);
        let found = ffi::avformat_find_stream_info(context.as_ptr().cast_mut(), ptr::null_mut());
        if found < 0 {
            return Err(found);
        }
        Ok(context)
    }
}

/// An FFmpeg error while opening, as the player says it.
fn open_error(code: c_int, input: &Input) -> LoadError {
    if code == ffi::AVERROR_EXIT {
        return LoadError::Cancelled;
    }
    match input {
        Input::File(_) | Input::Song(..) if code == ffi::AVERROR(ffi::ENOENT) => LoadError::Missing,
        Input::File(_) | Input::Song(..) if code == ffi::AVERROR(ffi::EACCES) => {
            LoadError::NoAccess
        }
        Input::File(_) | Input::Song(..) => LoadError::Damaged,
        Input::Stream(_) => {
            let http_4xx = [
                ffi::AVERROR_HTTP_BAD_REQUEST,
                ffi::AVERROR_HTTP_UNAUTHORIZED,
                ffi::AVERROR_HTTP_FORBIDDEN,
                ffi::AVERROR_HTTP_NOT_FOUND,
                ffi::AVERROR_HTTP_OTHER_4XX,
            ];
            if http_4xx.contains(&code) || code == ffi::AVERROR_INVALIDDATA {
                LoadError::Gone
            } else {
                log::info!("cannot connect: {}", super::ffmpeg::describe(code));
                LoadError::Unreachable
            }
        }
    }
}

/// A string option of the input's I/O layer (the http protocol keeps the
/// ICY headers and the latest metadata block there), as bytes.
fn icy_option(context: &AVFormatContextInput, name: &CStr) -> Option<Vec<u8>> {
    let io = context.pb;
    if io.is_null() {
        return None;
    }
    let mut value: *mut u8 = ptr::null_mut();
    let got = unsafe {
        ffi::av_opt_get(
            io.cast(),
            name.as_ptr(),
            ffi::AV_OPT_SEARCH_CHILDREN as c_int,
            &mut value,
        )
    };
    if got < 0 || value.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(value.cast()) }.to_bytes().to_vec();
    unsafe { ffi::av_free(value.cast()) };
    (!bytes.is_empty()).then_some(bytes)
}

/// Seconds of real sound in an MP4 file. FFmpeg drops the encoder's delay
/// at the front (by the edit list, or the iTunes gapless tag) but plays the
/// padding at the end; the tag's count of real frames, or the length the
/// edit list gives the stream, says where the sound ends.
fn mp4_length(context: &AVFormatContextInput, stream: usize) -> Option<f64> {
    let container = unsafe { CStr::from_ptr((*context.iformat).name) }.to_string_lossy();
    if !container.contains("mp4") {
        return None;
    }
    let av_stream = unsafe { &**context.streams.add(stream) };
    let rate = unsafe { (*av_stream.codecpar).sample_rate };
    if let Some((_, frames)) = itunes_gapless(context)
        && rate > 0
    {
        return Some(frames as f64 / f64::from(rate));
    }
    (av_stream.duration > 0 && av_stream.duration != ffi::AV_NOPTS_VALUE).then(|| {
        av_stream.duration as f64 * f64::from(av_stream.time_base.num)
            / f64::from(av_stream.time_base.den.max(1))
    })
}

/// Seconds of real sound in an Ogg Vorbis file: its last granule position,
/// which FFmpeg reads as the stream's length. FFmpeg dates the first packet,
/// which makes no sound, as the first 128 samples, so the end it trims by
/// that position is 128 samples early (burakov_docs/bugs-found-by-tests.md,
/// BS-01): the player cuts there itself. None for a station, which has no
/// known end.
fn ogg_vorbis_length(context: &AVFormatContextInput, stream: usize) -> Option<f64> {
    let container = unsafe { CStr::from_ptr((*context.iformat).name) }.to_string_lossy();
    let av_stream = unsafe { &**context.streams.add(stream) };
    let codec = unsafe { (*av_stream.codecpar).codec_id };
    if container != "ogg" || codec != ffi::AV_CODEC_ID_VORBIS {
        return None;
    }
    (av_stream.duration > 0 && av_stream.duration != ffi::AV_NOPTS_VALUE).then(|| {
        av_stream.duration as f64 * f64::from(av_stream.time_base.num)
            / f64::from(av_stream.time_base.den.max(1))
    })
}

/// Take FFmpeg's end trim off a packet: its skip-samples side data says how
/// many frames to drop at the front, then at the end; the end goes to zero.
fn keep_end(packet: &mut AVPacket) {
    let mut size = 0usize;
    let data = unsafe {
        ffi::av_packet_get_side_data(packet.as_ptr(), ffi::AV_PKT_DATA_SKIP_SAMPLES, &mut size)
    };
    if !data.is_null() {
        clear_end_trim(unsafe { std::slice::from_raw_parts_mut(data, size) });
    }
}

/// Skip-samples side data: frames dropped at the front (4 bytes,
/// little-endian), then at the end (4 bytes), then the reasons; the end
/// count is set to none.
fn clear_end_trim(side_data: &mut [u8]) {
    if let Some(end) = side_data.get_mut(4..8) {
        end.fill(0);
    }
}

/// The iTunes gapless tag ("iTunSMPB": encoder delay, padding and the count
/// of real frames, in hex), from the file's or the stream's metadata.
fn itunes_gapless(context: &AVFormatContextInput) -> Option<(u64, u64)> {
    let key = c"iTunSMPB";
    let find = |dictionary: *mut ffi::AVDictionary| {
        let entry = unsafe {
            ffi::av_dict_get(
                dictionary,
                key.as_ptr(),
                ptr::null(),
                ffi::AV_DICT_IGNORE_SUFFIX as c_int,
            )
        };
        (!entry.is_null()).then(|| {
            unsafe { CStr::from_ptr((*entry).value) }
                .to_string_lossy()
                .into_owned()
        })
    };
    let mut text = find(context.metadata);
    for index in 0..context.nb_streams as usize {
        if text.is_some() {
            break;
        }
        text = find(unsafe { (**context.streams.add(index)).metadata });
    }
    parse_itunes_gapless(&text?)
}

/// " 00000000 00000840 000001CA 00000000003F31F6 ..." is the delay (0x840
/// frames), the padding (0x1CA) and the real frames (0x3F31F6).
pub fn parse_itunes_gapless(text: &str) -> Option<(u64, u64)> {
    let mut fields = text
        .split_whitespace()
        .map(|field| u64::from_str_radix(field, 16).ok());
    let (_, delay, _, frames) = (
        fields.next()?,
        fields.next()??,
        fields.next()??,
        fields.next()??,
    );
    (frames > 0).then_some((delay, frames))
}

/// The stream info of the input's audio stream (spec 3).
fn describe(
    context: &AVFormatContextInput,
    stream: usize,
    decoder: Option<&AVCodecContext>,
) -> StreamInfo {
    let av_stream = unsafe { &**context.streams.add(stream) };
    let parameters = unsafe { &*av_stream.codecpar };
    let container = unsafe { CStr::from_ptr((*context.iformat).name) }
        .to_str()
        .unwrap_or("");
    let format = codec_name(parameters.codec_id, parameters.profile, container);
    let dsd = is_dsd(parameters.codec_id);
    let decoded_bits = decoder.map_or(0, |d| d.bits_per_raw_sample);
    let bits = [
        decoded_bits,
        parameters.bits_per_raw_sample,
        if is_pcm(parameters.codec_id) {
            parameters.bits_per_coded_sample
        } else {
            0
        },
    ]
    .into_iter()
    .find(|&bits| bits > 0);
    let only_stream = context.nb_streams == 1;
    let bit_rate = if parameters.bit_rate > 0 {
        parameters.bit_rate
    } else if only_stream {
        context.bit_rate
    } else {
        0
    };
    let rate = u32::try_from(parameters.sample_rate)
        .ok()
        .filter(|&r| r > 0);
    let duration = if context.duration > 0 && context.duration != ffi::AV_NOPTS_VALUE {
        Some(context.duration as f64 / f64::from(ffi::AV_TIME_BASE))
    } else if av_stream.duration > 0 && av_stream.duration != ffi::AV_NOPTS_VALUE {
        Some(
            av_stream.duration as f64 * f64::from(av_stream.time_base.num)
                / f64::from(av_stream.time_base.den.max(1)),
        )
    } else {
        None
    };
    StreamInfo {
        format: Some(format),
        bit_depth: bits
            .filter(|_| !dsd)
            .and_then(|bits| u8::try_from(bits).ok()),
        kbps: u32::try_from(bit_rate / 1000).ok().filter(|&k| k > 0),
        // A DSD stream's own rate is eight times the PCM FFmpeg makes of it.
        sample_rate: rate.map(|r| if dsd { r * 8 } else { r }),
        channels: u8::try_from(parameters.ch_layout.nb_channels)
            .ok()
            .filter(|&c| c > 0),
        duration,
        station: None,
    }
}

fn is_pcm(codec: ffi::AVCodecID) -> bool {
    (0x10000..0x11000).contains(&codec)
}

fn is_dsd(codec: ffi::AVCodecID) -> bool {
    matches!(
        codec,
        ffi::AV_CODEC_ID_DSD_LSBF
            | ffi::AV_CODEC_ID_DSD_MSBF
            | ffi::AV_CODEC_ID_DSD_LSBF_PLANAR
            | ffi::AV_CODEC_ID_DSD_MSBF_PLANAR
    )
}

/// The name the stream info gives a codec. PCM is named by its container
/// (a WAV or an AIFF file); DTS by its profile, so the lossless DTS-HD
/// Master Audio reads as such.
pub fn codec_name(codec: ffi::AVCodecID, profile: c_int, container: &str) -> &'static str {
    let profile = u32::try_from(profile).unwrap_or(0);
    match codec {
        ffi::AV_CODEC_ID_MP3 => "MP3",
        ffi::AV_CODEC_ID_MP2 => "MP2",
        ffi::AV_CODEC_ID_MP1 => "MP1",
        ffi::AV_CODEC_ID_AAC | ffi::AV_CODEC_ID_AAC_LATM => "AAC",
        ffi::AV_CODEC_ID_ALAC => "ALAC",
        ffi::AV_CODEC_ID_FLAC => "FLAC",
        ffi::AV_CODEC_ID_VORBIS => "Vorbis",
        ffi::AV_CODEC_ID_OPUS => "Opus",
        ffi::AV_CODEC_ID_WMAV1 | ffi::AV_CODEC_ID_WMAV2 => "WMA",
        ffi::AV_CODEC_ID_WMAPRO => "WMA Pro",
        ffi::AV_CODEC_ID_WMALOSSLESS => "WMA Lossless",
        ffi::AV_CODEC_ID_APE => "APE",
        ffi::AV_CODEC_ID_WAVPACK => "WavPack",
        ffi::AV_CODEC_ID_MUSEPACK7 | ffi::AV_CODEC_ID_MUSEPACK8 => "Musepack",
        ffi::AV_CODEC_ID_TTA => "TTA",
        ffi::AV_CODEC_ID_AC3 => "AC3",
        ffi::AV_CODEC_ID_EAC3 => "E-AC3",
        ffi::AV_CODEC_ID_DTS
            if matches!(
                profile,
                ffi::AV_PROFILE_DTS_HD_MA
                    | ffi::AV_PROFILE_DTS_HD_MA_X
                    | ffi::AV_PROFILE_DTS_HD_MA_X_IMAX
            ) =>
        {
            "DTS-HD MA"
        }
        ffi::AV_CODEC_ID_DTS if profile == ffi::AV_PROFILE_DTS_HD_HRA => "DTS-HD",
        ffi::AV_CODEC_ID_DTS => "DTS",
        ffi::AV_CODEC_ID_TRUEHD => "TrueHD",
        ffi::AV_CODEC_ID_MLP => "MLP",
        ffi::AV_CODEC_ID_SPEEX => "Speex",
        _ if is_dsd(codec) => "DSD",
        _ if is_pcm(codec) && container.contains("aiff") => "AIFF",
        _ if is_pcm(codec) && (container.contains("wav") || container == "w64") => "WAV",
        _ if is_pcm(codec) => "PCM",
        _ => "Audio",
    }
}

/// Every name `codec_name` gives, for the tests that check each is a
/// format the playlist knows.
#[cfg(test)]
pub(crate) fn codec_names() -> Vec<&'static str> {
    use ffi::*;
    let mut names: Vec<&'static str> = [
        AV_CODEC_ID_MP3,
        AV_CODEC_ID_MP2,
        AV_CODEC_ID_MP1,
        AV_CODEC_ID_AAC,
        AV_CODEC_ID_ALAC,
        AV_CODEC_ID_FLAC,
        AV_CODEC_ID_VORBIS,
        AV_CODEC_ID_OPUS,
        AV_CODEC_ID_WMAV2,
        AV_CODEC_ID_WMAPRO,
        AV_CODEC_ID_WMALOSSLESS,
        AV_CODEC_ID_APE,
        AV_CODEC_ID_WAVPACK,
        AV_CODEC_ID_MUSEPACK8,
        AV_CODEC_ID_TTA,
        AV_CODEC_ID_AC3,
        AV_CODEC_ID_EAC3,
        AV_CODEC_ID_DTS,
        AV_CODEC_ID_TRUEHD,
        AV_CODEC_ID_MLP,
        AV_CODEC_ID_SPEEX,
        AV_CODEC_ID_DSD_LSBF,
        AV_CODEC_ID_PCM_S16LE,
        AV_CODEC_ID_H264,
    ]
    .into_iter()
    .map(|codec| codec_name(codec, 0, ""))
    .collect();
    names.push(codec_name(
        AV_CODEC_ID_DTS,
        AV_PROFILE_DTS_HD_MA as c_int,
        "",
    ));
    names.push(codec_name(
        AV_CODEC_ID_DTS,
        AV_PROFILE_DTS_HD_HRA as c_int,
        "",
    ));
    names.push(codec_name(AV_CODEC_ID_PCM_S16LE, 0, "wav"));
    names.push(codec_name(AV_CODEC_ID_PCM_S16BE, 0, "aiff"));
    names
}

/// The speaker of each channel of a decoded layout. A layout FFmpeg doesn't
/// name (just a channel count) is taken as the usual one for that count.
fn speakers(layout: &ffi::AVChannelLayout) -> Vec<Speaker> {
    let count = layout.nb_channels.max(0) as u32;
    let mut usual: ffi::AVChannelLayout = unsafe { std::mem::zeroed() };
    let named = if layout.order == ffi::AV_CHANNEL_ORDER_UNSPEC {
        unsafe { ffi::av_channel_layout_default(&mut usual, count as c_int) };
        &usual
    } else {
        layout
    };
    let speakers = (0..count)
        .map(|index| speaker(unsafe { ffi::av_channel_layout_channel_from_index(named, index) }))
        .collect();
    unsafe { ffi::av_channel_layout_uninit(&mut usual) };
    speakers
}

fn speaker(channel: ffi::AVChannel) -> Speaker {
    match channel {
        ffi::AV_CHAN_FRONT_LEFT => Speaker::FrontLeft,
        ffi::AV_CHAN_FRONT_RIGHT => Speaker::FrontRight,
        ffi::AV_CHAN_FRONT_CENTER => Speaker::FrontCenter,
        ffi::AV_CHAN_LOW_FREQUENCY | ffi::AV_CHAN_LOW_FREQUENCY_2 => Speaker::Lfe,
        ffi::AV_CHAN_BACK_LEFT => Speaker::BackLeft,
        ffi::AV_CHAN_BACK_RIGHT => Speaker::BackRight,
        ffi::AV_CHAN_FRONT_LEFT_OF_CENTER => Speaker::FrontLeftOfCenter,
        ffi::AV_CHAN_FRONT_RIGHT_OF_CENTER => Speaker::FrontRightOfCenter,
        ffi::AV_CHAN_BACK_CENTER => Speaker::BackCenter,
        ffi::AV_CHAN_SIDE_LEFT | ffi::AV_CHAN_SURROUND_DIRECT_LEFT => Speaker::SideLeft,
        ffi::AV_CHAN_SIDE_RIGHT | ffi::AV_CHAN_SURROUND_DIRECT_RIGHT => Speaker::SideRight,
        ffi::AV_CHAN_TOP_CENTER => Speaker::TopCenter,
        ffi::AV_CHAN_TOP_FRONT_LEFT => Speaker::TopFrontLeft,
        ffi::AV_CHAN_TOP_FRONT_CENTER => Speaker::TopFrontCenter,
        ffi::AV_CHAN_TOP_FRONT_RIGHT => Speaker::TopFrontRight,
        ffi::AV_CHAN_TOP_BACK_LEFT => Speaker::TopBackLeft,
        ffi::AV_CHAN_TOP_BACK_CENTER => Speaker::TopBackCenter,
        ffi::AV_CHAN_TOP_BACK_RIGHT => Speaker::TopBackRight,
        ffi::AV_CHAN_WIDE_LEFT => Speaker::WideLeft,
        ffi::AV_CHAN_WIDE_RIGHT => Speaker::WideRight,
        ffi::AV_CHAN_STEREO_LEFT => Speaker::FrontLeft,
        ffi::AV_CHAN_STEREO_RIGHT => Speaker::FrontRight,
        _ => Speaker::Other,
    }
}

/// How a decoded sample is stored, whatever its layout in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    U8,
    S16,
    S32,
    S64,
    F32,
    F64,
}

impl Kind {
    fn of(format: ffi::AVSampleFormat) -> Option<Kind> {
        match unsafe { ffi::av_get_packed_sample_fmt(format) } {
            ffi::AV_SAMPLE_FMT_U8 => Some(Kind::U8),
            ffi::AV_SAMPLE_FMT_S16 => Some(Kind::S16),
            ffi::AV_SAMPLE_FMT_S32 => Some(Kind::S32),
            ffi::AV_SAMPLE_FMT_S64 => Some(Kind::S64),
            ffi::AV_SAMPLE_FMT_FLT => Some(Kind::F32),
            ffi::AV_SAMPLE_FMT_DBL => Some(Kind::F64),
            _ => None,
        }
    }

    pub fn size(self) -> usize {
        match self {
            Kind::U8 => 1,
            Kind::S16 => 2,
            Kind::S32 | Kind::F32 => 4,
            Kind::S64 | Kind::F64 => 8,
        }
    }

    /// One sample from its bytes, as -1..1. A float that isn't a number (a
    /// damaged file) is silence: one NaN would stay in the equalizer's
    /// filters and silence everything after it.
    pub fn read(self, bytes: &[u8]) -> f32 {
        match self {
            Kind::U8 => (f32::from(bytes[0]) - 128.) / 128.,
            Kind::S16 => f32::from(i16::from_ne_bytes([bytes[0], bytes[1]])) / 32_768.,
            Kind::S32 => {
                i32::from_ne_bytes(bytes[..4].try_into().expect("4 bytes")) as f32 / 2_147_483_648.
            }
            Kind::S64 => {
                i64::from_ne_bytes(bytes[..8].try_into().expect("8 bytes")) as f32
                    / 9_223_372_036_854_775_808.
            }
            Kind::F32 => finite(f32::from_ne_bytes(bytes[..4].try_into().expect("4 bytes"))),
            Kind::F64 => finite(f64::from_ne_bytes(bytes[..8].try_into().expect("8 bytes")) as f32),
        }
    }
}

fn finite(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0. }
}

/// Copy planes (one per channel) or one packed buffer of `kind` samples into
/// `out`, interleaved, as `f32`.
pub fn interleave_planes(kind: Kind, planes: &[&[u8]], channels: usize, out: &mut Vec<f32>) {
    let size = kind.size();
    out.clear();
    match planes {
        [packed] if channels > 1 => {
            out.extend(packed.chunks_exact(size).map(|bytes| kind.read(bytes)));
        }
        _ => {
            let frames = planes.first().map_or(0, |plane| plane.len() / size);
            out.resize(frames * channels, 0.);
            for (channel, plane) in planes.iter().enumerate().take(channels) {
                for (frame, bytes) in plane.chunks_exact(size).enumerate().take(frames) {
                    out[frame * channels + channel] = kind.read(bytes);
                }
            }
        }
    }
}

/// A decoded frame's samples into `out`, interleaved.
///
/// # Safety
/// `frame` is a decoded audio frame of `channels` channels and `frames`
/// samples each.
unsafe fn interleave(frame: &AVFrame, channels: usize, frames: usize, out: &mut Vec<f32>) {
    let Some(kind) = Kind::of(frame.format) else {
        out.clear();
        out.resize(frames * channels, 0.);
        return;
    };
    let planar = unsafe { ffi::av_sample_fmt_is_planar(frame.format) } != 0;
    let size = kind.size();
    let data = frame.extended_data;
    let planes: Vec<&[u8]> = if planar {
        (0..channels)
            .map(|channel| unsafe { std::slice::from_raw_parts(*data.add(channel), frames * size) })
            .collect()
    } else {
        vec![unsafe { std::slice::from_raw_parts(*data, frames * channels * size) }]
    };
    interleave_planes(kind, &planes, channels, out);
}

/// What FFmpeg finds in a file lofty can't read (spec 6 rows and file info:
/// WMA, DSD, video containers and the like): its tags, lowercased keys as
/// FFmpeg names them, and its stream info.
pub struct Probe {
    pub tags: Vec<(String, String)>,
    pub info: StreamInfo,
}

pub fn probe(path: &Path) -> Option<Probe> {
    super::ffmpeg::init();
    let url = format!("file:{}", path.to_str()?);
    let context = open_input(&url, false, None).ok()?;
    let (stream, _) = context.find_best_stream(ffi::AVMEDIA_TYPE_AUDIO).ok()??;
    Some(Probe {
        tags: metadata(&context, stream),
        info: describe(&context, stream, None),
    })
}

/// The tags of the file and of its audio stream (Ogg keeps them on the
/// stream), keys lowercased, the file's first when both have one.
fn metadata(context: &AVFormatContextInput, stream: usize) -> Vec<(String, String)> {
    let mut tags = Vec::new();
    let mut collect = |dictionary: *mut ffi::AVDictionary| {
        let mut entry: *const ffi::AVDictionaryEntry = ptr::null();
        loop {
            entry = unsafe {
                ffi::av_dict_get(
                    dictionary,
                    c"".as_ptr(),
                    entry,
                    ffi::AV_DICT_IGNORE_SUFFIX as c_int,
                )
            };
            if entry.is_null() {
                break;
            }
            let (key, value) = unsafe {
                (
                    CStr::from_ptr((*entry).key)
                        .to_string_lossy()
                        .to_lowercase(),
                    CStr::from_ptr((*entry).value)
                        .to_string_lossy()
                        .trim()
                        .to_string(),
                )
            };
            if !value.is_empty() && !tags.iter().any(|(k, _): &(String, String)| *k == key) {
                tags.push((key, value));
            }
        }
    };
    collect(context.metadata);
    collect(unsafe { (**context.streams.add(stream)).metadata });
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_of_every_kind_read_as_minus_one_to_one() {
        assert_eq!(Kind::U8.read(&[128]), 0.);
        assert_eq!(Kind::U8.read(&[0]), -1.);
        assert_eq!(Kind::S16.read(&i16::MIN.to_ne_bytes()), -1.);
        assert_eq!(Kind::S16.read(&16_384i16.to_ne_bytes()), 0.5);
        assert_eq!(Kind::S32.read(&(i32::MIN).to_ne_bytes()), -1.);
        assert_eq!(Kind::S64.read(&(i64::MIN / 2).to_ne_bytes()), -0.5);
        assert_eq!(Kind::F32.read(&0.25f32.to_ne_bytes()), 0.25);
        assert_eq!(Kind::F64.read(&(-0.75f64).to_ne_bytes()), -0.75);
        assert_eq!(Kind::S64.size(), 8);
    }

    #[test]
    fn a_float_sample_that_is_not_a_number_reads_as_silence() {
        assert_eq!(Kind::F32.read(&f32::NAN.to_ne_bytes()), 0.);
        assert_eq!(Kind::F32.read(&f32::INFINITY.to_ne_bytes()), 0.);
        assert_eq!(Kind::F64.read(&f64::NEG_INFINITY.to_ne_bytes()), 0.);
        assert_eq!(
            Kind::F64.read(&1e300f64.to_ne_bytes()),
            0.,
            "too big for an f32"
        );
    }

    #[test]
    fn planes_and_packed_buffers_come_out_interleaved() {
        let left: Vec<u8> = [0.1f32, 0.2].iter().flat_map(|s| s.to_ne_bytes()).collect();
        let right: Vec<u8> = [0.3f32, 0.4].iter().flat_map(|s| s.to_ne_bytes()).collect();
        let mut out = Vec::new();
        interleave_planes(Kind::F32, &[&left, &right], 2, &mut out);
        assert_eq!(out, [0.1, 0.3, 0.2, 0.4]);
        let packed: Vec<u8> = [16_384i16, -16_384, 0, 8_192]
            .iter()
            .flat_map(|s| s.to_ne_bytes())
            .collect();
        interleave_planes(Kind::S16, &[&packed], 2, &mut out);
        assert_eq!(out, [0.5, -0.5, 0., 0.25]);
        interleave_planes(Kind::F32, &[&left], 1, &mut out);
        assert_eq!(out, [0.1, 0.2], "one plane of mono");
    }

    #[test]
    fn codecs_have_the_names_people_know() {
        assert_eq!(codec_name(ffi::AV_CODEC_ID_FLAC, 0, "flac"), "FLAC");
        assert_eq!(codec_name(ffi::AV_CODEC_ID_PCM_S16LE, 0, "wav"), "WAV");
        assert_eq!(codec_name(ffi::AV_CODEC_ID_PCM_S16BE, 0, "aiff"), "AIFF");
        assert_eq!(
            codec_name(ffi::AV_CODEC_ID_PCM_S24LE, 0, "matroska,webm"),
            "PCM"
        );
        let ma = ffi::AV_PROFILE_DTS_HD_MA as c_int;
        assert_eq!(codec_name(ffi::AV_CODEC_ID_DTS, ma, "dts"), "DTS-HD MA");
        assert_eq!(codec_name(ffi::AV_CODEC_ID_DTS, 0, "dts"), "DTS");
        assert_eq!(
            codec_name(ffi::AV_CODEC_ID_DSD_LSBF_PLANAR, 0, "dsf"),
            "DSD"
        );
        assert_eq!(
            codec_name(ffi::AV_CODEC_ID_WMALOSSLESS, 0, "asf"),
            "WMA Lossless"
        );
        assert_eq!(codec_name(ffi::AV_CODEC_ID_H264, 0, "mp4"), "Audio");
    }

    #[test]
    fn only_the_end_trim_comes_off_a_packet() {
        let mut side_data = [0x40, 0, 0, 0, 0x01, 0x02, 0, 0, 1, 2];
        clear_end_trim(&mut side_data);
        assert_eq!(side_data, [0x40, 0, 0, 0, 0, 0, 0, 0, 1, 2]);
        let mut short = [7, 7];
        clear_end_trim(&mut short);
        assert_eq!(short, [7, 7], "too short to hold an end count");
    }

    #[test]
    fn the_itunes_gapless_tag_gives_delay_and_length() {
        assert_eq!(
            parse_itunes_gapless(
                " 00000000 00000840 000001CA 00000000003F31F6 00000000 00000000 00000000"
            ),
            Some((0x840, 0x3F_31F6))
        );
        assert_eq!(parse_itunes_gapless("00000000 00000840"), None);
        assert_eq!(parse_itunes_gapless("garbage"), None);
    }

    #[test]
    fn a_song_of_a_file_names_its_file_in_the_log() {
        let song = Input::Song(PathBuf::from("D:/Games/Steppe Run.nsf"), 2);
        assert_eq!(song.to_string(), "D:/Games/Steppe Run.nsf (song 3)");
    }

    #[test]
    fn each_failure_says_what_to_do_about_it() {
        assert_eq!(
            LoadError::Unsupported.reason(),
            "SID tunes aren't supported"
        );
        assert_eq!(
            LoadError::Missing.reason(),
            "the file is gone. Remove > Missing files clears such tracks from the list"
        );
        assert!(
            LoadError::Damaged
                .reason()
                .ends_with("Replace it with a good copy")
        );
        assert!(LoadError::NoAccess.reason().starts_with("no permission"));
        assert!(
            LoadError::Unreachable
                .reason()
                .contains("internet connection")
        );
        assert!(
            LoadError::Dropped
                .reason()
                .ends_with("Press Play to try again")
        );
        assert_eq!(
            LoadError::Unreadable("it has no audio".into()).reason(),
            "can't be played: it has no audio"
        );
    }

    #[test]
    fn open_errors_read_as_what_happened() {
        let file = Input::File(PathBuf::from("D:/Music/a.flac"));
        let station = Input::Stream("http://radio.example.com/live".into());
        assert_eq!(
            open_error(ffi::AVERROR(ffi::ENOENT), &file),
            LoadError::Missing
        );
        assert_eq!(
            open_error(ffi::AVERROR(ffi::EACCES), &file),
            LoadError::NoAccess
        );
        assert_eq!(
            open_error(ffi::AVERROR_INVALIDDATA, &file),
            LoadError::Damaged
        );
        assert_eq!(
            open_error(ffi::AVERROR_HTTP_NOT_FOUND, &station),
            LoadError::Gone
        );
        assert_eq!(
            open_error(ffi::AVERROR(ffi::ECONNREFUSED), &station),
            LoadError::Unreachable
        );
        assert_eq!(
            open_error(ffi::AVERROR_EXIT, &station),
            LoadError::Cancelled
        );
    }
}

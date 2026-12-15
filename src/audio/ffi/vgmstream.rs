//! vgmstream (ISC), the decoder of game audio (spec 10): the calls of its
//! C API (libvgmstream 1.x) the player makes, and a stream handle. Files are
//! read through a streamfile of the player's own, on `std::fs`, so a path in
//! any script opens on every system, and so do the companion files a format
//! names (a `.txth` header, an `.acb` beside its `.awb`, `!tags.m3u`).
//! Linked dynamically (build.rs).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::Once;

/// `libstreamfile_t`: the player's file, as vgmstream reads it.
#[repr(C)]
struct StreamFile {
    user_data: *mut c_void,
    read: Option<unsafe extern "C" fn(*mut c_void, *mut u8, i64, c_int) -> c_int>,
    get_size: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
    get_name: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    open: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut StreamFile>,
    close: Option<unsafe extern "C" fn(*mut StreamFile)>,
}

/// `libvgmstream_format_t`.
#[repr(C)]
struct RawFormat {
    channels: c_int,
    sample_rate: c_int,
    sample_format: c_int,
    sample_size: c_int,
    channel_layout: u32,
    subsong_index: c_int,
    subsong_count: c_int,
    input_channels: c_int,
    stream_samples: i64,
    loop_start: i64,
    loop_end: i64,
    loop_flag: bool,
    play_forever: bool,
    play_samples: i64,
    stream_bitrate: c_int,
    codec_name: [c_char; 128],
    layout_name: [c_char; 128],
    meta_name: [c_char; 128],
    stream_name: [c_char; 256],
    format_id: c_int,
}

/// `libvgmstream_decoder_t`.
#[repr(C)]
struct RawDecoder {
    buf: *mut c_void,
    buf_samples: c_int,
    buf_bytes: c_int,
    done: bool,
}

/// `libvgmstream_t`.
#[repr(C)]
struct RawLib {
    private: *mut c_void,
    format: *const RawFormat,
    decoder: *mut RawDecoder,
}

/// `libvgmstream_config_t`.
#[repr(C)]
#[derive(Default)]
struct RawConfig {
    disable_config_override: bool,
    allow_play_forever: bool,
    play_forever: bool,
    ignore_loop: bool,
    force_loop: bool,
    really_force_loop: bool,
    ignore_fade: bool,
    loop_count: f64,
    fade_time: f64,
    fade_delay: f64,
    stereo_track: c_int,
    auto_downmix_channels: c_int,
    force_sfmt: c_int,
}

/// `libvgmstream_tags_t`.
#[repr(C)]
struct RawTags {
    private: *mut c_void,
    key: *const c_char,
    val: *const c_char,
}

/// `LIBVGMSTREAM_SFMT_FLOAT`: interleaved `f32`.
const FLOAT: c_int = 4;
/// `LIBVGMSTREAM_LOG_LEVEL_INFO`.
const LOG_INFO: c_int = 30;

unsafe extern "C" {
    fn libvgmstream_get_version() -> u32;
    fn libvgmstream_init() -> *mut RawLib;
    fn libvgmstream_free(lib: *mut RawLib);
    fn libvgmstream_setup(lib: *mut RawLib, config: *mut RawConfig);
    fn libvgmstream_open_stream(lib: *mut RawLib, file: *mut StreamFile, subsong: c_int) -> c_int;
    fn libvgmstream_render(lib: *mut RawLib) -> c_int;
    fn libvgmstream_seek(lib: *mut RawLib, sample: i64);
    fn libvgmstream_reset(lib: *mut RawLib);
    fn libvgmstream_get_play_position(lib: *mut RawLib) -> i64;
    fn libvgmstream_set_log(
        level: c_int,
        callback: Option<unsafe extern "C" fn(c_int, *const c_char)>,
    );
    #[cfg(test)]
    fn libvgmstream_get_extensions(size: *mut c_int) -> *const *const c_char;
    #[cfg(test)]
    fn libvgmstream_get_common_extensions(size: *mut c_int) -> *const *const c_char;
    fn libvgmstream_tags_init(file: *mut StreamFile) -> *mut RawTags;
    fn libvgmstream_tags_find(tags: *mut RawTags, target: *const c_char);
    fn libvgmstream_tags_next_tag(tags: *mut RawTags) -> bool;
    fn libvgmstream_tags_free(tags: *mut RawTags);
    fn libstreamfile_open_buffered(inner: *mut StreamFile) -> *mut StreamFile;
    fn libstreamfile_close(file: *mut StreamFile);
}

/// vgmstream's messages about the files it reads go to the player's log.
unsafe extern "C" fn route_log(_level: c_int, text: *const c_char) {
    if !text.is_null() {
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        log::debug!("vgmstream: {}", text.trim_end());
    }
}

fn init() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe { libvgmstream_set_log(LOG_INFO, Some(route_log)) });
}

/// The API version as "1.1.0".
pub fn version() -> String {
    let packed = unsafe { libvgmstream_get_version() };
    format!(
        "{}.{}.{}",
        packed >> 24,
        (packed >> 16) & 0xFF,
        packed & 0xFFFF
    )
}

#[cfg(test)]
fn list(get: unsafe extern "C" fn(*mut c_int) -> *const *const c_char) -> Vec<String> {
    let mut size = 0;
    let items = unsafe { get(&mut size) };
    if items.is_null() {
        return Vec::new();
    }
    (0..usize::try_from(size).unwrap_or(0))
        .filter_map(|index| {
            let item = unsafe { *items.add(index) };
            (!item.is_null()).then(|| {
                unsafe { CStr::from_ptr(item) }
                    .to_string_lossy()
                    .to_ascii_lowercase()
            })
        })
        .collect()
}

/// Every extension vgmstream reads.
#[cfg(test)]
pub fn extensions() -> Vec<String> {
    list(libvgmstream_get_extensions)
}

/// The extensions vgmstream reads that other decoders usually take ("wav",
/// "ogg", "mp4").
#[cfg(test)]
pub fn common_extensions() -> Vec<String> {
    list(libvgmstream_get_common_extensions)
}

/// One open file behind a streamfile.
struct Opened {
    file: File,
    size: i64,
    name: CString,
}

unsafe extern "C" fn file_read(
    data: *mut c_void,
    dst: *mut u8,
    offset: i64,
    length: c_int,
) -> c_int {
    let opened = unsafe { &mut *(data as *mut Opened) };
    let (Ok(offset), Ok(length)) = (u64::try_from(offset), usize::try_from(length)) else {
        return 0;
    };
    if dst.is_null() || opened.file.seek(SeekFrom::Start(offset)).is_err() {
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(dst, length) };
    let mut done = 0;
    while done < length {
        match opened.file.read(&mut out[done..]) {
            Ok(0) | Err(_) => break,
            Ok(read) => done += read,
        }
    }
    c_int::try_from(done).unwrap_or(0)
}

unsafe extern "C" fn file_size(data: *mut c_void) -> i64 {
    unsafe { &*(data as *const Opened) }.size
}

unsafe extern "C" fn file_name(data: *mut c_void) -> *const c_char {
    unsafe { &*(data as *const Opened) }.name.as_ptr()
}

unsafe extern "C" fn file_open(_data: *mut c_void, name: *const c_char) -> *mut StreamFile {
    if name.is_null() {
        return ptr::null_mut();
    }
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    open_file(Path::new(name.as_ref())).map_or(ptr::null_mut(), NonNull::as_ptr)
}

unsafe extern "C" fn file_close(file: *mut StreamFile) {
    if file.is_null() {
        return;
    }
    let file = unsafe { Box::from_raw(file) };
    if !file.user_data.is_null() {
        drop(unsafe { Box::from_raw(file.user_data as *mut Opened) });
    }
}

/// A streamfile over `path`, without vgmstream's cache.
fn open_raw(path: &Path) -> Option<NonNull<StreamFile>> {
    let file = File::open(path).ok()?;
    let size = i64::try_from(file.metadata().ok()?.len()).ok()?;
    let name = CString::new(path.to_str()?).ok()?;
    let opened = Box::new(Opened { file, size, name });
    let stream = Box::new(StreamFile {
        user_data: Box::into_raw(opened).cast(),
        read: Some(file_read),
        get_size: Some(file_size),
        get_name: Some(file_name),
        open: Some(file_open),
        close: Some(file_close),
    });
    NonNull::new(Box::into_raw(stream))
}

/// A streamfile over `path` behind vgmstream's read cache (it reads in
/// small pieces at scattered offsets); closing it closes the file.
fn open_file(path: &Path) -> Option<NonNull<StreamFile>> {
    let raw = open_raw(path)?;
    let cached = unsafe { libstreamfile_open_buffered(raw.as_ptr()) };
    match NonNull::new(cached) {
        Some(cached) => Some(cached),
        None => {
            unsafe { file_close(raw.as_ptr()) };
            None
        }
    }
}

/// How vgmstream ends a looping stream (spec 10, E3-G3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ending {
    /// Times the looped part plays.
    pub loops: f64,
    /// Seconds of fade after them.
    pub fade: f64,
}

/// What vgmstream sees in a stream.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Format {
    pub channels: usize,
    pub rate: u32,
    /// WAVE speaker bits; 0 when the file doesn't say.
    pub layout: u32,
    /// The stream open, from 1; 0 for a format without subsongs.
    pub song: usize,
    pub songs: usize,
    /// Frames played to the end, loops and fade included.
    pub frames: u64,
    pub looped: bool,
    pub kbps: Option<u32>,
    pub codec: String,
    pub meta: String,
    /// The stream's own name inside the file, when it has one.
    pub name: String,
}

fn text(field: &[c_char]) -> String {
    let bytes: Vec<u8> = field
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// One stream of a file, open for decoding as interleaved `f32`.
pub struct Stream {
    lib: NonNull<RawLib>,
    format: Format,
}

// The decoder thread owns a stream; the open-ahead thread only hands it over.
unsafe impl Send for Stream {}

impl Stream {
    /// Open subsong `song` (from 1; 0 for the file's first) of `path`.
    pub fn open(path: &Path, song: usize, ending: Ending) -> Result<Stream, String> {
        init();
        let lib = NonNull::new(unsafe { libvgmstream_init() })
            .ok_or_else(|| "vgmstream didn't start".to_string())?;
        let stream = Stream {
            lib,
            format: Format::default(),
        };
        let mut config = RawConfig {
            loop_count: ending.loops,
            fade_time: ending.fade,
            force_sfmt: FLOAT,
            ..RawConfig::default()
        };
        unsafe { libvgmstream_setup(lib.as_ptr(), &mut config) };
        let file = open_file(path).ok_or_else(|| "the file can't be opened".to_string())?;
        let song = c_int::try_from(song).unwrap_or(0);
        let opened = unsafe { libvgmstream_open_stream(lib.as_ptr(), file.as_ptr(), song) };
        // vgmstream opens the files it needs again by name.
        unsafe { libstreamfile_close(file.as_ptr()) };
        if opened < 0 {
            return Err("vgmstream doesn't know this format".into());
        }
        let mut stream = stream;
        stream.format = stream.read_format();
        Ok(stream)
    }

    fn read_format(&self) -> Format {
        let raw = unsafe { &*(*self.lib.as_ptr()).format };
        Format {
            channels: usize::try_from(raw.channels).unwrap_or(0),
            rate: u32::try_from(raw.sample_rate).unwrap_or(0),
            layout: raw.channel_layout,
            song: usize::try_from(raw.subsong_index).unwrap_or(0),
            songs: usize::try_from(raw.subsong_count).unwrap_or(0),
            frames: u64::try_from(raw.play_samples).unwrap_or(0),
            looped: raw.loop_flag,
            kbps: u32::try_from(raw.stream_bitrate / 1000)
                .ok()
                .filter(|&k| k > 0),
            codec: text(&raw.codec_name),
            meta: text(&raw.meta_name),
            name: text(&raw.stream_name),
        }
    }

    pub fn format(&self) -> &Format {
        &self.format
    }

    /// Decode the next frames, interleaved; empty at the end.
    pub fn render(&mut self) -> Result<&[f32], String> {
        let lib = self.lib.as_ptr();
        let decoder = unsafe { (*lib).decoder };
        if decoder.is_null() || unsafe { (*decoder).done } {
            return Ok(&[]);
        }
        if unsafe { libvgmstream_render(lib) } < 0 {
            return Err("vgmstream couldn't decode the stream".into());
        }
        let decoder = unsafe { &*(*lib).decoder };
        let samples = usize::try_from(decoder.buf_samples).unwrap_or(0) * self.format.channels;
        if decoder.buf.is_null() || samples == 0 {
            return Ok(&[]);
        }
        Ok(unsafe { std::slice::from_raw_parts(decoder.buf as *const f32, samples) })
    }

    /// Jump to `frame`; where playback goes on.
    pub fn seek(&mut self, frame: u64) -> u64 {
        let lib = self.lib.as_ptr();
        unsafe {
            // vgmstream 1.1.0 keeps a stream that played to its end finished
            // through a seek; a reset starts it over first.
            let decoder = (*lib).decoder;
            if !decoder.is_null() && (*decoder).done {
                libvgmstream_reset(lib);
            }
            libvgmstream_seek(lib, i64::try_from(frame).unwrap_or(i64::MAX));
            u64::try_from(libvgmstream_get_play_position(lib)).unwrap_or(0)
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe { libvgmstream_free(self.lib.as_ptr()) };
    }
}

/// The tags `!tags.m3u` in `folder` gives the file `name`, keys upper case
/// ("TITLE", "ARTIST", "ALBUM").
pub fn tags(folder: &Path, name: &str) -> Vec<(String, String)> {
    init();
    let Some(file) = open_file(&folder.join("!tags.m3u")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let tags = unsafe { libvgmstream_tags_init(file.as_ptr()) };
    if let (false, Ok(target)) = (tags.is_null(), CString::new(name)) {
        unsafe { libvgmstream_tags_find(tags, target.as_ptr()) };
        while unsafe { libvgmstream_tags_next_tag(tags) } {
            let (key, value) = unsafe { ((*tags).key, (*tags).val) };
            if key.is_null() || value.is_null() {
                continue;
            }
            let key = unsafe { CStr::from_ptr(key) }
                .to_string_lossy()
                .to_ascii_uppercase();
            let value = unsafe { CStr::from_ptr(value) }
                .to_string_lossy()
                .trim()
                .to_string();
            if !value.is_empty() {
                found.push((key, value));
            }
        }
        unsafe { libvgmstream_tags_free(tags) };
    }
    unsafe { libstreamfile_close(file.as_ptr()) };
    found
}

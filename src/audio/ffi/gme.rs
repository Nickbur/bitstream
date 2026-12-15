//! Game_Music_Emu (LGPL-2.1+, an unmodified DLL built with the Nuked YM2612
//! core, never the GPL MAME one), the decoder of chip and console music
//! (spec 10): the calls of its C API the player makes, and an emulator
//! handle. Linked dynamically (build.rs).

use std::ffi::{CStr, c_char, c_int, c_long, c_void};
use std::ptr::{self, NonNull};

#[repr(C)]
struct RawEmu {
    _private: [u8; 0],
}

/// `gme_info_t`: lengths in milliseconds, -1 when the file doesn't say.
#[repr(C)]
struct RawInfo {
    length: c_int,
    intro_length: c_int,
    loop_length: c_int,
    play_length: c_int,
    fade_length: c_int,
    is_utf8: c_int,
    reserved: [c_int; 10],
    system: *const c_char,
    game: *const c_char,
    song: *const c_char,
    author: *const c_char,
    copyright: *const c_char,
    comment: *const c_char,
    dumper: *const c_char,
    reserved_text: [*const c_char; 9],
}

type GmeType = *const c_void;
/// An error message from GME, or null for none.
type GmeErr = *const c_char;

unsafe extern "C" {
    fn gme_open_data(
        data: *const c_void,
        size: c_long,
        out: *mut *mut RawEmu,
        rate: c_int,
    ) -> GmeErr;
    fn gme_load_m3u_data(emu: *mut RawEmu, data: *const c_void, size: c_long) -> GmeErr;
    fn gme_delete(emu: *mut RawEmu);
    fn gme_track_count(emu: *const RawEmu) -> c_int;
    fn gme_track_info(emu: *const RawEmu, out: *mut *mut RawInfo, track: c_int) -> GmeErr;
    fn gme_free_info(info: *mut RawInfo);
    fn gme_start_track(emu: *mut RawEmu, index: c_int) -> GmeErr;
    fn gme_play(emu: *mut RawEmu, count: c_int, out: *mut i16) -> GmeErr;
    fn gme_set_fade_msecs(emu: *mut RawEmu, start_msec: c_int, length_msecs: c_int);
    fn gme_set_autoload_playback_limit(emu: *mut RawEmu, do_autoload_limit: c_int);
    fn gme_track_ended(emu: *const RawEmu) -> c_int;
    fn gme_seek(emu: *mut RawEmu, msec: c_int) -> GmeErr;
    fn gme_type(emu: *const RawEmu) -> GmeType;
    fn gme_type_extension(music_type: GmeType) -> *const c_char;
}

/// GME's error text, or `Ok` for none.
fn check(error: GmeErr) -> Result<(), String> {
    if error.is_null() {
        Ok(())
    } else {
        Err(unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned())
    }
}

/// A text field of the track info as bytes: GME hands over what the file
/// holds, UTF-8 only when `is_utf8` says so.
fn bytes(text: *const c_char) -> Vec<u8> {
    if text.is_null() {
        return Vec::new();
    }
    unsafe { CStr::from_ptr(text) }.to_bytes().to_vec()
}

/// What GME says about one track.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackInfo {
    /// Milliseconds; none when the file doesn't say.
    pub length: Option<u32>,
    pub intro: Option<u32>,
    pub looped: Option<u32>,
    pub fade: Option<u32>,
    /// The texts are UTF-8; otherwise they are in a legacy code page.
    pub utf8: bool,
    pub game: Vec<u8>,
    pub song: Vec<u8>,
    pub author: Vec<u8>,
    pub copyright: Vec<u8>,
    pub comment: Vec<u8>,
}

fn millis(value: c_int) -> Option<u32> {
    u32::try_from(value).ok().filter(|&ms| ms > 0)
}

/// One emulator with a file loaded. GME lets one thread at a time use it.
pub struct Emu {
    raw: NonNull<RawEmu>,
}

// The decoder thread owns an emulator; the open-ahead thread only hands it
// over.
unsafe impl Send for Emu {}

impl Emu {
    /// Load a file's bytes, rendering at `rate`.
    pub fn load(data: &[u8], rate: u32) -> Result<Emu, String> {
        let size = c_long::try_from(data.len()).map_err(|_| "the file is too big".to_string())?;
        let rate = c_int::try_from(rate).unwrap_or(48_000);
        let mut raw: *mut RawEmu = ptr::null_mut();
        check(unsafe { gme_open_data(data.as_ptr().cast(), size, &mut raw, rate) })?;
        let raw = NonNull::new(raw).ok_or_else(|| "no emulator".to_string())?;
        // The player sets each track's end itself (spec 10, E3-G3): GME
        // would apply an SPC tag's length on its own.
        unsafe { gme_set_autoload_playback_limit(raw.as_ptr(), 0) };
        Ok(Emu { raw })
    }

    /// The titles, lengths and order of a NEZplug-style `.m3u` beside the
    /// file.
    pub fn load_m3u(&mut self, data: &[u8]) -> Result<(), String> {
        let size = c_long::try_from(data.len()).map_err(|_| "the list is too big".to_string())?;
        check(unsafe { gme_load_m3u_data(self.raw.as_ptr(), data.as_ptr().cast(), size) })
    }

    pub fn tracks(&self) -> usize {
        usize::try_from(unsafe { gme_track_count(self.raw.as_ptr()) }).unwrap_or(0)
    }

    pub fn info(&self, track: usize) -> Result<TrackInfo, String> {
        let index = c_int::try_from(track).map_err(|_| "no such track".to_string())?;
        let mut raw: *mut RawInfo = ptr::null_mut();
        check(unsafe { gme_track_info(self.raw.as_ptr(), &mut raw, index) })?;
        if raw.is_null() {
            return Err("no track info".into());
        }
        let info = unsafe { &*raw };
        let out = TrackInfo {
            length: millis(info.length),
            intro: millis(info.intro_length),
            looped: millis(info.loop_length),
            fade: millis(info.fade_length),
            utf8: info.is_utf8 != 0,
            game: bytes(info.game),
            song: bytes(info.song),
            author: bytes(info.author),
            copyright: bytes(info.copyright),
            comment: bytes(info.comment),
        };
        unsafe { gme_free_info(raw) };
        Ok(out)
    }

    /// The file type's usual extension, upper case ("NSF", "SPC", "VGM").
    pub fn kind(&self) -> String {
        let kind = unsafe { gme_type(self.raw.as_ptr()) };
        if kind.is_null() {
            return String::new();
        }
        let extension = unsafe { gme_type_extension(kind) };
        if extension.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(extension) }
            .to_string_lossy()
            .to_ascii_uppercase()
    }

    /// Play `track` from its start; it fades out from `fade_at` over `fade`
    /// milliseconds.
    pub fn start(&mut self, track: usize, fade_at: u32, fade: u32) -> Result<(), String> {
        let index = c_int::try_from(track).map_err(|_| "no such track".to_string())?;
        check(unsafe { gme_start_track(self.raw.as_ptr(), index) })?;
        self.set_fade(fade_at, fade);
        Ok(())
    }

    /// A start or a seek back resets GME's fade, so it is set again after
    /// each.
    fn set_fade(&mut self, fade_at: u32, fade: u32) {
        let at = c_int::try_from(fade_at).unwrap_or(c_int::MAX);
        let length = c_int::try_from(fade).unwrap_or(c_int::MAX);
        unsafe { gme_set_fade_msecs(self.raw.as_ptr(), at, length) };
    }

    /// Render interleaved stereo 16-bit samples into all of `out`.
    pub fn play(&mut self, out: &mut [i16]) -> Result<(), String> {
        let count = c_int::try_from(out.len()).map_err(|_| "too many samples".to_string())?;
        check(unsafe { gme_play(self.raw.as_ptr(), count, out.as_mut_ptr()) })
    }

    /// The track came to its end or faded out.
    pub fn ended(&self) -> bool {
        unsafe { gme_track_ended(self.raw.as_ptr()) != 0 }
    }

    /// Jump to `msec` into the track, keeping its fade.
    pub fn seek(&mut self, msec: u32, fade_at: u32, fade: u32) -> Result<(), String> {
        let at = c_int::try_from(msec).unwrap_or(c_int::MAX);
        check(unsafe { gme_seek(self.raw.as_ptr(), at) })?;
        self.set_fade(fade_at, fade);
        Ok(())
    }
}

impl Drop for Emu {
    fn drop(&mut self) {
        unsafe { gme_delete(self.raw.as_ptr()) };
    }
}

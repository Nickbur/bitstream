//! FluidSynth (LGPL-2.1+, an unmodified DLL), the synthesizer that plays MIDI
//! with a General MIDI SoundFont (spec 10, 16): the calls of its C API the
//! player makes, and a synthesizer handle. The SoundFont is read through
//! file callbacks of the player's own on `std::fs`, so it loads from a path
//! in any script. Linked dynamically (build.rs).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::Once;

use super::super::smf::Message;

#[repr(C)]
struct RawSettings {
    _private: [u8; 0],
}

#[repr(C)]
struct RawSynth {
    _private: [u8; 0],
}

#[repr(C)]
struct RawLoader {
    _private: [u8; 0],
}

type LogFunction =
    Option<unsafe extern "C" fn(level: c_int, message: *const c_char, data: *mut c_void)>;

const FLUID_OK: c_int = 0;
const FLUID_FAILED: c_int = -1;
/// The log levels, from `FLUID_PANIC` to `FLUID_DBG`.
const LOG_LEVELS: [c_int; 5] = [0, 1, 2, 3, 4];
const LOG_WARN: c_int = 2;

unsafe extern "C" {
    fn new_fluid_settings() -> *mut RawSettings;
    fn delete_fluid_settings(settings: *mut RawSettings);
    fn fluid_settings_setnum(settings: *mut RawSettings, name: *const c_char, value: f64) -> c_int;
    fn fluid_settings_setint(
        settings: *mut RawSettings,
        name: *const c_char,
        value: c_int,
    ) -> c_int;
    fn new_fluid_synth(settings: *mut RawSettings) -> *mut RawSynth;
    fn delete_fluid_synth(synth: *mut RawSynth);
    fn new_fluid_defsfloader(settings: *mut RawSettings) -> *mut RawLoader;
    fn fluid_sfloader_set_callbacks(
        loader: *mut RawLoader,
        open: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>,
        read: Option<unsafe extern "C" fn(*mut c_void, i64, *mut c_void) -> c_int>,
        seek: Option<unsafe extern "C" fn(*mut c_void, i64, c_int) -> c_int>,
        tell: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
        close: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    ) -> c_int;
    fn fluid_synth_add_sfloader(synth: *mut RawSynth, loader: *mut RawLoader);
    fn fluid_synth_sfload(
        synth: *mut RawSynth,
        filename: *const c_char,
        reset_presets: c_int,
    ) -> c_int;
    fn fluid_synth_noteon(
        synth: *mut RawSynth,
        channel: c_int,
        key: c_int,
        velocity: c_int,
    ) -> c_int;
    fn fluid_synth_noteoff(synth: *mut RawSynth, channel: c_int, key: c_int) -> c_int;
    fn fluid_synth_cc(synth: *mut RawSynth, channel: c_int, number: c_int, value: c_int) -> c_int;
    fn fluid_synth_program_change(synth: *mut RawSynth, channel: c_int, program: c_int) -> c_int;
    fn fluid_synth_pitch_bend(synth: *mut RawSynth, channel: c_int, value: c_int) -> c_int;
    fn fluid_synth_channel_pressure(synth: *mut RawSynth, channel: c_int, value: c_int) -> c_int;
    fn fluid_synth_key_pressure(
        synth: *mut RawSynth,
        channel: c_int,
        key: c_int,
        value: c_int,
    ) -> c_int;
    fn fluid_synth_sysex(
        synth: *mut RawSynth,
        data: *const c_char,
        len: c_int,
        response: *mut c_char,
        response_len: *mut c_int,
        handled: *mut c_int,
        dryrun: c_int,
    ) -> c_int;
    fn fluid_synth_system_reset(synth: *mut RawSynth) -> c_int;
    fn fluid_synth_write_float(
        synth: *mut RawSynth,
        len: c_int,
        lout: *mut c_void,
        loff: c_int,
        lincr: c_int,
        rout: *mut c_void,
        roff: c_int,
        rincr: c_int,
    ) -> c_int;
    fn fluid_set_log_function(
        level: c_int,
        function: LogFunction,
        data: *mut c_void,
    ) -> LogFunction;
    fn fluid_version_str() -> *const c_char;
}

/// FluidSynth's warnings and errors go to the player's log, its chatter
/// nowhere.
unsafe extern "C" fn route_log(level: c_int, message: *const c_char, _data: *mut c_void) {
    if message.is_null() || level > LOG_WARN {
        return;
    }
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    log::warn!("fluidsynth: {text}");
}

fn init() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        for level in LOG_LEVELS {
            unsafe { fluid_set_log_function(level, Some(route_log), ptr::null_mut()) };
        }
    });
}

/// The library's version as "2.6.4".
pub fn version() -> String {
    let text = unsafe { fluid_version_str() };
    if text.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

unsafe extern "C" fn file_open(name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return ptr::null_mut();
    }
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    match File::open(name.as_ref()) {
        Ok(file) => Box::into_raw(Box::new(file)).cast(),
        Err(_) => ptr::null_mut(),
    }
}

unsafe extern "C" fn file_read(buf: *mut c_void, count: i64, handle: *mut c_void) -> c_int {
    let file = unsafe { &mut *(handle as *mut File) };
    let Ok(count) = usize::try_from(count) else {
        return FLUID_FAILED;
    };
    let out = unsafe { std::slice::from_raw_parts_mut(buf.cast::<u8>(), count) };
    // FluidSynth wants all of it or a failure.
    match file.read_exact(out) {
        Ok(()) => FLUID_OK,
        Err(_) => FLUID_FAILED,
    }
}

unsafe extern "C" fn file_seek(handle: *mut c_void, offset: i64, origin: c_int) -> c_int {
    let file = unsafe { &mut *(handle as *mut File) };
    let target = match origin {
        0 => u64::try_from(offset).map(SeekFrom::Start),
        1 => Ok(SeekFrom::Current(offset)),
        2 => Ok(SeekFrom::End(offset)),
        _ => return FLUID_FAILED,
    };
    match target.map(|target| file.seek(target)) {
        Ok(Ok(_)) => FLUID_OK,
        _ => FLUID_FAILED,
    }
}

unsafe extern "C" fn file_tell(handle: *mut c_void) -> i64 {
    let file = unsafe { &mut *(handle as *mut File) };
    file.stream_position()
        .ok()
        .and_then(|at| i64::try_from(at).ok())
        .unwrap_or(i64::from(FLUID_FAILED))
}

unsafe extern "C" fn file_close(handle: *mut c_void) -> c_int {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle as *mut File) });
    }
    FLUID_OK
}

/// One synthesizer with the SoundFont loaded, stereo at a fixed rate.
pub struct Synth {
    settings: NonNull<RawSettings>,
    synth: NonNull<RawSynth>,
}

// The decoder thread owns a synthesizer; the open-ahead thread only hands it
// over.
unsafe impl Send for Synth {}

impl Synth {
    /// A synthesizer rendering at `rate` with the SoundFont at `soundfont`.
    pub fn new(rate: u32, gain: f64, soundfont: &Path) -> Result<Synth, String> {
        init();
        let settings = NonNull::new(unsafe { new_fluid_settings() })
            .ok_or_else(|| "FluidSynth didn't start".to_string())?;
        let set_number = |name: &CStr, value: f64| unsafe {
            fluid_settings_setnum(settings.as_ptr(), name.as_ptr(), value)
        };
        let set_int = |name: &CStr, value: c_int| unsafe {
            fluid_settings_setint(settings.as_ptr(), name.as_ptr(), value)
        };
        set_number(c"synth.sample-rate", f64::from(rate));
        set_number(c"synth.gain", gain);
        // One thread drives it: no locks inside, and the samples of an
        // instrument load when a program picks it, not all 30 MB at once.
        set_int(c"synth.threadsafe-api", 0);
        // unslop-allow: the name is FluidSynth's own setting
        set_int(c"synth.dynamic-sample-loading", 1);
        let raw = unsafe { new_fluid_synth(settings.as_ptr()) };
        let Some(synth) = NonNull::new(raw) else {
            unsafe { delete_fluid_settings(settings.as_ptr()) };
            return Err("FluidSynth didn't start".into());
        };
        let synth = Synth { settings, synth };
        let loader = unsafe { new_fluid_defsfloader(settings.as_ptr()) };
        if !loader.is_null() {
            unsafe {
                fluid_sfloader_set_callbacks(
                    loader,
                    Some(file_open),
                    Some(file_read),
                    Some(file_seek),
                    Some(file_tell),
                    Some(file_close),
                );
                // Tried before the built-in loader, which takes the synth's.
                fluid_synth_add_sfloader(synth.synth.as_ptr(), loader);
            }
        }
        let path = soundfont
            .to_str()
            .and_then(|text| CString::new(text).ok())
            .ok_or_else(|| "the SoundFont's path isn't valid text".to_string())?;
        if unsafe { fluid_synth_sfload(synth.synth.as_ptr(), path.as_ptr(), 1) } == FLUID_FAILED {
            return Err(format!("the SoundFont {} didn't load", soundfont.display()));
        }
        Ok(synth)
    }

    pub fn send(&mut self, message: &Message) {
        let synth = self.synth.as_ptr();
        let int = c_int::from;
        unsafe {
            match message {
                Message::NoteOn {
                    channel,
                    key,
                    velocity,
                } => fluid_synth_noteon(synth, int(*channel), int(*key), int(*velocity)),
                Message::NoteOff { channel, key } => {
                    fluid_synth_noteoff(synth, int(*channel), int(*key))
                }
                Message::KeyPressure {
                    channel,
                    key,
                    value,
                } => fluid_synth_key_pressure(synth, int(*channel), int(*key), int(*value)),
                Message::Control {
                    channel,
                    number,
                    value,
                } => fluid_synth_cc(synth, int(*channel), int(*number), int(*value)),
                Message::Program { channel, program } => {
                    fluid_synth_program_change(synth, int(*channel), int(*program))
                }
                Message::ChannelPressure { channel, value } => {
                    fluid_synth_channel_pressure(synth, int(*channel), int(*value))
                }
                Message::PitchBend { channel, value } => {
                    fluid_synth_pitch_bend(synth, int(*channel), c_int::from(*value))
                }
                Message::SysEx(data) => match c_int::try_from(data.len()) {
                    Ok(len) => fluid_synth_sysex(
                        synth,
                        data.as_ptr().cast(),
                        len,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        0,
                    ),
                    Err(_) => FLUID_FAILED,
                },
            };
        }
    }

    /// Back to the state after loading: every note off, every controller
    /// and program at its default.
    pub fn reset(&mut self) {
        unsafe { fluid_synth_system_reset(self.synth.as_ptr()) };
    }

    /// Render `out.len() / 2` interleaved stereo frames.
    pub fn render(&mut self, out: &mut [f32]) {
        let frames = c_int::try_from(out.len() / 2).unwrap_or(0);
        let buf: *mut c_void = out.as_mut_ptr().cast();
        unsafe { fluid_synth_write_float(self.synth.as_ptr(), frames, buf, 0, 2, buf, 1, 2) };
    }
}

impl Drop for Synth {
    fn drop(&mut self) {
        unsafe {
            delete_fluid_synth(self.synth.as_ptr());
            delete_fluid_settings(self.settings.as_ptr());
        }
    }
}

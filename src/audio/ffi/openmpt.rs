//! libopenmpt (BSD-3-Clause), the decoder of tracker modules (spec 10): the
//! calls of its C API the player makes, and a module handle that frees what
//! the library allocates. Linked dynamically (build.rs).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{self, NonNull};

#[repr(C)]
struct RawModule {
    _private: [u8; 0],
}

#[repr(C)]
struct InitialCtl {
    ctl: *const c_char,
    value: *const c_char,
}

type LogFunc = Option<unsafe extern "C" fn(message: *const c_char, user: *mut c_void)>;
type ErrorFunc = Option<unsafe extern "C" fn(error: c_int, user: *mut c_void) -> c_int>;

unsafe extern "C" {
    fn openmpt_get_library_version() -> u32;
    fn openmpt_free_string(text: *const c_char);
    #[cfg(test)]
    fn openmpt_get_supported_extensions() -> *const c_char;
    fn openmpt_module_create_from_memory2(
        data: *const c_void,
        size: usize,
        logfunc: LogFunc,
        loguser: *mut c_void,
        errfunc: ErrorFunc,
        erruser: *mut c_void,
        error: *mut c_int,
        error_message: *mut *const c_char,
        ctls: *const InitialCtl,
    ) -> *mut RawModule;
    fn openmpt_module_destroy(module: *mut RawModule);
    fn openmpt_module_get_num_subsongs(module: *mut RawModule) -> i32;
    fn openmpt_module_select_subsong(module: *mut RawModule, subsong: i32) -> c_int;
    fn openmpt_module_get_subsong_name(module: *mut RawModule, index: i32) -> *const c_char;
    fn openmpt_module_get_duration_seconds(module: *mut RawModule) -> f64;
    fn openmpt_module_set_repeat_count(module: *mut RawModule, count: i32) -> c_int;
    fn openmpt_module_set_position_seconds(module: *mut RawModule, seconds: f64) -> f64;
    fn openmpt_module_read_interleaved_float_stereo(
        module: *mut RawModule,
        rate: i32,
        count: usize,
        out: *mut f32,
    ) -> usize;
    fn openmpt_module_get_metadata(module: *mut RawModule, key: *const c_char) -> *const c_char;
}

/// libopenmpt's own messages go to the player's log.
unsafe extern "C" fn route_log(message: *const c_char, _user: *mut c_void) {
    if !message.is_null() {
        let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
        log::debug!("libopenmpt: {text}");
    }
}

/// A string libopenmpt allocated, copied out and freed; none for null or
/// empty.
fn take_string(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    let owned = unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .trim()
        .to_string();
    unsafe { openmpt_free_string(text) };
    (!owned.is_empty()).then_some(owned)
}

/// The library's version as "0.8.10".
pub fn version() -> String {
    let packed = unsafe { openmpt_get_library_version() };
    format!(
        "{}.{}.{}",
        packed >> 24,
        (packed >> 16) & 0xFF,
        packed & 0xFFFF
    )
}

/// Every extension libopenmpt reads, lowercase.
#[cfg(test)]
pub fn extensions() -> Vec<String> {
    take_string(unsafe { openmpt_get_supported_extensions() })
        .map(|list| list.split(';').map(str::to_string).collect())
        .unwrap_or_default()
}

/// One loaded module. libopenmpt lets one thread at a time use it.
pub struct Module {
    raw: NonNull<RawModule>,
}

// The decoder thread owns a module; the open-ahead thread only hands it over.
unsafe impl Send for Module {}

impl Module {
    /// Load a module from its bytes; libopenmpt's words when it can't.
    pub fn load(data: &[u8]) -> Result<Module, String> {
        let mut error = 0;
        let mut message: *const c_char = ptr::null();
        let ctls = [InitialCtl {
            ctl: ptr::null(),
            value: ptr::null(),
        }];
        let raw = unsafe {
            openmpt_module_create_from_memory2(
                data.as_ptr().cast(),
                data.len(),
                Some(route_log),
                ptr::null_mut(),
                None,
                ptr::null_mut(),
                &mut error,
                &mut message,
                ctls.as_ptr(),
            )
        };
        let why = take_string(message);
        match NonNull::new(raw) {
            Some(raw) => {
                let module = Module { raw };
                // Played once, to the song's own end (spec 10, E3-G3).
                unsafe { openmpt_module_set_repeat_count(module.raw.as_ptr(), 0) };
                Ok(module)
            }
            None => Err(why.unwrap_or_else(|| format!("error {error}"))),
        }
    }

    /// Subsongs the module holds: separate songs in one file.
    pub fn songs(&self) -> usize {
        usize::try_from(unsafe { openmpt_module_get_num_subsongs(self.raw.as_ptr()) })
            .unwrap_or(0)
            .max(1)
    }

    /// Play `song` (from 0) from its start.
    pub fn select(&mut self, song: usize) -> bool {
        let song = i32::try_from(song).unwrap_or(i32::MAX);
        unsafe { openmpt_module_select_subsong(self.raw.as_ptr(), song) != 0 }
    }

    /// The selected song's length in seconds.
    pub fn duration(&self) -> f64 {
        unsafe { openmpt_module_get_duration_seconds(self.raw.as_ptr()) }
    }

    /// The name the module gives `song`, when it has one.
    pub fn song_name(&self, song: usize) -> Option<String> {
        let song = i32::try_from(song).ok()?;
        take_string(unsafe { openmpt_module_get_subsong_name(self.raw.as_ptr(), song) })
    }

    /// A metadata item: "title", "artist", "date", "message", "type".
    pub fn metadata(&self, key: &str) -> Option<String> {
        let key = CString::new(key).ok()?;
        take_string(unsafe { openmpt_module_get_metadata(self.raw.as_ptr(), key.as_ptr()) })
    }

    /// Render up to `out.len() / 2` stereo frames at `rate`; how many came,
    /// none at the song's end.
    pub fn render(&mut self, rate: u32, out: &mut [f32]) -> usize {
        let rate = i32::try_from(rate).unwrap_or(48_000);
        unsafe {
            openmpt_module_read_interleaved_float_stereo(
                self.raw.as_ptr(),
                rate,
                out.len() / 2,
                out.as_mut_ptr(),
            )
        }
    }

    /// Jump to `seconds` into the selected song; where it landed.
    pub fn seek(&mut self, seconds: f64) -> f64 {
        unsafe { openmpt_module_set_position_seconds(self.raw.as_ptr(), seconds) }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { openmpt_module_destroy(self.raw.as_ptr()) };
    }
}

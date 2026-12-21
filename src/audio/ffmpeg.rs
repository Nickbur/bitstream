//! FFmpeg, the decoder of every format of spec 10: its one-time setup, what
//! the loaded libraries say about themselves, and their log, which goes to
//! the player's log instead of a console nobody sees.

use rsmpeg::ffi;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::Once;

/// The argument list FFmpeg hands its log callback; x86-64 macOS passes it
/// as a pointer to the list, every other target as the list itself.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
type VaList = *mut ffi::__va_list_tag;
#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
type VaList = ffi::va_list;

/// Set FFmpeg up once per process: its log into ours, and its network code
/// for internet radio.
pub fn init() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        ffi::av_log_set_level(ffi::AV_LOG_WARNING as c_int);
        ffi::av_log_set_callback(Some(route_log));
        ffi::avformat_network_init();
    });
}

/// FFmpeg's warnings and errors, line by line, in the player's log.
unsafe extern "C" fn route_log(
    context: *mut c_void,
    level: c_int,
    format: *const c_char,
    arguments: VaList,
) {
    if level > unsafe { ffi::av_log_get_level() } {
        return;
    }
    let mut line = [0 as c_char; 1024];
    let mut prefix = 1;
    unsafe {
        ffi::av_log_format_line2(
            context,
            level,
            format,
            arguments,
            line.as_mut_ptr(),
            line.len() as c_int,
            &mut prefix,
        );
    }
    let text = unsafe { CStr::from_ptr(line.as_ptr()) }.to_string_lossy();
    let text = text.trim_end();
    if text.is_empty() {
        return;
    }
    if level <= ffi::AV_LOG_ERROR as c_int {
        log::warn!("ffmpeg: {text}");
    } else {
        log::info!("ffmpeg: {text}");
    }
}

/// What the loaded FFmpeg says about itself.
#[derive(Debug)]
pub struct Libraries {
    /// "n8.1.4-18-g22b33bc196-20261213".
    pub version: String,
    /// The licence of each library the player calls, as it reports it.
    pub licenses: Vec<String>,
    /// The `configure` line it was built with.
    pub configuration: String,
}

impl Libraries {
    /// The libraries in this process.
    pub fn loaded() -> Libraries {
        init();
        let text = |text: *const c_char| {
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        };
        unsafe {
            Libraries {
                version: text(ffi::av_version_info()),
                licenses: vec![
                    text(ffi::avutil_license()),
                    text(ffi::avcodec_license()),
                    text(ffi::avformat_license()),
                ],
                configuration: text(ffi::avutil_configuration()),
            }
        }
    }

    /// Whether this build may ship with the player (spec 10, BS17): every
    /// library LGPL, configured without the GPL and nonfree parts.
    pub fn is_lgpl(&self) -> bool {
        self.licenses
            .iter()
            .all(|license| license.starts_with("LGPL"))
            && !self
                .configuration
                .split_whitespace()
                .any(|flag| flag == "--enable-gpl" || flag == "--enable-nonfree")
    }
}

/// FFmpeg's words for an error code, for the log.
pub fn describe(code: c_int) -> String {
    init();
    rsmpeg::avutil::err2str(code).unwrap_or_else(|| format!("error {code}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The libraries next to the binary are the LGPL build BUILD.md asks
    /// for: no GPL or nonfree code ships with the player (spec 10).
    #[test]
    fn the_loaded_libraries_are_lgpl() {
        let loaded = Libraries::loaded();
        assert!(loaded.is_lgpl(), "{loaded:?}");
        assert!(loaded.version.starts_with("n8.") || loaded.version.starts_with("8."));
        assert_eq!(loaded.licenses.len(), 3);
        assert!(loaded.configuration.contains("--enable-shared"));
    }

    /// Without the linker settings in build.rs the program also loads
    /// FFmpeg libraries it never calls. Those have no notice, and
    /// scripts/stage-native.mjs refuses to package them.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_program_loads_only_ffmpeg_libraries_the_notices_name() {
        let program = std::env::current_exe().expect("the path of the test program");
        let otool = std::process::Command::new("otool")
            .arg("-L")
            .arg(program)
            .output()
            .expect("otool comes with the linker");
        let listing = String::from_utf8_lossy(&otool.stdout);
        let ffmpeg: Vec<&str> = listing
            .split_whitespace()
            .filter_map(|word| word.strip_prefix("@rpath/"))
            .filter(|name| name.starts_with("libav") || name.starts_with("libsw"))
            .collect();
        assert!(!ffmpeg.is_empty(), "no FFmpeg library in {listing}");
        let notices = include_str!("../../NATIVE-NOTICES");
        let unnamed: Vec<&str> = ffmpeg
            .into_iter()
            .filter(|name| !notices.contains(name))
            .collect();
        assert!(unnamed.is_empty(), "no notice names {unnamed:?}");
    }

    #[test]
    fn gpl_or_nonfree_builds_are_refused() {
        let build = |license: &str, configuration: &str| Libraries {
            version: "n8.1".into(),
            licenses: vec![license.into()],
            configuration: configuration.into(),
        };
        assert!(build("LGPL version 2.1 or later", "--enable-shared").is_lgpl());
        assert!(build("LGPL version 3 or later", "--enable-version3").is_lgpl());
        assert!(!build("GPL version 3 or later", "--enable-gpl").is_lgpl());
        assert!(
            !build(
                "LGPL version 3 or later",
                "--enable-shared --enable-nonfree"
            )
            .is_lgpl(),
            "nonfree with an LGPL label"
        );
        assert!(!build("nonfree and unredistributable", "").is_lgpl());
    }

    #[test]
    fn the_log_takes_ffmpeg_lines_and_errors_read_as_words() {
        init();
        init();
        assert_eq!(
            unsafe { ffi::av_log_get_level() },
            ffi::AV_LOG_WARNING as c_int
        );
        assert!(!describe(ffi::AVERROR_INVALIDDATA).is_empty());
        assert!(describe(ffi::AVERROR_EOF).contains("End of file"));
    }
}

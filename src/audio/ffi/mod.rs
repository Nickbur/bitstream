//! The native libraries of spec 10 besides FFmpeg: libopenmpt (BSD-3-Clause),
//! Game_Music_Emu (LGPL-2.1+), vgmstream (ISC) and FluidSynth (LGPL-2.1+).
//! Each is linked dynamically and ships as its own unmodified DLL / dylib
//! files next to the player (BS17, E3-G4); build.rs links them from
//! `native/<library>` and BUILD.md says how to get them.

pub mod fluidsynth;
pub mod gme;
pub mod openmpt;
pub mod vgmstream;

/// The libraries that report a version (Game_Music_Emu doesn't).
#[derive(Clone, Copy)]
pub enum Library {
    Openmpt,
    Vgmstream,
    FluidSynth,
}

/// Log a library's version the first time a file needs it: asking for it at
/// start would load the library before any file of its kind plays (BS47).
pub fn log_version_once(library: Library) {
    use std::sync::Once;
    static LOGGED: [Once; 3] = [Once::new(), Once::new(), Once::new()];
    let (index, name, version): (usize, &str, fn() -> String) = match library {
        Library::Openmpt => (0, "libopenmpt", openmpt::version),
        Library::Vgmstream => (1, "vgmstream", vgmstream::version),
        Library::FluidSynth => (2, "FluidSynth", fluidsynth::version),
    };
    LOGGED[index].call_once(|| log::info!("{name} {}", version()));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The libraries next to the binary are the versions BUILD.md names.
    #[test]
    fn the_loaded_libraries_are_the_ones_built_against() {
        assert!(
            openmpt::version().starts_with("0.8."),
            "{}",
            openmpt::version()
        );
        assert!(
            vgmstream::version().starts_with("1."),
            "{}",
            vgmstream::version()
        );
        assert!(
            fluidsynth::version().starts_with("2.6."),
            "{}",
            fluidsynth::version()
        );
        assert!(openmpt::extensions().iter().any(|e| e == "it"));
        assert!(vgmstream::extensions().iter().any(|e| e == "adx"));
        assert!(vgmstream::common_extensions().iter().any(|e| e == "wav"));
    }
}

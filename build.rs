use std::path::{Path, PathBuf};

fn main() {
    // Embed the icon and the version details into the Windows executable.
    // Explorer, Task Manager and the file's Properties read the name, the
    // publisher and the copyright from here; the version comes from Cargo.toml.
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Bitstream");
        res.set("FileDescription", "Bitstream");
        res.set("CompanyName", "burakov");
        res.set("LegalCopyright", "Copyright (c) 2026 Mykola Burakov");
        res.set("OriginalFilename", "bitstream.exe");
        res.set("InternalName", "bitstream");
        res.compile().expect("failed to embed Windows resources");
    }
    link_native_libraries();
}

/// The native libraries of spec 10 in `native/` (BUILD.md, "Native
/// libraries"): the folder, and the name to link on Windows and on macOS.
/// FFmpeg is linked by `rsmpeg` (.cargo/config.toml); only its files are
/// placed here.
const LIBRARIES: [(&str, Option<(&str, &str)>); 5] = [
    ("ffmpeg", None),
    ("openmpt", Some(("libopenmpt", "openmpt"))),
    ("gme", Some(("gme", "gme"))),
    ("vgmstream", Some(("libvgmstream", "vgmstream"))),
    ("fluidsynth", Some(("libfluidsynth-3", "fluidsynth"))),
];

/// The General MIDI SoundFont FluidSynth plays MIDI with (spec 16):
/// GeneralUser GS with its samples stored as Ogg Vorbis (SF3, owner's choice
/// E4-G4), kept in the repository (BUILD.md, "The MIDI sound bank").
const SOUNDFONT: &str = "assets/soundfont/GeneralUser-GS.sf3";

/// The native libraries are linked as separate DLL / dylib files (spec 10),
/// which the player's binary finds beside itself, and so is the SoundFont.
/// They are placed in target/<profile>, where `cargo run` starts the player;
/// `cargo test` runs its binaries from folders of their own with
/// target/<profile> on the library search path (cargo's "dynamic library
/// paths").
fn link_native_libraries() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let windows = target_os == "windows";
    // OUT_DIR lies under target/<profile>/build/; the binary that `cargo
    // run` starts is in target/<profile>.
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo"));
    let profile = out
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    if windows && std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        // The tracker, chip, game and MIDI libraries load on the first file
        // that needs one, not at start (BS47). Their import libraries are
        // MSVC-built, so the linker can delay them. FFmpeg's are GNU-style
        // (E1) and stay loaded at start.
        println!("cargo:rustc-link-lib=delayimp");
        for (_, link) in LIBRARIES {
            if let Some((dll, _)) = link {
                println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}.dll");
            }
        }
    }
    if target_os == "macos" {
        // Beside the binary and inside the app bundle; the packaging step
        // removes the folders of this machine added below.
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
        // `rsmpeg` links all seven FFmpeg libraries and the player calls
        // three, so those without a caller are dropped. The three go first:
        // libavdevice and libavfilter re-export functions of theirs, and the
        // linker takes a function from the first library that has it.
        for library in ["avutil", "avcodec", "avformat"] {
            println!("cargo:rustc-link-lib=dylib={library}");
        }
        println!("cargo:rustc-link-arg=-Wl,-dead_strip_dylibs");
    }
    for (name, link) in LIBRARIES {
        let base = root.join("native").join(name);
        let (folder, extension) = if windows {
            (base.join("bin"), "dll")
        } else {
            (base.join("lib"), "dylib")
        };
        println!("cargo:rerun-if-changed={}", folder.display());
        let Ok(entries) = std::fs::read_dir(&folder) else {
            panic!(
                "{name} is missing: {} doesn't exist. BUILD.md, \"Native libraries\", says how to get it",
                folder.display()
            );
        };
        if let Some((windows_name, macos_name)) = link {
            println!(
                "cargo:rustc-link-search=native={}",
                base.join("lib").display()
            );
            let library = if windows { windows_name } else { macos_name };
            println!("cargo:rustc-link-lib=dylib={library}");
        }
        if target_os == "macos" {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", folder.display());
        }
        let Some(profile) = &profile else {
            continue;
        };
        for library in entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == extension))
        {
            place(
                &library,
                &profile.join(library.file_name().expect("a file")),
            );
        }
    }
    let soundfont = root.join(SOUNDFONT);
    println!("cargo:rerun-if-changed={}", soundfont.display());
    assert!(
        soundfont.is_file(),
        "the SoundFont is missing: {} doesn't exist. It is part of the repository",
        soundfont.display()
    );
    if let Some(profile) = &profile {
        place(
            &soundfont,
            &profile.join(soundfont.file_name().expect("a file")),
        );
    }
}

/// Put `from` at `to` as a hard link, or a copy where links can't be made.
/// One already there from an earlier build stays when it is the same file:
/// a running player holds it open, and Windows can't replace it.
fn place(from: &Path, to: &Path) {
    let stamp = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .map(|meta| (meta.len(), meta.modified().ok()))
    };
    if stamp(to).is_some() && stamp(to) == stamp(from) {
        return;
    }
    let _ = std::fs::remove_file(to);
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to)
            .unwrap_or_else(|e| panic!("cannot copy {} to {}: {e}", from.display(), to.display()));
    }
}

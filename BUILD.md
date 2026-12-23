# Building Bitstream from source

Bitstream is Rust plus the native libraries that decode its formats: FFmpeg,
and libopenmpt, Game_Music_Emu, vgmstream and FluidSynth for tracker modules,
chip music, game audio and MIDI. Building it is the same on Windows and macOS:
install the Rust toolchain, a system linker and libclang, put the libraries
into `native/` (an audio-only LGPL build of FFmpeg, then the other four), get
the source, run one `cargo` command. The General MIDI SoundFont is part of the
repository. The result is an executable, `bitstream.exe` on Windows and
`bitstream` on macOS, with the libraries beside it, that opens the player
window and puts its icon in the system tray on Windows and the menu bar on
macOS, and a small console program beside it, `bitstream-do`, that controls
the running player.

Nothing needs configuring. The player keeps its data per user: `settings.json`
and, in release builds, the log `bitstream.log` (`%APPDATA%\burakov\Bitstream\data`
on Windows, `~/Library/Application Support/net.burakov.Bitstream` on macOS).
The log rotates at 1 MB and the previous file is kept as `bitstream.log.1`.

Debug builds (`cargo run`, `npm run serve`) run as a separate app,
Bitstream-Dev. It has its own data folder (`%APPDATA%\burakov\Bitstream-Dev\data`
on Windows, `~/Library/Application Support/net.burakov.Bitstream-Dev` on macOS),
its own single-instance lock and logs printed to the terminal. A debug build
can therefore run next to an installed Bitstream without touching its settings.

The first build compiles the whole dependency tree (GPUI, the FFmpeg bindings
and the rest), so it is slow. Later builds only recompile what changed. Debug builds
optimize the dependencies (`[profile.dev.package."*"]` in `Cargo.toml`):
unoptimized, the resampler can't keep up with a 96 kHz FLAC and playback
stutters.

---

## Get the source (both platforms)

The repository is a Cargo workspace of three packages: the player (`src/`),
`crates/outside`, the channel through which other programs reach a running
app, which knows nothing about music, and `crates/commands`, what Bitstream
can be told, with `bitstream-do`. Every `cargo` command below works on all
three.

Clone the repository:

```bash
git clone https://github.com/Nickbur/bitstream.git
cd bitstream
```

Or download the source archive, unzip it, and `cd` into the folder that
contains `Cargo.toml`.

---

## FFmpeg (both platforms)

Bitstream decodes every format and internet radio with FFmpeg 8 (spec 10).
FFmpeg is not in the repository and not compiled by `cargo`: it sits in
`native/` (gitignored) in two folders.

- `native/ffmpeg`, the FFmpeg Bitstream ships and links to: FFmpeg 8.1.4 from
    ffmpeg.org, checked by its SHA-256, built as LGPL 2.1 shared libraries with
    only what an audio player runs (every audio decoder, every demuxer and
    parser, the protocols of internet radio) and no external library.
    `scripts/ffmpeg-audio.sh` lists the configuration, which refuses GPL,
    "version 3" and nonfree parts. It holds `include/` (the headers `rsmpeg`'s
    bindings are generated from), `lib/` (the import libraries on Windows,
    the `.dylib` files on macOS), `bin/` (the DLLs on Windows) and
    `LICENSE.txt`. The player loads `avcodec`, `avformat`, `avutil` and
    `swresample`, about 8 MB; the bindings link the other three libraries,
    which are built nearly empty and never ship.
- `native/ffmpeg-tools`, the general-purpose FFmpeg the tests make their
    audio files with (MP3, Vorbis and Opus encoders, video for the "sound of
    a video file" tests). It is a test tool and never ships.

`.cargo/config.toml` points the bindings at `native/ffmpeg`. `build.rs` puts
its DLLs next to the binary in `target/<profile>`, where `cargo run` and
`cargo test` find them, and stops with "ffmpeg is missing" when the folder is
empty. A test fails the build when the libraries next to the binary don't say
"LGPL". Never use a "gpl" or "nonfree" build in `native/ffmpeg`, nor
Homebrew's `ffmpeg`, which has GPL parts.

The bindings are generated with bindgen, which needs libclang: LLVM 20 or 21.
LLVM 22 and newer changed how Clang describes C types, and the bindgen version
`rsmpeg` 0.18 uses turns FFmpeg's main structs into empty ones (errors like
"no field `pb` on type `AVFormatContext`" while compiling `rsmpeg`).

### Windows

Install LLVM 20 (bindgen finds `C:\Program Files\LLVM\bin\libclang.dll` on
its own):

```powershell
winget install --id LLVM.LLVM -e --version 20.1.8
```

The shipped FFmpeg is cross-compiled with MinGW-w64 on Linux, which Docker
Desktop runs: from the project folder, in a terminal that has Docker,

```powershell
docker run --rm -v "${PWD}:/src" -w /src ubuntu:24.04 sh -c "apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev gcc-mingw-w64-x86-64-win32 nasm make pkgconf curl ca-certificates xz-utils && sh scripts/build-ffmpeg-windows.sh"
```

It downloads the build tools into the container (about 60 MB, gone when the
container ends) and the FFmpeg source (12 MB), and takes a few minutes. The
DLLs need nothing beside Windows' own DLLs. The CI builds the same way on a
Linux runner (`.github/workflows/ffmpeg-windows.yml`).

`native/ffmpeg-tools` comes with the other native libraries (below): BtbN's
LGPL shared build of FFmpeg 8.1, checked against the checksums its release
publishes.

### macOS

Homebrew's `ffmpeg` has GPL parts, so both folders are built from FFmpeg's
source by a script:

```bash
brew install llvm@21 pkg-config nasm lame opus libvorbis
sh scripts/build-ffmpeg-macos.sh
```

The shipped libraries name themselves `@rpath/...`, and `build.rs` adds the
binary's own folder, the app bundle's `Contents/Frameworks` and
`native/ffmpeg/lib` to the search path; packaging removes the last one
(`scripts/stage-native.mjs`). The tests' `ffmpeg` is a static program with
Homebrew's LAME, Opus and Vorbis encoders. If bindgen picks up an older
libclang, point it at Homebrew's with
`export LIBCLANG_PATH="$(brew --prefix llvm@21)/lib"`.

---

## Native libraries (both platforms)

The formats FFmpeg doesn't play have a library each (spec 10), linked
dynamically and kept unmodified in its own folder of `native/` (gitignored),
like FFmpeg. `build.rs` links them and puts their DLLs (dylibs on macOS) and
the SoundFont next to the binary in `target/<profile>`; it stops with
"<library> is missing" when a folder is empty.

| Folder | Library | Plays | Licence |
| --- | --- | --- | --- |
| `native/openmpt` | libopenmpt 0.8.10 | tracker modules | BSD-3-Clause; its mpg123 DLL LGPL-2.1 |
| `native/gme` | Game_Music_Emu 0.6.6 | chip and console music | LGPL-2.1+ |
| `native/vgmstream` | vgmstream r2168 | game audio | ISC; its FFmpeg (audio only) and mpg123 DLLs LGPL-2.1 |
| `native/fluidsynth` | FluidSynth 2.6.4 | MIDI | LGPL-2.1+, with libsndfile LGPL-2.1+ |

Game_Music_Emu is built with its Nuked YM2612 core: its MAME core is GPL and
must never be chosen. vgmstream and Game_Music_Emu have no Windows downloads,
so both are built from their source with CMake. Each folder keeps the
library's licence texts for the notices of the installer.

### Windows

Install CMake (Visual Studio's C++ build tools are already there for Rust's
linker), then run the script from the project folder:

```powershell
winget install --id Kitware.CMake -e
powershell -ExecutionPolicy Bypass -File scripts\get-native-windows.ps1
```

It downloads libopenmpt's Visual Studio package, the source of Game_Music_Emu
and vgmstream, FluidSynth's build without glib, FLAC's licence text (libFLAC
is inside FluidSynth's `sndfile.dll`) and the tests' FFmpeg, checks each
against its SHA-256, builds the two from source and fills the five folders.
vgmstream's FFmpeg DLLs are named `*-vgmstream-*`, so they sit next to
Bitstream's own FFmpeg without clashing.

### macOS

A script builds Game_Music_Emu, vgmstream and FluidSynth from source and takes
libopenmpt from Homebrew. Homebrew's `fluid-synth`
links readline, which is GPL, and its `game-music-emu` doesn't say which
YM2612 core it has, so neither is used. vgmstream builds on the FFmpeg in
`native/ffmpeg`, so that comes first:

```bash
brew install cmake pkg-config libopenmpt mpg123 libvorbis speex libsndfile
sh scripts/build-ffmpeg-macos.sh
sh scripts/build-native-macos.sh
```

The libraries name themselves `@rpath/...`, as FFmpeg's do. libopenmpt from
Homebrew still points at Homebrew's mpg123 and Vorbis, and FluidSynth at
Homebrew's libsndfile: packaging copies every library outside the system into
the app bundle and renames it (`scripts/stage-native.mjs`).

---

## The MIDI sound bank

FluidSynth plays MIDI with the GeneralUser GS 2.0.3 General MIDI SoundFont
(spec 16), shipped as `assets/soundfont/GeneralUser-GS.sf3` with its licence
beside it. It is the author's SF2 (SHA-256
`9575028c7a1f589f5770fccc8cff2734566af40cd26ed836944e9a5152688cfe`, from
`https://raw.githubusercontent.com/mrbumpy409/GeneralUser-GS/97049183643d5fc5a9322a69c5b09efb667c6c3a/GeneralUser-GS.sf2`)
with its samples stored as Ogg Vorbis (SF3), 9 MB instead of 32 (owner's
choice E4-G4; the licence allows changing the bank). It was converted with
Polyphone 2.7.3's portable build at its default quality:

```powershell
polyphone.exe --convert sf3 GeneralUser-GS.sf2 -d <folder> -o GeneralUser-GS --quality medium
```

The result, SHA-256
`6b98bddd0578a240332bc44b89acfaca73cc56c52e02f659c169d6745fceabe6`, is part of
the repository; redo it only for a new version of the bank. FluidSynth reads
SF3 through its libsndfile, which carries Ogg Vorbis; a test plays a note
from the bank.

---

## Development commands (optional)

`package.json` lists the everyday commands. It is only a command list; the
project itself is pure Rust, and plain `cargo` commands build it without
Node.js. The npm commands need Node.js 24.16 or newer (`engines` in
`package.json`, enforced by `.npmrc`) and a one-time `npm install`, which
installs Prettier, Vitest and Husky:

```bash
npm install              # once per clone; also activates the Git hooks
npm run serve            # build and run the app (cargo run)
npm run fix              # Prettier, cargo fmt, cargo clippy --fix
npm run build            # the full check, listed below
npm run re-install-deps  # clean rebuild (cargo clean && cargo build)
npm run license-check    # regenerate THIRD-PARTY-NOTICES (cargo-about)
```

`NATIVE-NOTICES`, the notices of the native libraries and the sound bank, is
regenerated with `node scripts/native-notices.mjs` after a native library
changes, with `native/` filled the Windows way.

`npm run build` runs these steps in order and stops at the first failure:

1. `prettier --check .`
2. `node scripts/unslop-check.mjs`, the copy check
3. `cargo fmt --all --check`
4. `cargo clippy --all-targets -- -D warnings`
5. `cargo deny check licenses bans sources`, the dependency policy in `deny.toml`
6. `vitest run`, the tests of the build scripts, 80% of their lines,
    branches and functions in all and in every file
7. `cargo llvm-cov clean --workspace`, then `cargo llvm-cov --workspace
    --release --no-report`: every Rust test, measured
8. `cargo llvm-cov report --workspace ... --output-path target/llvm-cov-summary.json` and
    `node scripts/coverage-check.mjs target/llvm-cov-summary.json`: the
    coverage gate of spec 14, 80% of the lines and regions of all the code
    and 90% in each logic group (the decoding pipeline, the playlist and CUE,
    the equalizer, the spectrum bands, the commands from outside; `GROUPS` in
    the script)
9. `cargo build --release`

Steps 5, 7 and 8 and `license-check` need cargo tools, installed once:

```bash
cargo install cargo-deny --locked
cargo install cargo-llvm-cov --locked
rustup component add llvm-tools-preview
cargo install cargo-about --locked --features cli
```

The clean in step 7 drops the test binaries of earlier runs, which
`cargo llvm-cov` would count twice. Nothing is left out of the count: the
window's drawing code has window tests of its own (`src/ui/window_tests.rs`,
owner's choice E4-G1), which open the player and Settings windows on GPUI's
test platform, off screen, and press their keys and buttons.

`deny.toml` allows only permissive licences (plus MPL-2.0 for crates used
unmodified): a dependency under any other licence fails the build. After a
dependency change, run `npm run license-check` and commit the new
`THIRD-PARTY-NOTICES`: it holds the licence texts of every crate compiled
into Bitstream and ships in every package. `about.toml` must accept the same
licences as `deny.toml`.

The copy check fails the build on characters people don't type on a keyboard
(em dashes, curly quotes, emoji) in the source, `README.md`, `BUILD.md` and
`Cargo.toml`, and on marker words in the text users read. Fix the lines it
reports.

The Git hooks in `.husky/` reject accidental files, run `rustfmt` and Prettier
on staged files, and enforce Conventional Commit messages. `npm install`
activates them, because the `prepare` script runs Husky.

### Prepared states (debug builds only)

A debug build opens a state that is hard to reach by hand, for reviewing the
interface:

```bash
cargo run -- --scenario long
```

The scenarios are `empty`, `playing`, `broken`, `missing`, `unsupported`,
`stream`, `stream-down`, `long`, `long-info`, `card`, `card-long`,
`card-bare`, `settings`, `cue`, `hundred-hours`, `reading`, `no-audio`,
`bad-playlist` and `save-failed`; an unknown name prints the list. `stream`
plays a radio station the player serves itself on 127.0.0.1 (generated music
with two titles in turn); in the others the station's address is a port
nothing listens on, which `stream-down` plays. Nothing goes online. A scenario
runs on its own data
in the temp folder (`bitstream-scenario`), with generated music and made-up
tags. It never touches the Bitstream-Dev data, takes no single-instance lock,
registers no global hotkeys or media keys, and its Settings switches leave the
login item and the Explorer menu alone. The first run of a scenario writes its
music, about 170 MB for all of them, and later runs reuse it. Release builds
don't have the switch.

---

## Windows

### 1. Install the C++ build tools (the linker)

Rust on Windows uses the MSVC toolchain, which needs Microsoft's linker and the
Windows SDK. Install the Visual Studio 2022 Build Tools with the "Desktop
development with C++" workload. Download them from
<https://visualstudio.microsoft.com/downloads/> (under "Tools for Visual
Studio", "Build Tools for Visual Studio 2022"), or install from a terminal:

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e
```

In the installer, tick "Desktop development with C++" and install. That
provides `link.exe`, the MSVC compiler and the Windows SDK. If Visual Studio
2022 with the C++ workload is already installed, skip this step.

### 2. Install Rust

Run rustup (`rustup-init.exe`) from <https://rustup.rs>, or:

```powershell
winget install --id Rustlang.Rustup -e
```

Accept the defaults (the `stable-msvc` toolchain). Bitstream uses the Rust 2024
edition and the GPUI Kit 0.13 UI stack, so it needs Rust 1.100 or newer.
rustup installs the latest stable, which is enough.

Close and reopen your terminal, then check the install:

```powershell
rustc --version
cargo --version
```

### 3. Build

From the project folder (the one with `Cargo.toml`), build the optimized
release version:

```powershell
cargo build --release
```

To build and run in one step while trying it out:

```powershell
cargo run --release
```

### 4. Run it

The compiled binary is at:

```
target\release\bitstream.exe
```

Double-click it in File Explorer, or run it from the terminal:

```powershell
.\target\release\bitstream.exe
```

The player window opens and the Bitstream icon (five amber bars) appears in the
system tray, bottom right near the clock. Windows 11 puts new tray icons
behind the ^ arrow: drag the icon onto the taskbar once to keep it in sight.
Closing the window hides Bitstream to the tray and the music keeps playing;
you quit it from the tray menu or the window menu. Starting it again while it
runs brings the window back.

### Windows notes

- An unsigned app may get "Windows protected your PC" from SmartScreen: click
    "More info", then "Run anyway". To avoid the warning on machines you
    distribute to, sign the binary with a code-signing certificate.
- `cargo build` without `--release` compiles faster, produces
    `target\debug\bitstream.exe` and prints logs to the console, which helps
    when something misbehaves. It runs as Bitstream-Dev (see above). A release
    build has no console; its log is
    `%APPDATA%\burakov\Bitstream\data\bitstream.log`.

---

## macOS

The same steps, with Apple's toolchain instead of MSVC.

### 1. Install the Xcode Command Line Tools (the linker)

They provide `clang` and the system linker Rust needs:

```bash
xcode-select --install
```

Click through the prompt. The full Xcode app is not needed.

### 2. Install Rust

Install rustup from <https://rustup.rs>:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Choose the default installation, then load it into the current shell and check
the install:

```bash
source "$HOME/.cargo/env"
rustc --version
cargo --version
```

As on Windows, Rust 1.100 or newer is required (2024 edition, GPUI Kit
stack). The latest stable works.

### 3. Build

From the project folder:

```bash
cargo build --release
```

Or build and run at once:

```bash
cargo run --release
```

### 4. Run it

The compiled binary is at:

```
target/release/bitstream
```

Run it from the terminal:

```bash
./target/release/bitstream
```

The window opens and the Bitstream icon appears in the menu bar at the top
right. Closing the window hides Bitstream and the music keeps playing; you quit
it from the menu bar icon, the window menu or with Cmd+Q. Running the binary
again, or clicking its Dock icon, while it runs brings the window back.

### macOS notes

- A binary you build and run locally from the terminal is not quarantined, so
    Gatekeeper does not block it. Quarantine applies to apps downloaded from the
    internet, which show "cannot be opened because the developer cannot be
    verified". Clear that with right-click, then "Open", or with
    `xattr -dr com.apple.quarantine <path>`. To ship to other Macs without
    friction, sign and notarize the app.
- A release build writes its log to
    `~/Library/Application Support/net.burakov.Bitstream/bitstream.log`.
- `cargo build` produces a Unix executable, not a double-clickable `.app`
    bundle. That is enough to run Bitstream. For a `.app` or `.dmg`, see
    "Packages and releases" below.

---

## Run the tests (optional)

To check the build:

```bash
cargo test
```

All tests should pass. They need `native/ffmpeg-tools` with its `ffmpeg`
program: the decoding tests make their audio files with it at the start of the run
(MP3, AAC, FLAC, ALAC, Vorbis, Opus, WMA, WavPack, TTA, WAV, AIFF, AC3, E-AC3,
DTS, TrueHD, MP2 and two video files; DSD files are written byte by byte), so
the repository holds no audio. The tracker, chip, game audio and MIDI tests
write their files byte by byte too (`src/audio/tunes.rs`: a module with two
songs, NSF and NSFE files with a little 6502 code, a VGM file, a TXTH header
over raw PCM, a MIDI file and a SoundFont with one sine), and one MIDI test
plays a note with the GeneralUser GS sound bank. The internet radio tests talk
to a station the tests serve on 127.0.0.1. A few tests play short test tones
at zero volume through the default output device; on a machine without one
they check the rest and skip the sound. The window tests open the player and
Settings windows on GPUI's test platform, where nothing shows on the screen,
and the file type tests write their registry keys under a key of their own
(`HKEY_CURRENT_USER\Software\Bitstream-test-<process>-<name>`), deleted at the
end.

## Packages and releases

`cargo build --release` gives you a runnable binary, which is enough to use
Bitstream yourself. The installers people download are made with
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager) 0.11.8,
configured in `[package.metadata.packager]` of `Cargo.toml`:

```bash
cargo install cargo-packager --version 0.11.8 --locked
cargo build --release
node scripts/stage-native.mjs                 # Windows
cargo packager --release --formats nsis
```

```bash
cargo build --release --target aarch64-apple-darwin
node scripts/stage-native.mjs target/aarch64-apple-darwin/release   # macOS
cargo packager --config target/package/macos-packager.json --release --target aarch64-apple-darwin --formats app,dmg
```

The packages land in `target/packages`. Build first: packaging only wraps the
binary that is already there, so it never replaces one that was signed.

`scripts/stage-native.mjs` picks the native libraries a package ships: what
the binary loads, and what those load in turn, read from the binary itself
(the PE import tables on Windows, `otool` on macOS). It refuses a library that
`NATIVE-NOTICES` doesn't name. Every package, and the portable ZIP, carries
next to the binary: those libraries, the sound bank `GeneralUser-GS.sf3`,
`THIRD-PARTY-NOTICES` (the Rust crates) and `NATIVE-NOTICES` (the native
libraries, each with its version, licence, files and where its exact source
is, then every licence text). About, Third-party licences opens both.

- **Windows:** a per-user installer, made from `packaging/windows/installer.nsi`
    (cargo-packager's template with Bitstream's changes, each marked
    `Bitstream:`), about 20 MB. It installs into
    `%LOCALAPPDATA%\Programs\Bitstream` without administrator rights, asks a
    running Bitstream to quit with `bitstream --quit`, waits for its process to
    end before it replaces files, and runs `bitstream --register-file-types`, which registers the formats of
    spec 10 and the playlist files for this user: a ProgID per type
    (`Bitstream.FLAC`) in Open with, and a Default apps page (`Software\Clients\Media\Bitstream\Capabilities`,
    named in `RegisteredApplications`) that Make default player opens. It never
    takes a type's default: only the user picks that. The same run moves an
    Explorer menu the user turned on to the copy just installed. Then
    `bitstream --register-skill` puts the guide for AI agents (spec 8.1) into
    `~/.agents/skills/bitstream` and, if `~/.claude` exists,
    `~/.claude/skills/bitstream`, unless the user switched it off in Settings.
    Before it replaces or deletes files, the installer ends a running
    `bitstream-do.exe` (an AI chat keeps `bitstream-do mcp` open).
    The uninstaller removes the files, the file types, the Explorer menu, the
    guide (`--remove-skill`) and the launch-at-login entry; an old version
    uninstalled by an update keeps the file types, the menu, the guide and the
    login entry. The DLLs the stage picked include
    Microsoft's C++ runtime (`msvcp140.dll`, `vcruntime140.dll`,
    `vcruntime140_1.dll`, owner's choice E4-G3), from Visual Studio's
    redistributable folder, so Bitstream starts on a Windows that has none. A
    new cargo-packager version means comparing its template with this one.
- **macOS:** `Bitstream.app` and a `.dmg`, signed with a Developer ID
    Application certificate and notarized (not built yet). The stage copies the
    dylibs into `target/package/macos`, renames each `@rpath/<file>`, removes
    the build machine's folders from the binary's search path and writes
    `target/package/macos-packager.json`: `Cargo.toml`'s settings with those
    dylibs as `frameworks`, which cargo-packager copies into
    `Contents/Frameworks` and signs. `bitstream-do` goes into `Contents/MacOS`
    beside the player and is signed with it. The sound bank and the notices go to
    `Contents/Resources`, the document types of `file-associations` into
    `Info.plist`. Packaging for macOS needs the certificate,
    `APPLE_CERTIFICATE` and `APPLE_CERTIFICATE_PASSWORD`, plus an App Store
    Connect API key for notarization (`APPLE_API_KEY`, `APPLE_API_ISSUER`,
    `APPLE_API_KEY_PATH`). cargo-packager notarizes the app but only signs the
    `.dmg`, and Gatekeeper rejects a signed disk image that isn't notarized, so
    notarize and staple the `.dmg` afterwards:
    `xcrun notarytool submit <dmg> --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER" --wait`,
    then `xcrun stapler staple <dmg>`. The release workflow does both.

### Releases

Releases are built by GitHub Actions, not on a developer machine:

1. Set the version in `Cargo.toml` (`[workspace.package]`, shared by the player and its two crates) and
    `package.json`, commit, and push a tag
    `vX.Y.Z` with the same number.
2. `release.yml` builds the Windows installer and a portable ZIP, a signed and
    notarized disk image for Apple Silicon and one for Intel, and update
    archives signed with Bitstream's update key. `scripts/release.mjs` adds
    `latest.json` for the in-app updater and `SHA256SUMS.txt`. Everything goes
    into a draft GitHub release.
3. Publishing the draft runs `packages.yml`, which puts the version into the
    Scoop bucket, the Homebrew tap and winget. Scoop and Homebrew put
    `bitstream-do` on the PATH and run `--remove-skill` before an uninstall
    (Scoop first quits the player and ends a running `bitstream-do`); the
    cask says `auto_updates`, since the app updates itself.

Windows signing goes through [SignPath](https://signpath.org) (free for open
source): every signing request waits for an approval in SignPath. Without its
token the Windows installer is released unsigned. The secrets live in the
repository's `release` environment.

`ci.yml` runs `npm run build` on Windows and macOS for every push and pull
request. Both it and `release.yml` take the shipped Windows FFmpeg from
`ffmpeg-windows.yml`, which builds it on a Linux runner and keeps it until its
scripts change; the other native libraries come from the scripts above,
cached the same way.

---

## Troubleshooting

- On Windows, `error: linker 'link.exe' not found` means the C++ build tools
    are missing, or the C++ workload was not selected. Redo the Windows section,
    step 1, and make sure "Desktop development with C++" is ticked.
- On Windows, linker errors from Git Bash or MSYS usually come from Git Bash's
    own `/usr/bin/link.exe`, which can shadow MSVC's linker. Build from
    PowerShell or the Developer Command Prompt instead.
- On macOS, `xcrun: error: invalid active developer path` means the Command
    Line Tools are not installed. Run `xcode-select --install`.
- A first build that looks stuck is not. Compiling the GUI stack from scratch is
    slow, and later builds are incremental.
- "ffmpeg is missing: ... doesn't exist" from `build.rs`: build FFmpeg into
    `native/ffmpeg` as the FFmpeg section says. "openmpt is missing", "gme is
    missing" and the like: run the script of the "Native libraries" section.
    "cannot run ...native/ffmpeg-tools/bin/ffmpeg" in a test: the same script
    brings the tests' FFmpeg.
- "no field `pb` on type `AVFormatContext`" and similar errors in `rsmpeg`:
    bindgen used libclang from LLVM 22 or newer. Install LLVM 20 or 21, then
    `cargo clean -p rusty_ffmpeg` and build again.
- On Windows, a binary started outside `cargo` that exits at once with
    `0xc0000135` (STATUS_DLL_NOT_FOUND) can't find the FFmpeg DLLs or the
    other native libraries: they must sit next to it, as in `target\release`.

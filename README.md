<p align="center">
  <img src="assets/icon.png" width="88" height="88" alt="Bitstream">
</p>

<h1 align="center">Bitstream</h1>

<p align="center">
  A desktop audio player for Windows and macOS: one compact window that plays 168 types of audio file.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS-17181B?style=flat-square" alt="Windows and macOS">
  <img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-F2A93B?style=flat-square" alt="MIT or Apache-2.0">
</p>

<p align="center">
  <img src="docs/screenshots/player.png" width="452" alt="Bitstream: the display with the spectrum, the time, the cover and the scrolling title above the playlist">
</p>

Bitstream follows the one-window players of the 2000s: a display with a spectrum analyzer, an equalizer and a playlist. It
reads 168 file extensions, from MP3 and FLAC to DSD, surround formats, tracker modules, console chip music, game
soundtracks and MIDI. There is no account and no telemetry: the player goes online only to stream internet radio, to
look a track up when you press Find info, and to check for updates if you turn that on.

I loved Winamp in the 2000s. Bitstream is the ideal player I wanted for myself, built from that experience and those
memories.

## What it does

- Plays 168 file extensions through five decoders: FFmpeg for common and hi-res formats, libopenmpt for tracker
  modules, Game_Music_Emu for console chip music, vgmstream for game audio and FluidSynth for MIDI. Internet radio
  plays too, with the current song taken from the stream.
- Gapless playback, exact to the sample, also between the tracks of an album kept as one file with a `.cue` sheet.
- Bit-perfect output on Windows through WASAPI exclusive mode, at each track's own sample rate.
- A 10-band equalizer that sounds the way its curve looks: the bands are solved together, so each slider's value is
  what you hear at its frequency. A limiter keeps raised bands from clipping.
- ReplayGain by track or by album. A 5.1 or 7.1 file plays on every speaker of a surround setup.
- Big playlists open at once: rows appear immediately and tags are read in the background, the rows on screen first.
- A tag editor for one track or many, covers included. Find info recognizes a track by its sound through AcoustID,
  even with no tags at all, and looks it up in MusicBrainz. You pick the match, and nothing is written until you save.
- The tray icon shows a live spectrum of what plays, and a card with the cover appears when the track changes.
- Global hotkeys you set yourself, the media keys, the Windows media flyout and Now Playing on macOS, and "Play in
  Bitstream" in Explorer's context menu.
- Light on the system: only the display redraws, at up to 60 frames a second, and the decoders for rare formats load
  the first time you play such a file.

<p align="center">
  <img src="docs/screenshots/readme-file-info.png" width="600" alt="File info: the track's tags and cover, and the matches Find info found, marked by sound or by name">
</p>

<p align="center">
  <img src="docs/screenshots/readme-card.png" width="452" alt="The track-change card above the tray: the cover, the place in the playlist, the length, the title, the artist and the album">
</p>

## How it compares

| | Source code | Windows and macOS | Tracker modules and MIDI with no add-ons |
| --- | --- | --- | --- |
| **Bitstream** | Open, MIT or Apache-2.0 | Yes | Yes, plus console chip music and game audio |
| [foobar2000](https://www.foobar2000.org/) | Closed, freeware | Yes | Through add-on components |
| [AIMP](https://www.aimp.ru/) | Closed, freeware | Windows only | Yes |
| [VLC](https://www.videolan.org/vlc/) | Open | Yes | Tracker modules yes; MIDI needs a SoundFont you supply |
| [Winamp 5.9](https://winamp.com/) | Closed, freeware | Windows only | Yes |

From each player's official site, December 2026.

## Formats

| Formats | Decoder |
| --- | --- |
| MP3, AAC and M4A, FLAC, ALAC, Vorbis, Opus, WMA (Pro and Lossless too), APE, WavPack, Musepack, TTA, WAV, AIFF, DSD (DSF and DFF), AC3, E-AC3, DTS and DTS-HD MA, TrueHD, the audio of video files, internet radio | FFmpeg, an audio-only build without GPL and nonfree parts |
| MOD, XM, S3M, IT, MPTM, MO3 and the other tracker formats | libopenmpt |
| NSF, NSFE, SPC, SP2, GBS, VGM, VGZ, GYM, HES, KSS, AY, SAP | Game_Music_Emu |
| ADX, HCA, BRSTM, BCSTM, BFSTM, FSB, Wwise, XWB, AWB and the other game audio formats vgmstream reads | vgmstream |
| MID, MIDI, KAR, RMI | FluidSynth with the GeneralUser GS SoundFont |

A file that holds several songs, such as a game's soundtrack, a tracker module with subsongs or a bank of game sounds, gets one playlist row per song, titled from the file when it names them. Game music loops forever, so Bitstream plays the loop twice and fades out over 10 seconds; a song whose file gives no length plays for 2:30 before the fade.

Not supported: SID files, audio CDs and files with DRM.

The installer registers Bitstream for these formats and for playlists: it shows up in Open with for each of them, and never takes a format from the player you use now. Windows doesn't let an app make itself the default, so Settings has **Make default player**, which opens Bitstream's own page of Default apps in Windows Settings (the list of defaults on Windows 10); on a Mac, pick Bitstream in Finder with Open With, then Change All. Double-clicking a file adds it to the end of the playlist and plays it, so a stray click never wipes your list. On Windows, Explorer's context menu gets "Play in Bitstream" and "Add to Bitstream" (under "Show more options" on Windows 11). `bitstream file.mp3` on the command line does the same as a double click.

## Your data

- The playlist, the equalizer with your presets, and the settings live in your user data folder: `%APPDATA%\burakov\Bitstream\data` on Windows, `~/Library/Application Support/net.burakov.Bitstream` on macOS.
- Bitstream has no account, no telemetry and no crash reports. It goes online for the internet radio stations you add, to check for a new version at launch if you switch that on in Settings, and for Find info, only when you click it. Updates install only when you agree, and every download is checked against Bitstream's signing key first.
- Find info (in File info, Alt+3) looks a track up online. It listens to the first two minutes of the file on your computer and sends AcoustID only the resulting fingerprint, a short signature of the sound, and the track's length. It asks MusicBrainz for the recordings AcoustID names, and searches it by the artist and title from the tags, or from the file name when there are none. No file, path or tag value goes to AcoustID. What comes back is listed as candidates, marked by sound or by name, and nothing is written to a file until you save.
- A release build writes its log, `bitstream.log`, to the same folder and rotates it at 1 MB. Settings, About opens the folder.

## Install

Each release on the [Releases page](https://github.com/Nickbur/bitstream/releases) has:

- `Bitstream-win-x64.exe`, an installer of about 20 MB that puts Bitstream in `%LOCALAPPDATA%\Programs\Bitstream` for your account, with no administrator rights, and registers its file types; its uninstaller takes everything away again, Settings and the playlist too if you tick that;
- `Bitstream-win-x64-portable.zip`, the same files without an installer: unpack the folder anywhere and run `bitstream.exe`; it registers nothing;
- `Bitstream-mac-arm64.dmg` for Apple Silicon and `Bitstream-mac-x64.dmg` for Intel Macs, signed and notarized;
- `SHA256SUMS.txt` with the checksum of every file.

Package managers get each release too:

```bash
winget install burakov.Bitstream
scoop bucket add burakov https://github.com/Nickbur/scoop-bucket && scoop install bitstream
brew install --cask nickbur/tap/bitstream
```

Windows may show "Windows protected your PC" the first time you run the installer of a release that isn't signed: click "More info", then "Run anyway". The checksums in `SHA256SUMS.txt` tell you the file is the one published here.

To build it yourself, follow [BUILD.md](BUILD.md). It needs Rust 1.100 or newer, LLVM 20 or 21 for the FFmpeg bindings, and the native libraries in `native/`: an audio-only LGPL build of FFmpeg 8 (made by a script, in Docker on Windows) and the tracker, chip, game and MIDI libraries (a script fetches or builds them):

```bash
git clone https://github.com/Nickbur/bitstream.git
cd bitstream
cargo build --release
```

Linux is not supported. Bitstream has one dark theme and speaks English; it has no skins and no media library, because the playlist and your folders are the library.

## Development

Bitstream is a native Rust application: [GPUI Kit](https://crates.io/crates/gpui-kit) 0.13 for the interface, FFmpeg through `rsmpeg` and the libraries of the table above for decoding, `tray-icon` for the icon in the tray and menu bar, `global-hotkey` for Shift+Alt+B, N and P, `souvlaki` for the media keys and the system media panel, `auto-launch` for the login item. The decoders are native libraries, used unmodified, linked dynamically and shipped as separate files next to the binary with their licence texts; Bitstream's own code contains no GPL code.

Issues and pull requests are welcome. Before you send a change, run:

```bash
npm install
npm run build
```

`npm run build` checks formatting (Prettier, rustfmt), runs the copy check in `scripts/unslop-check.mjs`, Clippy with warnings as errors, the dependency licence policy (`cargo deny`), the script tests and the Rust tests with the coverage gate (`cargo llvm-cov`: 80% of all the code, 90% of the decoding, playlist, equalizer and spectrum code; the window's code is covered by tests that open it off screen), then builds a release binary. A debug build (`cargo run`) runs as a separate app, Bitstream-Dev, with its own data folder, so it never touches an installed Bitstream. [BUILD.md](BUILD.md) has the toolchain and packaging notes.

## License

Bitstream is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

Every package carries two notice files next to the program, and Settings, About, Third-party licences opens them:

- [`THIRD-PARTY-NOTICES`](THIRD-PARTY-NOTICES): the Rust crates compiled into Bitstream, all under permissive licences (MPL-2.0 for crates used unmodified);
- [`NATIVE-NOTICES`](NATIVE-NOTICES): the native libraries that decode the formats and ship as separate files (FFmpeg, libopenmpt, Game_Music_Emu, vgmstream, FluidSynth and the libraries they bring), the GeneralUser GS sound bank and Microsoft's C++ runtime on Windows. For each: its version, licence, files and where its exact source is, then every licence text.

FFmpeg, Game_Music_Emu, FluidSynth, libsndfile and mpg123 are under the LGPL. They are used unmodified and loaded dynamically from their own files, so you can replace any of them with your own build of the same version: put it in place of the shipped file (in `Contents/Frameworks` of the macOS app). The scripts that build Bitstream's copies are in `scripts/`. GeneralUser GS 2.0.3 by S. Christian Collins ships with its samples stored as Ogg Vorbis, which its licence allows.

<p align="center">
  <sub>Made by <a href="https://burakov.net">burakov</a> / <a href="https://github.com/Nickbur/bitstream/issues">Issues</a></sub>
</p>

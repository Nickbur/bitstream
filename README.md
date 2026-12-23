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
soundtracks and MIDI. It is free and open source, and it has no account.

## Why I made it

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
- A tag editor for one track or many, covers included. Find info recognizes a track by its sound through AcoustID, even
  with no tags at all, and looks it up in MusicBrainz. You pick the match, its cover comes from the Cover Art Archive,
  and nothing is written until you save.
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

A file that holds several songs, such as a game's soundtrack, a tracker module with subsongs or a bank of game sounds, gets
one playlist row per song, titled from the file when it names them. Game music loops forever, so Bitstream plays the loop
twice and fades out over 10 seconds; a song whose file gives no length plays for 2:30 before the fade.

The installer registers Bitstream for these formats and for playlists: it shows up in Open with for each of them, and never
takes a format from the player you use now. Windows doesn't let an app make itself the default, so Settings has Make
default player, which opens Bitstream's own page of Default apps in Windows Settings (the list of defaults on Windows 10);
on a Mac, pick Bitstream in Finder with Open With, then Change All. Double-clicking a file adds it to the end of the
playlist and plays it, so a stray click never wipes your list. On Windows, Explorer's context menu gets "Play in Bitstream"
and "Add to Bitstream" (under "Show more options" on Windows 11). `bitstream file.mp3` on the command line does the same as
a double click.

## Control from other programs and AI agents

`bitstream-do`, a small console program next to the player, gives the player commands from a terminal, a script or an
AI agent, and answers each with one line of JSON. It is in `%LOCALAPPDATA%\Programs\Bitstream` after the Windows
installer and in `Bitstream.app/Contents/MacOS` on a Mac; Scoop and Homebrew put it on the PATH. Everything the window
can do has a command:

```bash
bitstream-do state                                   # what plays, and how the player is set
bitstream-do next
bitstream-do volume 35
bitstream-do list --genre jazz --order last-played --count 20
bitstream-do add "D:/Music/Gloria" --play
bitstream-do set-tags 12 --year 2003 --genre Rock
bitstream-do preset load Rock
bitstream-do help                                    # every command, its options and examples
```

A player that isn't running starts hidden in the tray. The window stays where it is unless a command says `show`, or
carries `--show`; with `--slow` each change happens before your eyes, the sliders moving to their values. Long work, like
adding a big folder or looking tracks up online, can run with `--no-wait`, and `bitstream-do job <number>` tells how it
went.

AI agents find Bitstream on their own: the installer puts a short guide into the folder that Codex, Gemini CLI and other
agents read (`~/.agents/skills/bitstream`) and into Claude Code's (`~/.claude/skills/bitstream`). Ask such an agent for
"something calm I haven't heard in a while" and it picks from your playlist. Chats without a terminal, such as Claude
Desktop, connect to the same commands over MCP: add a server that runs `bitstream-do mcp`. Settings, General, "Tell AI
agents about Bitstream" takes the guide away again.

The player keeps how many times each track played and when it last did, on this computer only, so "not heard in a while"
has an answer. The count begins when this version is installed.

An agent that controls Bitstream can do everything you can, delete files included: they go to the Recycle Bin (the Trash
on a Mac). A cloud AI receives what it asks the player for, such as track names, paths and what you play.

## What it doesn't do

SID files, audio CDs and files with DRM are not supported. There are no skins and no media library, because the playlist
and your folders are the library. Bitstream has one dark theme and speaks English. Linux is not supported.

## Your data

- Bitstream has no account, no telemetry and no crash reports. It goes online for the internet radio stations you add, for
  Find info, only when you click it, and to ask GitHub for a newer version at launch if you switch that on in Settings.
- An update installs only when you press the button, and only after the download was checked against Bitstream's signing
  key.
- Find info (in File info, Alt+3) listens to the first two minutes of the file on your computer and sends AcoustID only
  the resulting fingerprint, a short signature of the sound, and the track's length. It asks MusicBrainz for the
  recordings AcoustID names, and searches it by the artist and title from the tags, or from the file name when there are
  none. No file, path or tag value goes to AcoustID. The cover comes from the Cover Art Archive, which keeps its
  pictures on archive.org and gets only the number of the release. What comes back is listed as candidates, marked by
  sound or by name, and nothing is written to a file until you save.
- The playlist, the equalizer with your presets, and the settings are in your user data folder:
  `%APPDATA%\burakov\Bitstream\data` on Windows, `~/Library/Application Support/net.burakov.Bitstream` on macOS. About in
  Settings opens it.
- `bitstream.log` in the same folder is rotated at 1 MB.
- A data file that can't be read at start, damaged by a power cut for example, is kept beside it as
  `<name>.damaged`, and the title says so, instead of being written over.
- `plays.json` in the same folder keeps how many times each track played and when. It never leaves the computer unless
  you ask an AI agent about it, which then receives what it asked for.

## Install

Each release on the [Releases page](https://github.com/Nickbur/bitstream/releases) has:

- `Bitstream-win-x64.exe`, an installer of about 20 MB for Windows 10 and 11 that puts Bitstream into
  `%LOCALAPPDATA%\Programs\Bitstream` for your account, without administrator rights, and registers its file types. The
  uninstaller takes everything away again, and your settings and the playlist only if you tick that.
- `Bitstream-win-x64-portable.zip`, the same files without an installer: unpack the folder anywhere and run
  `bitstream.exe`. It registers nothing.
- `Bitstream-mac-arm64.dmg` for Apple Silicon and `Bitstream-mac-x64.dmg` for Intel Macs, signed and notarized.
- `SHA256SUMS.txt` with the checksum of every file.

Package managers get each release too:

```bash
winget install burakov.Bitstream
scoop bucket add burakov https://github.com/Nickbur/scoop-bucket && scoop install bitstream
brew install --cask nickbur/tap/bitstream
```

Until the first release is published, build Bitstream yourself: the commands are under [Development](#development).

Windows may show "Windows protected your PC" for an installer that isn't signed: click "More info", then "Run anyway". The
checksum tells you that the file is the one published here.

## Development

Bitstream is a native Rust application: [GPUI Kit](https://crates.io/crates/gpui-kit) 0.13 for the interface, FFmpeg
through `rsmpeg` and the libraries of the table above for decoding, `tray-icon` for the icon in the tray and menu bar,
`global-hotkey` for Shift+Alt+B, N and P, `souvlaki` for the media keys and the system media panel, `auto-launch` for the
login item.

It needs Rust 1.100 or newer, LLVM 20 or 21 for the FFmpeg bindings, and the native libraries in `native/`: an audio-only
LGPL build of FFmpeg 8 (made by a script, in Docker on Windows) and the tracker, chip, game and MIDI libraries (a script
fetches or builds them). Get those first: [BUILD.md](BUILD.md) has the steps, the toolchain and the packaging.

```bash
git clone https://github.com/Nickbur/bitstream.git
cd bitstream
cargo run --release
```

Issues and pull requests are welcome; [CONTRIBUTING.md](CONTRIBUTING.md) says how, and [SECURITY.md](SECURITY.md) how to
report a security issue. Before you send a change, run `npm install` once and then `npm run build`: it checks the
formatting, the wording, Clippy's warnings, the licenses of the dependencies and the coverage of the tests, and builds a
release binary. A debug build (`cargo run`) is a separate app, Bitstream-Dev, with its own data folder, so it never
touches an installed Bitstream.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

- Committers and reviewers: [Mykola Burakov](https://github.com/Nickbur)
- Approvers: [Mykola Burakov](https://github.com/Nickbur)

SignPath signs the Windows programs `bitstream.exe` and `bitstream-do.exe` and their installer `Bitstream-win-x64.exe`,
built from the source code of this repository by [`release.yml`](.github/workflows/release.yml) on GitHub's servers. I
approve each signing request by hand. The native libraries that ship beside them as files of their own, listed in
[NATIVE-NOTICES](NATIVE-NOTICES), are other open source projects' and stay unsigned. A release signed this way says so
on its release page.

Privacy: Bitstream has no telemetry. What it sends over the network, and when, is listed under [Your data](#your-data).

## License

Bitstream is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

Every package carries two notice files, and About links to both:

- [`THIRD-PARTY-NOTICES`](THIRD-PARTY-NOTICES): the Rust crates compiled into Bitstream, all under permissive licenses
  (MPL-2.0 for crates used unmodified);
- [`NATIVE-NOTICES`](NATIVE-NOTICES): the native libraries that decode the formats and ship as separate files (FFmpeg,
  libopenmpt, Game_Music_Emu, vgmstream, FluidSynth and the libraries they bring), the GeneralUser GS sound bank and
  Microsoft's C++ runtime on Windows. For each: its version, license, files and where its exact source is, then every
  license text.

FFmpeg, Game_Music_Emu, FluidSynth, libsndfile and mpg123 are under the LGPL. They are used unmodified and loaded
dynamically from their own files, so you can replace any of them with your own build of the same version: put it in place of
the shipped file (in `Contents/Frameworks` of the macOS app). Bitstream's own code contains no GPL code. The scripts that
build Bitstream's copies are in `scripts/`. GeneralUser GS 2.0.3 by S. Christian Collins ships with its samples stored as
Ogg Vorbis, which its license allows.

<p align="center">
  <sub>Made by <a href="https://burakov.net">burakov</a> / <a href="https://docs.burakov.net/bitstream">User guide</a> / <a href="https://github.com/Nickbur/bitstream/issues">Issues</a></sub>
</p>

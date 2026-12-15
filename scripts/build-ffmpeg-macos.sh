#!/bin/sh
# Builds two FFmpegs for Bitstream on macOS (BUILD.md, "FFmpeg"), from one
# source (not run on a Mac yet):
# - native/ffmpeg, the one Bitstream ships: the audio-only LGPL build
#   scripts/ffmpeg-audio.sh describes, as dylibs naming themselves
#   @rpath/<file>, so the player finds them beside its binary or in the app
#   bundle's Frameworks folder (build.rs);
# - native/ffmpeg-tools, the `ffmpeg` program the tests make their audio
#   files with, LGPL too, with the MP3, Opus and Vorbis encoders. It never
#   ships. Homebrew's ffmpeg can't be used: it is built with GPL parts.
#
# Needs the Xcode Command Line Tools and Homebrew's pkg-config, nasm, lame,
# opus and libvorbis (the last three for the tools only; lame and libvorbis
# are LGPL, opus BSD).
#
# Usage, from the repository folder: sh scripts/build-ffmpeg-macos.sh
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
. "$ROOT/scripts/ffmpeg-audio.sh"
JOBS="$(sysctl -n hw.ncpu)"

for tool in pkg-config nasm curl; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "FAIL: $tool is missing: brew install pkg-config nasm lame opus libvorbis" >&2
        exit 1
    fi
done

SOURCE="$(ffmpeg_source "$WORK")"
cd "$SOURCE"

# The tools: a static `ffmpeg` program, so it needs only Homebrew's encoder
# libraries.
./configure \
    --prefix="$ROOT/native/ffmpeg-tools" \
    --disable-shared \
    --enable-static \
    --disable-debug \
    --disable-doc \
    --disable-ffplay \
    --disable-ffprobe \
    --enable-libmp3lame \
    --enable-libopus \
    --enable-libvorbis \
    --extra-cflags="-I$(brew --prefix)/include" \
    --extra-ldflags="-L$(brew --prefix)/lib"
check_lgpl
make -j "$JOBS"
rm -rf "$ROOT/native/ffmpeg-tools"
make install
make distclean

# The shipped libraries: Apple's TLS for https and POSIX threads.
# shellcheck disable=SC2046
./configure \
    --prefix="$ROOT/native/ffmpeg" \
    --install-name-dir='@rpath' \
    --enable-rpath \
    $(audio_options .) \
    --enable-pthreads \
    --enable-securetransport
check_lgpl
make -j "$JOBS"
rm -rf "$ROOT/native/ffmpeg"
make install
rm -rf "$ROOT/native/ffmpeg/share"
cp COPYING.LGPLv2.1 "$ROOT/native/ffmpeg/LICENSE.txt"

echo "ok: FFmpeg $FFMPEG_VERSION in native/ffmpeg (shipped) and native/ffmpeg-tools (tests)"

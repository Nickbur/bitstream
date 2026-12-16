#!/bin/sh
# Builds the native libraries of spec 10 besides FFmpeg for Bitstream on
# macOS (BUILD.md, "Native libraries") into native/<library>: Game_Music_Emu,
# vgmstream and FluidSynth from their source, libopenmpt from Homebrew. Run
# scripts/build-ffmpeg-macos.sh first: vgmstream uses that LGPL FFmpeg. The
# MIDI SoundFont is part of the repository.
#
# Licences (spec 10, BS17, E3-G4): Game_Music_Emu LGPL-2.1+ with the Nuked
# YM2612 core (never the GPL MAME one), vgmstream ISC, FluidSynth LGPL-2.1+
# built without readline (GPL), libopenmpt BSD-3-Clause. Homebrew's
# fluid-synth and game-music-emu are not used for that reason.
#
# Needs the Xcode Command Line Tools and Homebrew's cmake, pkg-config,
# libopenmpt, mpg123, libvorbis, speex and libsndfile.
#
# Usage, from the repository folder: sh scripts/build-native-macos.sh
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
NATIVE="$ROOT/native"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
JOBS="$(sysctl -n hw.ncpu)"

for tool in cmake pkg-config; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "FAIL: $tool is missing: brew install cmake pkg-config libopenmpt mpg123 libvorbis speex libsndfile" >&2
        exit 1
    fi
done
if [ ! -f "$NATIVE/ffmpeg/lib/pkgconfig/libavcodec.pc" ]; then
    echo "FAIL: FFmpeg is missing: run sh scripts/build-ffmpeg-macos.sh first" >&2
    exit 1
fi

# Download $1 to $2; with $3, stop unless the SHA-256 is $3.
fetch() {
    echo "Downloading $1"
    curl --fail --location --proto '=https' --tlsv1.2 --output "$2" "$1"
    actual="$(shasum -a 256 "$2" | cut -d' ' -f1)"
    echo "SHA-256 of $(basename "$2"): $actual"
    if [ -n "${3:-}" ] && [ "$actual" != "$3" ]; then
        echo "FAIL: expected $3" >&2
        exit 1
    fi
}

# The libraries name themselves @rpath/..., so the player finds them beside
# its binary or in the app bundle's Frameworks folder (build.rs).
CMAKE_COMMON="-DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_NAME_DIR=@rpath -DCMAKE_MACOSX_RPATH=ON"

# libopenmpt from Homebrew: its dylib and headers.
rm -rf "$NATIVE/openmpt"
mkdir -p "$NATIVE/openmpt/lib" "$NATIVE/openmpt/include"
OPENMPT="$(brew --prefix libopenmpt)"
cp -R "$OPENMPT/lib/"libopenmpt*.dylib "$NATIVE/openmpt/lib/"
cp -R "$OPENMPT/include/libopenmpt" "$NATIVE/openmpt/include/"
cp "$OPENMPT/share/doc/libopenmpt/LICENSE" "$NATIVE/openmpt/LICENSE.txt" 2>/dev/null || true

# Game_Music_Emu 0.6.6 from source, without zlib: the player unpacks VGZ
# files itself.
fetch "https://github.com/libgme/game-music-emu/releases/download/0.6.6/libgme-0.6.6-src.zip" \
    "$WORK/libgme.zip" "2d25cb6da40afbd7c93f65c60f93888ac4265507b36681cee800bac537bd3231"
unzip -q "$WORK/libgme.zip" -d "$WORK"
rm -rf "$NATIVE/gme"
# shellcheck disable=SC2086
cmake -S "$WORK/libgme-0.6.6" -B "$WORK/gme-build" $CMAKE_COMMON \
    -DCMAKE_INSTALL_PREFIX="$NATIVE/gme" \
    -DGME_BUILD_SHARED=ON -DGME_BUILD_STATIC=OFF -DGME_ZLIB=OFF -DGME_YM2612_EMU=Nuked \
    -DGME_BUILD_EXAMPLES=OFF -DGME_BUILD_TESTING=OFF
cmake --build "$WORK/gme-build" --parallel "$JOBS"
cmake --install "$WORK/gme-build"
cp "$WORK/libgme-0.6.6/license.txt" "$NATIVE/gme/LICENSE.txt"
cp "$WORK/libgme-0.6.6/gme/ext/LICENSE" "$NATIVE/gme/LICENSE.emu2413.txt"

# vgmstream r2168 as a dylib, on the LGPL FFmpeg in native/ffmpeg.
# FFMPEG_PATH must stay unset: with it vgmstream's CMake builds an FFmpeg of
# its own with --enable-gpl, and it does the same when it finds no FFmpeg.
# Its FindFFmpeg asks pkg-config but then looks for the headers and
# libraries under PC_LIB<NAME>_* while pkg-config sets PC_<NAME>_*, so the
# hints are empty: CMAKE_PREFIX_PATH points it at native/ffmpeg, and the
# check after configuring stops the build if it took anything else. CELT has
# no Homebrew formula, so FSB files in CELT don't play on macOS.
fetch "https://github.com/vgmstream/vgmstream/archive/refs/tags/r2168.zip" \
    "$WORK/vgmstream.zip" "a21c2936029b605d919688b80179c21d24e22a5c519a6e6246067063de546380"
unzip -q "$WORK/vgmstream.zip" -d "$WORK"
rm -rf "$NATIVE/vgmstream"
# vgmstream links its library with -Wl,--exclude-libs,ALL for any compiler
# whose name matches "GNU|Clang", AppleClang too, and Apple's linker has no
# such option. This file runs after vgmstream's CMakeLists and takes the
# option off again, so vgmstream's source stays as it is.
cat >"$WORK/vgmstream-macos.cmake" <<'EOF'
function(bitstream_drop_exclude_libs)
    if(TARGET libvgmstream_shared)
        get_target_property(options libvgmstream_shared LINK_OPTIONS)
        list(REMOVE_ITEM options "-Wl,--exclude-libs,ALL")
        set_target_properties(libvgmstream_shared PROPERTIES LINK_OPTIONS "${options}")
    endif()
endfunction()
cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL bitstream_drop_exclude_libs)
EOF
# shellcheck disable=SC2086
# vgmstream links its libraries by name (target_link_libraries(... mpg123 ...))
# with no -L for them, and macOS's ld doesn't search /opt/homebrew/lib on its
# own: the Homebrew prefix is passed as a library search path.
PKG_CONFIG_PATH="$NATIVE/ffmpeg/lib/pkgconfig:$(brew --prefix)/lib/pkgconfig" \
    cmake -S "$WORK/vgmstream-r2168" -B "$WORK/vgmstream-build" $CMAKE_COMMON \
    -DCMAKE_PREFIX_PATH="$NATIVE/ffmpeg" \
    -DCMAKE_SHARED_LINKER_FLAGS="-L$(brew --prefix)/lib" \
    -DCMAKE_PROJECT_INCLUDE="$WORK/vgmstream-macos.cmake" \
    -DBUILD_CLI=OFF -DBUILD_V123=OFF -DBUILD_AUDACIOUS=OFF -DBUILD_SHARED_LIBS=ON -DUSE_CELT=OFF
if ! grep -qF "AVCODEC_LIBRARIES:FILEPATH=$NATIVE/ffmpeg/lib/" "$WORK/vgmstream-build/CMakeCache.txt"; then
    echo "FAIL: vgmstream didn't take the FFmpeg in native/ffmpeg and would build its own with GPL parts" >&2
    exit 1
fi
cmake --build "$WORK/vgmstream-build" --parallel "$JOBS" --target libvgmstream_shared
mkdir -p "$NATIVE/vgmstream/lib" "$NATIVE/vgmstream/include"
cp "$WORK/vgmstream-build/src/"libvgmstream*.dylib "$NATIVE/vgmstream/lib/"
cp "$WORK/vgmstream-r2168/src/libvgmstream.h" "$WORK/vgmstream-r2168/src/libvgmstream_streamfile.h" \
    "$NATIVE/vgmstream/include/"
cp "$WORK/vgmstream-r2168/COPYING" "$NATIVE/vgmstream/LICENSE.txt"

# FluidSynth 2.6.4 from source, without readline (GPL) and audio drivers:
# the player only renders samples with it. libsndfile brings Ogg Vorbis, which
# the SF3 SoundFont's samples are stored in.
fetch "https://github.com/FluidSynth/fluidsynth/archive/refs/tags/v2.6.4.tar.gz" "$WORK/fluidsynth.tar.gz"
tar -xf "$WORK/fluidsynth.tar.gz" -C "$WORK"
rm -rf "$NATIVE/fluidsynth"
# shellcheck disable=SC2086
cmake -S "$WORK/fluidsynth-2.6.4" -B "$WORK/fluidsynth-build" $CMAKE_COMMON \
    -DCMAKE_INSTALL_PREFIX="$NATIVE/fluidsynth" \
    -Denable-readline=OFF -Denable-sdl3=OFF -Denable-portaudio=OFF -Denable-coreaudio=OFF \
    -Denable-coremidi=OFF -Denable-framework=OFF -Denable-libsndfile=ON -Denable-openmp=OFF
cmake --build "$WORK/fluidsynth-build" --parallel "$JOBS"
cmake --install "$WORK/fluidsynth-build"
if otool -L "$NATIVE/fluidsynth/lib/"libfluidsynth*.dylib | grep -qi readline; then
    echo "FAIL: FluidSynth links readline, which is GPL" >&2
    exit 1
fi
cp "$WORK/fluidsynth-2.6.4/LICENSE" "$NATIVE/fluidsynth/LICENSE.txt"

echo "ok: the native libraries are in $NATIVE"

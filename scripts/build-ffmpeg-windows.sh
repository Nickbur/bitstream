#!/bin/sh
# Builds the FFmpeg Bitstream ships on Windows (BUILD.md, "FFmpeg"; spec 10,
# E4) into native/ffmpeg: the audio-only LGPL build scripts/ffmpeg-audio.sh
# describes, as DLLs with the import libraries MSVC links.
#
# Cross-compiled with MinGW-w64 on Linux, the same way in the CI and locally
# in Docker (from the repository folder):
#   docker run --rm -v "$PWD:/src" -w /src ubuntu:24.04 sh -c "apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev gcc-mingw-w64-x86-64-win32 nasm make pkgconf curl ca-certificates xz-utils && sh scripts/build-ffmpeg-windows.sh"
#
# The tests make their audio with a general-purpose FFmpeg in
# native/ffmpeg-tools instead (scripts/get-native-windows.ps1): this one
# can't write files.
set -eu

HOST="x86_64-w64-mingw32"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PREFIX="$ROOT/native/ffmpeg"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
. "$ROOT/scripts/ffmpeg-audio.sh"

for tool in cc "$HOST-gcc" "$HOST-dlltool" nasm make pkg-config curl xz; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "FAIL: $tool is missing (see the docker line at the top of this script)" >&2
        exit 1
    fi
done

SOURCE="$(ffmpeg_source "$WORK")"
cd "$SOURCE"
echo "Audio decoders: $(audio_decoders . | tr ',' '\n' | wc -l)"

# Windows' own TLS (SChannel) and threads. The DLLs link libgcc statically,
# so they need nothing beside Windows' own DLLs.
# shellcheck disable=SC2046
./configure \
    --prefix="$PREFIX" \
    --target-os=mingw32 \
    --arch=x86_64 \
    --cross-prefix="$HOST-" \
    --pkg-config=pkg-config \
    $(audio_options .) \
    --enable-w32threads \
    --enable-schannel \
    --extra-ldflags="-static-libgcc"
check_lgpl

make -j "$(nproc)"
rm -rf "$PREFIX"
make install
# MSVC links the import libraries the build made with dlltool; make install
# puts them beside the DLLs.
mv "$PREFIX"/bin/*.lib "$PREFIX/lib/"
rm -rf "$PREFIX/lib/pkgconfig" "$PREFIX/share" "$PREFIX"/lib/*.dll.a "$PREFIX"/lib/*.def
cp COPYING.LGPLv2.1 "$PREFIX/LICENSE.txt"

echo "ok: FFmpeg $FFMPEG_VERSION (audio only, LGPL 2.1 or later) in $PREFIX"

# What the FFmpeg Bitstream ships holds (spec 10, E4), for
# scripts/build-ffmpeg-windows.sh and scripts/build-ffmpeg-macos.sh, which
# read it with `.`: FFmpeg 8.1.4 from ffmpeg.org as LGPL 2.1 or later shared
# libraries with only what an audio player runs: every audio decoder, every
# demuxer and parser (the sound of video files) and the protocols of internet
# radio (http, https, HLS). No encoders, muxers, filters, devices or video
# decoders and no external libraries, so the libraries carry FFmpeg's own
# code alone, about a tenth of a general-purpose build. avdevice, avfilter,
# swscale and swresample are built nearly empty: the Rust bindings link all
# seven libraries.

FFMPEG_VERSION="8.1.4"
FFMPEG_ARCHIVE="ffmpeg-$FFMPEG_VERSION.tar.xz"
FFMPEG_URL="https://ffmpeg.org/releases/$FFMPEG_ARCHIVE"
# The archive signed by FFmpeg's release key FCF986EA15E6E293A5644F10B4322F04D67658D8.
FFMPEG_SHA256="8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac"

# Download the source into $1, check it and unpack it there; prints the
# source folder.
ffmpeg_source() {
    echo "Downloading $FFMPEG_URL" >&2
    curl --fail --location --silent --show-error --proto '=https' --tlsv1.2 \
        --output "$1/$FFMPEG_ARCHIVE" "$FFMPEG_URL"
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$1/$FFMPEG_ARCHIVE" | cut -d' ' -f1)"
    else
        actual="$(shasum -a 256 "$1/$FFMPEG_ARCHIVE" | cut -d' ' -f1)"
    fi
    if [ "$actual" != "$FFMPEG_SHA256" ]; then
        echo "FAIL: $FFMPEG_ARCHIVE has SHA-256 $actual, expected $FFMPEG_SHA256" >&2
        exit 1
    fi
    tar -xf "$1/$FFMPEG_ARCHIVE" -C "$1"
    echo "$1/ffmpeg-$FFMPEG_VERSION"
}

# The audio decoders: the ones libavcodec/allcodecs.c of the source folder $1
# lists between its "audio codecs" and "subtitles" comments (audio, PCM, DPCM
# and ADPCM); the external libraries come after. Comma-separated.
audio_decoders() {
    decoders="$(sed -n '/\/\* audio codecs \*\//,/\/\* subtitles \*\//p' "$1/libavcodec/allcodecs.c" |
        sed -n 's/.*ff_\([a-z0-9_]*\)_decoder;.*/\1/p' | tr '\n' ',' | sed 's/,$//')"
    if [ -z "$decoders" ]; then
        echo "FAIL: no audio decoders found in $1/libavcodec/allcodecs.c" >&2
        exit 1
    fi
    echo "$decoders"
}

# The configure options both platforms share, for the source folder $1.
# --disable-autodetect keeps out every library configure would pick up on its
# own; each platform names its TLS and threads.
audio_options() {
    echo "--enable-shared --disable-static --disable-programs --disable-doc --disable-debug" \
        "--disable-everything --disable-autodetect" \
        "--enable-decoder=$(audio_decoders "$1") --enable-demuxers --enable-parsers" \
        "--enable-protocol=file,http,https,httpproxy,tcp,tls,hls,crypto,data"
}

# Stop unless the configuration in the current folder is LGPL 2.1 or later
# only: no GPL, no "version 3", no nonfree parts.
check_lgpl() {
    for flag in CONFIG_GPL CONFIG_VERSION3 CONFIG_NONFREE; do
        if grep -q "#define $flag 1" config.h; then
            echo "FAIL: this configuration sets $flag" >&2
            exit 1
        fi
    done
}

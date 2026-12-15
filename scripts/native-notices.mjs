// Writes NATIVE-NOTICES (spec 10, 14): the notices of the native libraries and the MIDI sound bank that ship
// next to Bitstream's binary, with each one's version, licence, files and the place its exact source is, then every
// licence text, once each. THIRD-PARTY-NOTICES covers the Rust crates; together they are what About, Third-party
// licences opens. Run it after a native library changes, from the repository folder, with native/ filled the
// Windows way (scripts/get-native-windows.ps1 and scripts/build-ffmpeg-windows.sh), and commit the result:
//
//     node scripts/native-notices.mjs
//
// scripts/stage-native.mjs refuses to package a library this file doesn't name.

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const REPOSITORY = 'https://github.com/Nickbur/bitstream';

/** The licence texts, by the name the components use, read from these files under the repository folder. */
export const TEXTS = {
    'LGPL-2.1': 'native/ffmpeg/LICENSE.txt',
    mpg123: 'native/vgmstream/licenses/mpg123-1.33.7-COPYING',
    'libopenmpt BSD-3-Clause': 'native/openmpt/LICENSE.txt',
    'libopenmpt BSL-1.0': 'native/openmpt/Licenses/License.mpt.BSL-1.0.txt',
    zlib: 'native/openmpt/Licenses/License.zlib.txt',
    libogg: 'native/vgmstream/licenses/libogg-1.3.5.COPYING',
    libvorbis: 'native/vgmstream/licenses/libvorbis-1.3.7.COPYING',
    Opus: 'native/vgmstream/licenses/opus-1.6.1-COPYING',
    Speex: 'native/vgmstream/licenses/speex-1.2.1.COPYING',
    CELT: 'native/vgmstream/licenses/celt-0.11.0.COPYING',
    FLAC: 'native/fluidsynth/LICENSE.FLAC.txt',
    emu2413: 'native/gme/LICENSE.emu2413.txt',
    vgmstream: 'native/vgmstream/LICENSE.txt',
    'GeneralUser GS': 'assets/soundfont/LICENSE.txt',
};

/**
 * What ships, by component. `windows` and `macos` list the files of each package (the macOS ones are the names
 * the libraries give themselves; not built on a Mac yet).
 */
export const COMPONENTS = [
    {
        name: 'FFmpeg 8.1.4, audio only',
        licence: 'LGPL-2.1-or-later',
        texts: ['LGPL-2.1'],
        windows: ['avcodec-62.dll', 'avformat-62.dll', 'avutil-60.dll', 'swresample-6.dll'],
        macos: ['libavcodec.62.dylib', 'libavformat.62.dylib', 'libavutil.60.dylib', 'libswresample.6.dylib'],
        source: `https://ffmpeg.org/releases/ffmpeg-8.1.4.tar.xz, unmodified, configured by scripts/ffmpeg-audio.sh and built by scripts/build-ffmpeg-windows.sh and scripts/build-ffmpeg-macos.sh in ${REPOSITORY}`,
    },
    {
        name: 'libopenmpt 0.8.10',
        licence: 'BSD-3-Clause, parts BSL-1.0',
        texts: ['libopenmpt BSD-3-Clause', 'libopenmpt BSL-1.0'],
        windows: ['libopenmpt.dll'],
        macos: ['libopenmpt.0.dylib'],
        source: 'https://lib.openmpt.org/libopenmpt/download/ (Windows: the DLLs of libopenmpt-0.8.10+release.dev.windows.vs2022.zip; macOS: Homebrew)',
    },
    {
        name: "mpg123, as libopenmpt's Windows package builds it",
        licence: 'LGPL-2.1',
        texts: ['mpg123', 'LGPL-2.1'],
        windows: ['openmpt-mpg123.dll'],
        macos: [],
        source: 'the MSVC source package libopenmpt-0.8.10+release.msvc.zip on https://lib.openmpt.org/libopenmpt/download/, which carries the sources libopenmpt builds its DLLs from',
    },
    {
        name: "libogg, libvorbis 1.3.7 and zlib 1.3.2, as libopenmpt's Windows package builds them",
        licence: 'BSD-3-Clause (Ogg, Vorbis), Zlib',
        texts: ['libogg', 'libvorbis', 'zlib'],
        windows: ['openmpt-ogg.dll', 'openmpt-vorbis.dll', 'openmpt-zlib.dll'],
        macos: [],
        source: 'libopenmpt-0.8.10+release.msvc.zip on https://lib.openmpt.org/libopenmpt/download/',
    },
    {
        name: 'Game_Music_Emu 0.6.6 with the Nuked OPN2 YM2612 core (its GPL MAME core is not built)',
        licence: 'LGPL-2.1-or-later; emu2413 MIT',
        texts: ['LGPL-2.1', 'emu2413'],
        windows: ['gme.dll'],
        macos: ['libgme.0.dylib'],
        source: `https://github.com/libgme/game-music-emu/releases/download/0.6.6/libgme-0.6.6-src.zip, unmodified, built by scripts/get-native-windows.ps1 and scripts/build-native-macos.sh in ${REPOSITORY}`,
    },
    {
        name: 'vgmstream r2168',
        licence: 'ISC',
        texts: ['vgmstream'],
        windows: ['libvgmstream.dll'],
        macos: ['libvgmstream.dylib'],
        source: `https://github.com/vgmstream/vgmstream/archive/refs/tags/r2168.zip, unmodified, built by scripts/get-native-windows.ps1 and scripts/build-native-macos.sh in ${REPOSITORY}`,
    },
    {
        name: "FFmpeg 9.0.2, vgmstream's own audio-only build (Windows)",
        licence: 'LGPL-2.1-or-later',
        texts: ['LGPL-2.1'],
        windows: ['avcodec-vgmstream-63.dll', 'avformat-vgmstream-63.dll', 'avutil-vgmstream-61.dll'],
        macos: [],
        source: 'https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz; the DLLs come from ext_libs of vgmstream r2168, whose doc/BUILD-LIB.md describes their build',
    },
    {
        name: "mpg123 1.33.7, libvorbis 1.3.7 with libogg 1.3.5, CELT 0.6.1 and 0.11.0, Speex 1.2.1: vgmstream's Windows DLLs",
        licence: 'LGPL-2.1 (mpg123); BSD-3-Clause (Vorbis, Ogg, CELT, Speex)',
        texts: ['mpg123', 'LGPL-2.1', 'libvorbis', 'libogg', 'CELT', 'Speex'],
        windows: ['libmpg123-0.dll', 'libvorbis.dll', 'libcelt-0061.dll', 'libcelt-0110.dll', 'libspeex-1.dll'],
        macos: [],
        source: 'https://www.mpg123.de/download/mpg123-1.33.7.tar.bz2 for mpg123; the DLLs come from ext_libs of vgmstream r2168',
    },
    {
        name: 'FluidSynth 2.6.4',
        licence: 'LGPL-2.1-or-later',
        texts: ['LGPL-2.1'],
        windows: ['libfluidsynth-3.dll'],
        macos: ['libfluidsynth.3.dylib'],
        source: `https://github.com/FluidSynth/fluidsynth/archive/refs/tags/v2.6.4.tar.gz (Windows: the DLL of fluidsynth-v2.6.4-win10-x64-cpp11.zip from the same release; macOS: built by scripts/build-native-macos.sh in ${REPOSITORY})`,
    },
    {
        name: 'libsndfile 1.2.2, with libFLAC 1.4.2, libvorbis 1.3.7 and libopus 1.4 inside (Windows)',
        licence: 'LGPL-2.1-or-later; BSD-3-Clause (FLAC, Vorbis, Ogg, Opus)',
        texts: ['LGPL-2.1', 'FLAC', 'libvorbis', 'libogg', 'Opus'],
        windows: ['sndfile.dll'],
        macos: ['libsndfile.1.dylib'],
        source: "https://github.com/libsndfile/libsndfile/releases/download/1.2.2/libsndfile-1.2.2.tar.xz (Windows: the DLL of FluidSynth's release package; macOS: Homebrew)",
    },
    {
        name: 'Libraries from Homebrew in the macOS app bundle',
        licence:
            'LGPL-2.1 (mpg123), LGPL-2.0-or-later, used under the LGPL 2.1 (LAME), BSD-3-Clause (FLAC, Ogg, Vorbis, Opus, Speex)',
        texts: ['LGPL-2.1', 'mpg123', 'FLAC', 'libogg', 'libvorbis', 'Opus', 'Speex'],
        windows: [],
        macos: [
            'libmpg123.0.dylib',
            'libmp3lame.0.dylib',
            'libFLAC.dylib',
            'libogg.0.dylib',
            'libvorbis.0.dylib',
            'libvorbisfile.3.dylib',
            'libvorbisenc.2.dylib',
            'libopus.0.dylib',
            'libspeex.1.dylib',
        ],
        source: 'the Homebrew formulae mpg123, lame, flac, libogg, libvorbis, opus and speex, https://formulae.brew.sh, at the versions of the release build',
    },
    {
        name: 'GeneralUser GS 2.0.3, the General MIDI sound bank',
        licence: 'GeneralUser GS License v2.0',
        texts: ['GeneralUser GS'],
        windows: ['GeneralUser-GS.sf3'],
        macos: ['GeneralUser-GS.sf3'],
        source: 'https://github.com/mrbumpy409/GeneralUser-GS at commit 97049183643d5fc5a9322a69c5b09efb667c6c3a; Bitstream ships it converted to SF3 (its samples stored as Ogg Vorbis) with Polyphone 2.7.3 at medium quality, which the licence allows',
    },
    {
        name: 'Microsoft Visual C++ runtime (Windows)',
        licence: "Microsoft's redistribution terms for Visual Studio's Distributable Code; not open source",
        texts: [],
        windows: ['msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'],
        macos: [],
        source: "Visual Studio's redistributable folder, unmodified; the same files as Microsoft's Visual C++ Redistributable",
    },
];

/** A licence text without carriage returns, trailing spaces and blank lines at its ends, so copies that differ only in those count once. */
export function normalize(text) {
    return text
        .replace(/\r\n?/g, '\n')
        .split('\n')
        .map((line) => line.trimEnd())
        .join('\n')
        .replace(/^\n+|\n+$/g, '');
}

/** The whole file, from the components and `read(path)` for the licence files. */
export function render(components, texts, read) {
    const used = new Set(components.flatMap((component) => component.texts));
    const unknown = [...used].filter((name) => !(name in texts));
    if (unknown.length > 0) throw new Error(`no licence file for ${unknown.join(', ')}`);
    const out = [];
    out.push('Bitstream: notices of the native libraries and the MIDI sound bank');
    out.push('');
    out.push(
        'Bitstream is MIT OR Apache-2.0. THIRD-PARTY-NOTICES covers the Rust crates compiled into its binary. This file',
        'covers what ships next to the binary as files of its own: native libraries, used unmodified and loaded',
        'dynamically, and the General MIDI sound bank. A library under the LGPL can be replaced by your own build of the',
        'same version: put it in place of the shipped file (Contents/Frameworks in the macOS app). Each entry says',
        "where that version's source is.",
    );
    for (const component of components) {
        out.push('', '', component.name, '-'.repeat(component.name.length));
        out.push(`Licence: ${component.licence}`);
        if (component.windows.length > 0) out.push(`Windows files: ${component.windows.join(', ')}`);
        if (component.macos.length > 0) out.push(`macOS files: ${component.macos.join(', ')}`);
        out.push(`Source: ${component.source}`);
        if (component.texts.length > 0) out.push(`Licence texts below: ${component.texts.join(', ')}`);
    }
    const seen = new Map();
    for (const name of Object.keys(texts).filter((name) => used.has(name))) {
        const text = normalize(read(texts[name]));
        const same = seen.get(text);
        if (same) {
            same.push(name);
            continue;
        }
        seen.set(text, [name]);
    }
    for (const [text, names] of seen) {
        const title = `Licence text: ${names.join(', ')}`;
        out.push('', '', '='.repeat(title.length), title, '='.repeat(title.length), '', text);
    }
    return `${out.join('\n')}\n`;
}

/** Writes the file; returns the exit code. */
export function run({
    root = ROOT,
    read = (path) => readFileSync(join(root, path), 'utf8'),
    write = (text) => writeFileSync(join(root, 'NATIVE-NOTICES'), text),
    say = (text) => process.stdout.write(text),
} = {}) {
    try {
        const text = render(COMPONENTS, TEXTS, read);
        write(text);
        say(`ok: NATIVE-NOTICES, ${COMPONENTS.length} components\n`);
        return 0;
    } catch (error) {
        say(`FAIL native-notices: ${error.message}\n`);
        return 1;
    }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    process.exitCode = run();
}

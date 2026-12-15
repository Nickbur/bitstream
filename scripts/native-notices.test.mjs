import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { COMPONENTS, TEXTS, normalize, render, run } from './native-notices.mjs';

const lgpl = 'GNU LESSER GENERAL PUBLIC LICENSE\r\nVersion 2.1, February 1999   \r\n';
const files = {
    'licences/lgpl.txt': lgpl,
    'licences/lgpl-copy.txt': 'GNU LESSER GENERAL PUBLIC LICENSE\nVersion 2.1, February 1999\n\n',
    'licences/isc.txt': 'Copyright (c) 2008-2025 vgmstream contributors\n\nPermission to use, copy, modify...',
};
const texts = {
    'LGPL-2.1': 'licences/lgpl.txt',
    'LGPL copy': 'licences/lgpl-copy.txt',
    ISC: 'licences/isc.txt',
    unused: 'gone.txt',
};
const components = [
    {
        name: 'FFmpeg 8.1.4, audio only',
        licence: 'LGPL-2.1-or-later',
        texts: ['LGPL-2.1', 'LGPL copy'],
        windows: ['avcodec-62.dll'],
        macos: ['libavcodec.62.dylib'],
        source: 'https://ffmpeg.org/releases/ffmpeg-8.1.4.tar.xz',
    },
    {
        name: 'vgmstream r2168',
        licence: 'ISC',
        texts: ['ISC'],
        windows: [],
        macos: ['libvgmstream.dylib'],
        source: 'https://github.com/vgmstream/vgmstream',
    },
    {
        name: 'Microsoft Visual C++ runtime',
        licence: "Microsoft's terms",
        texts: [],
        windows: ['vcruntime140.dll'],
        macos: [],
        source: "Visual Studio's redistributable folder",
    },
];

describe('the notices file', () => {
    const text = render(components, texts, (path) => files[path]);

    it('names each component with its files, licence and source', () => {
        expect(text).toContain('FFmpeg 8.1.4, audio only\n------------------------\nLicence: LGPL-2.1-or-later\n');
        expect(text).toContain('Windows files: avcodec-62.dll\nmacOS files: libavcodec.62.dylib\n');
        expect(text).toContain('Source: https://ffmpeg.org/releases/ffmpeg-8.1.4.tar.xz\n');
        expect(text).toContain('vgmstream r2168\n---------------\nLicence: ISC\nmacOS files: libvgmstream.dylib\n');
        expect(text).not.toMatch(/vgmstream r2168[\s\S]*Windows files:[\s\S]*Microsoft/);
        expect(text).toContain("Source: Visual Studio's redistributable folder\n\n\n");
    });

    it('carries each licence text once, the copies that differ only in spacing under one title', () => {
        expect(text).toContain('Licence text: LGPL-2.1, LGPL copy\n');
        expect(text.match(/GNU LESSER GENERAL PUBLIC LICENSE/g)).toHaveLength(1);
        expect(text).toContain(
            'Licence text: ISC\n=================\n\nCopyright (c) 2008-2025 vgmstream contributors',
        );
        expect(text).not.toContain('\r');
        expect(text).not.toContain('unused');
        expect(text.endsWith('Permission to use, copy, modify...\n')).toBe(true);
    });

    it('refuses a component whose licence text it has no file for', () => {
        expect(() => render([{ ...components[0], texts: ['GPL-2.0'] }], texts, () => '')).toThrow(
            'no licence file for GPL-2.0',
        );
    });

    it('normalizes line ends, trailing spaces and blank lines at the ends only', () => {
        expect(normalize('\n    a  \r\nb\rc\n\n')).toBe('    a\nb\nc');
    });
});

describe('the shipped list', () => {
    it('has a licence file for every text a component asks for', () => {
        for (const component of COMPONENTS) {
            for (const name of component.texts) expect(TEXTS).toHaveProperty([name]);
        }
    });

    it('names every Windows file of the installer, the C++ runtime and the sound bank among them', () => {
        const windows = COMPONENTS.flatMap((component) => component.windows);
        for (const name of [
            'avcodec-62.dll',
            'libopenmpt.dll',
            'gme.dll',
            'libvgmstream.dll',
            'sndfile.dll',
            'vcruntime140_1.dll',
            'GeneralUser-GS.sf3',
        ]) {
            expect(windows).toContain(name);
        }
        expect(new Set(windows).size).toBe(windows.length);
    });
});

describe('writing it', () => {
    it('writes the file and says so', () => {
        const written = [];
        const said = [];
        const read = (path) => (path.startsWith('native/') || path.startsWith('assets/') ? `text of ${path}` : '');
        expect(run({ read, write: (text) => written.push(text), say: (text) => said.push(text) })).toBe(0);
        expect(written[0]).toMatch(/^Bitstream: notices of the native libraries and the MIDI sound bank\n/);
        expect(said).toEqual([`ok: NATIVE-NOTICES, ${COMPONENTS.length} components\n`]);
    });

    it('stops when a licence file is missing', () => {
        const said = [];
        const read = (path) => {
            throw new Error(`ENOENT: ${path}`);
        };
        expect(run({ read, write: () => {}, say: (text) => said.push(text) })).toBe(1);
        expect(said[0]).toMatch(/^FAIL native-notices: ENOENT: native\//);
    });

    it('reads the licence files under the repository folder and writes NATIVE-NOTICES there', () => {
        const root = mkdtempSync(join(tmpdir(), 'bitstream-notices-'));
        try {
            for (const path of Object.values(TEXTS)) {
                mkdirSync(dirname(join(root, path)), { recursive: true });
                writeFileSync(join(root, path), `text of ${path}\n`);
            }
            expect(run({ root })).toBe(0);
            expect(readFileSync(join(root, 'NATIVE-NOTICES'), 'utf8')).toContain(
                'text of assets/soundfont/LICENSE.txt',
            );
        } finally {
            rmSync(root, { recursive: true, force: true });
        }
    });
});

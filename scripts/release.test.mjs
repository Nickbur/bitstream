import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
    ASSETS,
    checksums,
    downloadUrl,
    homebrewCask,
    run,
    scoopManifest,
    sha256,
    updateManifest,
    wingetManifests,
} from './release.mjs';

const made = [];

afterEach(() => {
    while (made.length > 0) rmSync(made.pop(), { recursive: true, force: true });
});

/** A release folder with every package, each holding its own name, and a signature per updater package. */
function releaseFolder({ skip = [] } = {}) {
    const folder = mkdtempSync(join(tmpdir(), 'bitstream-release-'));
    made.push(folder);
    for (const file of Object.values(ASSETS)) {
        if (!skip.includes(file)) writeFileSync(join(folder, file), file);
    }
    for (const file of [ASSETS.windowsSetup, ASSETS.macArmApp, ASSETS.macIntelApp]) {
        writeFileSync(join(folder, `${file}.sig`), `signature of ${file}\n`);
    }
    return folder;
}

const fixedNow = () => new Date('2026-12-13T09:30:00.000Z');

describe('update manifest', () => {
    it('lists one download per updater platform, pinned to the version', () => {
        const signatures = {
            [ASSETS.windowsSetup]: 'win-sig',
            [ASSETS.macArmApp]: 'arm-sig',
            [ASSETS.macIntelApp]: 'intel-sig',
        };
        const manifest = updateManifest({ version: '1.2.0', date: '2026-12-13T09:30:00.000Z', signatures });
        expect(manifest.version).toBe('1.2.0');
        expect(Object.keys(manifest.platforms)).toEqual(['windows-x86_64', 'macos-aarch64', 'macos-x86_64']);
        expect(manifest.platforms['windows-x86_64']).toEqual({
            url: 'https://github.com/Nickbur/bitstream/releases/download/v1.2.0/Bitstream-win-x64.exe',
            signature: 'win-sig',
            format: 'nsis',
        });
        expect(manifest.platforms['macos-aarch64'].format).toBe('app');
    });
});

describe('checksums', () => {
    it('writes sha256sum lines sorted by file name', () => {
        expect(checksums({ 'b.dmg': 'bb', 'a.exe': 'aa' })).toBe('aa  a.exe\nbb  b.dmg\n');
        expect(sha256('Bitstream')).toMatch(/^[0-9a-f]{64}$/);
    });
});

describe('package manager manifests', () => {
    it('points Scoop at the portable ZIP and lets it follow GitHub releases', () => {
        const manifest = JSON.parse(scoopManifest({ version: '1.2.0', hash: 'abc' }));
        expect(manifest.architecture['64bit']).toEqual({
            url: downloadUrl('1.2.0', ASSETS.windowsPortable),
            hash: 'abc',
        });
        expect(manifest.shortcuts).toEqual([['bitstream.exe', 'Bitstream']]);
        expect(manifest.autoupdate.architecture['64bit'].url).toContain('/v$version/');
    });

    it('puts bitstream-do on the PATH and clears the way before Scoop removes the files', () => {
        const manifest = JSON.parse(scoopManifest({ version: '1.2.0', hash: 'abc' }));
        expect(manifest.bin).toEqual(['bitstream-do.exe']);
        const [quit, mcp, skill] = manifest.pre_uninstall;
        expect(quit).toContain('"$dir\\bitstream.exe" -ArgumentList \'--quit\'');
        expect(quit).toMatch(/^Start-Process -Wait /);
        expect(mcp).toContain('Get-Process bitstream-do');
        expect(skill).toContain("'--remove-skill'");
    });

    it('gives the cask one disk image per architecture and removes its data on zap', () => {
        const cask = homebrewCask({ version: '1.2.0', armHash: 'arm', intelHash: 'intel' });
        expect(cask).toContain('version "1.2.0"');
        expect(cask).toContain('sha256 arm:   "arm",');
        expect(cask).toContain('intel: "intel"');
        expect(cask).toContain('Bitstream-mac-#{arch}.dmg');
        expect(cask).toContain('~/Library/Application Support/net.burakov.Bitstream');
    });

    it('leaves upgrades to the app, puts bitstream-do on the PATH and takes the AI guide away', () => {
        const cask = homebrewCask({ version: '1.2.0', armHash: 'arm', intelHash: 'intel' });
        expect(cask).toContain('auto_updates true');
        expect(cask).toContain('binary "#{appdir}/Bitstream.app/Contents/MacOS/bitstream-do"');
        expect(cask).toContain('executable:   "#{appdir}/Bitstream.app/Contents/MacOS/bitstream"');
        expect(cask).toContain('args:         ["--remove-skill"]');
    });

    it('describes a per-user NSIS installer to winget, with an upper-case hash', () => {
        const files = wingetManifests({ version: '1.2.0', hash: 'abcdef', date: '2026-12-13' });
        expect(Object.keys(files)).toEqual([
            'burakov.Bitstream.yaml',
            'burakov.Bitstream.installer.yaml',
            'burakov.Bitstream.locale.en-US.yaml',
        ]);
        const installer = files['burakov.Bitstream.installer.yaml'];
        expect(installer).toContain('InstallerType: nullsoft');
        expect(installer).toContain('Scope: user');
        expect(installer).toContain('InstallerSha256: ABCDEF');
        expect(installer).toContain('ReleaseDate: 2026-12-13');
        expect(files['burakov.Bitstream.locale.en-US.yaml']).toContain(
            'ReleaseNotesUrl: https://github.com/Nickbur/bitstream/releases/tag/v1.2.0',
        );
    });
});

describe('run', () => {
    it('writes the manifest, the checksums and every package manager file', () => {
        const folder = releaseFolder();
        const lines = [];
        expect(run([folder, '1.2.0'], { write: (text) => lines.push(text), now: fixedNow })).toBe(0);
        expect(lines.join('')).toMatch(/^ok release: 1\.2\.0, 6 packages/);

        const manifest = JSON.parse(readFileSync(join(folder, 'latest.json'), 'utf8'));
        expect(manifest.pub_date).toBe('2026-12-13T09:30:00.000Z');
        expect(manifest.platforms['windows-x86_64'].signature).toBe(`signature of ${ASSETS.windowsSetup}`);

        const sums = readFileSync(join(folder, 'SHA256SUMS.txt'), 'utf8');
        expect(sums).toContain(`${sha256(ASSETS.windowsSetup)}  ${ASSETS.windowsSetup}`);
        expect(sums.trim().split('\n')).toHaveLength(6);

        const scoop = JSON.parse(readFileSync(join(folder, 'packaging', 'scoop', 'bitstream.json'), 'utf8'));
        expect(scoop.architecture['64bit'].hash).toBe(sha256(ASSETS.windowsPortable));
        expect(readFileSync(join(folder, 'packaging', 'homebrew', 'bitstream.rb'), 'utf8')).toContain(
            sha256(ASSETS.macIntelDmg),
        );
        expect(readFileSync(join(folder, 'packaging', 'winget', 'burakov.Bitstream.installer.yaml'), 'utf8')).toContain(
            sha256(ASSETS.windowsSetup).toUpperCase(),
        );
    });

    it('refuses a folder with a package missing', () => {
        const folder = releaseFolder({ skip: [ASSETS.macIntelDmg] });
        const lines = [];
        expect(run([folder, '1.2.0'], { write: (text) => lines.push(text) })).toBe(1);
        expect(lines.join('')).toContain(`missing in ${folder}: ${ASSETS.macIntelDmg}`);
    });

    it('refuses a missing folder or a version that is not x.y.z', () => {
        const lines = [];
        const write = (text) => lines.push(text);
        expect(run([], { write })).toBe(1);
        expect(run(['dist', 'v1.2'], { write })).toBe(1);
        expect(lines.join('')).toContain('usage: node scripts/release.mjs <folder> <version, like 1.2.0>');
    });

    it('runs from the command line, as the release workflow calls it', async () => {
        const folder = releaseFolder();
        const argv = process.argv;
        const exitCode = process.exitCode;
        process.argv = [argv[0], fileURLToPath(new URL('./release.mjs', import.meta.url)), folder, '1.2.0'];
        try {
            vi.resetModules();
            await import('./release.mjs');
            expect(process.exitCode).toBe(0);
            expect(existsSync(join(folder, 'latest.json'))).toBe(true);
        } finally {
            process.argv = argv;
            process.exitCode = exitCode;
        }
    });
});

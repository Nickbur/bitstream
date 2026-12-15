import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
    closure,
    crtFolder,
    isSystemLibrary,
    isVcRuntime,
    macPackagerConfig,
    otoolDependencies,
    otoolRpaths,
    peImports,
    run,
    stem,
    system,
    unnoticed,
    vcRedist,
} from './stage-native.mjs';

/**
 * A minimal PE file whose import table names `imports` and whose delay-import table names `delayed`: the
 * DOS stub's pointer, the PE signature, a COFF header with one section, an optional header with its data
 * directories, and the tables in that section.
 */
function fakePe(imports, delayed = [], { pe32 = false } = {}) {
    const optionalSize = (pe32 ? 96 : 112) + 16 * 8;
    const table = 0x58 + optionalSize;
    const raw = 0x200;
    const base = 0x1000;
    const data = Buffer.alloc(0x400);
    let at = 0;
    const importAt = at;
    at += (imports.length + 1) * 20;
    const delayAt = at;
    at += (delayed.length + 1) * 32;
    const names = [...imports, ...delayed].map((name) => {
        const offset = at;
        data.write(`${name}\0`, offset, 'latin1');
        at += name.length + 1;
        return offset;
    });
    imports.forEach((_, i) => data.writeUInt32LE(base + names[i], importAt + i * 20 + 12));
    delayed.forEach((_, i) => data.writeUInt32LE(base + names[imports.length + i], delayAt + i * 32 + 4));

    const file = Buffer.alloc(raw + data.length);
    file.write('MZ', 0, 'latin1');
    file.writeUInt32LE(0x40, 0x3c);
    file.write('PE\0\0', 0x40, 'latin1');
    file.writeUInt16LE(0x8664, 0x44);
    file.writeUInt16LE(1, 0x46);
    file.writeUInt16LE(optionalSize, 0x54);
    file.writeUInt16LE(pe32 ? 0x10b : 0x20b, 0x58);
    const directories = 0x58 + (pe32 ? 96 : 112);
    if (imports.length > 0) file.writeUInt32LE(base + importAt, directories + 8);
    if (delayed.length > 0) file.writeUInt32LE(base + delayAt, directories + 13 * 8);
    file.write('.idata', table, 'latin1');
    file.writeUInt32LE(data.length, table + 8);
    file.writeUInt32LE(base, table + 12);
    file.writeUInt32LE(data.length, table + 16);
    file.writeUInt32LE(raw, table + 20);
    data.copy(file, raw);
    return file;
}

describe('PE imports', () => {
    it('reads the imported and the delay-loaded DLLs of a 64-bit file', () => {
        const file = fakePe(['avcodec-62.dll', 'KERNEL32.dll'], ['gme.dll']);
        expect(peImports(file)).toEqual(['avcodec-62.dll', 'KERNEL32.dll', 'gme.dll']);
    });

    it('reads a 32-bit file and one that imports nothing', () => {
        expect(peImports(fakePe(['msvcrt.dll'], [], { pe32: true }))).toEqual(['msvcrt.dll']);
        expect(peImports(fakePe([]))).toEqual([]);
    });

    it('refuses what is not a PE file', () => {
        expect(() => peImports(Buffer.from('#!/bin/sh\n'.padEnd(80, ' ')))).toThrow('not a PE file');
        const noSignature = fakePe(['a.dll']);
        noSignature.write('XX', 0x40, 'latin1');
        expect(() => peImports(noSignature)).toThrow('not a PE file');
        const outside = fakePe(['a.dll']);
        outside.writeUInt32LE(0x9000, 0x58 + 112 + 8);
        expect(() => peImports(outside)).toThrow('in no section');
    });
});

describe('what ships', () => {
    it('follows what each library loads, once each, and skips the system', () => {
        const loads = {
            'bitstream.exe': ['avcodec-62.dll', 'KERNEL32.dll', 'gme.dll'],
            'avcodec-62.dll': ['avutil-60.dll', 'swresample-6.dll', 'kernel32.dll'],
            'swresample-6.dll': ['avutil-60.dll'],
            'gme.dll': ['VCRUNTIME140.dll'],
            'avutil-60.dll': [],
            'VCRUNTIME140.dll': [],
        };
        const found = closure('bitstream.exe', {
            dependencies: (file) => loads[file],
            locate: (name) => (/kernel32/i.test(name) ? null : name),
        });
        expect(found.map(({ name }) => name)).toEqual([
            'avcodec-62.dll',
            'gme.dll',
            'avutil-60.dll',
            'swresample-6.dll',
            'VCRUNTIME140.dll',
        ]);
    });

    it("knows Microsoft's C++ runtime by name", () => {
        for (const name of ['msvcp140.dll', 'VCRUNTIME140.dll', 'vcruntime140_1.dll', 'MSVCP140_ATOMIC_WAIT.dll']) {
            expect(isVcRuntime(name)).toBe(true);
        }
        expect(isVcRuntime('msvcrt.dll')).toBe(false);
        expect(isVcRuntime('ucrtbase.dll')).toBe(false);
    });

    it('asks the notices for each file without its version and extension', () => {
        expect(stem('avcodec-62.dll')).toBe('avcodec');
        expect(stem('libcelt-0061.dll')).toBe('libcelt');
        expect(stem('vcruntime140_1.dll')).toBe('vcruntime140_1');
        expect(stem('avcodec-vgmstream-63.dll')).toBe('avcodec-vgmstream');
        expect(stem('libavcodec.62.dylib')).toBe('libavcodec');
        expect(stem('libFLAC.14.dylib')).toBe('libFLAC');
        expect(unnoticed(['avcodec-62.dll', 'gme.dll', 'libFLAC.14.dylib'], 'Files: avcodec-62.dll, libflac')).toEqual([
            'gme.dll',
        ]);
    });
});

describe("Visual Studio's redistributable", () => {
    const redist = join('R:', 'Redist', 'MSVC');
    const tree = {
        [redist]: ['14.29.30133', '14.44.35112', 'v143'],
        [join(redist, '14.44.35112', 'x64')]: ['Microsoft.VC143.CRT', 'Microsoft.VC143.OpenMP'],
        [join(redist, '14.29.30133', 'x64')]: ['Microsoft.VC142.CRT'],
    };
    const io = {
        list: (path) => tree[path] ?? [],
        exists: (path) => path in tree,
    };

    it('takes the newest version folder that has the runtime', () => {
        expect(crtFolder(redist, io)).toBe(join(redist, '14.44.35112', 'x64', 'Microsoft.VC143.CRT'));
    });

    it('also takes a version folder itself, and finds none in an empty one', () => {
        const version = join(redist, '14.29.30133');
        expect(crtFolder(version, io)).toBe(join(version, 'x64', 'Microsoft.VC142.CRT'));
        expect(crtFolder(join('R:', 'Empty'), io)).toBeNull();
    });

    it("is the developer prompt's folder, else the newest install vswhere names", () => {
        expect(vcRedist({ env: { VCToolsRedistDir: 'D:\\VS\\Redist\\14.44' }, exists: () => false })).toBe(
            'D:\\VS\\Redist\\14.44',
        );
        const env = { 'ProgramFiles(x86)': 'C:\\PF86' };
        const vswhere = join('C:\\PF86', 'Microsoft Visual Studio', 'Installer', 'vswhere.exe');
        const exec = (program, args) => {
            expect(program).toBe(vswhere);
            expect(args).toContain('installationPath');
            expect(args).toContain('Microsoft.VisualStudio.Component.VC.Tools.x86.x64');
            return 'C:\\BuildTools\r\n';
        };
        expect(vcRedist({ env, exec, exists: (path) => path === vswhere })).toBe(
            join('C:\\BuildTools', 'VC', 'Redist', 'MSVC'),
        );
        expect(vcRedist({ env, exec: () => '\r\n', exists: () => true })).toBeNull();
        expect(vcRedist({ env: {}, exists: () => false })).toBeNull();
    });
});

describe('otool', () => {
    it('lists what a library loads without its own name', () => {
        const output = [
            '/x/libavformat.62.dylib:',
            '\t@rpath/libavformat.62.dylib (compatibility version 62.0.0, current version 62.3.100)',
            '\t@rpath/libavcodec.62.dylib (compatibility version 62.0.0, current version 62.11.100)',
            '\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)',
            '',
        ].join('\n');
        expect(otoolDependencies(output, 'libavformat.62.dylib')).toEqual([
            '@rpath/libavcodec.62.dylib',
            '/usr/lib/libSystem.B.dylib',
        ]);
        expect(otoolDependencies(output, null)).toHaveLength(3);
    });

    it('reads the search paths and tells the system libraries', () => {
        const output = [
            'Load command 20',
            '          cmd LC_RPATH',
            '      cmdsize 32',
            '         path @executable_path (offset 12)',
            'Load command 21',
            '         path /Users/dev/bitstream/native/ffmpeg/lib (offset 12)',
        ].join('\n');
        expect(otoolRpaths(output)).toEqual(['@executable_path', '/Users/dev/bitstream/native/ffmpeg/lib']);
        expect(isSystemLibrary('/usr/lib/libz.1.dylib')).toBe(true);
        expect(isSystemLibrary('/System/Library/Frameworks/CoreAudio.framework/CoreAudio')).toBe(true);
        expect(isSystemLibrary('/opt/homebrew/opt/mpg123/lib/libmpg123.0.dylib')).toBe(false);
    });

    it("gives cargo-packager Cargo.toml's settings with absolute paths and the libraries", () => {
        const config = macPackagerConfig({
            packager: {
                'product-name': 'Bitstream',
                'out-dir': 'target/packages',
                icons: ['assets/icon.png'],
                resources: [
                    'NATIVE-NOTICES',
                    { src: 'assets/soundfont/GeneralUser-GS.sf3', target: 'GeneralUser-GS.sf3' },
                ],
                macos: { 'signing-identity': 'Developer ID Application' },
            },
            name: 'bitstream',
            version: '1.0.0',
            description: 'An audio player',
            authors: ['burakov'],
            root: '/repo',
            binaries: '/repo/target/aarch64-apple-darwin/release',
            frameworks: ['/repo/target/package/macos/libavcodec.62.dylib'],
        });
        expect(config['out-dir']).toBe(join('/repo', 'target/packages'));
        expect(config.icons).toEqual([join('/repo', 'assets/icon.png')]);
        expect(config.resources[0]).toBe(join('/repo', 'NATIVE-NOTICES'));
        expect(config.resources[1]).toEqual({
            src: join('/repo', 'assets/soundfont/GeneralUser-GS.sf3'),
            target: 'GeneralUser-GS.sf3',
        });
        expect(config.macos).toEqual({
            'signing-identity': 'Developer ID Application',
            frameworks: ['/repo/target/package/macos/libavcodec.62.dylib'],
        });
        expect(config['binaries-dir']).toBe('/repo/target/aarch64-apple-darwin/release');
        expect(config['product-name']).toBe('Bitstream');
    });
});

/** A machine in memory: files with their bytes, folder listings, and a record of what the script did. */
function machine({ platform, files, folders, env = {}, exec = () => '' }) {
    const done = { copied: [], written: {}, reset: [], exec: [] };
    const io = {
        platform,
        env,
        read: (path) => files[path],
        text: (path) => String(files[path]),
        list: (path) => folders[path] ?? [],
        exists: (path) => path in files || path in folders,
        copy: (from, to) => done.copied.push([from, to]),
        write: (path, text) => {
            done.written[path] = text;
        },
        reset: (path) => done.reset.push(path),
        exec: (program, args) => {
            done.exec.push([program, ...args]);
            return exec(program, args);
        },
    };
    return { io, done };
}

describe('staging on Windows', () => {
    const root = resolve('/repo');
    const release = join(root, 'target', 'release');
    const crt = join('C:\\VS', 'x64', 'Microsoft.VC143.CRT');
    const files = (notices) => ({
        [join(release, 'bitstream.exe')]: fakePe(['avcodec-62.dll', 'KERNEL32.dll', 'gme.dll']),
        [join(release, 'avcodec-62.dll')]: fakePe(['avutil-60.dll', 'msvcrt.dll']),
        [join(release, 'avutil-60.dll')]: fakePe(['bcrypt.dll']),
        [join(release, 'gme.dll')]: fakePe(['MSVCP140.dll', 'VCRUNTIME140.dll']),
        [join(crt, 'msvcp140.dll')]: fakePe(['VCRUNTIME140.dll', 'KERNEL32.dll']),
        [join(crt, 'vcruntime140.dll')]: fakePe(['KERNEL32.dll']),
        [join(root, 'NATIVE-NOTICES')]: notices,
    });
    const folders = {
        [release]: ['bitstream.exe', 'avcodec-62.dll', 'avutil-60.dll', 'avdevice-62.dll', 'gme.dll'],
        'C:\\VS': [],
        [join('C:\\VS', 'x64')]: ['Microsoft.VC143.CRT'],
    };
    const everything = 'avcodec-62.dll avutil-60.dll gme.dll msvcp140.dll vcruntime140.dll';

    it('copies the DLLs the binary loads and the C++ runtime, and nothing else', () => {
        const { io, done } = machine({
            platform: 'win32',
            files: files(everything),
            folders,
            env: { VCToolsRedistDir: 'C:\\VS' },
        });
        const out = [];
        expect(run([], { io, root, write: (text) => out.push(text) })).toBe(0);
        const packaged = join(root, 'target', 'package', 'windows');
        expect(done.reset).toEqual([packaged]);
        expect(done.copied).toEqual([
            [join(release, 'avcodec-62.dll'), join(packaged, 'avcodec-62.dll')],
            [join(release, 'gme.dll'), join(packaged, 'gme.dll')],
            [join(release, 'avutil-60.dll'), join(packaged, 'avutil-60.dll')],
            [join(crt, 'msvcp140.dll'), join(packaged, 'MSVCP140.dll')],
            [join(crt, 'vcruntime140.dll'), join(packaged, 'VCRUNTIME140.dll')],
        ]);
        expect(out.join('')).toMatch(/^ok: 5 libraries/);
    });

    it('stops when the notices miss a file', () => {
        const { io, done } = machine({
            platform: 'win32',
            files: files('avcodec-62.dll avutil-60.dll msvcp140.dll vcruntime140.dll'),
            folders,
            env: { VCToolsRedistDir: 'C:\\VS' },
        });
        const out = [];
        expect(run([], { io, root, write: (text) => out.push(text) })).toBe(1);
        expect(out.join('')).toBe("FAIL stage-native: NATIVE-NOTICES doesn't name gme.dll\n");
        expect(done.copied).toEqual([]);
    });

    it('stops without a binary, or without the C++ runtime it needs', () => {
        const out = [];
        const { io } = machine({ platform: 'win32', files: {}, folders: {} });
        expect(run(['target/other'], { io, root, write: (text) => out.push(text) })).toBe(1);
        expect(out.pop()).toMatch(/bitstream\.exe doesn't exist: build first/);

        const noRedist = machine({ platform: 'win32', files: files(everything), folders, env: {} });
        expect(run([], { io: noRedist.io, root, write: (text) => out.push(text) })).toBe(1);
        expect(out.pop()).toMatch(/redistributable folder wasn't found/);

        const partial = files(everything);
        delete partial[join(crt, 'msvcp140.dll')];
        const missing = machine({ platform: 'win32', files: partial, folders, env: { VCToolsRedistDir: 'C:\\VS' } });
        expect(run([], { io: missing.io, root, write: (text) => out.push(text) })).toBe(1);
        expect(out.pop()).toMatch(/MSVCP140\.dll is not in/);
    });
});

describe('staging on macOS', () => {
    const root = resolve('/repo');
    const release = join(root, 'target', 'aarch64-apple-darwin', 'release');
    const binary = join(release, 'bitstream');
    const native = join(root, 'native');
    const packaged = join(root, 'target', 'package', 'macos');
    const ffmpegLib = join(native, 'ffmpeg', 'lib');
    const homebrew = '/opt/homebrew/opt/mpg123/lib/libmpg123.0.dylib';
    const loads = {
        [binary]: ['@rpath/libavcodec.62.dylib', '@rpath/libopenmpt.0.dylib', '/usr/lib/libSystem.B.dylib'],
        [join(ffmpegLib, 'libavcodec.62.dylib')]: ['@rpath/libavcodec.62.dylib', '@loader_path/libavutil.60.dylib'],
        [join(ffmpegLib, 'libavutil.60.dylib')]: ['@rpath/libavutil.60.dylib'],
        [join(native, 'openmpt', 'lib', 'libopenmpt.0.dylib')]: ['/x/libopenmpt.0.dylib', homebrew],
        [homebrew]: ['/opt/homebrew/opt/mpg123/lib/libmpg123.0.dylib'],
        [join(packaged, 'libavcodec.62.dylib')]: ['@rpath/libavcodec.62.dylib', '@loader_path/libavutil.60.dylib'],
        [join(packaged, 'libavutil.60.dylib')]: ['@rpath/libavutil.60.dylib'],
        [join(packaged, 'libopenmpt.0.dylib')]: ['/x/libopenmpt.0.dylib', homebrew],
        [join(packaged, 'libmpg123.0.dylib')]: [homebrew],
    };
    const metadata = {
        packages: [
            {
                name: 'bitstream',
                version: '1.0.0',
                description: 'An audio player',
                authors: ['burakov'],
                metadata: {
                    packager: { 'out-dir': 'target/packages', icons: [], resources: [], macos: {} },
                },
            },
        ],
    };
    const exec = (program, args) => {
        if (program === 'otool' && args[0] === '-L') {
            const file = args[1];
            return [`${file}:`, ...(loads[file] ?? []).map((path) => `\t${path} (compatibility version 1.0.0)`)].join(
                '\n',
            );
        }
        if (program === 'otool' && args[0] === '-l') {
            return `         path @executable_path/../Frameworks (offset 12)\n         path ${ffmpegLib} (offset 12)\n`;
        }
        if (program === 'cargo') return JSON.stringify(metadata);
        return '';
    };
    const setup = (notices) =>
        machine({
            platform: 'darwin',
            files: {
                [binary]: '',
                [join(ffmpegLib, 'libavcodec.62.dylib')]: '',
                [join(ffmpegLib, 'libavutil.60.dylib')]: '',
                [join(native, 'openmpt', 'lib', 'libopenmpt.0.dylib')]: '',
                [join(root, 'NATIVE-NOTICES')]: notices,
            },
            folders: { [native]: ['ffmpeg', 'openmpt'] },
            exec,
        });

    it('stages every library outside the system, renamed to @rpath, and drops the build paths', () => {
        const { io, done } = setup('libavcodec libavutil libopenmpt libmpg123');
        const out = [];
        expect(run(['target/aarch64-apple-darwin/release'], { io, root, write: (text) => out.push(text) })).toBe(0);
        expect(done.copied.map(([, to]) => to)).toEqual([
            join(packaged, 'libavcodec.62.dylib'),
            join(packaged, 'libopenmpt.0.dylib'),
            join(packaged, 'libavutil.60.dylib'),
            join(packaged, 'libmpg123.0.dylib'),
        ]);
        const calls = done.exec.map((call) => call.join(' '));
        expect(calls).toContain(
            `install_name_tool -id @rpath/libmpg123.0.dylib ${join(packaged, 'libmpg123.0.dylib')}`,
        );
        expect(calls).toContain(
            `install_name_tool -change ${homebrew} @rpath/libmpg123.0.dylib ${join(packaged, 'libopenmpt.0.dylib')}`,
        );
        expect(calls).toContain(
            `install_name_tool -change @loader_path/libavutil.60.dylib @rpath/libavutil.60.dylib ${join(packaged, 'libavcodec.62.dylib')}`,
        );
        expect(calls).toContain(`install_name_tool -delete_rpath ${ffmpegLib} ${binary}`);
        expect(calls.some((call) => call.includes('-delete_rpath @executable_path'))).toBe(false);
        expect(calls).toContain(`codesign --force --sign - ${binary}`);
        const config = JSON.parse(done.written[join(root, 'target', 'package', 'macos-packager.json')]);
        expect(config.macos.frameworks).toHaveLength(4);
        expect(config.version).toBe('1.0.0');
        expect(out.join('')).toMatch(/^ok: 4 libraries/);
    });

    it('stops at a library it cannot find, or without a binary', () => {
        const { io } = setup('');
        delete loads[binary];
        loads[binary] = ['@rpath/libgone.1.dylib'];
        const out = [];
        expect(run(['target/aarch64-apple-darwin/release'], { io, root, write: (text) => out.push(text) })).toBe(1);
        expect(out.pop()).toMatch(/@rpath\/libgone\.1\.dylib, loaded by bitstream, is in none of/);

        const empty = machine({ platform: 'darwin', files: {}, folders: {} });
        expect(run([], { io: empty.io, root, write: (text) => out.push(text) })).toBe(1);
        expect(out.pop()).toMatch(/bitstream doesn't exist/);
    });
});

describe('staging on the disk', () => {
    const made = [];
    afterEach(() => {
        while (made.length > 0) rmSync(made.pop(), { recursive: true, force: true });
    });

    it('reads, copies and writes real files', () => {
        const root = mkdtempSync(join(tmpdir(), 'bitstream-stage-'));
        made.push(root);
        const release = join(root, 'target', 'release');
        const crt = join(root, 'redist', 'x64', 'Microsoft.VC143.CRT');
        mkdirSync(release, { recursive: true });
        mkdirSync(crt, { recursive: true });
        writeFileSync(join(release, 'bitstream.exe'), fakePe(['gme.dll', 'KERNEL32.dll']));
        writeFileSync(join(release, 'gme.dll'), fakePe(['VCRUNTIME140.dll']));
        writeFileSync(join(crt, 'vcruntime140.dll'), fakePe(['KERNEL32.dll']));
        writeFileSync(join(root, 'NATIVE-NOTICES'), 'gme.dll vcruntime140.dll');
        const packaged = join(root, 'target', 'package', 'windows');
        mkdirSync(packaged, { recursive: true });
        writeFileSync(join(packaged, 'stale.dll'), 'from an earlier run');
        const io = { ...system, platform: 'win32', env: { VCToolsRedistDir: join(root, 'redist') } };
        expect(run([], { io, root, write: () => {} })).toBe(0);
        expect(readdirSync(packaged).sort()).toEqual(['VCRUNTIME140.dll', 'gme.dll']);
        expect(existsSync(join(packaged, 'stale.dll'))).toBe(false);
        expect(system.exec(process.execPath, ['-e', 'process.stdout.write("ran")'])).toBe('ran');
        system.write(join(root, 'written.txt'), 'text');
        expect(system.text(join(root, 'written.txt'))).toBe('text');
    });
});

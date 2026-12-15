// Puts the native libraries a Bitstream package ships into target/package (BUILD.md, "Packages and releases";
// spec 10): the DLLs (dylibs on macOS) the player's binary loads and what those load in turn, nothing else. The
// libraries' folders in native/ hold more (FFmpeg's unused libraries, programs, import libraries), and build.rs
// puts every DLL next to the binary for development.
//
//     node scripts/stage-native.mjs [folder of the release binary, default target/release]
//
// Windows: the imports are read from the PE files themselves. A DLL found next to the binary is shipped; so is
// Microsoft's C++ runtime (owner's choice E4-G3), taken from Visual Studio's redistributable folder; the rest are
// Windows' own. cargo-packager's `resources` in Cargo.toml take target/package/windows/* into the installer.
//
// macOS (not run on a Mac yet): `otool` lists what the binary and each library load; everything outside the
// system goes into target/package/macos, named @rpath/<file>, and the binary loses the build machine's search
// paths. The script then writes target/package/macos-packager.json, Cargo.toml's packager settings with those
// files as `frameworks` (cargo-packager copies them into Contents/Frameworks and signs them), for
// `cargo packager --config target/package/macos-packager.json`.
//
// Every shipped file has to be named in NATIVE-NOTICES, or the script stops: a library without its licence
// notice must never reach a package.

import { execFileSync } from 'node:child_process';
import {
    chmodSync,
    copyFileSync,
    existsSync,
    mkdirSync,
    readFileSync,
    readdirSync,
    rmSync,
    writeFileSync,
} from 'node:fs';
import { basename, dirname, isAbsolute, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

/** Microsoft's C++ runtime DLLs, shipped next to the binary rather than looked for in Windows. */
export function isVcRuntime(name) {
    return /^(msvcp140(_\w+)?|vcruntime140(_\d)?|concrt140|vccorlib140)\.dll$/i.test(name);
}

/** The NUL-terminated ASCII string at `offset`. */
function cString(buffer, offset) {
    const end = buffer.indexOf(0, offset);
    return buffer.toString('latin1', offset, end < 0 ? buffer.length : end);
}

/** The names of the DLLs a PE file (EXE or DLL) imports, the delay-loaded ones included, in file order. */
export function peImports(buffer) {
    if (buffer.length < 0x40 || buffer.toString('latin1', 0, 2) !== 'MZ') throw new Error('not a PE file');
    const pe = buffer.readUInt32LE(0x3c);
    if (buffer.toString('latin1', pe, pe + 4) !== 'PE\0\0') throw new Error('not a PE file');
    const coff = pe + 4;
    const sections = buffer.readUInt16LE(coff + 2);
    const optionalSize = buffer.readUInt16LE(coff + 16);
    const optional = coff + 20;
    const magic = buffer.readUInt16LE(optional);
    const directories = optional + (magic === 0x20b ? 112 : 96);
    const table = optional + optionalSize;
    const toOffset = (rva) => {
        for (let i = 0; i < sections; i++) {
            const section = table + i * 40;
            const virtualSize = buffer.readUInt32LE(section + 8);
            const virtualAddress = buffer.readUInt32LE(section + 12);
            const rawSize = buffer.readUInt32LE(section + 16);
            const rawPointer = buffer.readUInt32LE(section + 20);
            if (rva >= virtualAddress && rva < virtualAddress + Math.max(virtualSize, rawSize)) {
                return rva - virtualAddress + rawPointer;
            }
        }
        throw new Error(`address ${rva} is in no section`);
    };
    const names = [];
    // Directory 1: imports, 20-byte descriptors with the name at 12. Directory 13: delay imports, 32-byte
    // descriptors with the name at 4. Both end with a descriptor of zeros.
    for (const [index, size, nameAt] of [
        [1, 20, 12],
        [13, 32, 4],
    ]) {
        const rva = buffer.readUInt32LE(directories + index * 8);
        if (rva === 0) continue;
        for (let descriptor = toOffset(rva); ; descriptor += size) {
            const nameRva = buffer.readUInt32LE(descriptor + nameAt);
            if (nameRva === 0) break;
            names.push(cString(buffer, toOffset(nameRva)));
        }
    }
    return names;
}

/**
 * Everything `start` loads, directly or through what it loads: `dependencies(file)` names what a file loads
 * (a DLL's name, or a dylib's install name such as `@rpath/libavcodec.62.dylib`), `locate(dependency, from)`
 * gives the file to ship for it or null for the system's own. Returns `[{ name, path }]` in the order found,
 * named by the file name alone, each once (compared without case).
 */
export function closure(start, { dependencies, locate }) {
    const found = new Map();
    const queue = [start];
    while (queue.length > 0) {
        const file = queue.shift();
        for (const dependency of dependencies(file)) {
            const name = dependency.split('/').pop();
            const key = name.toLowerCase();
            if (found.has(key)) continue;
            const path = locate(dependency, file);
            if (!path) continue;
            found.set(key, { name, path });
            queue.push(path);
        }
    }
    return [...found.values()];
}

/** The file name a notice has to mention: without the version and the extension. */
export function stem(name) {
    return name
        .replace(/\.(dll|dylib)$/i, '')
        .replace(/(\.\d+)+$/, '')
        .replace(/-\d+$/, '');
}

/** The shipped files NATIVE-NOTICES doesn't name. */
export function unnoticed(names, notices) {
    const text = notices.toLowerCase();
    return names.filter((name) => !text.includes(stem(name).toLowerCase()));
}

/** The newest Microsoft.VC*.CRT folder of a Visual Studio redistributable folder (`...\VC\Redist\MSVC`). */
export function crtFolder(redist, { list, exists }) {
    const numbers = (text) => text.split(/\D+/).filter(Boolean).map(Number);
    const newer = (a, b) => {
        const [x, y] = [numbers(a), numbers(b)];
        for (let i = 0; i < Math.max(x.length, y.length); i++) {
            if ((x[i] ?? 0) !== (y[i] ?? 0)) return (y[i] ?? 0) - (x[i] ?? 0);
        }
        return 0;
    };
    const candidates = [];
    const versions = exists(join(redist, 'x64')) ? [''] : list(redist).sort(newer);
    for (const version of versions) {
        const x64 = join(redist, version, 'x64');
        if (!exists(x64)) continue;
        for (const crt of list(x64)
            .filter((name) => /^Microsoft\.VC\d+\.CRT$/i.test(name))
            .sort(newer)) {
            candidates.push(join(x64, crt));
        }
    }
    return candidates[0] ?? null;
}

/** Visual Studio's redistributable folder: the developer prompt's variable, else the one vswhere finds. */
export function vcRedist({ env, exec, exists }) {
    if (env.VCToolsRedistDir) return env.VCToolsRedistDir;
    const vswhere = join(
        env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)',
        'Microsoft Visual Studio',
        'Installer',
        'vswhere.exe',
    );
    if (!exists(vswhere)) return null;
    // The newest install with the C++ build tools, which carry the redistributable; a Visual Studio without
    // them may be newer.
    const install = exec(vswhere, [
        '-latest',
        '-products',
        '*',
        '-requires',
        'Microsoft.VisualStudio.Component.VC.Tools.x86.x64',
        '-property',
        'installationPath',
    ]).trim();
    return install ? join(install, 'VC', 'Redist', 'MSVC') : null;
}

/** The dependencies `otool -L` prints, without the file's own name (a library's first line). */
export function otoolDependencies(output, ownName) {
    return output
        .split('\n')
        .slice(1)
        .map((line) => line.trim().replace(/\s+\(compatibility version.*$/, ''))
        .filter(Boolean)
        .filter((path) => !ownName || basename(path) !== ownName);
}

/** The LC_RPATH entries `otool -l` prints. */
export function otoolRpaths(output) {
    return [...output.matchAll(/^\s*path (.+?) \(offset \d+\)$/gm)].map((match) => match[1]);
}

/** Whether a macOS library belongs to the system, which every Mac has. */
export function isSystemLibrary(path) {
    return /^\/(usr\/lib|System)\//.test(path);
}

/** cargo-packager's settings for macOS: Cargo.toml's, with every path absolute and the staged libraries. */
export function macPackagerConfig({ packager, name, version, description, authors, root, binaries, frameworks }) {
    const absolute = (path) => (isAbsolute(path) ? path : join(root, path));
    return {
        ...packager,
        name,
        version,
        description,
        authors,
        'binaries-dir': binaries,
        'out-dir': absolute(packager['out-dir']),
        icons: packager.icons.map(absolute),
        resources: packager.resources.map((resource) =>
            typeof resource === 'string' ? absolute(resource) : { ...resource, src: absolute(resource.src) },
        ),
        macos: { ...packager.macos, frameworks },
    };
}

/** The real input and output; tests pass their own. */
export const system = {
    read: (path) => readFileSync(path),
    text: (path) => readFileSync(path, 'utf8'),
    list: (path) => readdirSync(path),
    exists: existsSync,
    copy: (from, to) => {
        copyFileSync(from, to);
        chmodSync(to, 0o755);
    },
    write: writeFileSync,
    reset: (path) => {
        rmSync(path, { recursive: true, force: true });
        mkdirSync(path, { recursive: true });
    },
    exec: (program, args) => execFileSync(program, args, { encoding: 'utf8' }),
    env: process.env,
    platform: process.platform,
};

function stageWindows({ binaries, io }) {
    const exe = join(binaries, 'bitstream.exe');
    if (!io.exists(exe)) throw new Error(`${exe} doesn't exist: build first (cargo build --release)`);
    const beside = new Map(io.list(binaries).map((name) => [name.toLowerCase(), join(binaries, name)]));
    let crt;
    const runtime = () => {
        if (crt === undefined) {
            const redist = vcRedist(io);
            crt = redist && io.exists(redist) ? crtFolder(redist, io) : null;
            if (!crt) throw new Error("Visual Studio's C++ redistributable folder wasn't found (VCToolsRedistDir)");
        }
        return crt;
    };
    return closure(exe, {
        dependencies: (file) => peImports(io.read(file)),
        locate: (name) => {
            if (beside.has(name.toLowerCase())) return beside.get(name.toLowerCase());
            if (!isVcRuntime(name)) return null;
            const path = join(runtime(), name.toLowerCase());
            if (!io.exists(path)) throw new Error(`${name} is not in ${runtime()}`);
            return path;
        },
    });
}

function stageMac({ binaries, out, io, root }) {
    const binary = join(binaries, 'bitstream');
    if (!io.exists(binary)) throw new Error(`${binary} doesn't exist: build first (cargo build --release)`);
    const native = join(root, 'native');
    const searched = [binaries, ...io.list(native).map((folder) => join(native, folder, 'lib'))];
    const locate = (path, from) => {
        if (isSystemLibrary(path)) return null;
        const leaf = basename(path);
        if (path.startsWith('@loader_path/')) return join(dirname(from), path.slice('@loader_path/'.length));
        if (path.startsWith('@rpath/') || path.startsWith('@executable_path/')) {
            const folder = searched.find((dir) => io.exists(join(dir, leaf)));
            if (!folder) throw new Error(`${path}, loaded by ${basename(from)}, is in none of ${searched.join(', ')}`);
            return join(folder, leaf);
        }
        return path;
    };
    const libraries = closure(binary, {
        dependencies: (file) =>
            otoolDependencies(io.exec('otool', ['-L', file]), file === binary ? null : basename(file)),
        locate,
    });
    // Each staged library names itself and what it loads @rpath/<file>; the binary finds them in
    // Contents/Frameworks (build.rs) and loses the build machine's folders.
    const relink = (file, own) => {
        if (own) io.exec('install_name_tool', ['-id', `@rpath/${own}`, file]);
        for (const dependency of otoolDependencies(io.exec('otool', ['-L', file]), own)) {
            if (isSystemLibrary(dependency) || dependency.startsWith('@rpath/')) continue;
            io.exec('install_name_tool', ['-change', dependency, `@rpath/${basename(dependency)}`, file]);
        }
    };
    const staged = [];
    for (const { name, path } of libraries) {
        const target = join(out, name);
        io.copy(path, target);
        relink(target, name);
        io.exec('codesign', ['--force', '--sign', '-', target]);
        staged.push({ name, path: target });
    }
    relink(binary, null);
    for (const rpath of otoolRpaths(io.exec('otool', ['-l', binary]))) {
        if (!rpath.startsWith('@')) io.exec('install_name_tool', ['-delete_rpath', rpath, binary]);
    }
    io.exec('codesign', ['--force', '--sign', '-', binary]);
    const metadata = JSON.parse(
        io.exec('cargo', [
            'metadata',
            '--no-deps',
            '--format-version',
            '1',
            '--manifest-path',
            join(root, 'Cargo.toml'),
        ]),
    );
    const pkg = metadata.packages.find((p) => p.name === 'bitstream');
    const config = macPackagerConfig({
        packager: pkg.metadata.packager,
        name: pkg.name,
        version: pkg.version,
        description: pkg.description,
        authors: pkg.authors,
        root,
        binaries,
        frameworks: staged.map(({ path }) => path),
    });
    io.write(join(dirname(out), 'macos-packager.json'), `${JSON.stringify(config, null, 4)}\n`);
    return staged;
}

/** Stages the libraries; returns the exit code. */
export function run(argv, { io = system, write = (text) => process.stdout.write(text), root = ROOT } = {}) {
    const binaries = resolve(root, argv[0] ?? join('target', 'release'));
    const mac = io.platform === 'darwin';
    const out = join(root, 'target', 'package', mac ? 'macos' : 'windows');
    try {
        io.reset(out);
        const libraries = mac ? stageMac({ binaries, out, io, root }) : stageWindows({ binaries, io });
        const missing = unnoticed(
            libraries.map(({ name }) => name),
            io.text(join(root, 'NATIVE-NOTICES')),
        );
        if (missing.length > 0) {
            write(`FAIL stage-native: NATIVE-NOTICES doesn't name ${missing.join(', ')}\n`);
            return 1;
        }
        if (!mac) for (const { name, path } of libraries) io.copy(path, join(out, name));
        write(`ok: ${libraries.length} libraries in ${out}: ${libraries.map(({ name }) => name).join(', ')}\n`);
        return 0;
    } catch (error) {
        write(`FAIL stage-native: ${error.message}\n`);
        return 1;
    }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    process.exitCode = run(process.argv.slice(2));
}

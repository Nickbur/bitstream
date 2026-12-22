// The Rust half of the coverage gate (spec 14, `npm run build`): reads the JSON summary of `cargo llvm-cov` and fails
// below 80% of the lines and regions of all the code, or below 90% in one of the logic groups the spec names: the
// decoding pipeline, the playlist and CUE, the equalizer, the spectrum bands, the control from outside. Each group
// counts its files together.
// Nothing is left out of the count: the window's drawing code has its off-screen window tests (owner's choice E4-G1).
//
//     node scripts/coverage-check.mjs target/llvm-cov-summary.json

import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export const TOTAL = 80;
export const LOGIC = 90;

/**
 * The logic groups of spec 14, by the files under src/. The decoding pipeline is the audio folder without the
 * output devices (WASAPI exclusive mode, cpal's stream and the device list, which play on the machine's own device)
 * and without the tests' own helpers. The control from outside is without what starts the player on the user's desktop
 * and without the console program's one line of main.
 */
export const GROUPS = [
    {
        name: 'decoding pipeline',
        files: [/^audio\//],
        except: [/^audio\/(exclusive|output|devices|fixtures|tunes|station|tests)\.rs$/],
    },
    { name: 'playlist and CUE', files: [/^playlist\//], except: [] },
    { name: 'equalizer', files: [/^eq\.rs$/, /^audio\/equalizer\.rs$/, /^audio\/limiter\.rs$/], except: [] },
    { name: 'spectrum bands', files: [/^vis\.rs$/], except: [] },
    {
        name: 'control from outside',
        files: [/^crates\/(outside|commands)\//],
        except: [/^crates\/outside\/start\.rs$/, /^crates\/commands\/main\.rs$/],
    },
    // Apart from the crates, so a report that misses them (cargo llvm-cov without --workspace) fails.
    { name: 'commands in the player', files: [/^ui\/from_outside\//], except: [] },
];

/** A file's path from src/, with forward slashes: `audio/chain.rs`; one of a crate says which: `crates/outside/wire.rs`. */
export function sourcePath(filename) {
    const path = filename.replace(/\\/g, '/');
    const at = path.lastIndexOf('/src/');
    if (at < 0) return path;
    const crate = /(?:^|\/)(crates\/[^/]+)$/.exec(path.slice(0, at));
    const file = path.slice(at + '/src/'.length);
    return crate ? `${crate[1]}/${file}` : file;
}

/** Lines and regions of `files` added up, with their percentages. */
export function sum(files) {
    const total = { lines: { count: 0, covered: 0 }, regions: { count: 0, covered: 0 } };
    for (const file of files) {
        for (const kind of ['lines', 'regions']) {
            total[kind].count += file.summary[kind].count;
            total[kind].covered += file.summary[kind].covered;
        }
    }
    for (const kind of ['lines', 'regions']) {
        const { count, covered } = total[kind];
        total[kind].percent = count === 0 ? 100 : (100 * covered) / count;
    }
    return total;
}

export function inGroup(group, path) {
    return group.files.some((pattern) => pattern.test(path)) && !group.except.some((pattern) => pattern.test(path));
}

/** The verdict on a summary: lines of text, and whether everything held. */
export function check(report) {
    const files = report.data
        .flatMap((data) => data.files)
        .map((file) => ({ ...file, path: sourcePath(file.filename) }));
    const lines = [];
    let ok = true;
    const judge = (name, total, floor) => {
        const failed = ['lines', 'regions'].filter((kind) => total[kind].percent < floor);
        if (failed.length > 0) ok = false;
        const figures = `lines ${total.lines.percent.toFixed(2)}% of ${total.lines.count}, regions ${total.regions.percent.toFixed(2)}% of ${total.regions.count}`;
        lines.push(`${failed.length > 0 ? 'FAIL' : 'ok'}: ${name}: ${figures} (at least ${floor}%)`);
    };
    judge(`all ${files.length} files`, sum(files), TOTAL);
    for (const group of GROUPS) {
        const members = files.filter((file) => inGroup(group, file.path));
        if (members.length === 0) {
            ok = false;
            lines.push(`FAIL: ${group.name}: no file matches, the group's patterns are out of date`);
            continue;
        }
        judge(`${group.name}, ${members.length} files`, sum(members), LOGIC);
    }
    return { ok, lines };
}

/** Returns the exit code. */
export function run(
    argv,
    { read = (path) => readFileSync(path, 'utf8'), write = (text) => process.stdout.write(text) } = {},
) {
    const [path] = argv;
    if (!path) {
        write('FAIL coverage: usage: node scripts/coverage-check.mjs <llvm-cov summary.json>\n');
        return 1;
    }
    const { ok, lines } = check(JSON.parse(read(path)));
    write(`${lines.join('\n')}\n`);
    return ok ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    process.exitCode = run(process.argv.slice(2));
}

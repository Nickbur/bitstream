import { describe, expect, it } from 'vitest';
import { GROUPS, check, inGroup, run, sourcePath, sum } from './coverage-check.mjs';

/** A file of an llvm-cov summary with `covered` of `count` lines and regions. */
function file(path, covered, count, folder = '') {
    return {
        filename: `E:\\projects\\bitstream\\${folder}src\\${path.replace(/\//g, '\\')}`,
        summary: { lines: { count, covered }, regions: { count, covered } },
    };
}

/** A summary that passes: every logic group at 90% or more, all files at 86.38%. */
function report(extra = []) {
    return {
        data: [
            {
                files: [
                    file('audio/chain.rs', 95, 100),
                    file('audio/exclusive.rs', 10, 100),
                    file('playlist/cue.rs', 99, 100),
                    file('eq.rs', 92, 100),
                    file('vis.rs', 100, 100),
                    file('ui/display.rs', 100, 100),
                    file('ui/from_outside/mod.rs', 95, 100),
                    file('door.rs', 100, 100, 'crates\\outside\\'),
                    ...extra,
                ],
            },
        ],
    };
}

describe('paths', () => {
    it('reads a file path from src on any system', () => {
        expect(sourcePath('E:\\projects\\bitstream\\src\\audio\\ffi\\gme.rs')).toBe('audio/ffi/gme.rs');
        expect(sourcePath('/Users/dev/bitstream/src/main.rs')).toBe('main.rs');
        expect(sourcePath('main.rs')).toBe('main.rs');
    });

    it('keeps the crate of a file that is not the player itself', () => {
        expect(sourcePath('E:\\projects\\bitstream\\crates\\outside\\src\\channel\\windows.rs')).toBe(
            'crates/outside/channel/windows.rs',
        );
        expect(sourcePath('/Users/dev/bitstream/crates/commands/src/read.rs')).toBe('crates/commands/read.rs');
    });

    it('counts the control from outside without the start of the player and the one line of main', () => {
        const outside = GROUPS.find((group) => group.name === 'control from outside');
        for (const path of ['crates/outside/wire.rs', 'crates/commands/read.rs']) {
            expect(inGroup(outside, path)).toBe(true);
        }
        for (const path of ['crates/outside/start.rs', 'crates/commands/main.rs', 'ui/from_outside/mod.rs']) {
            expect(inGroup(outside, path)).toBe(false);
        }
    });

    it('puts the decoding files in the pipeline and leaves out the devices and the test helpers', () => {
        const [pipeline, playlist, equalizer, bands] = GROUPS;
        expect(inGroup(pipeline, 'audio/source.rs')).toBe(true);
        expect(inGroup(pipeline, 'audio/ffi/vgmstream.rs')).toBe(true);
        for (const path of [
            'audio/exclusive.rs',
            'audio/output.rs',
            'audio/devices.rs',
            'audio/tests.rs',
            'audio/fixtures.rs',
        ]) {
            expect(inGroup(pipeline, path)).toBe(false);
        }
        expect(inGroup(playlist, 'playlist/cue.rs')).toBe(true);
        expect(inGroup(equalizer, 'audio/equalizer.rs')).toBe(true);
        expect(inGroup(equalizer, 'eq.rs')).toBe(true);
        expect(inGroup(bands, 'vis.rs')).toBe(true);
        expect(inGroup(bands, 'ui/vis_menu.rs')).toBe(false);
    });
});

describe('the verdict', () => {
    it('adds files up and counts an empty set as whole', () => {
        const total = sum([file('a.rs', 1, 4), file('b.rs', 3, 4)]);
        expect(total.lines).toEqual({ count: 8, covered: 4, percent: 50 });
        expect(sum([]).regions.percent).toBe(100);
    });

    it('passes with every group at 90% and the whole at 80%', () => {
        const { ok, lines } = check(report());
        expect(ok).toBe(true);
        expect(lines[0]).toBe('ok: all 8 files: lines 86.38% of 800, regions 86.38% of 800 (at least 80%)');
        expect(lines[1]).toBe(
            'ok: decoding pipeline, 1 files: lines 95.00% of 100, regions 95.00% of 100 (at least 90%)',
        );
    });

    it('fails below 80% in all, or below 90% in a group', () => {
        const low = check(report([file('main.rs', 0, 200)]));
        expect(low.ok).toBe(false);
        expect(low.lines[0]).toMatch(/^FAIL: all 9 files: lines 69\.10% of 1000/);
        const group = check(report([file('playlist/edit.rs', 50, 100)]));
        expect(group.ok).toBe(false);
        expect(group.lines).toContain(
            'FAIL: playlist and CUE, 2 files: lines 74.50% of 200, regions 74.50% of 200 (at least 90%)',
        );
    });

    it('fails when a group finds no file', () => {
        const { ok, lines } = check({ data: [{ files: [file('main.rs', 100, 100)] }] });
        expect(ok).toBe(false);
        expect(lines).toContain("FAIL: spectrum bands: no file matches, the group's patterns are out of date");
        const crates = report();
        crates.data[0].files.pop();
        expect(check(crates).ok).toBe(false);
    });
});

describe('the command', () => {
    it('prints the verdict and returns its exit code', () => {
        const out = [];
        const write = (text) => out.push(text);
        expect(
            run(['summary.json'], { read: () => JSON.stringify(report([file('ui/app.rs', 100, 100)])), write }),
        ).toBe(0);
        expect(out.pop()).toMatch(/^ok: all 9 files/);
        expect(run(['summary.json'], { read: () => JSON.stringify(report([file('main.rs', 0, 400)])), write })).toBe(1);
        expect(run([], { write })).toBe(1);
        expect(out.pop()).toBe('FAIL coverage: usage: node scripts/coverage-check.mjs <llvm-cov summary.json>\n');
    });
});

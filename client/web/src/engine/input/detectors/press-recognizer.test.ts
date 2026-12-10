import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Claim, ExclusiveGroup } from '../claim';
import { DetectorConst } from './constants';
import { type PressOptions, PressRecognizer } from './press-recognizer';

function setup(options?: PressOptions) {
    const log: string[] = [];
    const claims = new Map<string, Claim>();
    const claim = (name: string) => {
        let c = claims.get(name);
        if (!c) claims.set(name, (c = new Claim(name)));
        return c;
    };
    const recognizer = new PressRecognizer(
        { emit: (output, value) => log.push(`${output}:${JSON.stringify(value)}`), claim },
        options
    );
    const names = () => log.map((l) => l.split(':')[0]);
    return { recognizer, log, names, claim };
}

const far = DetectorConst.MOVE_THRESHOLD_PX + 4;

describe('PressRecognizer', () => {
    beforeEach(() => vi.useFakeTimers());
    afterEach(() => vi.useRealTimers());

    it('reports a press released in place as a tap at the press point', () => {
        const { recognizer, log } = setup();
        recognizer.down({ x: 10, y: 20 });
        recognizer.move({ x: 11, y: 20 });
        recognizer.up({ x: 11, y: 20 });
        expect(log).toEqual(['tap:{"x":10,"y":20}']);
        expect(recognizer.active).toBe(false);
    });

    it('reports a moved press as a drag and never as a tap', () => {
        const { recognizer, log, names } = setup();
        recognizer.down({ x: 0, y: 0 });
        recognizer.move({ x: 2, y: 0 });
        expect(log).toEqual([]);

        recognizer.move({ x: far, y: 0 });
        expect(log).toEqual([
            'drag.start:{"x":0,"y":0}',
            `drag.move:{"start":{"x":0,"y":0},"prev":{"x":0,"y":0},"cur":{"x":${far},"y":0}}`,
            `drag.delta:{"x":${far},"y":0}`
        ]);

        recognizer.move({ x: far + 2, y: 3 });
        recognizer.up({ x: far + 2, y: 3 });
        expect(names()).toEqual(['drag.start', 'drag.move', 'drag.delta', 'drag.move', 'drag.delta', 'drag.end']);
        expect(log.at(-1)).toBe(`drag.end:{"x":${far + 2},"y":3}`);
        expect(names()).not.toContain('tap');
    });

    it('delivers deltas that add up to the whole movement', () => {
        const { recognizer, log } = setup();
        recognizer.down({ x: 5, y: 5 });
        for (const x of [8, 20, 21, 40]) recognizer.move({ x, y: 5 });
        const sum = log
            .filter((l) => l.startsWith('drag.delta'))
            .map((l) => JSON.parse(l.slice('drag.delta:'.length)) as { x: number })
            .reduce((a, d) => a + d.x, 0);
        expect(sum).toBe(40 - 5);
    });

    it('tells a long tap and a long drag only when the long press is on', () => {
        const off = setup();
        off.recognizer.down({ x: 0, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
        off.recognizer.up({ x: 0, y: 0 });
        expect(off.names()).toEqual(['tap']);

        const on = setup({ longPress: true });
        on.recognizer.down({ x: 0, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS);
        on.recognizer.up({ x: 0, y: 0 });
        expect(on.names()).toEqual(['longTap']);

        const drag = setup({ longPress: true });
        drag.recognizer.down({ x: 0, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS);
        drag.recognizer.move({ x: far, y: 0 });
        drag.recognizer.up({ x: far, y: 0 });
        expect(drag.names()).toEqual(['longDrag.start', 'longDrag.move', 'longDrag.delta', 'longDrag.end']);
    });

    it('reports a quick drag of a long-press recognizer as a plain drag', () => {
        const { recognizer, names } = setup({ longPress: true });
        recognizer.down({ x: 0, y: 0 });
        recognizer.move({ x: far, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
        recognizer.up({ x: far, y: 0 });
        expect(names()).toEqual(['drag.start', 'drag.move', 'drag.delta', 'drag.end']);
    });

    it('uses the thresholds of its options', () => {
        const { recognizer, names } = setup({ longPress: true, holdMs: 50, moveThreshold: 2 });
        recognizer.down({ x: 0, y: 0 });
        vi.advanceTimersByTime(50);
        recognizer.move({ x: 3, y: 0 });
        expect(names()).toContain('longDrag.start');
    });

    describe('claims', () => {
        it('holds the claim of a drag until it ends, and releases it on release', () => {
            const { recognizer, claim } = setup();
            recognizer.down({ x: 0, y: 0 });
            recognizer.move({ x: far, y: 0 });
            expect(claim('drag').held).toBe(true);
            expect(recognizer.claimed).toBe(true);
            recognizer.up({ x: far, y: 0 });
            expect(claim('drag').held).toBe(false);
        });

        it('voids a press whose claim is denied: no drag and no tap', () => {
            const { recognizer, claim, log } = setup();
            const other = new Claim('other');
            new ExclusiveGroup('g', [claim('drag'), other]).attach();
            other.tryClaim();

            recognizer.down({ x: 0, y: 0 });
            recognizer.move({ x: far, y: 0 });
            recognizer.move({ x: far * 2, y: 0 });
            recognizer.up({ x: far * 2, y: 0 });
            expect(log).toEqual([]);
            expect(recognizer.active).toBe(false);
        });

        it('drops a tap while another claim holds its group, but not a tap outside the group', () => {
            const { recognizer, claim, log } = setup();
            const other = new Claim('other');
            new ExclusiveGroup('g', [claim('tap'), other]).attach();
            other.tryClaim();

            recognizer.down({ x: 0, y: 0 });
            recognizer.up({ x: 0, y: 0 });
            expect(log).toEqual([]);

            other.release();
            recognizer.down({ x: 1, y: 1 });
            recognizer.up({ x: 1, y: 1 });
            expect(log).toEqual(['tap:{"x":1,"y":1}']);
        });

        it('ends a running drag on cancel at its last position and frees the claim', () => {
            const { recognizer, claim, log } = setup();
            recognizer.down({ x: 0, y: 0 });
            recognizer.move({ x: far, y: 0 });
            recognizer.cancel();
            expect(log.at(-1)).toBe(`drag.end:{"x":${far},"y":0}`);
            expect(claim('drag').held).toBe(false);
            expect(recognizer.active).toBe(false);
        });

        it('reports nothing on cancel when nothing was decided, and never a tap', () => {
            const { recognizer, log } = setup({ longPress: true });
            recognizer.down({ x: 0, y: 0 });
            recognizer.cancel();
            vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
            expect(log).toEqual([]);
            expect(recognizer.active).toBe(false);
        });

        it('voids an unclaimed press, but a claimed drag keeps going', () => {
            const voided = setup();
            voided.recognizer.down({ x: 0, y: 0 });
            voided.recognizer.void();
            voided.recognizer.move({ x: far, y: 0 });
            voided.recognizer.up({ x: far, y: 0 });
            expect(voided.log).toEqual([]);

            const claimed = setup();
            claimed.recognizer.down({ x: 0, y: 0 });
            claimed.recognizer.move({ x: far, y: 0 });
            claimed.recognizer.void();
            claimed.recognizer.up({ x: far, y: 0 });
            expect(claimed.names()).toContain('drag.end');
        });
    });
});

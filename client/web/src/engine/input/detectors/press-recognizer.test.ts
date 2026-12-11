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
        expect(on.names()).toEqual(['held', 'longTap']);

        const drag = setup({ longPress: true });
        drag.recognizer.down({ x: 0, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS);
        drag.recognizer.move({ x: far, y: 0 });
        drag.recognizer.up({ x: far, y: 0 });
        expect(drag.names()).toEqual(['held', 'longDrag.start', 'longDrag.move', 'longDrag.delta', 'longDrag.end']);
    });

    it('reports a quick drag of a long-press recognizer as a plain drag', () => {
        const { recognizer, names } = setup({ longPress: true });
        recognizer.down({ x: 0, y: 0 });
        recognizer.move({ x: far, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
        recognizer.up({ x: far, y: 0 });
        expect(names()).toEqual(['drag.start', 'drag.move', 'drag.delta', 'drag.end']);
    });

    it('notifies a long press once when the hold time elapses on an unmoved press', () => {
        const { recognizer, names } = setup({ longPress: true });
        recognizer.down({ x: 1, y: 2 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS - 1);
        expect(names()).toEqual([]);
        vi.advanceTimersByTime(1);
        expect(names()).toEqual(['held']);
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS);
        recognizer.up({ x: 1, y: 2 });
        expect(names()).toEqual(['held', 'longTap']);
    });

    it('does not notify a long press after an early drag, a void or with the long press off', () => {
        const drag = setup({ longPress: true });
        drag.recognizer.down({ x: 0, y: 0 });
        drag.recognizer.move({ x: far, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
        expect(drag.names()).not.toContain('held');

        const voided = setup({ longPress: true });
        voided.recognizer.down({ x: 0, y: 0 });
        voided.recognizer.void();
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
        expect(voided.names()).toEqual([]);

        const off = setup();
        off.recognizer.down({ x: 0, y: 0 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
        expect(off.names()).toEqual([]);
    });

    describe('tap sequences', () => {
        const tap = (r: PressRecognizer, x = 0, y = 0) => {
            r.down({ x, y });
            r.up({ x, y });
        };

        it('confirms a tap that no second tap follows', () => {
            const { recognizer, names } = setup();
            tap(recognizer);
            expect(names()).toEqual(['tap']);
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS - 1);
            expect(names()).toEqual(['tap']);
            vi.advanceTimersByTime(1);
            expect(names()).toEqual(['tap', 'tapConfirmed']);
        });

        it('reports two close taps as a double tap and confirms neither', () => {
            const { recognizer, names, log } = setup();
            tap(recognizer, 5, 5);
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS / 2);
            tap(recognizer, 8, 5);
            expect(names()).toEqual(['tap', 'tap', 'doubleTap']);
            expect(log.at(-1)).toBe('doubleTap:{"x":8,"y":5}');
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS * 2);
            expect(names()).toEqual(['tap', 'tap', 'doubleTap']);
        });

        it('starts a new sequence after a double tap', () => {
            const { recognizer, names } = setup();
            tap(recognizer);
            tap(recognizer);
            tap(recognizer);
            expect(names()).toEqual(['tap', 'tap', 'doubleTap', 'tap']);
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS);
            expect(names().at(-1)).toBe('tapConfirmed');
        });

        it('does not pair taps that are late or far apart', () => {
            const late = setup();
            tap(late.recognizer);
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS);
            tap(late.recognizer);
            expect(late.names()).toEqual(['tap', 'tapConfirmed', 'tap']);

            const far = setup();
            tap(far.recognizer, 0, 0);
            tap(far.recognizer, DetectorConst.DOUBLE_TAP_SLOP_PX + 5, 0);
            expect(far.names()).toEqual(['tap', 'tapConfirmed', 'tap']);
        });

        it('confirms the waiting tap when the next press becomes a drag', () => {
            const { recognizer, names } = setup();
            tap(recognizer);
            recognizer.down({ x: 0, y: 0 });
            recognizer.move({ x: far, y: 0 });
            expect(names().slice(0, 3)).toEqual(['tap', 'tapConfirmed', 'drag.start']);
            recognizer.up({ x: far, y: 0 });
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS);
            expect(names().filter((n) => n === 'tapConfirmed')).toHaveLength(1);
        });

        it('drops the waiting tap on cancel without reporting it', () => {
            const { recognizer, names } = setup();
            tap(recognizer);
            recognizer.cancel();
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS * 2);
            expect(names()).toEqual(['tap']);
            tap(recognizer);
            expect(names()).toEqual(['tap', 'tap']);
        });

        it('keeps a waiting tap while the press that follows is voided', () => {
            const { recognizer, names } = setup();
            tap(recognizer);
            recognizer.down({ x: 0, y: 0 });
            recognizer.void();
            recognizer.up({ x: 0, y: 0 });
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS);
            expect(names()).toEqual(['tap', 'tapConfirmed']);
        });

        it('mutes a waiting tap whose claim is taken meanwhile, and a double tap on its own claim', () => {
            const a = setup();
            tap(a.recognizer);
            const ga = new ExclusiveGroup('g', [a.claim('tap'), new Claim('x')]);
            ga.attach();
            ga.claims[1]!.tryClaim();
            vi.advanceTimersByTime(DetectorConst.DOUBLE_TAP_MS);
            expect(a.names()).toEqual(['tap']);

            const b = setup();
            const gb = new ExclusiveGroup('g', [b.claim('doubleTap'), new Claim('x')]);
            gb.attach();
            gb.claims[1]!.tryClaim();
            tap(b.recognizer);
            tap(b.recognizer);
            expect(b.names()).toEqual(['tap', 'tap']);
        });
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

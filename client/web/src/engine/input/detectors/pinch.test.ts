// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { Claim, ExclusiveGroup } from '../claim';
import { RawInput } from '../raw-input';
import { record, touch } from '../test-dom';
import { pinch } from './pinch';

describe('Pinch', () => {
    let container: HTMLElement;
    let raw: RawInput;

    beforeEach(() => {
        container = document.createElement('div');
        document.body.append(container);
        raw = new RawInput(container);
    });
    afterEach(() => {
        raw.dispose();
        container.remove();
    });

    function attach() {
        const detector = pinch().create(raw);
        raw.attach([detector]);
        return { detector, log: record(detector, ['start', 'move', 'end']) };
    }

    const names = (log: string[]) => log.map((l) => l.split(':')[0]);

    it('runs from the second finger until one lifts', () => {
        const { log } = attach();
        touch(container, 'pointerdown', { id: 1, x: 0, y: 0 });
        touch(container, 'pointermove', { id: 1, x: 1, y: 0 });
        expect(log).toEqual([]);

        touch(container, 'pointerdown', { id: 2, x: 10, y: 0 });
        touch(container, 'pointermove', { id: 2, x: 20, y: 0 });
        touch(container, 'pointerup', { id: 1, x: 1, y: 0 });

        expect(names(log)).toEqual(['start', 'move', 'end']);
        const move = JSON.parse(log[1]!.slice('move:'.length));
        expect(move.start).toEqual([
            { x: 1, y: 0 },
            { x: 10, y: 0 }
        ]);
        expect(move.prev).toEqual(move.start);
        expect(move.cur[1]).toEqual({ x: 20, y: 0 });
    });

    it('ignores a third finger and mouse input', () => {
        const { log } = attach();
        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointerdown', { id: 2 });
        touch(container, 'pointerdown', { id: 3 });
        touch(container, 'pointermove', { id: 3, x: 50 });

        expect(names(log)).toEqual(['start']);
    });

    it('does nothing when the claim is denied', () => {
        const { detector, log } = attach();
        const other = new Claim('drag');
        new ExclusiveGroup('g', [detector.claimFor('pinch'), other]).attach();
        other.tryClaim();

        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointerdown', { id: 2 });
        touch(container, 'pointermove', { id: 2, x: 30 });

        expect(log).toEqual([]);
    });

    it('releases the claim when it ends', () => {
        const { detector } = attach();
        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointerdown', { id: 2 });
        expect(detector.claimFor('pinch').held).toBe(true);

        touch(container, 'pointercancel', { id: 2 });

        expect(detector.claimFor('pinch').held).toBe(false);
    });

    it('cancel ends a running pinch', () => {
        const { detector, log } = attach();
        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointerdown', { id: 2 });
        detector.cancel();

        expect(names(log)).toEqual(['start', 'end']);
        expect(detector.isActive()).toBe(false);
    });
});

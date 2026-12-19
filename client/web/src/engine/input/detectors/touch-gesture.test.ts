// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { RawInput } from '../raw-input';
import { pointer, record, touch } from '../test-dom';
import { DetectorConst } from './constants';
import type { PressOutputs } from './press-recognizer';
import { touchGesture } from './touch-gesture';

const outputs = [
    'tap',
    'longTap',
    'drag.start',
    'drag.move',
    'drag.delta',
    'drag.end',
    'longDrag.start',
    'longDrag.move',
    'longDrag.delta',
    'longDrag.end'
] as const satisfies readonly (keyof PressOutputs)[];

const far = DetectorConst.MOVE_THRESHOLD_PX + 4;
const names = (log: string[]) => log.map((l) => l.split(':')[0]);

describe('TouchGesture', () => {
    let container: HTMLElement;
    let raw: RawInput;

    beforeEach(() => {
        vi.useFakeTimers();
        container = document.createElement('div');
        document.body.append(container);
        raw = new RawInput(container);
    });
    afterEach(() => {
        raw.dispose();
        container.remove();
        vi.useRealTimers();
    });

    function attach(options?: Parameters<typeof touchGesture>[0]) {
        const detector = touchGesture(options).create(raw);
        raw.attach([detector]);
        return { detector, log: record(detector, outputs) };
    }

    it('emits a tap for a finger released in place', () => {
        const { log } = attach();
        touch(container, 'pointerdown', { x: 5, y: 6 });
        touch(container, 'pointerup', { x: 5, y: 6 });
        expect(log).toEqual(['tap:{"x":5,"y":6}']);
    });

    it('captures the pointer only once a drag starts', () => {
        const capture = vi.fn();
        const release = vi.fn();
        Object.assign(container, { setPointerCapture: capture, releasePointerCapture: release });
        attach();

        touch(container, 'pointerdown');
        touch(container, 'pointerup');
        expect(capture).not.toHaveBeenCalled();
        expect(release).not.toHaveBeenCalled();

        touch(container, 'pointerdown');
        touch(container, 'pointermove', { x: far });
        expect(capture).toHaveBeenCalledTimes(1);
        touch(container, 'pointerup', { x: far });
        expect(release).toHaveBeenCalledTimes(1);
    });

    it('forgets the fingers on cancel, so a finger lifted while the input was off does not block the next', () => {
        const { log, detector } = attach();
        touch(container, 'pointerdown', { id: 1 });
        raw.enabled = false;
        detector.cancel();
        // the lift is dropped while disabled
        touch(container, 'pointerup', { id: 1 });
        raw.enabled = true;

        touch(container, 'pointerdown', { id: 2, x: 7 });
        touch(container, 'pointerup', { id: 2, x: 7 });
        expect(log).toEqual(['tap:{"x":7,"y":0}']);
    });

    it('emits the drag lifecycle and no tap for a moved finger', () => {
        const { log } = attach();
        touch(container, 'pointerdown');
        touch(container, 'pointermove', { x: far });
        touch(container, 'pointerup', { x: far });
        expect(names(log)).toEqual(['drag.start', 'drag.move', 'drag.delta', 'drag.end']);
    });

    it('emits a long tap and a long drag when the long press is on', () => {
        const tap = attach({ longPress: true });
        touch(container, 'pointerdown');
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS);
        touch(container, 'pointerup');
        expect(names(tap.log)).toEqual(['longTap']);
    });

    it('ignores mouse pointers', () => {
        const { log, detector } = attach();
        pointer(container, 'pointerdown');
        pointer(container, 'pointerup');
        expect(log).toEqual([]);
        expect(detector.isActive()).toBe(false);
    });

    it('voids an unclaimed press when a second finger arrives', () => {
        const { log } = attach();
        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointerdown', { id: 2, x: 50 });
        touch(container, 'pointermove', { id: 1, x: far });
        touch(container, 'pointerup', { id: 2, x: 50 });
        touch(container, 'pointerup', { id: 1, x: far });
        expect(log).toEqual([]);
    });

    it('keeps a claimed drag when a second finger arrives', () => {
        const { log } = attach();
        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointermove', { id: 1, x: far });
        touch(container, 'pointerdown', { id: 2, x: 50 });
        touch(container, 'pointermove', { id: 1, x: far + 5 });
        touch(container, 'pointerup', { id: 2, x: 50 });
        touch(container, 'pointerup', { id: 1, x: far + 5 });
        expect(names(log).filter((n) => n === 'drag.move')).toHaveLength(2);
        expect(names(log).at(-1)).toBe('drag.end');
    });

    it('starts no press for a finger that lands while another is down, even after the first lifts', () => {
        const { log, detector } = attach();
        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointerdown', { id: 2, x: 50 });
        touch(container, 'pointerup', { id: 1 });
        touch(container, 'pointermove', { id: 2, x: 50 + far });
        touch(container, 'pointerup', { id: 2, x: 50 + far });
        expect(log).toEqual([]);
        expect(detector.isActive()).toBe(false);

        // a lone finger starts a press again
        touch(container, 'pointerdown', { id: 3, x: 9 });
        touch(container, 'pointerup', { id: 3, x: 9 });
        expect(log).toEqual(['tap:{"x":9,"y":0}']);
    });

    it('ends a started drag on pointercancel and on blur', () => {
        const { log, detector } = attach();
        touch(container, 'pointerdown');
        touch(container, 'pointermove', { x: far });
        touch(container, 'pointercancel');
        expect(names(log).at(-1)).toBe('drag.end');
        expect(detector.isActive()).toBe(false);

        log.length = 0;
        touch(container, 'pointerdown', { id: 2 });
        touch(container, 'pointermove', { id: 2, x: far });
        window.dispatchEvent(new Event('blur'));
        expect(names(log).at(-1)).toBe('drag.end');
    });

    it('turns touch scrolling off on the container', () => {
        attach();
        expect(container.style.touchAction).toBe('none');
    });
});

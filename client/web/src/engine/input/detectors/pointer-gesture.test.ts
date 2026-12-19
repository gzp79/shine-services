// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ExclusiveGroup } from '../claim';
import type { Detector } from '../detector';
import { RawInput } from '../raw-input';
import { pointer, record, touch } from '../test-dom';
import { DetectorConst } from './constants';
import { pointerGesture } from './pointer-gesture';
import type { PressOutputs } from './press-recognizer';
import type { PressOptions } from './press-recognizer';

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

describe('PointerGesture', () => {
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

    function attach(...buttons: { button: 'left' | 'middle' | 'right'; options?: PressOptions }[]) {
        const detectors = buttons.map(({ button, options }) => pointerGesture(button, options).create(raw));
        raw.attach(detectors);
        return detectors.map((d) => ({ detector: d as Detector, log: record(d, outputs) }));
    }
    const names = (log: string[]) => log.map((l) => l.split(':')[0]);

    it('emits a tap and no drag for a press released in place', () => {
        const [left] = attach({ button: 'left' });
        pointer(container, 'pointerdown', { x: 10, y: 10 });
        pointer(container, 'pointermove', { x: 11, y: 10, buttons: 1 });
        pointer(container, 'pointerup', { x: 11, y: 10 });
        expect(left!.log).toEqual(['tap:{"x":10,"y":10}']);
    });

    it('captures the pointer only once a drag starts', () => {
        const capture = vi.fn();
        const release = vi.fn();
        Object.assign(container, { setPointerCapture: capture, releasePointerCapture: release });
        attach({ button: 'left' });

        // a tap never captures, so a click on an overlay inside the container still reaches its target
        pointer(container, 'pointerdown');
        pointer(container, 'pointerup');
        expect(capture).not.toHaveBeenCalled();
        expect(release).not.toHaveBeenCalled();

        pointer(container, 'pointerdown');
        expect(capture).not.toHaveBeenCalled();
        pointer(container, 'pointermove', { x: far, buttons: 1 });
        pointer(container, 'pointermove', { x: far + 5, buttons: 1 });
        expect(capture).toHaveBeenCalledTimes(1);
        pointer(container, 'pointerup', { x: far + 5 });
        expect(release).toHaveBeenCalledTimes(1);
    });

    it('emits the drag lifecycle and no tap for a moved press', () => {
        const [left] = attach({ button: 'left' });
        pointer(container, 'pointerdown', { x: 0, y: 0 });
        pointer(container, 'pointermove', { x: far, y: 0, buttons: 1 });
        pointer(container, 'pointermove', { x: far + 5, y: 0, buttons: 1 });
        pointer(container, 'pointerup', { x: far + 5, y: 0 });
        expect(names(left!.log)).toEqual([
            'drag.start',
            'drag.move',
            'drag.delta',
            'drag.move',
            'drag.delta',
            'drag.end'
        ]);
    });

    it('emits a long tap and no tap after the hold time', () => {
        const [left] = attach({ button: 'left', options: { longPress: true } });
        pointer(container, 'pointerdown', { x: 3, y: 3 });
        vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS);
        pointer(container, 'pointerup', { x: 3, y: 3 });
        expect(names(left!.log)).toEqual(['longTap']);
    });

    it('only reacts to its own button', () => {
        const [left, right] = attach({ button: 'left' }, { button: 'right' });
        pointer(container, 'pointerdown', { button: 2 });
        pointer(container, 'pointerup', { button: 2 });
        expect(left!.log).toEqual([]);
        expect(names(right!.log)).toEqual(['tap']);
    });

    it('ignores touch pointers', () => {
        const [left] = attach({ button: 'left' });
        touch(container, 'pointerdown');
        touch(container, 'pointermove', { x: far, buttons: 1 });
        touch(container, 'pointerup');
        expect(left!.log).toEqual([]);
        expect(left!.detector.isActive()).toBe(false);
    });

    it('does not start a press when a held button enters from outside the container', () => {
        const [left] = attach({ button: 'left' });
        pointer(window, 'pointerdown', { x: 10, buttons: 1 });
        pointer(container, 'pointermove', { x: 20, buttons: 1 });
        pointer(window, 'pointerup', { x: 20 });

        expect(left!.log).toEqual([]);
        expect(left!.detector.isActive()).toBe(false);
    });

    it('allows an additional button to start during an in-container chord', () => {
        const [left, right] = attach({ button: 'left' }, { button: 'right' });
        pointer(container, 'pointerdown', { x: 0, buttons: 1 });
        pointer(container, 'pointermove', { x: far, buttons: 1 });
        pointer(container, 'pointermove', { x: far, y: 5, buttons: 3 });
        pointer(container, 'pointermove', { x: far, y: 5, buttons: 1 });
        pointer(container, 'pointerup', { x: far, y: 5 });

        expect(names(left!.log)).toContain('drag.start');
        expect(names(right!.log)).toContain('tap');
    });

    it('follows two simultaneous presses of different buttons independently (chord)', () => {
        const [left, right] = attach({ button: 'left' }, { button: 'right' });
        pointer(container, 'pointerdown', { x: 0, y: 0 });
        pointer(container, 'pointermove', { x: far, y: 0, buttons: 1 });
        // the second button is reported as a move with both bits set
        pointer(container, 'pointermove', { x: far, y: 5, buttons: 3 });
        // and its release as a move with only the first bit left
        pointer(container, 'pointermove', { x: far, y: 5, buttons: 1 });
        pointer(container, 'pointermove', { x: far + 4, y: 5, buttons: 1 });
        pointer(container, 'pointerup', { x: far + 4, y: 5 });

        expect(right!.log).toEqual([`tap:{"x":${far},"y":5}`]);
        expect(names(left!.log)).toContain('drag.start');
        expect(names(left!.log).at(-1)).toBe('drag.end');
        expect(names(left!.log)).not.toContain('tap');
    });

    it('ends a drag when its own button is released during a move', () => {
        const [left] = attach({ button: 'left' });
        pointer(container, 'pointerdown');
        pointer(container, 'pointermove', { x: far, buttons: 1 });
        pointer(container, 'pointermove', { x: far + 2, buttons: 0 });
        expect(names(left!.log).at(-1)).toBe('drag.end');
        expect(left!.detector.isActive()).toBe(false);
    });

    describe('lost input', () => {
        it('ends a started drag on pointercancel and frees the pointer', () => {
            const [left] = attach({ button: 'left' });
            pointer(container, 'pointerdown');
            pointer(container, 'pointermove', { x: far, buttons: 1 });
            pointer(container, 'pointercancel');
            expect(names(left!.log).at(-1)).toBe('drag.end');
            expect(left!.detector.isActive()).toBe(false);

            pointer(container, 'pointerdown', { x: 50 });
            pointer(container, 'pointerup', { x: 50 });
            expect(left!.log.at(-1)).toBe('tap:{"x":50,"y":0}');
        });

        it('reports nothing for a press cancelled before it was decided', () => {
            const [left] = attach({ button: 'left', options: { longPress: true } });
            pointer(container, 'pointerdown');
            pointer(container, 'pointercancel');
            vi.advanceTimersByTime(DetectorConst.LONG_PRESS_MS * 2);
            pointer(container, 'pointerup');
            expect(left!.log).toEqual([]);
        });

        it('cancels on window blur', () => {
            const [left] = attach({ button: 'left' });
            pointer(container, 'pointerdown');
            pointer(container, 'pointermove', { x: far, buttons: 1 });
            window.dispatchEvent(new Event('blur'));
            expect(names(left!.log).at(-1)).toBe('drag.end');
        });

        it('cancels when the browser takes the pointer capture away', () => {
            const [left] = attach({ button: 'left' });
            pointer(container, 'pointerdown');
            pointer(container, 'pointermove', { x: far, buttons: 1 });
            pointer(container, 'lostpointercapture');
            expect(names(left!.log).at(-1)).toBe('drag.end');
        });

        it('ignores events of another pointer while one press runs', () => {
            const [left] = attach({ button: 'left' });
            pointer(container, 'pointerdown', { id: 1, x: 0 });
            pointer(container, 'pointerdown', { id: 2, x: 100 });
            pointer(container, 'pointerup', { id: 2, x: 100 });
            expect(left!.log).toEqual([]);
            pointer(container, 'pointerup', { id: 1, x: 0 });
            expect(left!.log).toEqual(['tap:{"x":0,"y":0}']);
        });
    });

    describe('exclusion', () => {
        it('voids a second drag while the first one runs, with no tap on release', () => {
            const [left, right] = attach({ button: 'left' }, { button: 'right' });
            new ExclusiveGroup('pointer', [left!.detector.claimFor('drag'), right!.detector.claimFor('drag')]).attach();

            pointer(container, 'pointerdown', { x: 0, y: 0 });
            pointer(container, 'pointermove', { x: far, y: 0, buttons: 1 });
            pointer(container, 'pointermove', { x: far, y: 1, buttons: 3 });
            pointer(container, 'pointermove', { x: far, y: 30, buttons: 3 });
            pointer(container, 'pointermove', { x: far, y: 30, buttons: 1 });
            pointer(container, 'pointerup', { x: far, y: 30 });

            expect(names(left!.log)).toContain('drag.start');
            expect(right!.log).toEqual([]);
        });

        it('lets a tap through when it is outside the group, and drops it when it is inside', () => {
            const [left, right] = attach({ button: 'left' }, { button: 'right' });
            const chord = () => {
                pointer(container, 'pointerdown', { x: 0, y: 0 });
                pointer(container, 'pointermove', { x: far, y: 0, buttons: 1 });
                pointer(container, 'pointermove', { x: far, y: 5, buttons: 3 });
                pointer(container, 'pointermove', { x: far, y: 5, buttons: 1 });
                pointer(container, 'pointerup', { x: far, y: 5 });
            };

            chord();
            expect(names(right!.log)).toEqual(['tap']);

            right!.log.length = 0;
            new ExclusiveGroup('pointer', [left!.detector.claimFor('drag'), right!.detector.claimFor('tap')]).attach();
            chord();
            expect(right!.log).toEqual([]);
        });
    });

    it('reports the start of every physical press before its first output', () => {
        const detector = pointerGesture('left').create(raw);
        raw.attach([detector]);
        const order: string[] = [];
        detector.interactionStarted = () => order.push('started');
        detector.on('tap', () => order.push('tap'));

        pointer(container, 'pointerdown');
        pointer(container, 'pointerup');
        expect(order).toEqual(['started', 'tap']);
    });
});

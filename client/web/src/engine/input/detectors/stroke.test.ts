// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { RawInput } from '../raw-input';
import { key, pointer, touch } from '../test-dom';
import { DetectorConst } from './constants';
import { type StrokeOptions, stroke } from './stroke';

describe('Stroke', () => {
    let container: HTMLElement;
    let raw: RawInput;

    beforeEach(() => {
        container = document.createElement('div');
        document.body.append(container);
        container.getBoundingClientRect = () => new DOMRect(0, 0, 100, 100);
        raw = new RawInput(container);
    });
    afterEach(() => {
        raw.dispose();
        container.remove();
    });

    function attach(options: StrokeOptions) {
        const detector = stroke(options).create(raw);
        raw.attach([detector]);
        const capture: boolean[] = [];
        const moves: number[][] = [];
        const ends: number[][] = [];
        detector.on('capture', (v) => capture.push(v as boolean));
        detector.on('stroke.move', (v) => moves.push([...(v as Float32Array)]));
        detector.on('stroke.end', (v) => ends.push([...(v as Float32Array)]));
        return { detector, capture, moves, ends };
    }

    it('records a pointer stroke in normalized coordinates while capturing', () => {
        const { capture, moves, ends } = attach({ source: 'pointer' });
        key(window, 'keydown', ' ');
        pointer(container, 'pointerdown', { x: 0, y: 0 });
        pointer(container, 'pointermove', { x: 100, y: 100, buttons: 1 });
        pointer(container, 'pointerup', { x: 50, y: 25 });

        expect(capture).toEqual([true]);
        expect(moves).toEqual([[-1, 1, 1, -1]]);
        expect(ends).toEqual([[-1, 1, 1, -1, 0, 0.5]]);
    });

    it('ignores presses while capture is off', () => {
        const { detector, moves, ends } = attach({ source: 'pointer' });
        pointer(container, 'pointerdown', { x: 0, y: 0 });
        pointer(container, 'pointermove', { x: 10, y: 10, buttons: 1 });
        pointer(container, 'pointerup', { x: 10, y: 10 });

        expect(moves).toEqual([]);
        expect(ends).toEqual([]);
        expect(detector.isActive()).toBe(false);
    });

    it('toggles capture off with the same key and keeps it while idle active', () => {
        const { detector, capture } = attach({ source: 'pointer', toggle: 'c' });
        key(window, 'keydown', 'c');
        expect(detector.isActive()).toBe(true);
        key(window, 'keydown', 'c', { repeat: true });
        key(window, 'keydown', 'c');

        expect(capture).toEqual([true, false]);
        expect(detector.isActive()).toBe(false);
    });

    it('cancel drops the stroke and turns capture off', () => {
        const { detector, capture, ends } = attach({ source: 'pointer' });
        key(window, 'keydown', ' ');
        pointer(container, 'pointerdown', { x: 5, y: 5 });
        detector.cancel();
        pointer(container, 'pointerup', { x: 5, y: 5 });

        expect(capture).toEqual([true, false]);
        expect(ends).toEqual([]);
        expect(detector.claimFor('stroke').held).toBe(false);
    });

    it('drops a stroke longer than the buffer', () => {
        const { ends } = attach({ source: 'pointer' });
        key(window, 'keydown', ' ');
        pointer(container, 'pointerdown', { x: 1, y: 1 });
        for (let i = 0; i < DetectorConst.STROKE_MAX_POINTS + 5; i++) {
            pointer(container, 'pointermove', { x: 2, y: 2, buttons: 1 });
        }
        pointer(container, 'pointerup', { x: 2, y: 2 });

        expect(ends).toEqual([]);
    });

    it('touch source records a single finger only', () => {
        const { ends } = attach({ source: 'touch' });
        key(window, 'keydown', ' ');
        touch(container, 'pointerdown', { id: 1, x: 0, y: 0 });
        touch(container, 'pointerdown', { id: 2, x: 50, y: 50 });
        touch(container, 'pointerup', { id: 2, x: 50, y: 50 });
        touch(container, 'pointerup', { id: 1, x: 0, y: 0 });

        expect(ends).toEqual([[-1, 1, -1, 1]]);
    });

    it('touch source forgets the fingers on cancel', () => {
        const { detector, ends } = attach({ source: 'touch' });
        key(window, 'keydown', ' ');
        touch(container, 'pointerdown', { id: 1 });
        raw.enabled = false;
        detector.cancel();
        // the lift is dropped while disabled
        touch(container, 'pointerup', { id: 1 });
        raw.enabled = true;

        key(window, 'keydown', ' ');
        touch(container, 'pointerdown', { id: 2, x: 0, y: 0 });
        touch(container, 'pointerup', { id: 2, x: 0, y: 0 });

        expect(ends).toEqual([[-1, 1, -1, 1]]);
    });

    it('pointer source ignores touch and non-left buttons', () => {
        const { ends } = attach({ source: 'pointer' });
        key(window, 'keydown', ' ');
        touch(container, 'pointerdown', { id: 1 });
        touch(container, 'pointerup', { id: 1 });
        pointer(container, 'pointerdown', { id: 2, button: 2 });
        pointer(container, 'pointerup', { id: 2, button: 2 });

        expect(ends).toEqual([]);
    });
});

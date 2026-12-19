// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { Claim, ExclusiveGroup } from '../claim';
import { RawInput } from '../raw-input';
import { pointer, record, touch } from '../test-dom';
import { hover } from './hover';
import { wheel } from './wheel';

function wheelEvent(target: EventTarget, init: WheelEventInit): WheelEvent {
    const ev = new WheelEvent('wheel', { bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(ev);
    return ev;
}

describe('wheel and hover', () => {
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

    it('wheel emits delta and scroll, and prevents page scroll', () => {
        const detector = wheel().create(raw);
        raw.attach([detector]);
        const log = record(detector, ['delta', 'scroll']);

        const ev = wheelEvent(container, { deltaY: 30, clientX: 4, clientY: 5 });

        expect(ev.defaultPrevented).toBe(true);
        expect(log).toEqual(['delta:30', 'scroll:{"delta":30,"at":{"x":4,"y":5}}']);
    });

    it('wheel converts lines to pixels and skips zero delta', () => {
        const detector = wheel().create(raw);
        raw.attach([detector]);
        const deltas: number[] = [];
        detector.on('delta', (v) => deltas.push(v as number));

        wheelEvent(container, { deltaY: 3, deltaMode: WheelEvent.DOM_DELTA_LINE });
        wheelEvent(container, { deltaY: 0 });

        expect(deltas).toHaveLength(1);
        expect(deltas[0]).toBeGreaterThan(3);
    });

    it('wheel is dropped while its claim is not permitted', () => {
        const detector = wheel().create(raw);
        raw.attach([detector]);
        const log = record(detector, ['delta']);
        const other = new Claim('other');
        new ExclusiveGroup('g', [detector.claimFor('wheel'), other]).attach();
        other.tryClaim();

        wheelEvent(container, { deltaY: 10 });
        expect(log).toEqual([]);

        other.release();
        wheelEvent(container, { deltaY: 10 });
        expect(log).toEqual(['delta:10']);
    });

    it('hover is muted while its claim is not permitted', () => {
        const detector = hover().create(raw);
        raw.attach([detector]);
        const log = record(detector, ['at']);
        const other = new Claim('other');
        new ExclusiveGroup('g', [detector.claimFor('hover'), other]).attach();
        other.tryClaim();

        pointer(container, 'pointermove', { x: 1, y: 1 });

        expect(log).toEqual([]);
    });

    it('hover reports container-relative position and leave', () => {
        const detector = hover().create(raw);
        raw.attach([detector]);
        const log = record(detector, ['at', 'leave']);

        pointer(container, 'pointermove', { x: 10, y: 20 });
        pointer(container, 'pointerleave');

        expect(log).toEqual(['at:{"x":10,"y":20}', 'leave']);
    });

    it('hover ignores touch', () => {
        const detector = hover().create(raw);
        raw.attach([detector]);
        const log = record(detector, ['at', 'leave']);

        touch(container, 'pointermove', { x: 10, y: 20 });
        touch(container, 'pointerleave');

        expect(log).toEqual([]);
    });
});

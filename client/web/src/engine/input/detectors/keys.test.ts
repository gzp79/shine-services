// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { Claim, ExclusiveGroup } from '../claim';
import { RawInput } from '../raw-input';
import { key, record } from '../test-dom';
import { keyAxis1d, keyAxis2d } from './key-axis';
import { keyHold } from './key-hold';

describe('key detectors', () => {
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

    it('keyHold follows the key and ignores auto-repeat', () => {
        const detector = keyHold('Shift').create(raw);
        raw.attach([detector]);
        const log = record(detector, ['hold']);

        key(window, 'keydown', 'Shift');
        key(window, 'keydown', 'Shift', { repeat: true });
        key(window, 'keyup', 'Shift');

        expect(log).toEqual(['hold:true', 'hold:false']);
    });

    it('keyHold releases on blur', () => {
        const detector = keyHold('Shift').create(raw);
        raw.attach([detector]);
        const log = record(detector, ['hold']);

        key(window, 'keydown', 'Shift');
        window.dispatchEvent(new Event('blur'));

        expect(log).toEqual(['hold:true', 'hold:false']);
    });

    it('keyHold ignores keys typed into an input', () => {
        const detector = keyHold('a').create(raw);
        raw.attach([detector]);
        const log = record(detector, ['hold']);
        const input = document.createElement('input');
        container.append(input);

        key(input, 'keydown', 'a');

        expect(log).toEqual([]);
    });

    it('keyAxis1d combines the opposite keys', () => {
        const detector = keyAxis1d({ negative: 'q', positive: 'e' }).create(raw);
        raw.attach([detector]);
        const log = record(detector, ['value']);

        key(window, 'keydown', 'e');
        key(window, 'keydown', 'q');
        key(window, 'keyup', 'e');
        key(window, 'keyup', 'q');

        expect(log).toEqual(['value:1', 'value:0', 'value:-1', 'value:0']);
    });

    it('keyAxis2d has up as positive y and normalizes diagonals', () => {
        const detector = keyAxis2d({ up: 'w', down: 's', left: 'a', right: 'd' }).create(raw);
        raw.attach([detector]);
        const values: { x: number; y: number }[] = [];
        detector.on('value', (v) => values.push(v as { x: number; y: number }));

        key(window, 'keydown', 'w');
        key(window, 'keydown', 'd');
        key(window, 'keyup', 'w');
        key(window, 'keyup', 'd');

        expect(values[0]).toEqual({ x: 0, y: 1 });
        expect(Math.hypot(values[1]!.x, values[1]!.y)).toBeCloseTo(1);
        expect(values[1]!.x).toBeGreaterThan(0);
        expect(values[1]!.y).toBeGreaterThan(0);
        expect(values[2]).toEqual({ x: 1, y: 0 });
        expect(values[3]).toEqual({ x: 0, y: 0 });
    });

    it('cancel releases held keys', () => {
        const detector = keyHold('a').create(raw);
        raw.attach([detector]);
        const log = record(detector, ['hold']);

        key(window, 'keydown', 'a');
        expect(detector.isActive()).toBe(true);
        detector.cancel();

        expect(log).toEqual(['hold:true', 'hold:false']);
        expect(detector.isActive()).toBe(false);
    });

    it('holds its claim while a key is down and ignores keys while a group holds it', () => {
        const detector = keyAxis1d({ negative: 'q', positive: 'e' }).create(raw);
        raw.attach([detector]);
        const log = record(detector, ['value']);
        const other = new Claim('other');
        new ExclusiveGroup('g', [detector.claimFor('value'), other]).attach();

        key(window, 'keydown', 'e');
        expect(detector.claimFor('value').held).toBe(true);
        expect(other.permits()).toBe(false);
        key(window, 'keyup', 'e');
        expect(other.permits()).toBe(true);

        other.tryClaim();
        key(window, 'keydown', 'e');
        key(window, 'keyup', 'e');

        expect(log).toEqual(['value:1', 'value:0']);
    });
});

import { describe, expect, it } from 'vitest';
import { RoundTripMeter } from './round-trip-meter';

function setup() {
    let t = 0;
    const meter = new RoundTripMeter(10, () => t);
    return { meter, at: (ms: number) => void (t = ms) };
}

describe('RoundTripMeter', () => {
    it('measures from the first send to the return', () => {
        const { meter, at } = setup();
        meter.sent('a');
        at(100);
        meter.sent('a');
        at(250);
        meter.returned('a');
        expect(meter.current()).toBe(250);
    });

    it('ignores unknown ids and returns only once', () => {
        const { meter, at } = setup();
        meter.returned('x');
        meter.sent('a');
        at(40);
        meter.returned('a');
        at(90);
        meter.returned('a');
        expect(meter.current()).toBe(40);
    });

    it('keeps the peak for the window', () => {
        const { meter, at } = setup();
        meter.sent('a');
        at(300);
        meter.returned('a');
        meter.sent('b');
        at(1400);
        meter.returned('b');
        expect(meter.current()).toBe(1100);
        expect(meter.max()).toBe(1100);
        at(11500);
        expect(meter.max()).toBe(0);
        expect(meter.current()).toBe(1100);
    });

    it('counts a command without an answer in the window as lost', () => {
        const { meter, at } = setup();
        meter.sent('a');
        meter.sent('b');
        at(5000);
        meter.returned('b');
        expect(meter.lost()).toBe(0);
        at(10000);
        expect(meter.lost()).toBe(1);
        meter.returned('a');
        expect(meter.lost()).toBe(1);
        expect(meter.current()).toBe(5000);
    });

    it('does not count cleared commands as lost', () => {
        const { meter, at } = setup();
        meter.sent('a');
        meter.clear();
        at(20000);
        expect(meter.lost()).toBe(0);
    });
});

import { describe, expect, it } from 'vitest';
import { RateCounter } from './rate-counter';

function setup() {
    let t = 0;
    const counter = new RateCounter(10, () => t);
    return { counter, at: (ms: number) => void (t = ms) };
}

describe('RateCounter', () => {
    it('reports the last completed second', () => {
        const { counter, at } = setup();
        counter.record(3);
        expect(counter.rate()).toBe(0);
        at(1000);
        expect(counter.rate()).toBe(3);
        at(2000);
        expect(counter.rate()).toBe(0);
    });

    it('keeps the peak for the window then forgets it', () => {
        const { counter, at } = setup();
        counter.record(5);
        at(1000);
        counter.record(2);
        expect(counter.max()).toBe(5);
        at(9999);
        expect(counter.max()).toBe(5);
        at(10000);
        expect(counter.max()).toBe(2);
        at(11000);
        expect(counter.max()).toBe(0);
        at(30000);
        expect(counter.max()).toBe(0);
    });
});

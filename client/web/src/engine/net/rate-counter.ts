/**
 * Message rate (count/s) with the peak over a trailing window.
 * Keeps one counter per second in a fixed ring, so memory does not depend on the message count.
 */
export class RateCounter {
    private readonly buckets: Float64Array;
    private lastSecond = 0;
    private started = false;

    constructor(
        private readonly windowSeconds = 10,
        private readonly now: () => number = () => performance.now()
    ) {
        this.buckets = new Float64Array(windowSeconds);
    }

    record(count = 1): void {
        const second = this.advance();
        this.buckets[second % this.windowSeconds] += count;
    }

    /** Count/s of the last completed second. */
    rate(): number {
        const second = this.advance();
        return this.buckets[(second - 1 + this.windowSeconds) % this.windowSeconds];
    }

    /** Highest count/s of any second in the window, including the running one. */
    max(): number {
        this.advance();
        let max = 0;
        for (const value of this.buckets) max = Math.max(max, value);
        return max;
    }

    // Moves to the current second and zeroes the buckets that fell out of the window.
    private advance(): number {
        const second = Math.floor(this.now() / 1000);
        if (!this.started) {
            this.started = true;
            this.lastSecond = second;
        }
        const gap = Math.min(second - this.lastSecond, this.windowSeconds);
        for (let i = 1; i <= gap; i++) this.buckets[(this.lastSecond + i) % this.windowSeconds] = 0;
        this.lastSecond = Math.max(this.lastSecond, second);
        return this.lastSecond;
    }
}

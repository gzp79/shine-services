const MAX_IN_FLIGHT = 4096;

/**
 * Round trip of commands: the time from sending a command to getting it back, last value and peak over a
 * trailing window. A command with no answer within the window is counted as lost. Only the in-flight ids and one
 * peak per second are kept.
 */
export class RoundTripMeter {
    private readonly sentAt = new Map<string, number>();
    private readonly peaks: Float64Array;
    private lastSecond = 0;
    private started = false;
    private latest = 0;
    private lostTotal = 0;

    constructor(
        private readonly windowSeconds = 10,
        private readonly now: () => number = () => performance.now()
    ) {
        this.peaks = new Float64Array(windowSeconds);
    }

    /** The first send of a command starts its clock; a resend keeps it. */
    sent(commandId: string): void {
        this.expire();
        if (this.sentAt.has(commandId)) return;
        if (this.sentAt.size >= MAX_IN_FLIGHT) {
            const oldest = this.sentAt.keys().next();
            if (!oldest.done) {
                this.sentAt.delete(oldest.value);
                this.lostTotal++;
            }
        }
        this.sentAt.set(commandId, this.now());
    }

    /** The command came back, or was refused. */
    returned(commandId: string): void {
        this.expire();
        const start = this.sentAt.get(commandId);
        if (start === undefined) return;
        this.sentAt.delete(commandId);
        const elapsed = this.now() - start;
        const second = this.advance();
        this.latest = elapsed;
        const slot = second % this.windowSeconds;
        this.peaks[slot] = Math.max(this.peaks[slot], elapsed);
    }

    /** Round trip (ms) of the last command that came back. */
    current(): number {
        return this.latest;
    }

    /** Longest round trip (ms) of the window. */
    max(): number {
        this.advance();
        let max = 0;
        for (const value of this.peaks) max = Math.max(max, value);
        return max;
    }

    /** Commands that got no answer within the window since the start (an answer after that is ignored). */
    lost(): number {
        this.expire();
        return this.lostTotal;
    }

    /** Forgets the in-flight commands without counting them as lost. */
    clear(): void {
        this.sentAt.clear();
    }

    // The map is in send order, so the expired ones are at the front.
    private expire(): void {
        const limit = this.now() - this.windowSeconds * 1000;
        for (const [id, start] of this.sentAt) {
            if (start > limit) break;
            this.sentAt.delete(id);
            this.lostTotal++;
        }
    }

    private advance(): number {
        const second = Math.floor(this.now() / 1000);
        if (!this.started) {
            this.started = true;
            this.lastSecond = second;
        }
        const gap = Math.min(second - this.lastSecond, this.windowSeconds);
        for (let i = 1; i <= gap; i++) this.peaks[(this.lastSecond + i) % this.windowSeconds] = 0;
        this.lastSecond = Math.max(this.lastSecond, second);
        return this.lastSecond;
    }
}

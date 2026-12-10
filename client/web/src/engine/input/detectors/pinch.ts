import { DetectorBase, type DetectorDefinition, detectorDefinition } from '../detector';
import type { PinchStep, Point, PointPair } from '../types';

export type PinchOutputs = {
    start: PinchStep;
    move: PinchStep;
    end: PinchStep;
};

// Two fingers. It follows the first two fingers that land, and runs from the moment the second one lands until
// one of them lifts. It claims when it starts; when the claim is denied, for example by a finger drag that
// already runs, the two fingers do nothing until a new second finger lands.
class PinchDetector extends DetectorBase {
    readonly blocksTouchScroll = true;

    // The followed fingers, in the order they landed
    private readonly fingers = new Map<number, Point>();
    private running = false;
    private start: PointPair | null = null;
    private last: PointPair | null = null;

    pointerdown(ev: PointerEvent): void {
        if (ev.pointerType !== 'touch' || this.fingers.size >= 2) return;
        this.fingers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
        if (this.fingers.size === 1) this.beginInteraction();
        if (this.fingers.size === 2) this.tryStart();
    }

    pointermove(ev: PointerEvent): void {
        if (!this.fingers.has(ev.pointerId)) return;
        this.fingers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
        if (this.running) this.move();
    }

    pointerup(ev: PointerEvent): void {
        this.lift(ev.pointerId);
    }

    pointercancel(ev: PointerEvent): void {
        this.lift(ev.pointerId);
    }

    blur(): void {
        this.cancel();
    }

    isActive(): boolean {
        return this.fingers.size > 0;
    }

    cancel(): void {
        this.stop();
        this.fingers.clear();
    }

    state(): string {
        return this.running ? 'pinching' : this.fingers.size === 0 ? 'idle' : `${this.fingers.size} finger`;
    }

    private tryStart(): void {
        const claim = this.claimFor('pinch');
        if (!claim.tryClaim()) return;
        const pair = this.pair();
        this.running = true;
        this.start = pair;
        this.last = pair;
        this.emit('start', this.stepOf(pair));
    }

    private move(): void {
        const cur = this.pair();
        this.emit('move', { start: copy(this.start!), prev: copy(this.last!), cur: copy(cur) });
        this.last = cur;
    }

    private lift(pointerId: number): void {
        if (!this.fingers.has(pointerId)) return;
        this.stop();
        this.fingers.delete(pointerId);
    }

    // Ends a running pinch where it was
    private stop(): void {
        if (!this.running) return;
        this.emit('end', { start: copy(this.start!), prev: copy(this.last!), cur: copy(this.last!) });
        this.running = false;
        this.start = null;
        this.last = null;
        this.releaseClaims();
    }

    private pair(): PointPair {
        const [a, b] = [...this.fingers.values()];
        return [{ ...a! }, { ...b! }];
    }

    private stepOf(pair: PointPair): PinchStep {
        return { start: copy(pair), prev: copy(pair), cur: copy(pair) };
    }
}

function copy(pair: PointPair): PointPair {
    return [{ ...pair[0] }, { ...pair[1] }];
}

// Two fingers as a pinch, pan and rotation of the pair.
export function pinch(): DetectorDefinition<PinchOutputs> {
    return detectorDefinition<PinchOutputs>(
        'touch.pinch',
        'touch:pair',
        { start: { claim: 'pinch' }, move: { claim: 'pinch' }, end: { claim: 'pinch' } },
        () => new PinchDetector()
    );
}

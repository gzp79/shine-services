import { DetectorBase, type DetectorDefinition, type DetectorHost, detectorDefinition } from '../detector';
import type { Point } from '../types';
import { DetectorConst } from './constants';
import { isTyping, keyName } from './key-input';

// Interleaved `x0, y0, x1, y1, ...` in normalized device coordinates of the container:
// center (0, 0), x to the right, y up, both in -1 to 1.
export type StrokePoints = Float32Array;

export type StrokeOutputs = {
    // Whether capture mode is on
    capture: boolean;
    // The points so far; a view into the recording buffer, valid until the next event
    'stroke.move': StrokePoints;
    // The finished stroke, a copy
    'stroke.end': StrokePoints;
};

export type StrokeOptions = {
    // The device the stroke is drawn with: the left mouse button, or one finger
    source: 'pointer' | 'touch';
    // The key that turns capture mode on and off
    toggle?: string;
};

// Records what is drawn while capture mode is on. Capture mode is a toggle key, and a stroke is a press
// that starts while it is on. It claims at the press, not at the move threshold, so it wins against a press
// drag that is decided on the first move.
//
// A cancel discards the stroke and turns capture mode off. A stroke longer than the buffer is dropped.
class StrokeDetector extends DetectorBase {
    readonly blocksTouchScroll: boolean;

    private capturing = false;
    private pointerId: number | null = null;
    private readonly fingers = new Set<number>();
    private readonly buffer = new Float32Array(DetectorConst.STROKE_MAX_POINTS * 2);
    private count = 0;
    private overflow = false;
    private readonly toggle: string;

    constructor(
        private readonly host: DetectorHost,
        private readonly source: 'pointer' | 'touch',
        toggle: string
    ) {
        super();
        this.toggle = toggle.toLowerCase();
        this.blocksTouchScroll = source === 'touch';
    }

    keydown(ev: KeyboardEvent): void {
        if (isTyping(ev) || keyName(ev) !== this.toggle) return;
        ev.preventDefault();
        if (ev.repeat) return;
        this.beginInteraction();
        this.setCapturing(!this.capturing);
    }

    pointerdown(ev: PointerEvent): void {
        if (ev.pointerType === 'touch') this.fingers.add(ev.pointerId);
        if (!this.capturing || this.pointerId !== null || !this.isSource(ev)) return;
        if (this.source === 'touch' && this.fingers.size !== 1) return;
        if (!this.claimFor('stroke').tryClaim()) return;

        this.pointerId = ev.pointerId;
        this.host.capturePointer(ev.pointerId);
        this.count = 0;
        this.overflow = false;
        this.push(ev);
    }

    pointermove(ev: PointerEvent): void {
        if (ev.pointerId !== this.pointerId) return;
        this.push(ev);
        if (!this.overflow) this.emit('stroke.move', this.buffer.subarray(0, this.count * 2));
    }

    pointerup(ev: PointerEvent): void {
        this.fingers.delete(ev.pointerId);
        if (ev.pointerId !== this.pointerId) return;
        this.push(ev);
        if (!this.overflow && this.count > 0) this.emit('stroke.end', this.buffer.slice(0, this.count * 2));
        this.endStroke();
    }

    pointercancel(ev: PointerEvent): void {
        this.fingers.delete(ev.pointerId);
        if (ev.pointerId === this.pointerId) this.endStroke();
    }

    blur(): void {
        this.cancel();
    }

    // Capture mode holds the active schema, so a schema switch cannot lose a stroke that is about to start.
    isActive(): boolean {
        return this.capturing || this.pointerId !== null;
    }

    // Forgets the fingers too: a finger lifted while the input was off never reported its end
    cancel(): void {
        this.fingers.clear();
        this.endStroke();
        this.setCapturing(false);
    }

    state(): string {
        if (this.pointerId !== null) return this.overflow ? 'overflow' : `${this.count} points`;
        return this.capturing ? 'capturing' : 'idle';
    }

    private isSource(ev: PointerEvent): boolean {
        return this.source === 'touch' ? ev.pointerType === 'touch' : ev.pointerType !== 'touch' && ev.button === 0;
    }

    private setCapturing(value: boolean): void {
        if (this.capturing === value) return;
        this.capturing = value;
        if (!value) this.endStroke();
        this.emit('capture', value);
    }

    private push(ev: PointerEvent): void {
        if (this.count >= DetectorConst.STROKE_MAX_POINTS) {
            this.overflow = true;
            return;
        }
        const p = this.normalize({ x: ev.clientX, y: ev.clientY });
        this.buffer[this.count * 2] = p.x;
        this.buffer[this.count * 2 + 1] = p.y;
        this.count++;
    }

    private normalize(p: Point): Point {
        const rect = this.host.container.getBoundingClientRect();
        return {
            x: ((p.x - rect.left) / (rect.width || 1)) * 2 - 1,
            y: -(((p.y - rect.top) / (rect.height || 1)) * 2 - 1)
        };
    }

    // Drops what was recorded and frees the pointer and the claim
    private endStroke(): void {
        if (this.pointerId !== null) this.host.releasePointer(this.pointerId);
        this.pointerId = null;
        this.count = 0;
        this.overflow = false;
        this.releaseClaims();
    }
}

// Draws strokes while capture mode is on; the toggle key (space by default) switches the mode.
export function stroke(options: StrokeOptions): DetectorDefinition<StrokeOutputs> {
    return detectorDefinition<StrokeOutputs>(
        `stroke.${options.source}`,
        `stroke:${options.source}`,
        { capture: {}, 'stroke.move': { claim: 'stroke' }, 'stroke.end': { claim: 'stroke' } },
        (host) => new StrokeDetector(host, options.source, options.toggle ?? ' ')
    );
}

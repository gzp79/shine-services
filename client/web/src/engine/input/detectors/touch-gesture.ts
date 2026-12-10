import { DetectorBase, type DetectorDefinition, type DetectorHost, detectorDefinition } from '../detector';
import type { Point } from '../types';
import { type PressOutputs, pressOutputs } from './press-outputs';
import { type PressOptions, PressRecognizer } from './press-recognizer';

// The press of one finger. A press begins only for the sole finger on the screen: a second finger voids a
// press that has not claimed yet, and a claimed drag keeps going. Fingers that arrive while another is down
// never start a press.
class TouchGestureDetector extends DetectorBase {
    readonly blocksTouchScroll = true;

    private pointerId: number | null = null;
    private readonly fingers = new Set<number>();
    private readonly press: PressRecognizer;

    constructor(
        private readonly host: DetectorHost,
        options?: PressOptions
    ) {
        super();
        this.press = new PressRecognizer({ emit: (o, v) => this.emit(o, v), claim: (n) => this.claimFor(n) }, options);
    }

    pointerdown(ev: PointerEvent): void {
        if (ev.pointerType !== 'touch') return;
        this.fingers.add(ev.pointerId);
        if (this.fingers.size === 1) {
            this.beginInteraction();
            this.pointerId = ev.pointerId;
            this.host.capturePointer(ev.pointerId);
            this.press.down(position(ev));
        } else {
            this.press.void();
        }
    }

    pointermove(ev: PointerEvent): void {
        if (ev.pointerType === 'touch' && ev.pointerId === this.pointerId) this.press.move(position(ev));
    }

    pointerup(ev: PointerEvent): void {
        if (ev.pointerType !== 'touch') return;
        this.fingers.delete(ev.pointerId);
        if (ev.pointerId === this.pointerId) {
            this.press.up(position(ev));
            this.release();
        }
    }

    pointercancel(ev: PointerEvent): void {
        if (ev.pointerType !== 'touch') return;
        this.fingers.delete(ev.pointerId);
        if (ev.pointerId === this.pointerId) this.cancel();
    }

    blur(): void {
        this.cancel();
        this.fingers.clear();
    }

    isActive(): boolean {
        return this.pointerId !== null;
    }

    cancel(): void {
        if (this.pointerId === null) return;
        this.press.cancel();
        this.release();
    }

    state(): string {
        return this.press.label;
    }

    private release(): void {
        if (this.pointerId !== null) this.host.releasePointer(this.pointerId);
        this.pointerId = null;
    }
}

function position(ev: PointerEvent): Point {
    return { x: ev.clientX, y: ev.clientY };
}

// The press of one finger, as the outputs of `PressOutputs`.
export function touchGesture(options?: PressOptions): DetectorDefinition<PressOutputs> {
    return detectorDefinition<PressOutputs>(
        'touch.finger',
        'touch:finger',
        pressOutputs,
        (host) => new TouchGestureDetector(host, options)
    );
}

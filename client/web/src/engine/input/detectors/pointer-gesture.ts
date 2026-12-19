import { DetectorBase, type DetectorDefinition, type DetectorHost, detectorDefinition } from '../detector';
import type { Point } from '../types';
import { type PressOptions, type PressOutputs, PressRecognizer, pressOutputs } from './press-recognizer';

export type PointerButton = 'left' | 'middle' | 'right';

// Bit of each button in `PointerEvent.buttons`
const buttonMasks: Record<PointerButton, number> = { left: 1, right: 2, middle: 4 };

// The press of one mouse or pen button. Touch pointers are left to the touch gesture.
//
// It follows the `buttons` bit of its own button on every pointer event: a browser reports a second button
// pressed or released during a drag as a move, so a press of this button can begin and end on one.
class PointerGestureDetector extends DetectorBase {
    readonly suppressContextMenu: boolean;

    private pointerId: number | null = null;
    private captured = false;
    private readonly mask: number;
    private readonly press: PressRecognizer;

    constructor(
        private readonly host: DetectorHost,
        button: PointerButton,
        options?: PressOptions
    ) {
        super();
        this.mask = buttonMasks[button];
        // A right-button press would open the context menu
        this.suppressContextMenu = button === 'right';
        this.press = new PressRecognizer(
            { emit: (o, v) => this.emit(o, v), claim: (n) => this.claimFor(n), dragStarted: () => this.capture() },
            options
        );
    }

    pointerdown(ev: PointerEvent): void {
        if (this.pointerId === null && ev.pointerType !== 'touch' && this.isDown(ev)) this.begin(ev);
    }

    pointermove(ev: PointerEvent): void {
        if (ev.pointerType === 'touch') return;
        if (this.pointerId === null) {
            if (this.isDown(ev) && this.host.pointerStartedWithinContainer(ev.pointerId)) this.begin(ev);
        } else if (ev.pointerId === this.pointerId) {
            if (this.isDown(ev)) this.press.move(position(ev));
            else this.finish(ev);
        }
    }

    pointerup(ev: PointerEvent): void {
        if (ev.pointerId === this.pointerId) this.finish(ev);
    }

    pointercancel(ev: PointerEvent): void {
        if (ev.pointerId === this.pointerId) this.cancel();
    }

    blur(): void {
        this.cancel();
    }

    isActive(): boolean {
        return this.pointerId !== null;
    }

    cancel(): void {
        this.press.cancel();
        this.release();
    }

    state(): string {
        return this.press.label;
    }

    private isDown(ev: PointerEvent): boolean {
        return (ev.buttons & this.mask) !== 0;
    }

    private begin(ev: PointerEvent): void {
        this.beginInteraction();
        this.pointerId = ev.pointerId;
        this.press.down(position(ev));
    }

    private capture(): void {
        if (this.pointerId === null || this.captured) return;
        this.host.capturePointer(this.pointerId);
        this.captured = true;
    }

    private finish(ev: PointerEvent): void {
        this.press.up(position(ev));
        this.release();
    }

    private release(): void {
        if (this.pointerId !== null && this.captured) this.host.releasePointer(this.pointerId);
        this.captured = false;
        this.pointerId = null;
    }
}

function position(ev: PointerEvent): Point {
    return { x: ev.clientX, y: ev.clientY };
}

// The press of one mouse or pen button, as the outputs of `PressOutputs`.
export function pointerGesture(button: PointerButton, options?: PressOptions): DetectorDefinition<PressOutputs> {
    return detectorDefinition<PressOutputs>(
        `pointer.${button}`,
        `pointer:${button}`,
        pressOutputs,
        (host) => new PointerGestureDetector(host, button, options)
    );
}

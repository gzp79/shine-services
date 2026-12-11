// Helpers to drive the input system from tests (jsdom): dispatch browser events and record outputs.
import type { Detector } from './detector';

export type PointerInit = {
    x?: number;
    y?: number;
    id?: number;
    // The button of the event, 0 left, 1 middle, 2 right
    button?: number;
    // Bits of the buttons held after the event; defaults to the bit of `button` on a down and 0 otherwise
    buttons?: number;
    pointerType?: 'mouse' | 'pen' | 'touch';
};

export type PointerEventType =
    | 'pointerdown'
    | 'pointermove'
    | 'pointerup'
    | 'pointercancel'
    | 'pointerenter'
    | 'pointerleave'
    | 'lostpointercapture';

const bitOfButton = [1, 4, 2];

export function pointer(target: EventTarget, type: PointerEventType, init: PointerInit = {}): void {
    const button = init.button ?? 0;
    const buttons = init.buttons ?? (type === 'pointerdown' ? bitOfButton[button]! : 0);
    target.dispatchEvent(
        new PointerEvent(type, {
            bubbles: true,
            clientX: init.x ?? 0,
            clientY: init.y ?? 0,
            pointerId: init.id ?? 1,
            pointerType: init.pointerType ?? 'mouse',
            button,
            buttons
        })
    );
}

// A finger: the pointer type is touch and each finger has its own id.
export function touch(target: EventTarget, type: PointerEventType, init: Omit<PointerInit, 'pointerType'> = {}): void {
    pointer(target, type, { ...init, pointerType: 'touch', buttons: init.buttons ?? (type === 'pointerdown' ? 1 : 0) });
}

export function key(target: EventTarget, type: 'keydown' | 'keyup', k: string, init: KeyboardEventInit = {}): void {
    target.dispatchEvent(new KeyboardEvent(type, { key: k, bubbles: true, ...init }));
}

// Records what a detector emits, in order, as `name` or `name:json` lines.
export function record(detector: Detector, outputs: readonly string[]): string[] {
    const log: string[] = [];
    for (const output of outputs) {
        detector.on(output, (value) => log.push(value === undefined ? output : `${output}:${JSON.stringify(value)}`));
    }
    return log;
}

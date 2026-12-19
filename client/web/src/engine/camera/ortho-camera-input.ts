import type { WheelScroll } from '../input/detectors/wheel';
import type { PinchStep, Point } from '../input/types';

const WHEEL_ZOOM_PER_PIXEL = 0.0015;

// One thing the user asked of the camera. Zooms and pans do not commute, so they are kept in order.
export type OrthoCameraOp =
    | { kind: 'pan'; delta: Point }
    | { kind: 'zoom'; at: Point; factor: number }
    | { kind: 'pinch'; step: PinchStep }
    | { kind: 'fit'; width: number; height: number };

// The pending inputs of the ortho camera.
export class OrthoCameraInput {
    private pending: OrthoCameraOp[] = [];

    readonly actions = {
        pan: (delta: Point): void => {
            this.pending.push({ kind: 'pan', delta });
        },
        zoomWheel: (scroll: WheelScroll): void => {
            this.pending.push({ kind: 'zoom', at: scroll.at, factor: Math.exp(-scroll.delta * WHEEL_ZOOM_PER_PIXEL) });
        },
        pinch: (step: PinchStep): void => {
            this.pending.push({ kind: 'pinch', step });
        }
    };

    // Asks to show the whole `width` x `height` area, centered on the origin.
    requestFit(width: number, height: number): void {
        this.pending.push({ kind: 'fit', width, height });
    }

    // The pending operations in arrival order; the queue is empty afterwards.
    drain(): OrthoCameraOp[] {
        const ops = this.pending;
        this.pending = [];
        return ops;
    }
}

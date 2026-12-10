import { input } from '../../engine/input/catalog';
import { schema } from '../../engine/input/schema';
import type { Point } from '../../engine/input/types';

// The state of the pixel map's input: a tap, with the mouse or a finger, says where to paint.
// Dragging and pinching are left to the orbit controls.
export class PixelMapInput {
    constructor(private readonly onPaintAt: (pos: Point) => void) {}

    readonly actions = {
        paintAt: (pos: Point): void => this.onPaintAt(pos)
    };
}

export const pixelMapSchema = schema<PixelMapInput>('pixel-map')
    .map(input.pointer.left.tap, (s) => s.actions.paintAt)
    .map(input.touch.finger.tap, (s) => s.actions.paintAt)
    .build();

import type { OrthoCameraInput } from '../../engine/camera/ortho-camera-input';
import { input } from '../../engine/input/catalog';
import { schema } from '../../engine/input/schema';
import type { DragStep, Point } from '../../engine/input/types';

// The state of the pixel map's input: painting, and the actions that navigate the ortho camera.
export class PixelMapInput {
    constructor(
        readonly navigation: OrthoCameraInput,
        private readonly onPaintAt: (pos: Point) => void
    ) {}

    readonly actions = {
        paintAt: (pos: Point): void => this.onPaintAt(pos)
    };
}

const dragPos = (step: DragStep): Point => step.cur;

// Paint: left tap and drag, touch tap and long drag (a quick finger drag pans).
// Camera: right mouse drag and finger drag pan, pinch zooms and pans, the wheel zooms to the pointer.
export const pixelMapSchema = schema<PixelMapInput>('pixel-map')
    .map(input.pointer.left.tap, (s) => s.actions.paintAt)
    .map(input.pointer.left.drag.start, (s) => s.actions.paintAt)
    .map(input.pointer.left.drag.move, (s) => s.actions.paintAt, dragPos)
    .map(input.touch.finger.tap, (s) => s.actions.paintAt)
    .map(input.touch.finger.longDrag.start, (s) => s.actions.paintAt)
    .map(input.touch.finger.longDrag.move, (s) => s.actions.paintAt, dragPos)
    .map(input.pointer.right.drag.delta, (s) => s.navigation.actions.pan)
    .map(input.touch.finger.drag.delta, (s) => s.navigation.actions.pan)
    .map(input.touch.pinch.move, (s) => s.navigation.actions.pinch)
    .map(input.wheel.scroll, (s) => s.navigation.actions.zoomWheel)
    .exclusiveGroup('touch-navigation', [input.touch.finger.drag, input.touch.pinch])
    .build();

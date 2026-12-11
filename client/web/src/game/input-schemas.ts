import { InputConst } from '../constants';
import { input } from '../engine/input/catalog';
import { schema } from '../engine/input/schema';
import type { DragStep } from '../engine/input/types';
import type { InputState } from './input-state';

const wasd = input.keys.axis2d({ up: 'w', down: 's', left: 'a', right: 'd' });
const sprint = input.keys.hold('Shift');
const rotateKeys = input.keys.axis1d({ negative: 'q', positive: 'e' });
const zoomKeys = input.keys.axis1d({ negative: 'r', positive: 'f' });

const current = (step: DragStep) => step.cur;

export const desktopSchema = schema<InputState>('desktop')
    .map(wasd, (s) => s.actions.move)
    .map(sprint, (s) => s.actions.sprint)
    .map(rotateKeys, (s) => s.actions.rotate)
    .map(zoomKeys, (s) => s.actions.zoom)
    .map(input.pointer.left.tap, (s) => s.actions.moveTo)
    .map(input.pointer.left.drag.start, (s) => s.actions.moveTo)
    .map(input.pointer.left.drag.move, (s) => s.actions.moveTo, current)
    .map(input.pointer.left.drag.end, (s) => s.actions.moveTo)
    .map(
        input.pointer.right.drag.delta,
        (s) => s.actions.rotateBy,
        (delta) => delta.x * InputConst.ROTATE_SENSITIVITY
    )
    .map(
        input.wheel.delta,
        (s) => s.actions.zoomBy,
        (delta) => delta * InputConst.ZOOM_SENSITIVITY
    )
    .map(input.hover.enter, (s) => s.actions.pointerAt)
    .map(input.hover.at, (s) => s.actions.pointerAt)
    .map(input.hover.leave, (s) => s.actions.pointerLeave)
    .exclusiveGroup('move', [wasd, input.pointer.left.tap, input.pointer.left.drag])
    .exclusiveGroup('rotate', [rotateKeys, input.pointer.right.drag])
    .exclusiveGroup('zoom', [zoomKeys, input.wheel])
    .build();

// One finger: a tap or a drag moves the cursor.
export const touchSchema = schema<InputState>('touch')
    .map(input.touch.finger.tap, (s) => s.actions.moveTo)
    .map(input.touch.finger.drag.start, (s) => s.actions.moveTo)
    .map(input.touch.finger.drag.move, (s) => s.actions.moveTo, current)
    .map(input.touch.finger.drag.end, (s) => s.actions.moveTo)
    .build();

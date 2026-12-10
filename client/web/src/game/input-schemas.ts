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

// Keyboard and mouse. Inputs that do the same thing never run together; the first to start holds it:
// - WASD or left tap and drag move the cursor
// - Q/E or right drag rotate
// - R/F or the wheel zoom
// - a long left drag interacts, and mutes the hover while it runs
export const desktopSchema = schema<InputState>('desktop')
    .map(wasd, (s) => s.actions.move)
    .map(sprint, (s) => s.actions.sprint)
    .map(rotateKeys, (s) => s.actions.rotate)
    .map(zoomKeys, (s) => s.actions.zoom)
    .map(input.pointer.left.tap, (s) => s.actions.moveTo)
    .map(input.pointer.left.drag.start, (s) => s.actions.moveTo)
    .map(input.pointer.left.drag.move, (s) => s.actions.moveTo, current)
    .map(input.pointer.left.drag.end, (s) => s.actions.moveTo)
    .map(input.pointer.left.longDrag.start, (s) => s.actions.interactStart)
    .map(input.pointer.left.longDrag.move, (s) => s.actions.interactMove, current)
    .map(input.pointer.left.longDrag.end, (s) => s.actions.interactEnd)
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
    .map(input.hover.at, (s) => s.actions.pointerAt)
    .map(input.hover.leave, (s) => s.actions.pointerLeave)
    .exclusiveGroup('move', [wasd, input.pointer.left.tap, input.pointer.left.drag])
    .exclusiveGroup('rotate', [rotateKeys, input.pointer.right.drag])
    .exclusiveGroup('zoom', [zoomKeys, input.wheel])
    .exclusiveGroup('hover', [input.pointer.left.longDrag, input.hover.at])
    .build();

// One finger: a tap or a drag moves the cursor, a long drag interacts.
export const touchSchema = schema<InputState>('touch')
    .map(input.touch.finger.tap, (s) => s.actions.moveTo)
    .map(input.touch.finger.drag.start, (s) => s.actions.moveTo)
    .map(input.touch.finger.drag.move, (s) => s.actions.moveTo, current)
    .map(input.touch.finger.drag.end, (s) => s.actions.moveTo)
    .map(input.touch.finger.longDrag.start, (s) => s.actions.interactStart)
    .map(input.touch.finger.longDrag.move, (s) => s.actions.interactMove, current)
    .map(input.touch.finger.longDrag.end, (s) => s.actions.interactEnd)
    .build();

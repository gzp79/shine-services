import type { DetectorDefinition, OutputTypes } from './detector';
import { gamepad } from './detectors/gamepad';
import { hover } from './detectors/hover';
import { type KeyAxis1dKeys, type KeyAxis2dKeys, keyAxis1d, keyAxis2d } from './detectors/key-axis';
import { keyHold } from './detectors/key-hold';
import { pinch } from './detectors/pinch';
import { pointerGesture } from './detectors/pointer-gesture';
import type { PressOutputs } from './detectors/press-recognizer';
import { stroke } from './detectors/stroke';
import { touchGesture } from './detectors/touch-gesture';
import { wheel } from './detectors/wheel';
import { signal, source } from './source';

// Everything an app can map. The detector definitions behind it are shared, so every schema that names
// `input.pointer.left.drag` runs on the same detector.

// A press: a tap, a long tap and the two drags. The outputs of a drag run under one claim. `held` fires
// when the hold time elapses, before the press is decided.
function press(detector: DetectorDefinition<PressOutputs>) {
    return {
        held: source(signal(detector, 'held')),
        tap: source(signal(detector, 'tap')),
        tapConfirmed: source(signal(detector, 'tapConfirmed')),
        doubleTap: source(signal(detector, 'doubleTap')),
        longTap: source(signal(detector, 'longTap')),
        drag: source({
            start: signal(detector, 'drag.start'),
            move: signal(detector, 'drag.move'),
            delta: signal(detector, 'drag.delta'),
            end: signal(detector, 'drag.end')
        }),
        longDrag: source({
            start: signal(detector, 'longDrag.start'),
            move: signal(detector, 'longDrag.move'),
            delta: signal(detector, 'longDrag.delta'),
            end: signal(detector, 'longDrag.end')
        })
    };
}

function strokes(detector: ReturnType<typeof stroke>) {
    return {
        capture: source(signal(detector, 'capture')),
        draw: source({ move: signal(detector, 'stroke.move'), end: signal(detector, 'stroke.end') })
    };
}

const pointerDefinitions = {
    left: pointerGesture('left', { longPress: true }),
    middle: pointerGesture('middle', { longPress: true }),
    right: pointerGesture('right', { longPress: true })
};
const touchFinger = touchGesture({ longPress: true });
const touchPinch = pinch();
const wheelDefinition = wheel();
const hoverDefinition = hover();
const gamepadDefinition = gamepad();

// Key detectors are made per set of keys; asking for the same keys again gives the same detector, so that
// two schemas share it.
const keyDefinitions = new Map<string, DetectorDefinition<OutputTypes>>();
function shared<D extends DetectorDefinition<OutputTypes>>(create: () => D): D {
    const made = create();
    const known = keyDefinitions.get(made.id);
    if (known) return known as D;
    keyDefinitions.set(made.id, made);
    return made;
}

export const input = {
    pointer: {
        left: press(pointerDefinitions.left),
        middle: press(pointerDefinitions.middle),
        right: press(pointerDefinitions.right),
        stroke: strokes(stroke({ source: 'pointer' }))
    },
    touch: {
        finger: press(touchFinger),
        pinch: source({
            start: signal(touchPinch, 'start'),
            move: signal(touchPinch, 'move'),
            end: signal(touchPinch, 'end')
        }),
        stroke: strokes(stroke({ source: 'touch' }))
    },
    wheel: source({ delta: signal(wheelDefinition, 'delta'), scroll: signal(wheelDefinition, 'scroll') }),
    hover: {
        enter: source(signal(hoverDefinition, 'enter')),
        at: source(signal(hoverDefinition, 'at')),
        leave: source(signal(hoverDefinition, 'leave'))
    },
    gamepad: {
        leftStick: source(signal(gamepadDefinition, 'leftStick')),
        rightStick: source(signal(gamepadDefinition, 'rightStick')),
        buttonA: source(signal(gamepadDefinition, 'buttonA')),
        buttonB: source(signal(gamepadDefinition, 'buttonB')),
        buttonX: source(signal(gamepadDefinition, 'buttonX')),
        buttonY: source(signal(gamepadDefinition, 'buttonY'))
    },
    keys: {
        // WASD like keys as a direction of at most unit length, up is positive y
        axis2d: (keys: KeyAxis2dKeys) => {
            const definition = shared(() => keyAxis2d(keys));
            return source(signal(definition, 'value'));
        },
        // Two keys as a value from -1 to 1
        axis1d: (keys: KeyAxis1dKeys) => {
            const definition = shared(() => keyAxis1d(keys));
            return source(signal(definition, 'value'));
        },
        // One key as a held button
        hold: (key: string) => {
            const definition = shared(() => keyHold(key));
            return source(signal(definition, 'hold'));
        }
    }
};

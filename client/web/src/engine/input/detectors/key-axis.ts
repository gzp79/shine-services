import { type DetectorDefinition, detectorDefinition } from '../detector';
import type { Point } from '../types';
import { KeyDetector } from './key-input';

export type KeyAxis1dOutputs = { value: number };
export type KeyAxis2dOutputs = { value: Point };

export type KeyAxis1dKeys = { negative: string; positive: string };
export type KeyAxis2dKeys = { up: string; down: string; left: string; right: string };

class KeyAxis1dDetector extends KeyDetector {
    private last = 0;

    constructor(private readonly mapping: KeyAxis1dKeys) {
        super([mapping.negative, mapping.positive], 'value');
    }

    protected changed(): void {
        const value = (this.isHeld(this.mapping.positive) ? 1 : 0) - (this.isHeld(this.mapping.negative) ? 1 : 0);
        if (value === this.last) return;
        this.last = value;
        this.emit('value', value);
    }
}

class KeyAxis2dDetector extends KeyDetector {
    private last: Point = { x: 0, y: 0 };

    constructor(private readonly mapping: KeyAxis2dKeys) {
        super([mapping.up, mapping.down, mapping.left, mapping.right], 'value');
    }

    protected changed(): void {
        const x = (this.isHeld(this.mapping.right) ? 1 : 0) - (this.isHeld(this.mapping.left) ? 1 : 0);
        const y = (this.isHeld(this.mapping.up) ? 1 : 0) - (this.isHeld(this.mapping.down) ? 1 : 0);
        // A diagonal is as long as a straight line
        const length = Math.hypot(x, y) || 1;
        const value = { x: x / length, y: y / length };
        if (value.x === this.last.x && value.y === this.last.y) return;
        this.last = value;
        this.emit('value', { ...value });
    }
}

// Two keys as a value from -1 to 1, such as Q and E.
export function keyAxis1d(mapping: KeyAxis1dKeys): DetectorDefinition<KeyAxis1dOutputs> {
    const keys = `${mapping.negative}${mapping.positive}`.toLowerCase();
    return detectorDefinition<KeyAxis1dOutputs>(
        `keys.axis1d.${keys}`,
        `keys:${keys}`,
        { value: { rest: 0 } },
        () => new KeyAxis1dDetector(mapping)
    );
}

// Four keys as a direction of at most unit length, such as WASD. Up is positive y.
export function keyAxis2d(mapping: KeyAxis2dKeys): DetectorDefinition<KeyAxis2dOutputs> {
    const keys = `${mapping.up}${mapping.left}${mapping.down}${mapping.right}`.toLowerCase();
    return detectorDefinition<KeyAxis2dOutputs>(
        `keys.axis2d.${keys}`,
        `keys:${keys}`,
        { value: { rest: { x: 0, y: 0 } } },
        () => new KeyAxis2dDetector(mapping)
    );
}

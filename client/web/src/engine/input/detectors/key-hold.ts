import { type DetectorDefinition, detectorDefinition } from '../detector';
import { KeyDetector } from './key-input';

export type KeyHoldOutputs = { hold: boolean };

class KeyHoldDetector extends KeyDetector {
    private last = false;

    constructor(private readonly key: string) {
        super([key], 'hold');
    }

    protected changed(): void {
        const pressed = this.isHeld(this.key);
        if (pressed === this.last) return;
        this.last = pressed;
        this.emit('hold', pressed);
    }
}

// One key as a button: true while it is held, false when it is released, on blur or on cancel.
export function keyHold(key: string): DetectorDefinition<KeyHoldOutputs> {
    const name = key.toLowerCase();
    return detectorDefinition<KeyHoldOutputs>(
        `keys.hold.${name}`,
        `keys:${name}`,
        { hold: { rest: false } },
        () => new KeyHoldDetector(key)
    );
}

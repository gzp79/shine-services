import { DetectorBase, type DetectorDefinition, detectorDefinition } from '../detector';
import type { Point } from '../types';
import { DetectorConst } from './constants';

export type GamepadOutputs = {
    // Up is positive y
    leftStick: Point;
    rightStick: Point;
    buttonA: boolean;
    buttonB: boolean;
    buttonX: boolean;
    buttonY: boolean;
};

export type GamepadOptions = {
    deadZone?: number;
    // Where the pads come from; the browser's by default
    read?: () => readonly (Gamepad | null)[];
};

type Value = Point | boolean;
type Name = keyof GamepadOutputs;

const buttons = { buttonA: 0, buttonB: 1, buttonX: 2, buttonY: 3 } as const;
const zero: Point = { x: 0, y: 0 };

// The first connected gamepad with the standard layout, read on every `poll`. A stick is a direction of at
// most unit length, with a dead zone around the center.
//
// A cancel releases what is held. Whatever was held then stays silent until it is back at rest, so a
// stick that is still pushed does not act again in the schema that takes over.
class GamepadDetector extends DetectorBase {
    private readonly last = new Map<Name, Value>();
    private readonly blocked = new Set<Name>();
    private readonly deadZone: number;
    private readonly read: () => readonly (Gamepad | null)[];

    constructor(options: GamepadOptions) {
        super();
        this.deadZone = options.deadZone ?? DetectorConst.GAMEPAD_DEAD_ZONE;
        this.read = options.read ?? (() => navigator.getGamepads?.() ?? []);
    }

    poll(): void {
        const pad = this.read().find((p) => p?.connected && p.mapping === 'standard') ?? null;
        const axes = pad?.axes ?? [];
        this.update('leftStick', this.stick(axes[0], axes[1]));
        this.update('rightStick', this.stick(axes[2], axes[3]));
        for (const name of Object.keys(buttons) as (keyof typeof buttons)[]) {
            this.update(name, pad?.buttons[buttons[name]]?.pressed ?? false);
        }
    }

    isActive(): boolean {
        for (const value of this.last.values()) if (!isRest(value)) return true;
        return false;
    }

    cancel(): void {
        for (const [name, value] of [...this.last]) {
            if (isRest(value)) continue;
            this.blocked.add(name);
            this.set(name, restOf(value));
        }
    }

    state(): string {
        return this.isActive() ? 'active' : 'idle';
    }

    private stick(x = 0, y = 0): Point {
        // The pad reports up as negative
        const length = Math.hypot(x, y);
        if (length <= this.deadZone) return zero;
        const scale = (Math.min(length, 1) - this.deadZone) / (1 - this.deadZone) / length;
        return { x: x * scale, y: -y * scale };
    }

    private update(name: Name, value: Value): void {
        if (this.blocked.has(name)) {
            if (!isRest(value)) return;
            this.blocked.delete(name);
        }
        if (same(this.last.get(name) ?? restOf(value), value)) return;
        if (!this.isActive()) this.beginInteraction();
        this.set(name, value);
    }

    private set(name: Name, value: Value): void {
        this.last.set(name, value);
        this.emit(name, value);
    }
}

function isRest(value: Value): boolean {
    return typeof value === 'boolean' ? !value : value.x === 0 && value.y === 0;
}

function restOf(value: Value): Value {
    return typeof value === 'boolean' ? false : { ...zero };
}

function same(a: Value, b: Value): boolean {
    if (typeof a === 'boolean' || typeof b === 'boolean') return a === b;
    return a.x === b.x && a.y === b.y;
}

// A gamepad, polled by the input system's `update`.
export function gamepad(options: GamepadOptions = {}): DetectorDefinition<GamepadOutputs> {
    const rest = { rest: zero };
    return detectorDefinition<GamepadOutputs>(
        'gamepad',
        'gamepad',
        {
            leftStick: rest,
            rightStick: rest,
            buttonA: { rest: false },
            buttonB: { rest: false },
            buttonX: { rest: false },
            buttonY: { rest: false }
        },
        () => new GamepadDetector(options)
    );
}

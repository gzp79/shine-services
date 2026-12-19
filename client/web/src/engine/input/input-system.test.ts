// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { input } from './catalog';
import { detectorDefinition } from './detector';
import { keyHold } from './detectors/key-hold';
import { InputSystem, InputSystemError, inputSystem } from './input-system';
import { schema } from './schema';
import { signal, source } from './source';
import { key, pointer } from './test-dom';
import type { Point } from './types';

class State {
    log: string[] = [];
    actions = {
        tap: (p: Point) => this.log.push(`tap:${p.x},${p.y}`),
        drag: (d: Point) => this.log.push(`drag:${d.x},${d.y}`),
        zoom: (n: number) => this.log.push(`zoom:${n}`),
        move: (p: Point) => this.log.push(`move:${p.x},${p.y}`),
        run: (held: boolean) => this.log.push(`run:${held}`)
    };
}

const wasd = { up: 'w', down: 's', left: 'a', right: 'd' };

const desktop = schema<State>('desktop')
    .map(input.pointer.left.tap, (s) => s.actions.tap)
    .map(input.pointer.left.drag.delta, (s) => s.actions.drag)
    .map(input.wheel.delta, (s) => s.actions.zoom)
    .map(input.keys.axis2d(wasd), (s) => s.actions.move)
    .map(input.keys.hold('Shift'), (s) => s.actions.run)
    .exclusiveGroup('pointer', [input.pointer.left.drag, input.wheel])
    .build();

const pad = schema<State>('pad')
    .map(input.gamepad.leftStick, (s) => s.actions.move)
    .map(input.gamepad.buttonA, (s) => s.actions.run)
    .build();

describe('InputSystem', () => {
    let container: HTMLElement;
    let state: State;
    let system: InputSystem<State> | undefined;

    beforeEach(() => {
        container = document.createElement('div');
        document.body.append(container);
        state = new State();
    });
    afterEach(() => {
        system?.dispose();
        system = undefined;
        container.remove();
        vi.restoreAllMocks();
    });

    function build(options = {}) {
        system = inputSystem(state).schema(desktop).schema(pad).build(container, options);
        return system;
    }

    it('calls the mapped action with the outcome of the input', () => {
        build();
        pointer(container, 'pointerdown', { x: 3, y: 4 });
        pointer(container, 'pointerup', { x: 3, y: 4 });
        container.dispatchEvent(new WheelEvent('wheel', { deltaY: 5 }));

        expect(state.log).toEqual(['tap:3,4', 'zoom:5']);
    });

    it('uses one set of listeners for all the schemas', () => {
        const add = vi.spyOn(container, 'addEventListener');
        build();
        const types = add.mock.calls.map((c) => c[0]);

        expect(types.filter((t) => t === 'pointerdown')).toHaveLength(1);
        expect(types.filter((t) => t === 'pointermove')).toHaveLength(1);
    });

    it('exclusive group: a running drag drops the wheel', () => {
        build();
        pointer(container, 'pointerdown', { x: 0, y: 0 });
        pointer(container, 'pointermove', { x: 10, y: 0, buttons: 1 });
        container.dispatchEvent(new WheelEvent('wheel', { deltaY: 5 }));
        pointer(container, 'pointerup', { x: 10, y: 0 });
        container.dispatchEvent(new WheelEvent('wheel', { deltaY: 6 }));

        expect(state.log).toEqual(['drag:10,0', 'zoom:6']);
    });

    it('a switch lets go of what the old schema holds and ignores its inputs', () => {
        build({ autoSwitch: false });
        key(window, 'keydown', 'Shift');
        system!.use('pad');
        key(window, 'keydown', 'w');
        pointer(container, 'pointerdown');
        pointer(container, 'pointerup');

        expect(system!.active).toBe('pad');
        expect(state.log).toEqual(['run:true', 'run:false']);
    });

    it('a key held through a switch is not replayed', () => {
        build({ autoSwitch: false });
        key(window, 'keydown', 'w');
        system!.use('pad');
        system!.use('desktop');
        state.log.length = 0;
        key(window, 'keyup', 'w');
        key(window, 'keydown', 'w');

        expect(state.log).toEqual(['move:0,1']);
    });

    it('switches to the schema of a device used while the active one is idle', () => {
        const onSwitch = vi.fn();
        build({ initial: 'pad', onSwitch });
        key(window, 'keydown', 'w');

        expect(system!.active).toBe('desktop');
        expect(onSwitch).toHaveBeenCalledWith('desktop');
        // The input that caused the switch reaches the new schema
        expect(state.log).toEqual(['move:0,1']);
    });

    it('does not switch while the active schema is in use', () => {
        build();
        pointer(container, 'pointerdown', { x: 1, y: 1 });
        system!.use('pad');
        system!.use('desktop');
        pointer(container, 'pointerdown', { x: 1, y: 1 });

        expect(system!.active).toBe('desktop');
    });

    it('polls the gamepad on update', () => {
        const pads = [{ connected: true, mapping: 'standard', axes: [1, 0, 0, 0], buttons: [{ pressed: false }] }];
        Object.defineProperty(navigator, 'getGamepads', { value: () => pads, configurable: true });
        build({ initial: 'pad' });
        system!.update(0.016);
        system!.update(0.016);
        delete (navigator as unknown as Record<string, unknown>).getGamepads;

        expect(state.log).toEqual(['move:1,0']);
    });

    it('switches to a gamepad schema that the active one does not map', () => {
        const pads = [{ connected: true, mapping: 'standard', axes: [1, 0, 0, 0], buttons: [{ pressed: false }] }];
        Object.defineProperty(navigator, 'getGamepads', { value: () => pads, configurable: true });
        const onSwitch = vi.fn();
        build({ initial: 'desktop', onSwitch });
        system!.update(0.016);
        delete (navigator as unknown as Record<string, unknown>).getGamepads;

        expect(system!.active).toBe('pad');
        expect(onSwitch).toHaveBeenCalledWith('pad');
        expect(state.log).toEqual(['move:1,0']);
    });

    it('does not poll the devices of the other schemas without autoSwitch', () => {
        const pads = [{ connected: true, mapping: 'standard', axes: [1, 0, 0, 0], buttons: [{ pressed: false }] }];
        Object.defineProperty(navigator, 'getGamepads', { value: () => pads, configurable: true });
        build({ initial: 'desktop', autoSwitch: false });
        system!.update(0.016);
        delete (navigator as unknown as Record<string, unknown>).getGamepads;

        expect(system!.active).toBe('desktop');
        expect(state.log).toEqual([]);
    });

    it('dispose can run twice', () => {
        build();
        system!.dispose();

        expect(() => system!.dispose()).not.toThrow();
        system = undefined;
    });

    it('two systems keep their own state', () => {
        const other = new State();
        const second = inputSystem(other).schema(desktop).build(container);
        build();
        key(window, 'keydown', 'w');
        second.dispose();

        expect(state.log).toEqual(['move:0,1']);
        expect(other.log).toEqual(['move:0,1']);
    });

    it('a disabled system lets go of what is held and ignores input', () => {
        build();
        key(window, 'keydown', 'Shift');
        system!.enabled = false;
        key(window, 'keydown', 'w');
        container.dispatchEvent(new WheelEvent('wheel', { deltaY: 5 }));
        system!.enabled = true;
        container.dispatchEvent(new WheelEvent('wheel', { deltaY: 6 }));

        expect(state.log).toEqual(['run:true', 'run:false', 'zoom:6']);
    });

    it('dispose removes the listeners', () => {
        const remove = vi.spyOn(container, 'removeEventListener');
        build();
        system!.dispose();
        system = undefined;

        expect(remove).toHaveBeenCalled();
        pointer(container, 'pointerdown');
        expect(state.log).toEqual([]);
    });

    describe('build', () => {
        const empty = () => inputSystem(state);
        // Another definition on the key that `desktop` already listens on
        const sameKey = () => {
            const other = detectorDefinition<{ hold: boolean }>(
                'other.shift',
                keyHold('Shift').physical,
                { hold: {} },
                () => {
                    throw new Error('not created');
                }
            );
            return schema<State>('twin')
                .map(source(signal(other, 'hold')), (s) => s.actions.run)
                .build();
        };

        it('needs a schema', () => {
            expect(() => empty().build(container)).toThrow(InputSystemError);
        });

        it('rejects a repeated schema name', () => {
            expect(() => empty().schema(pad).schema(pad).build(container)).toThrow(/registered twice/);
        });

        it('rejects an unknown initial schema', () => {
            expect(() => empty().schema(pad).build(container, { initial: 'x' })).toThrow(/not registered/);
        });

        it('rejects two definitions on one physical source', () => {
            const twin = sameKey();
            expect(() => empty().schema(desktop).schema(twin).build(container)).toThrow(/both listen on/);
        });

        it('rejects a signal of an output the detector does not have', () => {
            const definition = detectorDefinition<{ a: number }>('fake', 'fake', { a: {} }, () => {
                throw new Error('not created');
            });
            const bad = signal(definition, 'a');
            delete (definition.outputs as Record<string, unknown>).a;
            const built = schema<State>('bad')
                .map(bad, (s) => s.actions.zoom)
                .build();
            expect(() => empty().schema(built).build(container)).toThrow(/no output 'a'/);
        });

        it('leaves no listener behind when it fails', () => {
            const add = vi.spyOn(window, 'addEventListener');
            expect(() => empty().schema(desktop).schema(sameKey()).build(container)).toThrow();
            expect(add).not.toHaveBeenCalled();
        });
    });
});

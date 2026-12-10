import { describe, expect, it } from 'vitest';
import { type DetectorBase, type DetectorDefinition, detectorDefinition } from './detector';
import { type PressOutputs, pressOutputs } from './detectors/press-recognizer';
import { schema } from './schema';
import { type Signal, claimOf, signal, source } from './source';
import type { Point } from './types';

const never = (): DetectorBase => {
    throw new Error('not created in these tests');
};
const detectors = {
    left: detectorDefinition<PressOutputs>('left', 'pointer:0', pressOutputs, never),
    right: detectorDefinition<PressOutputs>('right', 'pointer:2', pressOutputs, never),
    // Stand-ins until the wheel and key detectors exist
    wheel: detectorDefinition<{ delta: number }>('wheel', 'wheel', { delta: {} }, never),
    jump: detectorDefinition<{ hold: boolean }>('jump', 'key:space', { hold: { rest: false } }, never)
};

function drag(detector: DetectorDefinition<PressOutputs>) {
    return source({
        start: signal(detector, 'drag.start'),
        delta: signal(detector, 'drag.delta'),
        end: signal(detector, 'drag.end')
    });
}

const input = {
    left: { tap: source(signal(detectors.left, 'tap')), drag: drag(detectors.left) },
    right: { drag: drag(detectors.right) },
    wheel: { delta: source(signal(detectors.wheel, 'delta')) },
    keys: { jump: signal(detectors.jump, 'hold') }
};

class State {
    camera = { x: 0, y: 0 };
    zoom = 0;
    readonly actions = {
        rotate: (d: Point) => {
            this.camera.x += d.x;
        },
        zoom: (d: number) => {
            this.zoom += d;
        },
        click: () => {}
    };
}

describe('schema', () => {
    it('keeps its mappings and groups immutable', () => {
        const built = schema<State>('desktop')
            .map(input.right.drag.delta, (s) => s.actions.rotate)
            .map(input.wheel.delta, (s) => s.actions.zoom)
            .exclusiveGroup('pointer', [input.right.drag, input.wheel.delta])
            .build();

        expect(built.name).toBe('desktop');
        expect(built.mappings).toHaveLength(2);
        expect(built.groups[0]!.members).toEqual([claimOf(input.right.drag), claimOf(input.wheel.delta)]);
        expect(Object.isFrozen(built)).toBe(true);
        expect(Object.isFrozen(built.mappings)).toBe(true);
    });

    it('checks types of signal and action', () => {
        const b = schema<State>('types');
        b.map(input.right.drag.delta, (s) => s.actions.rotate);
        b.map(input.wheel.delta, (s) => s.actions.zoom);
        b.map(input.left.tap, (s) => s.actions.click);
        // an explicit transform bridges the types
        b.map(
            input.keys.jump,
            (s) => s.actions.zoom,
            (pressed) => (pressed ? 1 : 0)
        );
        expect(b.build().mappings).toHaveLength(4);
    });

    // Compile-time only: never called, checked by tsc
    it.skip('rejects incompatible types at compile time', () => {
        const b = schema<State>('types');
        // @ts-expect-error a Point signal cannot drive a scalar action
        b.map(input.left.drag.delta, (s) => s.actions.zoom);
        // @ts-expect-error a scalar signal cannot drive a Point action
        b.map(input.wheel.delta, (s) => s.actions.rotate);
        // @ts-expect-error a boolean signal cannot drive a scalar action without a transform
        b.map(input.keys.jump, (s) => s.actions.zoom);
    });

    // Compile-time only: never called, checked by tsc
    it.skip('infers the value type from the detector output', () => {
        const wheel: Signal<number> = signal(detectors.wheel, 'delta');
        // @ts-expect-error the wheel delta is a number
        const wrong: Signal<string> = signal(detectors.wheel, 'delta');
        // @ts-expect-error the detector has no such output
        signal(detectors.wheel, 'dleta');
        expect([wheel, wrong]).toBeDefined();
    });

    // Compile-time only: never called, checked by tsc
    it.skip('accepts only input sources in an exclusive group', () => {
        const b = schema<State>('types');
        b.exclusiveGroup('ok', [input.left.drag, input.left.tap, input.wheel.delta]);
        // @ts-expect-error one signal of a drag is not an input source
        b.exclusiveGroup('start', [input.left.drag.start, input.left.tap]);
        // @ts-expect-error a plain signal is not an input source
        b.exclusiveGroup('signal', [input.keys.jump, input.left.tap]);
        // @ts-expect-error the signals of a drag do not expose a claim
        void input.left.drag.start.claim;
        // @ts-expect-error an input source does not expose its claim either
        void input.left.drag.claim;
    });

    it('exposes the claim to the engine only', () => {
        for (const item of [input.left.drag, input.left.tap, input.left.drag.start, input.keys.jump]) {
            expect('claim' in item).toBe(false);
        }
        expect('kind' in input.left.drag).toBe(true);
        expect('kind' in input.left.tap).toBe(true);
        expect('kind' in input.left.drag.start).toBe(false);
    });

    it('reads claim and rest from the detector definition', () => {
        expect(input.left.drag.delta).toMatchObject({ id: 'left.drag.delta', output: 'drag.delta' });
        expect(claimOf(input.left.drag.delta)).toMatchObject({ id: 'left.drag', name: 'drag' });
        // an output without a claim runs under the claim of its own name
        expect(claimOf(input.left.tap)).toMatchObject({ id: 'left.tap', name: 'tap' });
        expect(input.keys.jump.rest).toBe(false);
        expect(() => signal(detectors.wheel, 'dleta' as 'delta')).toThrow(/no output/);
    });

    it('shares one claim between the signals of a drag, and none between detectors', () => {
        expect(claimOf(input.left.drag.start)).toBe(claimOf(input.left.drag.delta));
        expect(claimOf(input.left.drag.end)).toBe(claimOf(input.left.drag));
        expect(claimOf(input.left.drag)).not.toBe(claimOf(input.right.drag));
        expect(claimOf(signal(detectors.left, 'drag.delta'))).toBe(claimOf(input.left.drag));
    });

    it('rejects an input source of signals under different claims', () => {
        expect(() =>
            source({ tap: signal(detectors.left, 'tap'), delta: signal(detectors.left, 'drag.delta') })
        ).toThrow(/one claim/);
        expect(() => source({})).toThrow(/at least one/);
    });

    it('rejects a signal mapped twice and different signals sharing an id', () => {
        expect(() =>
            schema<State>('s')
                .map(input.right.drag.delta, (s) => s.actions.rotate)
                .map(input.right.drag.delta, (s) => s.actions.rotate)
                .build()
        ).toThrow(/mapped twice/);

        // another definition with the same id
        const twin = detectorDefinition<PressOutputs>('right', 'pointer:3', pressOutputs, never);
        expect(() =>
            schema<State>('s')
                .map(input.right.drag.delta, (s) => s.actions.rotate)
                .map(signal(twin, 'drag.delta'), (s) => s.actions.rotate)
                .build()
        ).toThrow(/share the id/);

        // a copy was not created by signal()
        const copy: Signal<Point> = { ...input.left.drag.delta };
        expect(() =>
            schema<State>('s')
                .map(copy, (s) => s.actions.rotate)
                .build()
        ).toThrow(/not created by signal/);
    });

    it('allows one action with many signals', () => {
        const built = schema<State>('s')
            .map(input.left.drag.delta, (s) => s.actions.rotate)
            .map(input.right.drag.delta, (s) => s.actions.rotate)
            .build();
        expect(built.mappings).toHaveLength(2);
    });

    describe('exclusive groups', () => {
        const base = () =>
            schema<State>('s')
                .map(input.right.drag.delta, (s) => s.actions.rotate)
                .map(input.left.tap, (s) => s.actions.click)
                .map(input.wheel.delta, (s) => s.actions.zoom);
        const members = [input.right.drag, input.left.tap, input.wheel.delta];

        it('accepts independent sources and does not depend on declaration order', () => {
            const early = schema<State>('s')
                .exclusiveGroup('g', members)
                .map(input.right.drag.delta, (s) => s.actions.rotate)
                .map(input.left.tap, (s) => s.actions.click)
                .map(input.wheel.delta, (s) => s.actions.zoom)
                .build();
            const late = base().exclusiveGroup('g', members).build();
            expect(early.groups).toEqual(late.groups);
        });

        it('is satisfied by any mapped signal of the source', () => {
            const built = schema<State>('s')
                .map(input.right.drag.end, (s) => s.actions.rotate)
                .map(input.wheel.delta, (s) => s.actions.zoom)
                .exclusiveGroup('g', [input.right.drag, input.wheel.delta])
                .build();
            expect(built.groups).toHaveLength(1);
        });

        it('needs two members', () => {
            expect(() => base().exclusiveGroup('g', [input.right.drag]).build()).toThrow(/at least two/);
        });

        it('rejects duplicate members and duplicate group names', () => {
            expect(() => base().exclusiveGroup('g', [input.right.drag, input.right.drag]).build()).toThrow(/twice/);
            expect(() =>
                base()
                    .exclusiveGroup('g', [input.right.drag, input.wheel.delta])
                    .exclusiveGroup('g', [input.right.drag, input.left.tap])
                    .build()
            ).toThrow(/named 'g'/);
        });

        it('rejects a member that is not mapped', () => {
            expect(() => base().exclusiveGroup('g', [input.right.drag, input.left.drag]).build()).toThrow(/not mapped/);
        });

        it('rejects a member that was not created by source()', () => {
            const fake = { kind: 'source' } as const;
            expect(() => base().exclusiveGroup('g', [input.right.drag, fake]).build()).toThrow(
                /not created by signal\(\) or source\(\)/
            );
        });

        it('keeps the member order as the priority', () => {
            const a = base().exclusiveGroup('g', [input.wheel.delta, input.right.drag]).build();
            expect(a.groups[0]!.members.map((m) => m.id)).toEqual(['wheel.delta', 'right.drag']);
        });
    });
});

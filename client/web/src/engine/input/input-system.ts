import { ExclusiveGroup } from './claim';
import type { Detector, DetectorDefinition } from './detector';
import { RawInput } from './raw-input';
import type { ActionSelector, SchemaDefinition } from './schema';

export type InputSystemOptions = {
    // The schema active at the start; the first registered one by default
    initial?: string;
    // Switch to a schema that maps a device when that device is used while the active one is idle
    autoSwitch?: boolean;
    onSwitch?: (name: string) => void;
};

export class InputSystemError extends Error {
    constructor(message: string) {
        super(`Input system: ${message}`);
        this.name = 'InputSystemError';
    }
}

type MappingRuntime = {
    readonly rest: unknown;
    // The last value handed to the action, to tell whether it is still held
    last: unknown;
    deliver(value: unknown): void;
};

type SchemaRuntime = {
    readonly name: string;
    readonly definitions: ReadonlySet<DetectorDefinition>;
    readonly mappings: readonly MappingRuntime[];
    readonly groups: readonly ExclusiveGroup[];
    readonly pollOrder: readonly Detector[];
};

export class InputSystemBuilder<S> {
    private readonly schemas: SchemaDefinition<S>[] = [];

    constructor(private readonly state: S) {}

    schema(definition: SchemaDefinition<S>): this {
        this.schemas.push(definition);
        return this;
    }

    // Creates the detectors and the browser listeners once for all the schemas.
    build(container: HTMLElement, options: InputSystemOptions = {}): InputSystem<S> {
        return new InputSystem(this.state, this.schemas, container, options);
    }
}

export function inputSystem<S>(state: S): InputSystemBuilder<S> {
    return new InputSystemBuilder(state);
}

// Owns the detectors, the browser listeners and the active schema. Actions are called the moment an input
// happens, so nothing is queued; only polled devices wait for `update`.
export class InputSystem<S> {
    private readonly raw: RawInput;
    private readonly detectors = new Map<DetectorDefinition, Detector>();
    private readonly runtimes = new Map<string, SchemaRuntime>();
    private current: SchemaRuntime;
    private switching = false;

    constructor(
        private readonly state: S,
        schemas: readonly SchemaDefinition<S>[],
        container: HTMLElement,
        private readonly options: InputSystemOptions
    ) {
        if (schemas.length === 0) throw new InputSystemError('no schema is registered');
        const names = new Set<string>();
        for (const schema of schemas) {
            if (names.has(schema.name)) throw new InputSystemError(`schema '${schema.name}' is registered twice`);
            names.add(schema.name);
        }
        const initial = options.initial ?? schemas[0]!.name;
        if (!names.has(initial)) throw new InputSystemError(`the initial schema '${initial}' is not registered`);

        const definitions = this.collect(schemas);
        this.raw = new RawInput(container);
        try {
            for (const definition of definitions) {
                const detector = definition.create(this.raw);
                detector.interactionStarted = () => this.interactionStarted(definition, detector);
                this.detectors.set(definition, detector);
            }
            this.raw.attach([...this.detectors.values()]);
            for (const schema of schemas) this.runtimes.set(schema.name, this.createRuntime(schema));
        } catch (error) {
            this.dispose();
            throw error;
        }

        this.current = this.runtimes.get(initial)!;
        for (const group of this.current.groups) group.attach();
    }

    get active(): string {
        return this.current.name;
    }

    // Makes a schema the active one. What was in progress is cancelled and nothing is replayed to the new
    // schema: a key that is held must be pressed again, and a gamepad input that is held stays silent until
    // it is neutral.
    use(name: string): void {
        this.switchTo(this.runtimeOf(name), null);
    }

    get enabled(): boolean {
        return this.raw.enabled;
    }

    // A disabled system lets go of what is held and ignores every input until it is enabled again.
    set enabled(value: boolean) {
        if (this.raw.enabled === value) return;
        if (!value) this.cancelAll(null);
        this.raw.enabled = value;
    }

    // Polls the gamepads and perform any per-frame updates for the detectors that require it.
    update(dt: number): void {
        if (!this.raw.enabled) return;
        for (const detector of this.current.pollOrder) detector.poll?.(dt);
    }

    // What each detector is doing, for diagnostics
    states(): Record<string, string> {
        const result: Record<string, string> = {};
        for (const [definition, detector] of this.detectors) result[definition.id] = detector.state();
        return result;
    }

    dispose(): void {
        for (const group of this.current?.groups ?? []) group.detach();
        for (const detector of this.detectors.values()) detector.dispose();
        this.detectors.clear();
        this.raw.dispose();
    }

    // The detector definitions of all the schemas, once each
    private collect(schemas: readonly SchemaDefinition<S>[]): DetectorDefinition[] {
        const definitions = new Set<DetectorDefinition>();
        const ids = new Map<string, DetectorDefinition>();
        const physical = new Map<string, DetectorDefinition>();
        for (const schema of schemas) {
            for (const { signal } of schema.mappings) {
                const definition = signal.detector;
                if (definitions.has(definition)) continue;

                if (!(signal.output in definition.outputs)) {
                    throw new InputSystemError(
                        `schema '${schema.name}': detector '${definition.id}' has no output '${signal.output}'`
                    );
                }
                const sameId = ids.get(definition.id);
                if (sameId) throw new InputSystemError(`two detector definitions share the id '${definition.id}'`);
                const samePhysical = physical.get(definition.physical);
                if (samePhysical) {
                    throw new InputSystemError(
                        `detectors '${samePhysical.id}' and '${definition.id}' both listen on '${definition.physical}'`
                    );
                }
                definitions.add(definition);
                ids.set(definition.id, definition);
                physical.set(definition.physical, definition);
            }
        }
        return [...definitions];
    }

    private createRuntime(schema: SchemaDefinition<S>): SchemaRuntime {
        const definitions = new Set<DetectorDefinition>();
        const mappings: MappingRuntime[] = [];

        for (const mapping of schema.mappings) {
            const definition = mapping.signal.detector;
            definitions.add(definition);
            const select = mapping.target as ActionSelector<S, unknown>;
            const transform = mapping.transform as ((value: unknown) => unknown) | undefined;
            const runtime: MappingRuntime = {
                rest: mapping.signal.rest,
                last: undefined,
                deliver: (value) => {
                    runtime.last = value;
                    select(this.state)(transform ? transform(value) : value);
                }
            };
            mappings.push(runtime);

            this.detectors.get(definition)!.on(mapping.signal.output, (value) => {
                if (this.runtimes.get(schema.name) === this.current) runtime.deliver(value);
            });
        }

        const groups = schema.groups.map((group) => {
            const claims = group.members.map((member) => {
                const detector = this.detectors.get(member.detector);
                if (!detector) throw new InputSystemError(`group '${group.name}': '${member.id}' has no detector`);
                const outputs = Object.entries(member.detector.outputs) as [string, { claim?: string }][];
                if (!outputs.some(([output, meta]) => (meta.claim ?? output) === member.name)) {
                    throw new InputSystemError(`group '${group.name}': no output runs under '${member.id}'`);
                }
                return detector.claimFor(member.name);
            });
            return new ExclusiveGroup(`${schema.name}.${group.name}`, claims);
        });

        // A detector that owns an earlier member of a group decides first when several start in one poll
        const order: DetectorDefinition[] = [];
        for (const group of schema.groups) {
            for (const member of group.members) if (!order.includes(member.detector)) order.push(member.detector);
        }
        for (const definition of definitions) if (!order.includes(definition)) order.push(definition);
        const pollOrder = order.map((d) => this.detectors.get(d)!).filter((d) => typeof d.poll === 'function');

        return { name: schema.name, definitions, mappings, groups, pollOrder };
    }

    private runtimeOf(name: string): SchemaRuntime {
        const runtime = this.runtimes.get(name);
        if (!runtime) throw new InputSystemError(`schema '${name}' is not registered`);
        return runtime;
    }

    // Switch to the given schema runtime, cancelling all other detectors except the one starting the interaction.
    private switchTo(next: SchemaRuntime, except: Detector | null): void {
        if (next === this.current || this.switching) return;
        this.switching = true;
        try {
            const previous = this.current;
            this.cancelAll(except);
            for (const group of previous.groups) group.detach();
            this.current = next;
            for (const group of next.groups) group.attach();
        } finally {
            this.switching = false;
        }
        this.options.onSwitch?.(next.name);
    }

    // Cancels the detectors and lets go of whatever the active schema still holds
    private cancelAll(except: Detector | null): void {
        for (const detector of this.detectors.values()) if (detector !== except) detector.cancel();
        for (const mapping of this.current.mappings) {
            if (mapping.rest === undefined || mapping.last === undefined) continue;
            if (JSON.stringify(mapping.last) !== JSON.stringify(mapping.rest)) mapping.deliver(mapping.rest);
        }
    }

    // A device that the active schema does not use is picked up when the active one is idle
    private interactionStarted(definition: DetectorDefinition, detector: Detector): void {
        if (this.options.autoSwitch === false || this.switching) return;
        if (this.current.definitions.has(definition)) return;
        for (const used of this.current.definitions) if (this.detectors.get(used)!.isActive()) return;

        for (const runtime of this.runtimes.values()) {
            if (runtime.definitions.has(definition)) {
                this.switchTo(runtime, detector);
                return;
            }
        }
    }
}

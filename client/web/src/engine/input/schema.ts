import { type ClaimRef, type InputSource, type Signal, claimOf } from './source';

export class SchemaError extends Error {
    constructor(schema: string, message: string) {
        super(`Schema '${schema}': ${message}`);
        this.name = 'SchemaError';
    }
}

// Selects the action of the app state that receives the signal values.
export type ActionSelector<S, T> = (state: S) => (value: T) => void;

export type Mapping<S> = {
    readonly signal: Signal<unknown>;
    readonly target: ActionSelector<S, never>;
    readonly transform?: (value: never) => unknown;
};

export type GroupDefinition = {
    readonly name: string;
    // The claims of the members, in priority order
    readonly members: readonly ClaimRef[];
};

// Immutable once built; shared by any number of input systems.
export type SchemaDefinition<S> = {
    readonly name: string;
    readonly mappings: readonly Mapping<S>[];
    readonly groups: readonly GroupDefinition[];
};

type PendingGroup = { name: string; members: readonly InputSource[] };

export class SchemaBuilder<S> {
    private readonly mappings: Mapping<S>[] = [];
    private readonly groups: PendingGroup[] = [];

    constructor(private readonly name: string) {}

    map<T>(signal: Signal<T>, target: ActionSelector<S, T>): this;
    map<T, U>(signal: Signal<T>, target: ActionSelector<S, U>, transform: (value: T) => U): this;
    map<T, U>(signal: Signal<T>, target: ActionSelector<S, U>, transform?: (value: T) => U): this {
        this.mappings.push({
            signal: signal as Signal<unknown>,
            target: target as ActionSelector<S, never>,
            transform: transform as ((value: never) => unknown) | undefined
        });
        return this;
    }

    // The members never run together. Declared apart from the mappings, so their order does not matter;
    // the order of `members` is the priority.
    exclusiveGroup(name: string, members: readonly InputSource[]): this {
        this.groups.push({ name, members: [...members] });
        return this;
    }

    build(): SchemaDefinition<S> {
        const groups = this.validate();
        return Object.freeze({
            name: this.name,
            mappings: Object.freeze([...this.mappings]),
            groups: Object.freeze(groups.map((g) => Object.freeze({ ...g, members: Object.freeze([...g.members]) })))
        });
    }

    // Returns the groups with their members resolved to claims
    private validate(): GroupDefinition[] {
        const fail = (message: string): never => {
            throw new SchemaError(this.name, message);
        };
        const claimOfItem = (item: object, what: string): ClaimRef => {
            try {
                return claimOf(item);
            } catch {
                return fail(`${what} was not created by signal() or source()`);
            }
        };
        if (!this.name) fail('the name is empty');

        const ids = new Map<string, Signal<unknown>>();
        const mapped = new Set<Signal<unknown>>();
        const claimed = new Set<ClaimRef>();
        for (const { signal } of this.mappings) {
            if (!signal.detector) fail(`signal '${signal.id}' has no detector`);
            const same = ids.get(signal.id);
            if (same && same !== signal) fail(`two different signals share the id '${signal.id}'`);
            ids.set(signal.id, signal);
            if (mapped.has(signal)) fail(`signal '${signal.id}' is mapped twice`);
            mapped.add(signal);
            claimed.add(claimOfItem(signal, `signal '${signal.id}'`));
        }

        const groupNames = new Set<string>();
        return this.groups.map((group) => {
            if (groupNames.has(group.name)) fail(`two exclusive groups are named '${group.name}'`);
            groupNames.add(group.name);
            if (group.members.length < 2) fail(`exclusive group '${group.name}' needs at least two members`);

            const seen = new Set<ClaimRef>();
            const members = group.members.map((member) => {
                const claim = claimOfItem(member, `a member of exclusive group '${group.name}'`);
                if (seen.has(claim)) fail(`exclusive group '${group.name}' lists '${claim.id}' twice`);
                seen.add(claim);
                if (!claimed.has(claim)) fail(`exclusive group '${group.name}' member '${claim.id}' is not mapped`);
                return claim;
            });
            return { name: group.name, members };
        });
    }
}

export function schema<S = unknown>(name: string): SchemaBuilder<S> {
    return new SchemaBuilder<S>(name);
}

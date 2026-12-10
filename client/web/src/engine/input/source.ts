import type { DetectorDefinition, OutputTypes } from './detector';

/**
 * A named claim of one detector: the unit that exclusive groups arbitrate. Apps hold input sources,
 * which run under one.
 * @internal
 */
export type ClaimRef = {
    readonly kind: 'claim';
    // `<detector id>.<claim>`
    readonly id: string;
    readonly detector: DetectorDefinition;
    readonly name: string;
};

// One typed output of a detector, which a schema maps to an action. `T` is the value the action receives.
export type Signal<T> = {
    // `<detector id>.<output>`
    readonly id: string;
    readonly detector: DetectorDefinition;
    // Name of the detector output this signal reads
    readonly output: string;
    // The value a held signal reports when its action is released
    readonly rest?: T;
};

// What an app excludes: a gesture or an input and its signals, which all run under one claim, such as
// the start, delta and end of a drag. A signal is not an input source, so it cannot be put in a group.
export type InputSource<S extends object = object> = S & { readonly kind: 'source' };

// One reference per detector and claim name, so that references can be compared by identity.
const claimRefs = new WeakMap<DetectorDefinition, Map<string, ClaimRef>>();
// The claim of every signal and input source; it is not a property, so only the engine can see it.
const claims = new WeakMap<object, ClaimRef>();

function claimRef(detector: DetectorDefinition, name: string): ClaimRef {
    let byName = claimRefs.get(detector);
    if (!byName) {
        byName = new Map();
        claimRefs.set(detector, byName);
    }
    let ref = byName.get(name);
    if (!ref) {
        ref = { kind: 'claim', id: `${detector.id}.${name}`, detector, name };
        byName.set(name, ref);
    }
    return ref;
}

// Names an output of a detector. Its claim and rest come from the definition.
export function signal<O extends OutputTypes, K extends keyof O & string>(
    detector: DetectorDefinition<O>,
    output: K
): Signal<O[K]> {
    const meta = detector.outputs[output];
    if (!meta) throw new Error(`Detector '${detector.id}' has no output '${output}'`);
    const definition = detector as unknown as DetectorDefinition;
    const result: Signal<O[K]> = {
        id: `${detector.id}.${output}`,
        detector: definition,
        output,
        rest: meta.rest
    };
    claims.set(result, claimRef(definition, meta.claim ?? output));
    return result;
}

/**
 * The claim a signal or an input source runs under.
 * @internal
 */
export function claimOf(item: object): ClaimRef {
    const claim = claims.get(item);
    if (!claim) throw new Error('Not created by signal() or source()');
    return claim;
}

export function source<T>(single: Signal<T>): InputSource<Signal<T>>;
export function source<S extends Record<string, Signal<unknown>>>(signals: S): InputSource<S>;
export function source(arg: Signal<unknown> | Record<string, Signal<unknown>>): unknown {
    if (typeof (arg as Signal<unknown>).output === 'string') {
        const claim = claimOf(arg);
        const result = { ...arg, kind: 'source' };
        claims.set(result, claim);
        return result;
    }

    const all = Object.values(arg as Record<string, Signal<unknown>>);
    if (all.length === 0) throw new Error('An input source needs at least one signal');
    const claim = claimOf(all[0]!);
    if (all.some((s) => claimOf(s) !== claim)) {
        throw new Error(`Signals of an input source must run under one claim, but '${claim.id}' differs`);
    }
    const result = { ...arg, kind: 'source' };
    claims.set(result, claim);
    return result;
}

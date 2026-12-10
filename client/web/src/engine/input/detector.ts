import { Claim } from './claim';

// Normalized browser events a detector can react to. RawInput installs one listener per event type that
// at least one detector implements, and calls the matching method.
export interface RawHandlers {
    pointerdown?(ev: PointerEvent): void;
    pointermove?(ev: PointerEvent): void;
    pointerup?(ev: PointerEvent): void;
    pointercancel?(ev: PointerEvent): void;
    pointerleave?(ev: PointerEvent): void;
    wheel?(ev: WheelEvent): void;
    keydown?(ev: KeyboardEvent): void;
    keyup?(ev: KeyboardEvent): void;
    blur?(): void;
}

export const rawEventTypes = [
    'pointerdown',
    'pointermove',
    'pointerup',
    'pointercancel',
    'pointerleave',
    'wheel',
    'keydown',
    'keyup',
    'blur'
] as const satisfies readonly (keyof RawHandlers)[];

export type RawEventType = (typeof rawEventTypes)[number];

// What a detector may ask of the browser layer.
export interface DetectorHost {
    readonly container: HTMLElement;
    capturePointer(pointerId: number): void;
    releasePointer(pointerId: number): void;
}

export type OutputListener = (value: unknown) => void;

export interface Detector extends RawHandlers {
    // RawInput prevents the context menu on the container
    readonly suppressContextMenu?: boolean;
    // RawInput turns off browser touch scrolling and zooming on the container
    readonly blocksTouchScroll?: boolean;

    // Set by the system; called when a physical interaction starts, before any output of it.
    interactionStarted?: () => void;

    on(output: string, listener: OutputListener): void;
    claimFor(name: string): Claim;
    isActive(): boolean;
    cancel(): void;
    poll?(dt: number): void;
    dispose(): void;
    state(): string;
}

// Maps each output name of a detector to the type of value it emits, e.g. `{ delta: number; scroll: WheelScroll }`.
export type OutputTypes = Record<string, unknown>;

export type OutputMeta<T = unknown> = {
    claim?: string;
    // The value a held output reports when its action is released
    rest?: T;
};

// The metadata of every output of a detector.
export type OutputMetas<O extends OutputTypes> = { readonly [K in keyof O]: OutputMeta<O[K]> };

// Static description of a detector. The definition object is its identity: the system creates one
// instance per definition. `O` lists its outputs, so a source can only name an output that exists.
export type DetectorDefinition<O extends OutputTypes = OutputTypes, D extends Detector = Detector> = {
    readonly id: string;
    // The physical source it listens on, such as `pointer:0`. Two definitions must not share one.
    readonly physical: string;
    readonly outputs: OutputMetas<O>;
    create(host: DetectorHost): D;
};

export function detectorDefinition<O extends OutputTypes, D extends Detector = Detector>(
    id: string,
    physical: string,
    outputs: OutputMetas<O>,
    create: (host: DetectorHost) => D
): DetectorDefinition<O, D> {
    return { id, physical, outputs, create };
}

export abstract class DetectorBase implements Detector {
    interactionStarted?: () => void;

    private readonly listeners = new Map<string, OutputListener[]>();
    private readonly claims = new Map<string, Claim>();

    on(output: string, listener: OutputListener): void {
        const list = this.listeners.get(output);
        if (list) list.push(listener);
        else this.listeners.set(output, [listener]);
    }

    claimFor(name: string): Claim {
        let claim = this.claims.get(name);
        if (!claim) {
            claim = new Claim(name);
            this.claims.set(name, claim);
        }
        return claim;
    }

    abstract isActive(): boolean;
    abstract cancel(): void;
    abstract state(): string;

    dispose(): void {
        this.cancel();
        this.listeners.clear();
    }

    protected emit(output: string, value?: unknown): void {
        const list = this.listeners.get(output);
        if (list) for (const listener of list) listener(value);
    }

    // Must be called when a physical interaction starts, before its first output.
    protected beginInteraction(): void {
        this.interactionStarted?.();
    }

    protected releaseClaims(): void {
        for (const claim of this.claims.values()) claim.release();
    }
}

import { DetectorBase } from '../detector';

// A key event aimed at something the user types into is not game input.
export function isTyping(ev: KeyboardEvent): boolean {
    const target = ev.target;
    if (!(target instanceof HTMLElement)) return false;
    return (
        target.isContentEditable ||
        target instanceof HTMLInputElement ||
        target instanceof HTMLTextAreaElement ||
        target instanceof HTMLSelectElement
    );
}

// Keys are compared by their lower-case `key`, so `W` with shift held is still `w`.
export function keyName(ev: KeyboardEvent): string {
    return ev.key.toLowerCase();
}

// The held state of a few keys. A subclass turns the held keys into one value.
//
// Keys are forgotten on cancel (blur, schema switch): a key that is still physically held counts again only
// after it is pressed anew, so the auto-repeat of a held key is ignored.
export abstract class KeyDetector extends DetectorBase {
    private readonly held = new Set<string>();
    private readonly keys: ReadonlySet<string>;

    // `claim` is the one the keys run under, as named by the outputs of the definition
    constructor(
        keys: readonly string[],
        private readonly claim: string
    ) {
        super();
        this.keys = new Set(keys.map((k) => k.toLowerCase()));
    }

    keydown(ev: KeyboardEvent): void {
        if (isTyping(ev)) return;
        const key = keyName(ev);
        if (!this.keys.has(key)) return;
        ev.preventDefault();
        if (this.held.has(key) || ev.repeat) return;
        if (this.held.size === 0) {
            this.beginInteraction();
            if (!this.claimFor(this.claim).tryClaim()) return;
        }
        this.held.add(key);
        this.changed();
    }

    keyup(ev: KeyboardEvent): void {
        const key = keyName(ev);
        if (!this.held.delete(key)) return;
        ev.preventDefault();
        if (this.held.size === 0) this.releaseClaims();
        this.changed();
    }

    blur(): void {
        this.cancel();
    }

    isActive(): boolean {
        return this.held.size > 0;
    }

    cancel(): void {
        if (this.held.size === 0) return;
        this.held.clear();
        this.releaseClaims();
        this.changed();
    }

    state(): string {
        return this.held.size === 0 ? 'idle' : [...this.held].join('+');
    }

    protected isHeld(key: string): boolean {
        return this.held.has(key.toLowerCase());
    }

    // Recomputes the value from the held keys and emits it when it differs from the last one.
    protected abstract changed(): void;
}

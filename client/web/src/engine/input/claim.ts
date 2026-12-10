// A claim is the right of one outcome to run. Claims that share an attached group exclude each other:
// the first one to take the group holds it until it releases.
export class Claim {
    private readonly groups = new Set<ExclusiveGroup>();
    private _held = false;

    constructor(readonly name = '') { }

    get held(): boolean {
        return this._held;
    }

    // True when this claim holds, or when none of its groups is held by another claim.
    permits(): boolean {
        if (this._held) return true;
        for (const group of this.groups) if (group.holder !== null) return false;
        return true;
    }

    // Takes every group of the claim, or none. A claim in no group is always granted.
    tryClaim(): boolean {
        if (this._held) return true;
        if (!this.permits()) return false;
        this._held = true;
        for (const group of this.groups) group.holder = this;
        return true;
    }

    release(): void {
        if (!this._held) return;
        this._held = false;
        for (const group of this.groups) if (group.holder === this) group.holder = null;
    }

    /** @internal */
    join(group: ExclusiveGroup): void {
        this.groups.add(group);
    }

    /** @internal */
    leave(group: ExclusiveGroup): void {
        // The group must not stay held by a claim that no longer belongs to it
        if (group.holder === this) group.holder = null;
        this.groups.delete(group);
    }
}

// Mutually exclusive claims. 
export class ExclusiveGroup {
    holder: Claim | null = null;
    // Exclusion group takes effect only while attached.
    private attached = false;

    constructor(
        readonly name: string,
        readonly claims: readonly Claim[]
    ) { }

    attach(): void {
        if (this.attached) return;
        this.attached = true;
        for (const claim of this.claims) claim.join(this);
    }

    detach(): void {
        if (!this.attached) return;
        this.attached = false;
        for (const claim of this.claims) claim.leave(this);
        this.holder = null;
    }
}

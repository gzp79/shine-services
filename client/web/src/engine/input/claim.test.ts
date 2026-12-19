import { describe, expect, it } from 'vitest';
import { Claim, ExclusiveGroup } from './claim';

function attached(...claims: Claim[]): ExclusiveGroup {
    const group = new ExclusiveGroup('g', claims);
    group.attach();
    return group;
}

describe('Claim', () => {
    it('is always granted when it is in no group', () => {
        const a = new Claim();
        expect(a.permits()).toBe(true);
        expect(a.tryClaim()).toBe(true);
        expect(a.tryClaim()).toBe(true);
    });

    it('lets the first claim win until it releases', () => {
        const a = new Claim('a');
        const b = new Claim('b');
        attached(a, b);

        expect(a.tryClaim()).toBe(true);
        expect(b.permits()).toBe(false);
        expect(b.tryClaim()).toBe(false);

        a.release();
        expect(b.tryClaim()).toBe(true);
        expect(a.permits()).toBe(false);
    });

    it('does not block claims outside the group', () => {
        const a = new Claim();
        const b = new Claim();
        const outside = new Claim();
        attached(a, b);

        a.tryClaim();
        expect(outside.tryClaim()).toBe(true);
    });

    it('takes all overlapping groups or none', () => {
        const a = new Claim();
        const b = new Claim();
        const c = new Claim();
        attached(a, b);
        attached(a, c);

        expect(b.tryClaim()).toBe(true);
        expect(a.tryClaim()).toBe(false);
        expect(c.permits()).toBe(true);

        b.release();
        expect(a.tryClaim()).toBe(true);
        expect(b.permits()).toBe(false);
        expect(c.permits()).toBe(false);
    });

    it('has no effect once the group is detached', () => {
        const a = new Claim();
        const b = new Claim();
        const group = attached(a, b);

        a.tryClaim();
        group.detach();
        expect(b.tryClaim()).toBe(true);
        expect(group.holder).toBeNull();
    });
});

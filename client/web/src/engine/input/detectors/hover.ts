import { DetectorBase, type DetectorDefinition, type DetectorHost, detectorDefinition } from '../detector';
import type { Point } from '../types';

export type HoverOutputs = {
    // The pointer position relative to the container
    at: Point;
    leave: void;
};

class HoverDetector extends DetectorBase {
    constructor(private readonly host: DetectorHost) {
        super();
    }

    pointermove(ev: PointerEvent): void {
        if (ev.pointerType === 'touch' || !this.claimFor('hover').permits()) return;
        const rect = this.host.container.getBoundingClientRect();
        this.emit('at', { x: ev.clientX - rect.left, y: ev.clientY - rect.top });
    }

    pointerleave(ev: PointerEvent): void {
        if (ev.pointerType !== 'touch') this.emit('leave');
    }

    isActive(): boolean {
        return false;
    }

    cancel(): void {}

    state(): string {
        return 'idle';
    }
}

// The mouse position over the container, and when it leaves. A group that holds the `at` claim, such as one
// with a long drag, mutes the position.
export function hover(): DetectorDefinition<HoverOutputs> {
    return detectorDefinition<HoverOutputs>(
        'hover',
        'hover',
        { at: { claim: 'hover' }, leave: {} },
        (host) => new HoverDetector(host)
    );
}

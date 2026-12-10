import { DetectorBase, type DetectorDefinition, detectorDefinition } from '../detector';
import type { Point } from '../types';
import { DetectorConst } from './constants';

export type WheelScroll = {
    delta: number;
    // Where the pointer is, in client coordinates
    at: Point;
};

export type WheelOutputs = {
    delta: number;
    scroll: WheelScroll;
};

class WheelDetector extends DetectorBase {
    wheel(ev: WheelEvent): void {
        // The page must not scroll under the game, whichever schema listens
        ev.preventDefault();
        const delta = pixels(ev);
        if (delta === 0 || !this.claimFor('wheel').permits()) return;

        this.beginInteraction();
        this.emit('delta', delta);
        this.emit('scroll', { delta, at: { x: ev.clientX, y: ev.clientY } });
    }

    isActive(): boolean {
        return false;
    }

    cancel(): void {}

    state(): string {
        return 'idle';
    }
}

// The vertical scroll in pixels, whatever unit the device reports.
function pixels(ev: WheelEvent): number {
    switch (ev.deltaMode) {
        case WheelEvent.DOM_DELTA_LINE:
            return ev.deltaY * DetectorConst.WHEEL_LINE_PX;
        case WheelEvent.DOM_DELTA_PAGE:
            return ev.deltaY * DetectorConst.WHEEL_PAGE_PX;
        default:
            return ev.deltaY;
    }
}

// The wheel. Both outputs run under one claim, so a group holding it drops the whole scroll.
export function wheel(): DetectorDefinition<WheelOutputs> {
    return detectorDefinition<WheelOutputs>(
        'wheel',
        'wheel',
        { delta: { claim: 'wheel' }, scroll: { claim: 'wheel' } },
        () => new WheelDetector()
    );
}

import type { Claim } from '../claim';
import type { OutputMetas } from '../detector';
import type { DragStep, Point } from '../types';
import { DetectorConst } from './constants';

// What a press (a mouse button or one finger) can end as. Exactly one outcome per press.
export type PressOutputs = {
    tap: Point;
    'drag.start': Point;
    'drag.move': DragStep;
    'drag.delta': Point;
    'drag.end': Point;
    longTap: Point;
    'longDrag.start': Point;
    'longDrag.move': DragStep;
    'longDrag.delta': Point;
    'longDrag.end': Point;
};

export const pressOutputs: OutputMetas<PressOutputs> = {
    tap: {},
    'drag.start': { claim: 'drag' },
    'drag.move': { claim: 'drag' },
    'drag.delta': { claim: 'drag' },
    'drag.end': { claim: 'drag' },
    longTap: {},
    'longDrag.start': { claim: 'longDrag' },
    'longDrag.move': { claim: 'longDrag' },
    'longDrag.delta': { claim: 'longDrag' },
    'longDrag.end': { claim: 'longDrag' }
};

export type PressOptions = {
    longPress?: boolean;
    holdMs?: number;
    moveThreshold?: number;
};

export type PressSink = {
    emit(output: string, value: unknown): void;
    claim(name: string): Claim;
    dragStarted?(): void;
};

type State = 'idle' | 'pressed' | 'held' | 'dragging' | 'longDragging' | 'voided';
type DragKind = 'drag' | 'longDrag';

// The device-free logic of a press (a mouse button or one finger). A press ends as exactly one outcome:
//
//                      released before the hold time    released after the hold time
//   not moved          tap                              longTap
//   moved              drag                             longDrag
//
// A drag claims when it is decided. When the claim is denied the press is voided: no drag, and no tap on
// release. A tap never claims, but it is dropped while another claim holds its group.
export class PressRecognizer {
    private state: State = 'idle';
    private start: Point = { x: 0, y: 0 };
    private last: Point = { x: 0, y: 0 };
    private claim: Claim | null = null;
    private timer: ReturnType<typeof setTimeout> | null = null;

    private readonly longPress: boolean;
    private readonly holdMs: number;
    private readonly moveThreshold: number;

    constructor(
        private readonly sink: PressSink,
        options: PressOptions = {}
    ) {
        this.longPress = options.longPress ?? false;
        this.holdMs = options.holdMs ?? DetectorConst.LONG_PRESS_MS;
        this.moveThreshold = options.moveThreshold ?? DetectorConst.MOVE_THRESHOLD_PX;
    }

    get active(): boolean {
        return this.state !== 'idle';
    }

    get claimed(): boolean {
        return this.state === 'dragging' || this.state === 'longDragging';
    }

    get label(): string {
        return this.state;
    }

    down(pos: Point): void {
        if (this.state !== 'idle') return;
        this.start = { ...pos };
        this.last = { ...pos };
        this.state = 'pressed';
        if (this.longPress) {
            this.timer = setTimeout(() => {
                this.timer = null;
                if (this.state === 'pressed') this.state = 'held';
            }, this.holdMs);
        }
    }

    move(pos: Point): void {
        switch (this.state) {
            case 'pressed':
            case 'held':
                this.decideDrag(pos);
                break;
            case 'dragging':
                this.step('drag', pos);
                break;
            case 'longDragging':
                this.step('longDrag', pos);
                break;
        }
    }

    up(pos: Point): void {
        switch (this.state) {
            case 'pressed':
                if (this.sink.claim('tap').permits()) this.sink.emit('tap', { ...this.start });
                break;
            case 'held':
                if (this.sink.claim('longTap').permits()) this.sink.emit('longTap', { ...this.start });
                break;
            case 'dragging':
                this.sink.emit('drag.end', { ...pos });
                break;
            case 'longDragging':
                this.sink.emit('longDrag.end', { ...pos });
                break;
        }
        this.reset();
    }

    // The input was lost: a running drag ends where it was, nothing else is reported.
    cancel(): void {
        if (this.state === 'dragging') this.sink.emit('drag.end', { ...this.last });
        else if (this.state === 'longDragging') this.sink.emit('longDrag.end', { ...this.last });
        this.reset();
    }

    // Another input took over this press.
    void(): void {
        if (this.state !== 'pressed' && this.state !== 'held') return;
        this.clearTimer();
        this.state = 'voided';
    }

    private decideDrag(pos: Point): void {
        const dx = pos.x - this.start.x;
        const dy = pos.y - this.start.y;
        if (Math.hypot(dx, dy) < this.moveThreshold) return;

        this.clearTimer();
        const kind: DragKind = this.state === 'held' ? 'longDrag' : 'drag';
        const claim = this.sink.claim(kind);
        if (!claim.tryClaim()) {
            this.state = 'voided';
            return;
        }
        this.claim = claim;
        this.state = kind === 'drag' ? 'dragging' : 'longDragging';
        this.sink.dragStarted?.();
        this.sink.emit(`${kind}.start`, { ...this.start });
        this.step(kind, pos);
    }

    private step(kind: DragKind, pos: Point): void {
        const prev = this.last;
        const cur = { ...pos };
        this.sink.emit(`${kind}.move`, { start: { ...this.start }, prev: { ...prev }, cur });
        this.sink.emit(`${kind}.delta`, { x: cur.x - prev.x, y: cur.y - prev.y });
        this.last = cur;
    }

    private reset(): void {
        this.clearTimer();
        this.claim?.release();
        this.claim = null;
        this.state = 'idle';
    }

    private clearTimer(): void {
        if (this.timer !== null) {
            clearTimeout(this.timer);
            this.timer = null;
        }
    }
}

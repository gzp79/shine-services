import type { Claim } from '../claim';
import type { OutputMetas } from '../detector';
import type { DragStep, Point } from '../types';
import { DetectorConst } from './constants';

// What a press (a mouse button or one finger) reports. Exactly one outcome per press (tap, longTap, drag or
// longDrag); `held` is a notification that comes before the outcome. `tapConfirmed` and `doubleTap` report
// a sequence of taps and come after the `tap` of the press that completes them.
export type PressOutputs = {
    // The hold time has elapsed on a press that has not moved
    held: Point;
    tap: Point;
    // A tap that no second tap followed within the double tap window; it comes late, by that window
    tapConfirmed: Point;
    // The second tap of two close taps within the double tap window (at its position)
    doubleTap: Point;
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
    held: {},
    tap: {},
    tapConfirmed: { claim: 'tap' },
    doubleTap: {},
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
    // The window after a tap in which a second tap makes a double tap
    doubleTapMs?: number;
    // How far the second tap may be from the first
    doubleTapSlop?: number;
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
//
// Every tap is reported at once as `tap`. A tap also starts a window: a second tap inside it (and close to the
// first) reports `doubleTap`, otherwise the window's end reports `tapConfirmed` for the first. A drag or a
// hold that starts inside the window ends it. `cancel` drops the waiting tap without reporting it. The
// waiting tap outlives its press, so it does not make the recognizer `active`.
export class PressRecognizer {
    private state: State = 'idle';
    private start: Point = { x: 0, y: 0 };
    private last: Point = { x: 0, y: 0 };
    private claim: Claim | null = null;
    private timer: ReturnType<typeof setTimeout> | null = null;
    private waitingTap: Point | null = null;
    private waitingTimer: ReturnType<typeof setTimeout> | null = null;

    private readonly longPress: boolean;
    private readonly holdMs: number;
    private readonly moveThreshold: number;
    private readonly doubleTapMs: number;
    private readonly doubleTapSlop: number;

    constructor(
        private readonly sink: PressSink,
        options: PressOptions = {}
    ) {
        this.longPress = options.longPress ?? false;
        this.holdMs = options.holdMs ?? DetectorConst.LONG_PRESS_MS;
        this.moveThreshold = options.moveThreshold ?? DetectorConst.MOVE_THRESHOLD_PX;
        this.doubleTapMs = options.doubleTapMs ?? DetectorConst.DOUBLE_TAP_MS;
        this.doubleTapSlop = options.doubleTapSlop ?? DetectorConst.DOUBLE_TAP_SLOP_PX;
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
                if (this.state !== 'pressed') return;
                this.state = 'held';
                this.confirmWaitingTap();
                this.sink.emit('held', { ...this.start });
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
                this.tapped();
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

    // The input was lost: a running drag ends where it was, a waiting tap is dropped, nothing else is reported.
    cancel(): void {
        this.clearWaitingTap();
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
        this.confirmWaitingTap();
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

    private tapped(): void {
        if (!this.sink.claim('tap').permits()) {
            this.confirmWaitingTap();
            return;
        }
        const at = { ...this.start };
        const first = this.waitingTap;
        const paired = first !== null && Math.hypot(at.x - first.x, at.y - first.y) <= this.doubleTapSlop;
        // An unpaired waiting tap is confirmed before the new tap is reported
        if (!paired) this.confirmWaitingTap();
        this.sink.emit('tap', at);

        if (paired) {
            this.clearWaitingTap();
            if (this.sink.claim('doubleTap').permits()) this.sink.emit('doubleTap', at);
            return;
        }
        this.waitingTap = at;
        this.waitingTimer = setTimeout(() => {
            this.waitingTimer = null;
            this.confirmWaitingTap();
        }, this.doubleTapMs);
    }

    // The waiting tap got no second tap: report it
    private confirmWaitingTap(): void {
        const tap = this.waitingTap;
        this.clearWaitingTap();
        if (tap && this.sink.claim('tap').permits()) this.sink.emit('tapConfirmed', tap);
    }

    private clearWaitingTap(): void {
        if (this.waitingTimer !== null) clearTimeout(this.waitingTimer);
        this.waitingTimer = null;
        this.waitingTap = null;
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

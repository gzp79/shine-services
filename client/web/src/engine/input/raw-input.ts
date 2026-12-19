import { type Detector, type DetectorHost, type RawEventType, rawEventTypes } from './detector';

type Route = {
    // Pointer starts/moves and wheel are scoped to the container; pointer ends, keys and focus belong to the window
    target: 'container' | 'window';
    call(detector: Detector, ev: Event): void;
};

const routes: Record<RawEventType, Route> = {
    pointerdown: { target: 'container', call: (d, ev) => d.pointerdown?.(ev as PointerEvent) },
    pointermove: { target: 'container', call: (d, ev) => d.pointermove?.(ev as PointerEvent) },
    pointerup: { target: 'window', call: (d, ev) => d.pointerup?.(ev as PointerEvent) },
    pointercancel: { target: 'window', call: (d, ev) => d.pointercancel?.(ev as PointerEvent) },
    pointerenter: { target: 'container', call: (d, ev) => d.pointerenter?.(ev as PointerEvent) },
    pointerleave: { target: 'container', call: (d, ev) => d.pointerleave?.(ev as PointerEvent) },
    wheel: { target: 'container', call: (d, ev) => d.wheel?.(ev as WheelEvent) },
    keydown: { target: 'window', call: (d, ev) => d.keydown?.(ev as KeyboardEvent) },
    keyup: { target: 'window', call: (d, ev) => d.keyup?.(ev as KeyboardEvent) },
    blur: { target: 'window', call: (d) => d.blur?.() }
};

// The one place that subscribes to the browser. It installs a single listener per event type that at least
// one detector implements, and hands the events to the detectors. It knows nothing about gestures or actions.
export class RawInput implements DetectorHost {
    private detectors: readonly Detector[] = [];
    private readonly removers: (() => void)[] = [];
    // pointerId to count map storing the number of detectors that hold the capture of each pointer
    private readonly captures = new Map<number, number>();
    private readonly pointersStartedWithinContainer = new Set<number>();
    private savedTouchAction: string | null = null;
    private blocksTouchScroll = false;

    // While off, the browser events reach no detector and no default is prevented
    private _enabled = true;

    get enabled(): boolean {
        return this._enabled;
    }

    set enabled(value: boolean) {
        if (this._enabled === value) return;
        this._enabled = value;
        if (!this.blocksTouchScroll) return;
        if (value) {
            this.savedTouchAction = this.container.style.touchAction;
            this.container.style.touchAction = 'none';
        } else {
            this.container.style.touchAction = this.savedTouchAction!;
            this.savedTouchAction = null;
        }
    }

    constructor(readonly container: HTMLElement) {}

    // Installs the listeners the detectors need.
    attach(detectors: readonly Detector[]): void {
        if (this.detectors.length > 0 || this.removers.length > 0) throw new Error('RawInput is already attached');
        this.detectors = detectors;

        for (const type of rawEventTypes) {
            if (detectors.some((d) => typeof d[type] === 'function')) this.listen(type);
        }

        // A capture the browser took back ends the press as if it was cancelled
        if (detectors.some((d) => typeof d.pointercancel === 'function')) {
            this.add(this.container, 'lostpointercapture', (ev) => {
                if (ev.target !== this.container) return;
                const id = (ev as PointerEvent).pointerId;
                if (!this.captures.delete(id)) return;
                this.dispatch('pointercancel', ev);
            });
        }

        if (detectors.some((d) => d.suppressContextMenu)) {
            this.add(this.container, 'contextmenu', (ev) => {
                if (this.enabled) ev.preventDefault();
            });
        }
        this.blocksTouchScroll = detectors.some((d) => d.blocksTouchScroll);
        if (this.blocksTouchScroll && this.enabled) {
            this.savedTouchAction = this.container.style.touchAction;
            this.container.style.touchAction = 'none';
        }
    }

    pointerStartedWithinContainer(pointerId: number): boolean {
        return this.pointersStartedWithinContainer.has(pointerId);
    }

    capturePointer(pointerId: number): void {
        const count = this.captures.get(pointerId) ?? 0;
        this.captures.set(pointerId, count + 1);
        if (count === 0) {
            try {
                this.container.setPointerCapture?.(pointerId);
            } catch {
                // The browser does not know the pointer (a synthetic event); nothing to capture
            }
        }
    }

    releasePointer(pointerId: number): void {
        const count = this.captures.get(pointerId);
        if (count === undefined) return;
        if (count > 1) {
            this.captures.set(pointerId, count - 1);
            return;
        }
        this.captures.delete(pointerId);
        try {
            this.container.releasePointerCapture?.(pointerId);
        } catch {
            // Already released by the browser
        }
    }

    dispose(): void {
        for (const remove of this.removers) remove();
        this.removers.length = 0;
        this.captures.clear();
        this.pointersStartedWithinContainer.clear();
        this.detectors = [];
        if (this.savedTouchAction !== null) {
            this.container.style.touchAction = this.savedTouchAction;
            this.savedTouchAction = null;
        }
        this.blocksTouchScroll = false;
    }

    private listen(type: RawEventType): void {
        const target = routes[type].target === 'container' ? this.container : window;
        this.add(target, type, (ev) => this.dispatch(type, ev));
    }

    private add(target: EventTarget, type: string, listener: (ev: Event) => void): void {
        target.addEventListener(type, listener);
        this.removers.push(() => target.removeEventListener(type, listener));
    }

    private dispatch(type: RawEventType, ev: Event): void {
        const pointerEvent = ev as PointerEvent;
        if (type === 'pointerup' || type === 'pointercancel') {
            this.pointersStartedWithinContainer.delete(pointerEvent.pointerId);
        }
        if (!this.enabled) return;
        const route = routes[type];
        if (type === 'pointerdown') this.pointersStartedWithinContainer.add(pointerEvent.pointerId);
        for (const detector of this.detectors) route.call(detector, ev);
    }
}

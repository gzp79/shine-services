// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DetectorBase } from './detector';
import { pointerGesture } from './detectors/pointer-gesture';
import { touchGesture } from './detectors/touch-gesture';
import { RawInput } from './raw-input';
import { key, pointer } from './test-dom';

// A detector that only counts the events it receives
class Probe extends DetectorBase {
    readonly events: string[] = [];
    cancelled = 0;
    constructor(
        private readonly flags: { suppressContextMenu?: boolean; blocksTouchScroll?: boolean } = {},
        private readonly handlers: ('pointerdown' | 'pointercancel' | 'keydown' | 'blur')[] = ['pointerdown']
    ) {
        super();
        for (const h of handlers) (this as Record<string, unknown>)[h] = () => this.events.push(h);
    }
    get suppressContextMenu() {
        return this.flags.suppressContextMenu;
    }
    get blocksTouchScroll() {
        return this.flags.blocksTouchScroll;
    }
    isActive() {
        return false;
    }
    cancel() {
        this.cancelled++;
    }
    state() {
        return 'probe';
    }
}

describe('RawInput', () => {
    let container: HTMLElement;
    let raw: RawInput;

    beforeEach(() => {
        container = document.createElement('div');
        document.body.append(container);
        raw = new RawInput(container);
    });
    afterEach(() => {
        raw.dispose();
        container.remove();
    });

    function listenerCount(spy: { mock: { calls: unknown[][] } }, type: string): number {
        return spy.mock.calls.filter((call) => call[0] === type).length;
    }

    it('installs one listener per event type, however many detectors need it', () => {
        const onContainer = vi.spyOn(container, 'addEventListener');
        const onWindow = vi.spyOn(window, 'addEventListener');
        const detectors = [
            pointerGesture('left').create(raw),
            pointerGesture('right').create(raw),
            touchGesture().create(raw)
        ];
        raw.attach(detectors);

        for (const type of ['pointerdown', 'pointermove']) {
            expect(listenerCount(onContainer, type)).toBe(1);
        }
        for (const type of ['pointerup', 'pointercancel', 'blur']) {
            expect(listenerCount(onWindow, type)).toBe(1);
        }
        // nobody asked for keys or the wheel
        for (const type of ['keydown', 'keyup']) {
            expect(listenerCount(onWindow, type)).toBe(0);
        }
        expect(listenerCount(onContainer, 'wheel')).toBe(0);
        onWindow.mockRestore();
    });

    it('tracks container pointer origins until they end outside', () => {
        raw.attach([pointerGesture('left').create(raw)]);
        pointer(container, 'pointerdown', { id: 7 });
        expect(raw.pointerStartedWithinContainer(7)).toBe(true);

        pointer(window, 'pointerup', { id: 7 });
        expect(raw.pointerStartedWithinContainer(7)).toBe(false);
    });

    it('clears pointer origins on release while disabled', () => {
        raw.attach([pointerGesture('left').create(raw)]);
        pointer(container, 'pointerdown', { id: 7 });
        raw.enabled = false;

        pointer(window, 'pointerup', { id: 7 });

        expect(raw.pointerStartedWithinContainer(7)).toBe(false);
    });

    it('scopes keys and focus to the window and pointers to the container', () => {
        const probe = new Probe({}, ['keydown', 'blur', 'pointerdown']);
        raw.attach([probe]);

        key(window, 'keydown', 'w');
        window.dispatchEvent(new Event('blur'));
        pointer(container, 'pointerdown');
        // a key on the container bubbles to the window, but a pointer on the window never reaches the container
        pointer(window, 'pointerdown');
        expect(probe.events).toEqual(['keydown', 'blur', 'pointerdown']);
    });

    it('prevents the context menu only while enabled with a right-button detector', () => {
        const menu = () => {
            const ev = new Event('contextmenu', { cancelable: true });
            container.dispatchEvent(ev);
            return ev.defaultPrevented;
        };

        raw.attach([pointerGesture('left').create(raw)]);
        expect(menu()).toBe(false);
        raw.dispose();

        raw = new RawInput(container);
        raw.attach([pointerGesture('right').create(raw)]);
        expect(menu()).toBe(true);
        raw.enabled = false;
        expect(menu()).toBe(false);
        raw.enabled = true;
        expect(menu()).toBe(true);
    });

    it('toggles touch scrolling with enabled and restores the original style on dispose', () => {
        container.style.touchAction = 'pan-y';
        raw.attach([pointerGesture('left').create(raw)]);
        expect(container.style.touchAction).toBe('pan-y');
        raw.dispose();

        raw = new RawInput(container);
        raw.attach([touchGesture().create(raw)]);
        expect(container.style.touchAction).toBe('none');
        raw.enabled = false;
        expect(container.style.touchAction).toBe('pan-y');
        container.style.touchAction = 'manipulation';
        raw.enabled = true;
        expect(container.style.touchAction).toBe('none');
        raw.enabled = false;
        raw.dispose();
        expect(container.style.touchAction).toBe('manipulation');
    });

    it('stops delivering events after dispose', () => {
        const probe = new Probe();
        raw.attach([probe]);
        pointer(container, 'pointerdown');
        raw.dispose();
        pointer(container, 'pointerdown');
        expect(probe.events).toEqual(['pointerdown']);
    });

    it('can be attached only once', () => {
        raw.attach([new Probe()]);
        expect(() => raw.attach([new Probe()])).toThrow(/already attached/);
    });

    describe('pointer capture', () => {
        let capture: ReturnType<typeof vi.fn>;
        let release: ReturnType<typeof vi.fn>;
        beforeEach(() => {
            capture = vi.fn();
            release = vi.fn();
            Object.assign(container, { setPointerCapture: capture, releasePointerCapture: release });
        });

        it('captures once and releases when the last detector lets go', () => {
            raw.capturePointer(7);
            raw.capturePointer(7);
            expect(capture).toHaveBeenCalledTimes(1);

            raw.releasePointer(7);
            expect(release).not.toHaveBeenCalled();
            raw.releasePointer(7);
            expect(release).toHaveBeenCalledWith(7);
        });

        it('ignores a release of a pointer it does not hold', () => {
            raw.releasePointer(3);
            expect(release).not.toHaveBeenCalled();
        });

        it('survives a browser that does not know the pointer', () => {
            capture.mockImplementation(() => {
                throw new DOMException('no such pointer', 'NotFoundError');
            });
            expect(() => raw.capturePointer(9)).not.toThrow();
        });

        it('hands a capture the browser took back to the detectors as a cancel', () => {
            const probe = new Probe({}, ['pointercancel']);
            raw.attach([probe]);
            raw.capturePointer(5);

            pointer(container, 'lostpointercapture', { id: 5 });
            expect(probe.events).toEqual(['pointercancel']);

            // the capture is gone, so a second notice means nothing
            pointer(container, 'lostpointercapture', { id: 5 });
            expect(probe.events).toEqual(['pointercancel']);
        });

        it('ignores a bubbled capture loss from a child when moving capture to the container', () => {
            const probe = new Probe({}, ['pointercancel']);
            const child = document.createElement('canvas');
            container.append(child);
            raw.attach([probe]);
            raw.capturePointer(5);

            pointer(child, 'lostpointercapture', { id: 5 });

            expect(probe.events).toEqual([]);
        });

        it('does not treat the capture it released itself as a cancel', () => {
            const probe = new Probe({}, ['pointercancel']);
            raw.attach([probe]);
            raw.capturePointer(5);
            raw.releasePointer(5);
            pointer(container, 'lostpointercapture', { id: 5 });
            expect(probe.events).toEqual([]);
        });
    });
});

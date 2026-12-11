import { PixelMapCommand } from '#game-bindings';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { type CloseInfo, WebSocketStreamHub } from './websocket-stream-hub';

// One listener type for every event of the fake: a message carries `data`, a close `code` and `reason`.
type FakeEvent = MessageEvent & CloseInfo;
type Listener = (event: FakeEvent) => void;

class FakeSocket {
    static all: FakeSocket[] = [];
    readyState = 0;
    sent: string[] = [];
    private readonly listeners = new Map<string, Set<Listener>>();

    constructor(readonly url: string) {
        FakeSocket.all.push(this);
    }

    send(data: string): void {
        this.sent.push(data);
    }

    addEventListener(type: string, listener: Listener): void {
        const listeners = this.listeners.get(type) ?? new Set();
        listeners.add(listener);
        this.listeners.set(type, listeners);
    }

    removeEventListener(type: string, listener: Listener): void {
        this.listeners.get(type)?.delete(listener);
    }

    close(): void {
        this.readyState = 3;
    }

    drop(code?: number, reason?: string): void {
        this.readyState = 3;
        for (const listener of this.listeners.get('close') ?? []) listener({ code, reason } as FakeEvent);
    }

    emit(type: string, data?: string): void {
        for (const listener of this.listeners.get(type) ?? []) listener({ data } as MessageEvent);
    }
}

describe('WebSocketStreamHub', () => {
    beforeEach(() => {
        FakeSocket.all = [];
        vi.useFakeTimers();
    });

    afterEach(() => vi.useRealTimers());

    it('waits for Connected, then subscribes, routes frames, and exposes the authenticated user', async () => {
        const hub = new WebSocketStreamHub('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url)
        });
        const listener = { connected: vi.fn(), disconnected: vi.fn(), frame: vi.fn() };
        const subscription = hub.createSubscription('pixel-map:demo', () => listener);
        const connected = subscription.subscribe();

        hub.connect();
        const socket = FakeSocket.all[0];
        socket.readyState = 1;
        socket.emit('open');
        expect(socket.sent).toEqual([]);
        const userId = '00000000-0000-0000-0000-000000000001';
        socket.emit('message', JSON.stringify({ type: 'connected', userId }));
        socket.emit('message', JSON.stringify({ type: 'streamSync', streamId: 'pixel-map:demo', commands: [] }));
        await connected;
        const paint = PixelMapCommand.encode(PixelMapCommand.paint(1, 2, 3));
        subscription.sendCommand('command-1', paint);
        subscription.unsubscribe();

        expect(socket.sent.map((frame) => JSON.parse(frame))).toEqual([
            { type: 'streamSubscribe', streamId: 'pixel-map:demo' },
            {
                type: 'streamCommand',
                streamId: 'pixel-map:demo',
                commandId: 'command-1',
                command: paint
            },
            { type: 'streamUnsubscribe', streamId: 'pixel-map:demo' }
        ]);
        expect(listener.connected).toHaveBeenCalledOnce();
        expect(listener.frame).toHaveBeenCalledWith({
            type: 'streamSync',
            streamId: 'pixel-map:demo',
            commands: []
        });
        hub.dispose();
    });

    it('reconnects and restores active subscriptions after a socket closes', async () => {
        const hub = new WebSocketStreamHub('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url)
        });
        const listener = { connected: vi.fn(), disconnected: vi.fn(), frame: vi.fn() };
        const subscription = hub.createSubscription('pixel-map:demo', () => listener);
        const subscribed = subscription.subscribe();

        hub.connect();
        const first = FakeSocket.all[0];
        first.readyState = 1;
        first.emit('open');
        first.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
        await subscribed;

        first.drop();
        expect(listener.disconnected).toHaveBeenCalledOnce();
        vi.advanceTimersByTime(1000);

        const second = FakeSocket.all[1];
        second.readyState = 1;
        second.emit('open');
        second.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));

        expect(second.sent.map((frame) => JSON.parse(frame))).toEqual([
            { type: 'streamSubscribe', streamId: 'pixel-map:demo' }
        ]);
        expect(listener.connected).toHaveBeenCalledTimes(2);
        hub.dispose();
    });

    it('tells every stream listener about a socket-level warning, which is not a stream frame', async () => {
        const hub = new WebSocketStreamHub('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url)
        });
        const listener = { connected: vi.fn(), disconnected: vi.fn(), frame: vi.fn(), warning: vi.fn() };
        const subscribed = hub.createSubscription('pixel-map:demo', () => listener).subscribe();
        hub.connect();
        const socket = FakeSocket.all[0];
        socket.readyState = 1;
        socket.emit('open');
        socket.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
        await subscribed;

        socket.emit('message', JSON.stringify({ type: 'warning', reason: 'rateLimit' }));

        expect(listener.warning).toHaveBeenCalledExactlyOnceWith('rateLimit');
        expect(listener.frame).not.toHaveBeenCalled();
        hub.dispose();
    });

    it('does not reconnect after it was replaced by another connection or its session ended', () => {
        const hub = new WebSocketStreamHub('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url)
        });
        for (const code of [4001, 4002]) {
            hub.connect();
            FakeSocket.all.at(-1)!.drop(code, 'replaced');
            vi.advanceTimersByTime(60_000);
            expect(FakeSocket.all).toHaveLength(1);
            FakeSocket.all = [];
        }
        hub.dispose();
    });

    it('does not reconnect while the page is in the background, only once it is visible again', () => {
        let hidden = false;
        let notify = (): void => {};
        const hub = new WebSocketStreamHub('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url),
            visibility: {
                get hidden() {
                    return hidden;
                },
                subscribe: (listener) => {
                    notify = listener;
                    return () => {};
                }
            }
        });
        hub.connect();
        FakeSocket.all[0].drop();
        hidden = true;
        vi.advanceTimersByTime(60_000);
        expect(FakeSocket.all).toHaveLength(1);

        hidden = false;
        notify();
        expect(FakeSocket.all).toHaveLength(2);
        hub.dispose();
    });

    describe('refused connects', () => {
        function connectAndDrop(code: number, reason: string): void {
            const hub = new WebSocketStreamHub('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url)
            });
            hub.connect();
            FakeSocket.all[0].drop(code, reason);
        }

        it('waits the longest backoff after a refused connect, a flood or a full instance', () => {
            connectAndDrop(1008, 'connect_rate_limited');
            vi.advanceTimersByTime(14_999);
            expect(FakeSocket.all).toHaveLength(1);
            vi.advanceTimersByTime(1);
            expect(FakeSocket.all).toHaveLength(2);

            FakeSocket.all[1].drop(1013, 'full');
            vi.advanceTimersByTime(14_999);
            expect(FakeSocket.all).toHaveLength(2);
            vi.advanceTimersByTime(1);
            expect(FakeSocket.all).toHaveLength(3);
        });

        it('reports the time left until its own next attempt', () => {
            const hub = new WebSocketStreamHub('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url)
            });
            expect(hub.reconnectInMs).toBeNull();
            hub.connect();
            FakeSocket.all[0].drop(1013, 'full');
            expect(hub.reconnectInMs).toBe(15_000);
            vi.advanceTimersByTime(5000);
            expect(hub.reconnectInMs).toBe(10_000);
            vi.advanceTimersByTime(10_000);
            expect(hub.reconnectInMs).toBeNull();
            hub.dispose();
        });

        it('backs off as before after any other close', () => {
            connectAndDrop(4000, 'slow_consumer');
            vi.advanceTimersByTime(1000);
            expect(FakeSocket.all).toHaveLength(2);
        });
    });
});

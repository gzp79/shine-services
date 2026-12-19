import { type Mock, afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { StreamConnection, type VisibilitySource } from './stream-connection';
import { type CloseInfo, StreamConnectionClosedError } from './stream-hub';
import { type StreamReplica, StreamSession, type StreamStatus } from './stream-session';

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

function retryIn(hub: StreamConnection): number | null {
    const { retryAt } = hub.status;
    return retryAt === null ? null : retryAt - Date.now();
}

describe('StreamConnection', () => {
    beforeEach(() => {
        FakeSocket.all = [];
        vi.useFakeTimers();
    });

    afterEach(() => vi.useRealTimers());

    it('waits for Connected, then subscribes, routes frames, and exposes the authenticated user', async () => {
        const hub = new StreamConnection('wss://builder/connect', {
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
        // The command is opaque to the stream client: any encoded string goes through.
        const paint = 'AQID';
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
        const hub = new StreamConnection('wss://builder/connect', {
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

    it('reconnects through the backoff and subscribes afresh when asked to', async () => {
        const hub = new StreamConnection('wss://builder/connect', {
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

        hub.reconnect();
        expect(listener.disconnected).toHaveBeenCalledOnce();
        expect(hub.status.state).toBe('reconnecting');
        expect(FakeSocket.all).toHaveLength(1);
        vi.advanceTimersByTime(1000);

        const second = FakeSocket.all[1];
        second.readyState = 1;
        second.emit('open');
        second.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
        expect(second.sent.map((frame) => JSON.parse(frame))).toEqual([
            { type: 'streamSubscribe', streamId: 'pixel-map:demo' }
        ]);
        hub.dispose();
    });

    it('does nothing when asked to reconnect without a socket', () => {
        const hub = new StreamConnection('wss://builder/connect', { createSocket: (url) => new FakeSocket(url) });
        hub.reconnect();
        expect(FakeSocket.all).toHaveLength(0);
        hub.dispose();
    });

    it('tells every stream listener about a socket-level warning, which is not a stream frame', async () => {
        const hub = new StreamConnection('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url)
        });
        const listener = { connected: vi.fn(), disconnected: vi.fn(), frame: vi.fn(), warning: vi.fn() };
        const subscription = hub.createSubscription('pixel-map:demo', () => listener);
        const subscribed = subscription.subscribe();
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

    it('reports the final close details and settles a subscribe waiting for authentication', async () => {
        const hub = new StreamConnection('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url)
        });
        const listener = { connected: vi.fn(), disconnected: vi.fn(), frame: vi.fn() };
        const subscription = hub.createSubscription('pixel-map:demo', () => listener);
        const subscribed = subscription.subscribe();
        hub.connect();

        FakeSocket.all[0].drop(4002, 'session_invalid');

        const terminalError = new StreamConnectionClosedError({
            state: 'closed',
            code: 4002,
            reason: 'session_invalid'
        });
        await expect(subscribed).rejects.toEqual(terminalError);
        await expect(subscription.subscribe()).rejects.toEqual(terminalError);
        expect(listener.disconnected).not.toHaveBeenCalled();
        vi.advanceTimersByTime(60_000);
        expect(FakeSocket.all).toHaveLength(1);
        hub.dispose();
    });

    it('reports an invalid session as closed and settles the pending subscribe', async () => {
        const hub = new StreamConnection('wss://builder/connect', {
            createSocket: (url) => new FakeSocket(url)
        });
        const listener = { connected: vi.fn(), disconnected: vi.fn(), frame: vi.fn() };
        const subscription = hub.createSubscription('pixel-map:demo', () => listener);
        const subscribed = subscription.subscribe();
        hub.connect();
        const socket = FakeSocket.all[0];
        socket.readyState = 1;
        socket.emit('open');
        socket.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
        await subscribed;
        socket.drop(4002, 'session_invalid');

        expect(listener.disconnected).toHaveBeenCalledExactlyOnceWith({
            state: 'closed',
            code: 4002,
            reason: 'session_invalid'
        });
        hub.dispose();
    });

    it('does not reconnect after it was replaced by another connection or its session ended', () => {
        const hub = new StreamConnection('wss://builder/connect', {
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
        const hub = new StreamConnection('wss://builder/connect', {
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

    describe('status', () => {
        it('is a snapshot that is replaced, with a notification, only when it changes', () => {
            const hub = new StreamConnection('wss://builder/connect', { createSocket: (url) => new FakeSocket(url) });
            const changed = vi.fn();
            const off = hub.onChange(changed);
            expect(hub.status).toEqual({ state: 'connecting', retryAt: null });
            const initial = hub.status;

            hub.connect();
            expect(hub.status).toBe(initial);
            const socket = openAndAccept();
            expect(hub.status).toEqual({ state: 'live', retryAt: null });
            expect(changed).toHaveBeenCalledTimes(1);

            socket.drop(1006);
            expect(hub.status).toEqual({ state: 'reconnecting', retryAt: Date.now() + 1000 });
            vi.advanceTimersByTime(1000);
            expect(hub.status).toEqual({ state: 'connecting', retryAt: null });
            expect(changed).toHaveBeenCalledTimes(3);

            off();
            FakeSocket.all[1].drop(1006);
            expect(changed).toHaveBeenCalledTimes(3);
            hub.dispose();

            function openAndAccept(): FakeSocket {
                const opened = FakeSocket.all[0];
                opened.readyState = 1;
                opened.emit('open');
                opened.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
                return opened;
            }
        });

        it('tells a replaced and a closed connection apart', () => {
            const hub = new StreamConnection('wss://builder/connect', { createSocket: (url) => new FakeSocket(url) });
            hub.connect();
            FakeSocket.all[0].drop(4001, 'replaced');
            expect(hub.status).toEqual({ state: 'replaced', retryAt: null });
            hub.dispose();

            const other = new StreamConnection('wss://builder/connect', { createSocket: (url) => new FakeSocket(url) });
            other.connect();
            FakeSocket.all.at(-1)!.drop(4002, 'session_invalid');
            expect(other.status).toEqual({ state: 'closed', retryAt: null });
            other.dispose();
        });
    });

    describe('taking over from another tab', () => {
        function controlledVisibility(): { source: VisibilitySource; show(): void; hide(): void } {
            let hidden = false;
            const listeners = new Set<() => void>();
            const set = (value: boolean): void => {
                hidden = value;
                for (const listener of listeners) listener();
            };
            return {
                source: {
                    get hidden() {
                        return hidden;
                    },
                    subscribe: (listener) => {
                        listeners.add(listener);
                        return () => listeners.delete(listener);
                    }
                },
                show: () => set(false),
                hide: () => set(true)
            };
        }

        function replacedHub(): { hub: StreamConnection; visibility: ReturnType<typeof controlledVisibility> } {
            const visibility = controlledVisibility();
            const hub = new StreamConnection('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url),
                visibility: visibility.source
            });
            visibility.hide();
            hub.connect();
            FakeSocket.all[0].drop(4001, 'replaced');
            return { hub, visibility };
        }

        it('stays replaced while the page is in the background', () => {
            const { hub } = replacedHub();
            vi.advanceTimersByTime(60_000);
            expect(FakeSocket.all).toHaveLength(1);
            expect(hub.status).toEqual({ state: 'replaced', retryAt: null });
            hub.dispose();
        });

        it('connects once the page has stayed visible for a moment', () => {
            const { hub, visibility } = replacedHub();
            vi.advanceTimersByTime(60_000);

            visibility.show();
            expect(hub.status).toEqual({ state: 'replaced', retryAt: Date.now() + 500 });
            vi.advanceTimersByTime(500 - 1);
            expect(FakeSocket.all).toHaveLength(1);
            vi.advanceTimersByTime(1);
            expect(FakeSocket.all).toHaveLength(2);
            expect(hub.status).toEqual({ state: 'connecting', retryAt: null });
            hub.dispose();
        });

        it('sends nothing when the user flicks through the tab', () => {
            const { hub, visibility } = replacedHub();
            vi.advanceTimersByTime(60_000);

            visibility.show();
            vi.advanceTimersByTime(500 - 1);
            visibility.hide();
            expect(hub.status).toEqual({ state: 'replaced', retryAt: null });
            vi.advanceTimersByTime(60_000);
            expect(FakeSocket.all).toHaveLength(1);
            hub.dispose();
        });

        it('keeps a minimum time between two connect attempts, and shows when it will take over', () => {
            const { hub, visibility } = replacedHub();

            visibility.show();
            expect(hub.status.retryAt).toBe(Date.now() + 5000);
            vi.advanceTimersByTime(5000 - 1);
            expect(FakeSocket.all).toHaveLength(1);
            vi.advanceTimersByTime(1);
            expect(FakeSocket.all).toHaveLength(2);
            hub.dispose();
        });

        it('does not start a second takeover while one is waiting', () => {
            const { hub, visibility } = replacedHub();
            vi.advanceTimersByTime(60_000);

            visibility.show();
            vi.advanceTimersByTime(100);
            visibility.show();
            vi.advanceTimersByTime(500 - 100);
            expect(FakeSocket.all).toHaveLength(2);
            hub.dispose();
        });

        it('does not take over after the session ended', () => {
            const visibility = controlledVisibility();
            const hub = new StreamConnection('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url),
                visibility: visibility.source
            });
            hub.connect();
            FakeSocket.all[0].drop(4002, 'session_invalid');
            visibility.show();
            vi.advanceTimersByTime(60_000);
            expect(FakeSocket.all).toHaveLength(1);
            hub.dispose();
        });

        it('subscribes the streams again once the takeover is accepted', async () => {
            const visibility = controlledVisibility();
            const hub = new StreamConnection('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url),
                visibility: visibility.source
            });
            const listener = { connected: vi.fn(), disconnected: vi.fn(), frame: vi.fn() };
            const subscribed = hub.createSubscription('pixel-map:demo', () => listener).subscribe();
            hub.connect();
            const first = FakeSocket.all[0];
            first.readyState = 1;
            first.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
            await subscribed;

            visibility.hide();
            first.drop(4001, 'replaced');
            expect(listener.disconnected).toHaveBeenCalledWith({ state: 'replaced', code: 4001, reason: 'replaced' });

            vi.advanceTimersByTime(60_000);
            visibility.show();
            vi.advanceTimersByTime(500);
            const second = FakeSocket.all[1];
            second.readyState = 1;
            second.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));

            expect(second.sent.map((frame) => JSON.parse(frame))).toEqual([
                { type: 'streamSubscribe', streamId: 'pixel-map:demo' }
            ]);
            expect(listener.connected).toHaveBeenCalledTimes(2);
            hub.dispose();
        });
    });

    describe('refused connects', () => {
        function connectAndDrop(code: number, reason: string): void {
            const hub = new StreamConnection('wss://builder/connect', {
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
            const hub = new StreamConnection('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url)
            });
            expect(retryIn(hub)).toBeNull();
            hub.connect();
            FakeSocket.all[0].drop(1013, 'full');
            expect(retryIn(hub)).toBe(15_000);
            vi.advanceTimersByTime(5000);
            expect(retryIn(hub)).toBe(10_000);
            vi.advanceTimersByTime(10_000);
            expect(retryIn(hub)).toBeNull();
            hub.dispose();
        });

        it('doubles the wait after each failed attempt up to the longest backoff, and starts over once accepted', () => {
            const hub = new StreamConnection('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url)
            });
            hub.connect();
            for (const [index, delay] of [1000, 2000, 4000, 8000, 15_000, 15_000].entries()) {
                FakeSocket.all[index].drop(1006);
                vi.advanceTimersByTime(delay - 1);
                expect(FakeSocket.all).toHaveLength(index + 1);
                vi.advanceTimersByTime(1);
                expect(FakeSocket.all).toHaveLength(index + 2);
            }

            const socket = FakeSocket.all.at(-1)!;
            socket.readyState = 1;
            socket.emit('open');
            socket.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
            socket.drop(1006);
            expect(retryIn(hub)).toBe(1000);
            hub.dispose();
        });

        it('backs off as before after any other close', () => {
            connectAndDrop(4000, 'slow_consumer');
            vi.advanceTimersByTime(1000);
            expect(FakeSocket.all).toHaveLength(2);
        });
    });

    describe('with a stream session', () => {
        let status: StreamStatus;
        let replica: StreamReplica & { handle: Mock<(frame: unknown) => void>; resync: Mock<() => void> };

        function start(): { hub: StreamConnection; session: StreamSession; socket: FakeSocket } {
            status = 'waiting';
            replica = { status: () => status, handle: vi.fn<(frame: unknown) => void>(), resync: vi.fn<() => void>() };
            const hub = new StreamConnection('wss://builder/connect', { createSocket: (url) => new FakeSocket(url) });
            const session = new StreamSession(hub, {
                streamId: 'pixel-map:demo',
                createReplica: () => replica,
                retryDelayMs: 100,
                waitLiveTimeoutMs: 1000
            });
            void session.subscribe();
            hub.connect();
            const socket = FakeSocket.all[0];
            socket.readyState = 1;
            socket.emit('open');
            return { hub, session, socket };
        }

        function accept(socket: FakeSocket): void {
            socket.emit('message', JSON.stringify({ type: 'connected', userId: 'user-1' }));
        }

        function frame(socket: FakeSocket): void {
            socket.emit('message', JSON.stringify({ type: 'streamSync', streamId: 'pixel-map:demo', commands: [] }));
        }

        it('follows the connection and the stream, and allows edits only while all are live', () => {
            const { hub, session, socket } = start();
            expect(session.status.connection).toBe('connecting');
            expect(session.statusText).toBe('Connecting…');

            accept(socket);
            expect(session.status.connection).toBe('syncing');
            expect(session.canEdit).toBe(false);

            status = 'live';
            frame(socket);
            expect(replica.handle).toHaveBeenCalledOnce();
            expect(session.status.connection).toBe('live');
            expect(session.canEdit).toBe(true);
            expect(session.statusText).toBe('Live');
            hub.dispose();
        });

        it('shows the time left until the hub reconnects, and the final state of a replaced connection', () => {
            const { hub, session, socket } = start();
            accept(socket);
            status = 'live';
            frame(socket);

            socket.drop(1013, 'full');
            expect(session.status.connection).toBe('reconnecting');
            expect(session.canEdit).toBe(false);
            expect(session.statusText).toBe('Reconnecting in 15 s');

            vi.advanceTimersByTime(15_000);
            const second = FakeSocket.all[1];
            second.readyState = 1;
            second.drop(4001, 'replaced');
            expect(session.status.connection).toBe('replaced');
            expect(session.statusText).toContain('another tab');
            hub.dispose();
        });

        it('replaces its status snapshot and notifies only when something a UI shows changed', () => {
            const { hub, session, socket } = start();
            const changed = vi.fn();
            session.onChange(changed);
            const initial = session.status;
            expect(initial).toEqual({ connection: 'connecting', stream: 'waiting', canEdit: false, retryAt: null });

            accept(socket);
            expect(session.status).toEqual({ connection: 'syncing', stream: 'waiting', canEdit: false, retryAt: null });
            const syncing = session.status;
            expect(changed).toHaveBeenCalledTimes(1);

            frame(socket);
            expect(session.status).toBe(syncing);
            expect(changed).toHaveBeenCalledTimes(1);

            status = 'live';
            frame(socket);
            expect(session.status).toEqual({ connection: 'live', stream: 'live', canEdit: true, retryAt: null });
            expect(changed).toHaveBeenCalledTimes(2);

            socket.drop(1013, 'full');
            expect(session.status).toEqual({
                connection: 'reconnecting',
                stream: 'live',
                canEdit: false,
                retryAt: Date.now() + 15_000
            });
            const notified = changed.mock.calls.length;
            session.end();
            vi.advanceTimersByTime(15_000);
            expect(changed).toHaveBeenCalledTimes(notified);
            hub.dispose();
        });

        it('counts down to taking a replaced connection back', async () => {
            const visibility = { hidden: true, listener: (): void => {} };
            const hub = new StreamConnection('wss://builder/connect', {
                createSocket: (url) => new FakeSocket(url),
                visibility: {
                    get hidden() {
                        return visibility.hidden;
                    },
                    subscribe: (listener) => {
                        visibility.listener = listener;
                        return () => {};
                    }
                }
            });
            const session = new StreamSession(hub, { streamId: 'pixel-map:demo', createReplica: () => replica });
            void session.subscribe();
            hub.connect();
            FakeSocket.all[0].drop(4001, 'replaced');
            vi.advanceTimersByTime(60_000);
            await Promise.resolve();
            expect(session.status.connection).toBe('replaced');
            expect(session.statusText).toBe('Opened in another tab, switch back to this tab to take over');

            visibility.hidden = false;
            visibility.listener();
            expect(session.status.retryAt).toBe(Date.now() + 500);
            expect(session.statusText).toBe('Taking over in 1 s');
            hub.dispose();
        });

        it('reports a session that ended before the connection was accepted', async () => {
            const { hub, session, socket } = start();
            socket.drop(4002, 'session_invalid');
            await Promise.resolve();
            expect(session.status.connection).toBe('closed');
            expect(session.statusText).toBe('Disconnected');
            hub.dispose();
        });

        it('subscribes again after a pause while the stream stays desynced', () => {
            const { hub, socket } = start();
            accept(socket);
            status = 'desynced';
            frame(socket);
            frame(socket);
            expect(socket.sent).toHaveLength(1);

            vi.advanceTimersByTime(100);
            expect(replica.resync).toHaveBeenCalledOnce();
            expect(socket.sent.map((text) => JSON.parse(text))).toEqual([
                { type: 'streamSubscribe', streamId: 'pixel-map:demo' },
                { type: 'streamSubscribe', streamId: 'pixel-map:demo' }
            ]);
            hub.dispose();
        });

        it('reconnects when the stream gets no sync in time', () => {
            const { hub, socket } = start();
            accept(socket);
            vi.advanceTimersByTime(999);
            expect(FakeSocket.all).toHaveLength(1);

            vi.advanceTimersByTime(1);
            vi.advanceTimersByTime(1000);
            expect(FakeSocket.all).toHaveLength(2);
            hub.dispose();
        });

        it('does not reconnect when the sync or a refusal arrived, or the session ended', () => {
            const { hub, session, socket } = start();
            accept(socket);
            status = 'live';
            frame(socket);
            vi.advanceTimersByTime(5000);
            expect(FakeSocket.all).toHaveLength(1);

            status = 'waiting';
            frame(socket);
            status = 'desynced';
            frame(socket);
            vi.advanceTimersByTime(900);
            expect(FakeSocket.all).toHaveLength(1);

            status = 'waiting';
            frame(socket);
            session.end();
            vi.advanceTimersByTime(5000);
            expect(FakeSocket.all).toHaveLength(1);
            hub.dispose();
        });

        it('does not retry once the stream recovered, the connection dropped or the session ended', () => {
            const { hub, session, socket } = start();
            accept(socket);
            status = 'desynced';
            frame(socket);
            status = 'live';
            vi.advanceTimersByTime(100);
            expect(socket.sent).toHaveLength(1);

            status = 'desynced';
            frame(socket);
            socket.drop();
            vi.advanceTimersByTime(100);
            expect(replica.resync).not.toHaveBeenCalled();

            vi.advanceTimersByTime(1000);
            const second = FakeSocket.all[1];
            second.readyState = 1;
            accept(second);
            frame(second);
            session.end();
            vi.advanceTimersByTime(100);
            expect(replica.resync).not.toHaveBeenCalled();
            hub.dispose();
        });
    });
});

import {
    type DisconnectInfo,
    StreamConnectionClosedError,
    type StreamListener,
    type StreamSubscription
} from './stream-hub';

// What the router needs from a connection: sending an encoded frame, false when it cannot go out now.
export interface StreamTransport {
    send(frame: string): boolean;
}

type Entry = {
    createListener: (userId: string) => StreamListener;
    listener: StreamListener | null;
    terminalError?: StreamConnectionClosedError;
    resolve?: () => void;
    reject?: (reason: unknown) => void;
};

// The stream subscriptions of one connection: subscribes each stream again on every accepted connection
// and delivers frames to the listener of their `streamId`. The host drives it with `accept`, `route`,
// `warn` and `close`; it knows nothing about sockets.
export class StreamRouter {
    private readonly streams = new Map<string, Entry>();
    private currentUserId: string | null = null;

    constructor(private readonly transport: StreamTransport) {}

    // The authenticated user, once the connection is accepted.
    get userId(): string | null {
        return this.currentUserId;
    }

    createSubscription(streamId: string, createListener: (userId: string) => StreamListener): StreamSubscription {
        const entry: Entry = { createListener, listener: null };
        const live = (): boolean => this.streams.get(streamId) === entry;
        return {
            subscribe: () => {
                if (entry.terminalError) return Promise.reject(entry.terminalError);
                const current = this.streams.get(streamId);
                if (current && current !== entry) {
                    return Promise.reject(new Error(`Stream '${streamId}' is already subscribed.`));
                }
                if (current === entry && this.currentUserId !== null) {
                    this.sendSubscribe(streamId);
                    return Promise.resolve();
                }
                this.streams.set(streamId, entry);
                if (this.currentUserId !== null) {
                    this.activate(streamId, entry, this.currentUserId);
                    return Promise.resolve();
                }
                return new Promise((resolve, reject) => {
                    entry.resolve = resolve;
                    entry.reject = reject;
                });
            },
            sendCommand: (commandId, command) =>
                live() &&
                this.transport.send(
                    JSON.stringify({
                        type: 'streamCommand',
                        streamId,
                        commandId,
                        command
                    })
                ),
            unsubscribe: () => {
                if (!live()) return;
                this.streams.delete(streamId);
                this.settle(entry);
                this.transport.send(JSON.stringify({ type: 'streamUnsubscribe', streamId }));
            }
        };
    }

    // The server accepted the connection: every stream subscribes.
    accept(userId: string): void {
        this.currentUserId = userId;
        for (const [streamId, entry] of this.streams) this.activate(streamId, entry, userId);
    }

    // Delivers a decoded server frame to the stream it names; anything else is ignored.
    route(frame: unknown): void {
        if (typeof frame !== 'object' || frame === null || !('streamId' in frame)) return;
        if (typeof frame.streamId !== 'string') return;
        this.streams.get(frame.streamId)?.listener?.frame(frame);
    }

    // A socket-level warning concerns every stream.
    warn(reason: string): void {
        for (const entry of this.streams.values()) entry.listener?.warning?.(reason);
    }

    // The connection is gone. A final close rejects the pending `subscribe`s; an ended session also rejects
    // the later ones, while a replaced connection keeps the streams to subscribe again if it is taken back.
    close(info: DisconnectInfo): void {
        this.currentUserId = null;
        const terminal = info.state !== 'reconnecting';
        for (const entry of this.streams.values()) {
            entry.listener?.disconnected(info);
            if (terminal) {
                const error = new StreamConnectionClosedError(info);
                if (info.state === 'closed') entry.terminalError = error;
                entry.reject?.(error);
                entry.resolve = undefined;
                entry.reject = undefined;
            }
        }
    }

    // Ends every subscription without notifying the listeners.
    dispose(): void {
        for (const entry of this.streams.values()) this.settle(entry);
        this.streams.clear();
    }

    private activate(streamId: string, entry: Entry, userId: string): void {
        entry.listener ??= entry.createListener(userId);
        this.sendSubscribe(streamId);
        entry.listener.connected();
        this.settle(entry);
    }

    private sendSubscribe(streamId: string): void {
        this.transport.send(JSON.stringify({ type: 'streamSubscribe', streamId }));
    }

    private settle(entry: Entry): void {
        entry.resolve?.();
        entry.resolve = undefined;
        entry.reject = undefined;
    }
}

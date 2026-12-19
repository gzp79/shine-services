import type { CloseInfo, DisconnectInfo, StreamListener, StreamSubscription } from './stream-hub';
import { StreamRouter, type StreamTransport } from './stream-router';

const CLOSE_REPLACED = 4001;
const CLOSE_SESSION_INVALID = 4002;

// What a closed connection means for the streams on it.
function disconnectInfo(close: CloseInfo): DisconnectInfo {
    const state =
        close.code === CLOSE_REPLACED ? 'replaced' : close.code === CLOSE_SESSION_INVALID ? 'closed' : 'reconnecting';
    return { state, code: close.code, reason: close.reason };
}

// The stream side of one builder connection, driven by raw socket events. The host owns the socket and its
// reconnect timer; it feeds `message` every text frame, `close` every close, and acts on what `close` returns.
export class StreamClient {
    private readonly router: StreamRouter;

    constructor(transport: StreamTransport) {
        this.router = new StreamRouter(transport);
    }

    // The authenticated user, once the server accepted the connection.
    get userId(): string | null {
        return this.router.userId;
    }

    createSubscription(streamId: string, createListener: (userId: string) => StreamListener): StreamSubscription {
        return this.router.createSubscription(streamId, createListener);
    }

    // Handles a text frame of the server. Returns true when it accepted the connection (the host may then count
    // the connection as healthy); frames that are not for the streams are ignored.
    message(text: string): boolean {
        let frame: unknown;
        try {
            frame = JSON.parse(text);
        } catch {
            return false;
        }
        if (isConnectedFrame(frame)) {
            this.router.accept(frame.userId);
            return true;
        }
        if (isWarningFrame(frame)) this.router.warn(frame.reason);
        else this.router.route(frame);
        return false;
    }

    // The connection closed. Tells the streams and returns what it means: `info.state` is `reconnecting` when
    // the host may connect again, otherwise the connection is final.
    close(close: CloseInfo): DisconnectInfo {
        const info = disconnectInfo(close);
        this.router.close(info);
        return info;
    }

    dispose(): void {
        this.router.dispose();
    }
}

function isWarningFrame(frame: unknown): frame is { type: 'warning'; reason: string } {
    return isObject(frame) && frame.type === 'warning' && typeof frame.reason === 'string';
}

function isConnectedFrame(frame: unknown): frame is { type: 'connected'; userId: string } {
    return isObject(frame) && frame.type === 'connected' && typeof frame.userId === 'string' && frame.userId !== '';
}

function isObject(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null;
}

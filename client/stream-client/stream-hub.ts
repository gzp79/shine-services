export type ConnectionState = 'connecting' | 'syncing' | 'live' | 'reconnecting' | 'replaced' | 'closed';

// What the socket reports when it closes; a WebSocket close event fits.
export type CloseInfo = { code?: number; reason?: string };

// What a close means for the streams: `reconnecting` when the connection may be opened again, `replaced` and
// `closed` are final for the socket.
export type DisconnectInfo = {
    state: Extract<ConnectionState, 'reconnecting' | 'replaced' | 'closed'>;
    code?: number;
    reason?: string;
};

// Hosts and the bundle may hold separate copies of this module, so `instanceof` cannot tell the error apart.
export function isConnectionClosedError(error: unknown): error is StreamConnectionClosedError {
    return error instanceof Error && error.name === 'StreamConnectionClosedError' && 'info' in error;
}

export class StreamConnectionClosedError extends Error {
    constructor(readonly info: DisconnectInfo) {
        super(`Stream connection closed (${info.code ?? 'unknown'}): ${info.reason ?? ''}`);
        this.name = 'StreamConnectionClosedError';
    }
}

export interface StreamListener {
    frame(frame: unknown): void;
    connected(): void;
    disconnected(info: DisconnectInfo): void;
    warning?(reason: string): void;
}

export interface StreamSubscription {
    subscribe(): Promise<void>;
    sendCommand(commandId: string, command: string): boolean;
    unsubscribe(): void;
}

// Where the connection of a hub stands. `retryAt` (epoch ms) is when the next connect attempt starts: a
// reconnect after a loss, or the takeover of a replaced connection; null when none is waiting.
export type HubStatus = {
    readonly state: Extract<ConnectionState, 'connecting' | 'live' | 'reconnecting' | 'replaced' | 'closed'>;
    readonly retryAt: number | null;
};

// Scene-facing transport contract. Hosts provide the implementation and own its lifetime.
export interface StreamHub {
    readonly isConnected: boolean;
    // Replaced by a new object on every change, never mutated.
    readonly status: HubStatus;
    // Called after `status` or `isConnected` changed; returns the function that removes the listener.
    onChange(listener: () => void): () => void;
    // Drops the connection and connects again through the normal backoff; every stream syncs afresh.
    reconnect(): void;
    createSubscription(streamId: string, createListener: (userId: string) => StreamListener): StreamSubscription;
}

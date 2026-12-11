export type ConnectionState = 'connecting' | 'syncing' | 'live' | 'reconnecting' | 'replaced' | 'closed';

export interface StreamListener {
    frame(frame: unknown): void;
    connected(): void;
    disconnected(): void;
    warning?(reason: string): void;
}

export interface StreamSubscription {
    subscribe(): Promise<void>;
    sendCommand(commandId: string, command: string): boolean;
    unsubscribe(): void;
}

// Scene-facing transport contract. Hosts provide the implementation and own its lifetime.
export interface StreamHub {
    readonly isConnected: boolean;
    readonly reconnectInMs?: number | null;
    createSubscription(streamId: string, createListener: (userId: string) => StreamListener): StreamSubscription;
}

import { ChangeEmitter } from './change-emitter';
import {
    type ConnectionState,
    type DisconnectInfo,
    type StreamHub,
    type StreamSubscription,
    isConnectionClosedError
} from './stream-hub';

// How far a replica follows the server stream.
export type StreamStatus = 'waiting' | 'live' | 'desynced';

// The client side of one stream: applies the frames and tells how far it follows the server. The session owns
// everything around it (connection state, subscribing, retry); the adapter owns the stream's own state.
export interface StreamReplica {
    status(): StreamStatus;
    // Applies a server frame of the stream.
    handle(frame: unknown): void;
    // The connection was accepted and the stream is syncing again.
    connected?(): void;
    // About to subscribe again after the stream was unavailable.
    resync?(): void;
    // False when asking again cannot help (the server refused the stream); the session then stops retrying.
    retryable?(): boolean;
}

export interface StreamSessionOptions {
    streamId: string;
    // Runs once, when the user is first known; the replica serves every reconnect.
    createReplica: (userId: string, session: StreamSession) => StreamReplica;
    onWarning?: (reason: string) => void;
    onDisconnected?: (info: DisconnectInfo) => void;
    retryDelayMs?: number;
    waitLiveTimeoutMs?: number;
}

const DEFAULT_RETRY_DELAY_MS = 5000;
const DEFAULT_WAIT_LIVE_TIMEOUT_MS = 10000;

// What a UI shows about a session. A new object on every change, never mutated; `retryAt` (epoch ms) is the
// next connect attempt of the hub, which a UI can count down to.
export type SessionStatus = {
    readonly connection: ConnectionState;
    readonly stream: StreamStatus;
    readonly canEdit: boolean;
    readonly retryAt: number | null;
};

function canEditStream(connection: ConnectionState, stream: StreamStatus, transportConnected: boolean): boolean {
    return transportConnected && connection === 'live' && stream === 'live';
}

// Text for the user about where the connection and the stream stand. `retryInMs` is the time until the
// next connect attempt (a reconnect, or taking a replaced connection back), when the hub knows it.
export function streamStatusText(
    connection: ConnectionState,
    stream: StreamStatus,
    retryInMs: number | null = null
): string {
    if (connection === 'closed') return 'Disconnected';
    if (connection === 'replaced') {
        if (retryInMs === null) return 'Opened in another tab, switch back to this tab to take over';
        return retryInMs > 0 ? `Taking over in ${Math.ceil(retryInMs / 1000)} s` : 'Taking over…';
    }
    if (connection === 'reconnecting') {
        return retryInMs !== null && retryInMs > 0
            ? `Reconnecting in ${Math.ceil(retryInMs / 1000)} s`
            : 'Reconnecting…';
    }
    if (stream === 'desynced') return 'Stream unavailable, retrying';
    if (connection === 'connecting' || stream === 'waiting') return 'Connecting…';
    return 'Live';
}

// One stream of a hub, from subscribe to unsubscribe: follows the connection, tracks its state, subscribes
// again when the server cannot serve the stream, and tells when the stream can be edited.
export class StreamSession {
    private readonly subscription: StreamSubscription;
    private replica: StreamReplica | null = null;
    private connectionState: ConnectionState = 'connecting';
    private retryTimer: ReturnType<typeof setTimeout> | null = null;
    private waitLiveTimer: ReturnType<typeof setTimeout> | null = null;
    private ended = false;
    private currentStatus: SessionStatus;
    private readonly changes = new ChangeEmitter();
    private readonly unsubscribeHub: () => void;

    constructor(
        private readonly hub: StreamHub,
        private readonly options: StreamSessionOptions
    ) {
        this.currentStatus = this.readStatus();
        this.unsubscribeHub = hub.onChange(() => this.refresh());
        this.subscription = hub.createSubscription(options.streamId, (userId) => {
            const replica = options.createReplica(userId, this);
            this.replica = replica;
            return {
                connected: () => {
                    this.connectionState = 'syncing';
                    replica.connected?.();
                    this.waitLive(replica);
                    this.refresh();
                },
                disconnected: (info) => {
                    this.clearRetry();
                    this.clearWaitLive();
                    this.connectionState = info.state;
                    options.onDisconnected?.(info);
                    this.refresh();
                },
                warning: (reason) => options.onWarning?.(reason),
                frame: (frame) => this.onFrame(replica, frame)
            };
        });
    }

    // Whether a local edit may be applied now. Read live, so it follows the replica between frames too.
    get canEdit(): boolean {
        return this.replica !== null && canEditStream(this.connectionState, this.streamStatus, this.hub.isConnected);
    }

    // A new object whenever something a UI shows changed; see `onChange`.
    get status(): SessionStatus {
        return this.currentStatus;
    }

    // Time-dependent: a UI that counts down computes its own text from `status.retryAt`.
    get statusText(): string {
        const { retryAt } = this.hub.status;
        return streamStatusText(
            this.connectionState,
            this.streamStatus,
            retryAt === null ? null : retryAt - Date.now()
        );
    }

    // `waiting` until the stream is first created.
    private get streamStatus(): StreamStatus {
        return this.replica?.status() ?? 'waiting';
    }

    // Called after `status` changed. The session is not reactive itself: a reactive UI reads `status` again here.
    onChange(listener: () => void): () => void {
        return this.changes.on(listener);
    }

    // Subscribes, or asks the server to sync the stream again. A final close is reported through `status.connection`.
    subscribe(): Promise<void> {
        if (this.replica) this.waitLive(this.replica);
        return this.subscription.subscribe().catch((error: unknown) => {
            if (isConnectionClosedError(error)) {
                this.connectionState = error.info.state;
                this.refresh();
                return;
            }
            throw error;
        });
    }

    // Drops the connection and connects again, as for a resync the replica cannot do in place.
    reconnect(): void {
        this.hub.reconnect();
    }

    // False when the command could not be sent now.
    sendCommand(commandId: string, command: string): boolean {
        return this.subscription.sendCommand(commandId, command);
    }

    // Leaves the stream; the session cannot be used afterwards.
    end(): void {
        this.ended = true;
        this.clearRetry();
        this.clearWaitLive();
        this.unsubscribeHub();
        this.changes.clear();
        this.subscription.unsubscribe();
    }

    private onFrame(replica: StreamReplica, frame: unknown): void {
        replica.handle(frame);
        const status = replica.status();
        this.connectionState = status === 'live' ? 'live' : 'syncing';
        if (status === 'desynced') this.retryLater(replica);
        if (status === 'waiting') this.waitLive(replica);
        else this.clearWaitLive();
        this.refresh();
    }

    private readStatus(): SessionStatus {
        return {
            connection: this.connectionState,
            stream: this.streamStatus,
            canEdit: this.canEdit,
            retryAt: this.hub.status.retryAt
        };
    }

    private refresh(): void {
        const next = this.readStatus();
        const current = this.currentStatus;
        if (
            next.connection === current.connection &&
            next.stream === current.stream &&
            next.canEdit === current.canEdit &&
            next.retryAt === current.retryAt
        ) {
            return;
        }
        this.currentStatus = next;
        this.changes.emit();
    }

    // Asks for the stream again after a pause, unless something else already did.
    private retryLater(replica: StreamReplica): void {
        if (this.retryTimer !== null || this.ended || replica.retryable?.() === false) return;
        this.retryTimer = setTimeout(() => {
            this.retryTimer = null;
            if (this.ended || replica.status() !== 'desynced') return;
            replica.resync?.();
            void this.subscribe();
        }, this.options.retryDelayMs ?? DEFAULT_RETRY_DELAY_MS);
    }

    // A subscribe or its reply can get lost without a trace. When the stream is still waiting after the timeout the
    // connection is suspect, so the whole connection is renewed (through the hub's backoff) rather than asking again.
    private waitLive(replica: StreamReplica): void {
        if (this.ended) return;
        this.clearWaitLive();
        this.waitLiveTimer = setTimeout(() => {
            this.waitLiveTimer = null;
            const live = this.connectionState === 'syncing' || this.connectionState === 'live';
            if (this.ended || !live || replica.status() !== 'waiting') return;
            console.warn(`Stream ${this.options.streamId} got no sync, reconnecting`);
            this.reconnect();
        }, this.options.waitLiveTimeoutMs ?? DEFAULT_WAIT_LIVE_TIMEOUT_MS);
    }

    private clearWaitLive(): void {
        if (this.waitLiveTimer !== null) clearTimeout(this.waitLiveTimer);
        this.waitLiveTimer = null;
    }

    private clearRetry(): void {
        if (this.retryTimer !== null) clearTimeout(this.retryTimer);
        this.retryTimer = null;
    }
}

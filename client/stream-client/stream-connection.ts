import { ChangeEmitter } from './change-emitter';
import { StreamClient } from './stream-client';
import type { CloseInfo, HubStatus, StreamHub, StreamListener, StreamSubscription } from './stream-hub';

// The part of a WebSocket the connection uses; the browser's `WebSocket` fits.
export type SocketLike = {
    readonly readyState: number;
    send(data: string): void;
    close(): void;
    addEventListener(type: 'open', listener: () => void): void;
    addEventListener(type: 'message', listener: (event: MessageEvent) => void): void;
    addEventListener(type: 'close', listener: (event: CloseInfo) => void): void;
    addEventListener(type: 'error', listener: () => void): void;
    removeEventListener(type: 'open', listener: () => void): void;
    removeEventListener(type: 'message', listener: (event: MessageEvent) => void): void;
    removeEventListener(type: 'close', listener: (event: CloseInfo) => void): void;
    removeEventListener(type: 'error', listener: () => void): void;
};

// Whether the user is away from the page. The connection does not reconnect while `hidden`, and takes a
// replaced connection back when the listener tells that the user is (maybe) back.
export type VisibilitySource = {
    readonly hidden: boolean;
    subscribe(listener: () => void): () => void;
};

export type StreamConnectionOptions = {
    createSocket?: (url: string) => SocketLike;
    // The page's visibility and focus by default.
    visibility?: VisibilitySource;
};

const SOCKET_OPEN = 1;

const RECONNECT_MIN_MS = 1000;
const RECONNECT_MAX_MS = 15000;
const CLOSE_POLICY_VIOLATION = 1008;
const CLOSE_TRY_AGAIN_LATER = 1013;
const CLOSE_RECONNECT = 4000;

// A replaced connection is taken back when the user returns to the page. The page must stay visible for the
// dwell, so flicking through tabs sends nothing, and attempts keep a minimum spacing, so the server's connect
// rate limit is not used up by quick switching.
const TAKEOVER_DWELL_MS = 500;
const TAKEOVER_MIN_INTERVAL_MS = 5000;

// The server refused the connection or dropped it for load: asking again soon only costs it more.
function isRefused(close: CloseInfo): boolean {
    return close.code === CLOSE_POLICY_VIOLATION || close.code === CLOSE_TRY_AGAIN_LATER;
}

// Time to wait before connect attempt number `attempt` (0 for the first) after the connection closed.
function reconnectDelayMs(close: CloseInfo, attempt: number): number {
    if (isRefused(close)) return RECONNECT_MAX_MS;
    return Math.min(RECONNECT_MIN_MS * 2 ** attempt, RECONNECT_MAX_MS);
}

// Time to wait before taking a replaced connection back, `sinceLastConnectMs` after the last connect attempt
// (null when there was none).
function takeoverDelayMs(sinceLastConnectMs: number | null): number {
    if (sinceLastConnectMs === null) return TAKEOVER_DWELL_MS;
    return Math.max(TAKEOVER_DWELL_MS, TAKEOVER_MIN_INTERVAL_MS - sinceLastConnectMs);
}

const alwaysVisible: VisibilitySource = { hidden: false, subscribe: () => () => {} };

// A tab coming to the front changes the visibility, and a window the user clicks into gets the focus.
const pageVisibility: VisibilitySource = {
    get hidden() {
        return document.visibilityState === 'hidden';
    },
    subscribe(listener) {
        document.addEventListener('visibilitychange', listener);
        window.addEventListener('focus', listener);
        return () => {
            document.removeEventListener('visibilitychange', listener);
            window.removeEventListener('focus', listener);
        };
    }
};

function defaultVisibility(): VisibilitySource {
    return typeof document === 'undefined' || typeof window === 'undefined' ? alwaysVisible : pageVisibility;
}

// The connection to the builder: one reconnecting WebSocket with the stream subscriptions on it. It owns the
// backoff, the pause while the page is in the background and taking a replaced connection back, so a host
// only supplies the socket and the visibility. Reactive hosts read `status` and `isConnected` on `onChange`.
export class StreamConnection implements StreamHub {
    private readonly client = new StreamClient({ send: (frame) => this.send(frame) });
    private readonly changes = new ChangeEmitter();
    private readonly visibility: VisibilitySource;
    private readonly unsubscribeVisibility: () => void;
    private socket: SocketLike | null = null;
    private currentStatus: HubStatus = { state: 'connecting', retryAt: null };
    private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
    private takeoverTimer: ReturnType<typeof setTimeout> | null = null;
    private reconnectAttempt = 0;
    private lastConnectAt: number | null = null;
    private reconnectDeferred = false;
    private disposed = false;

    constructor(
        private readonly url: string,
        private readonly options: StreamConnectionOptions = {}
    ) {
        this.visibility = options.visibility ?? defaultVisibility();
        this.unsubscribeVisibility = this.visibility.subscribe(this.onActivity);
    }

    get isConnected(): boolean {
        return this.socket?.readyState === SOCKET_OPEN && this.client.userId !== null;
    }

    get status(): HubStatus {
        return this.currentStatus;
    }

    onChange(listener: () => void): () => void {
        return this.changes.on(listener);
    }

    connect(): void {
        if (this.disposed || this.socket) return;
        this.clearTimers();
        this.reconnectDeferred = false;
        this.lastConnectAt = Date.now();
        const socket: SocketLike = (this.options.createSocket ?? ((url) => new WebSocket(url)))(this.url);
        this.socket = socket;
        socket.addEventListener('open', this.onOpen);
        socket.addEventListener('message', this.onMessage);
        socket.addEventListener('close', this.onClose);
        socket.addEventListener('error', this.onError);
        this.setStatus('connecting', null);
    }

    reconnect(): void {
        const socket = this.socket;
        if (this.disposed || !socket) return;
        this.detach(socket);
        socket.close();
        this.onClose({ code: CLOSE_RECONNECT, reason: 'reconnect requested' });
    }

    createSubscription(streamId: string, createListener: (userId: string) => StreamListener): StreamSubscription {
        return this.client.createSubscription(streamId, createListener);
    }

    dispose(): void {
        this.disposed = true;
        this.unsubscribeVisibility();
        this.clearTimers();
        const socket = this.socket;
        this.socket = null;
        if (socket) {
            this.detach(socket);
            socket.close();
        }
        this.client.dispose();
        this.changes.clear();
    }

    private send(frame: string): boolean {
        if (!this.isConnected) return false;
        this.socket!.send(frame);
        return true;
    }

    private setStatus(state: HubStatus['state'], retryAt: number | null): void {
        if (this.currentStatus.state === state && this.currentStatus.retryAt === retryAt) return;
        this.currentStatus = { state, retryAt };
        this.changes.emit();
    }

    private clearTimers(): void {
        if (this.reconnectTimer !== null) clearTimeout(this.reconnectTimer);
        if (this.takeoverTimer !== null) clearTimeout(this.takeoverTimer);
        this.reconnectTimer = null;
        this.takeoverTimer = null;
    }

    private onOpen = (): void => {};

    private onMessage = (event: MessageEvent): void => {
        if (typeof event.data !== 'string') return;
        // Only an accepted connection counts as healthy: a server that opens and then drops must keep backing off.
        if (this.client.message(event.data)) {
            this.reconnectAttempt = 0;
            this.setStatus('live', null);
        }
    };

    private onClose = (event?: CloseInfo): void => {
        const socket = this.socket;
        if (socket) this.detach(socket);
        this.socket = null;
        const close = event ?? {};
        const info = this.client.close(close);
        if (this.disposed) return;
        // Another connection of the user took over, or the session ended: a reconnect would only fight it.
        // A replaced connection is taken back when the user returns to the page.
        if (info.state !== 'reconnecting') {
            console.warn(`Connection ended (${close.code}): ${close.reason ?? ''}, not reconnecting`);
            this.setStatus(info.state === 'replaced' ? 'replaced' : 'closed', null);
            return;
        }
        if (isRefused(close)) console.warn(`Connection refused (${close.code}): ${close.reason ?? ''}`);
        const delay = reconnectDelayMs(close, this.reconnectAttempt);
        this.reconnectAttempt += 1;
        this.reconnectTimer = setTimeout(() => {
            this.reconnectTimer = null;
            // A page in the background does not reconnect; it does when it comes back.
            if (this.visibility.hidden) {
                this.reconnectDeferred = true;
                this.setStatus('reconnecting', null);
            } else {
                this.connect();
            }
        }, delay);
        this.setStatus('reconnecting', Date.now() + delay);
    };

    // The user left the page or may be back.
    private onActivity = (): void => {
        if (this.disposed) return;
        if (this.visibility.hidden) {
            this.cancelTakeover();
            return;
        }
        if (this.reconnectDeferred) {
            this.connect();
        } else if (this.currentStatus.state === 'replaced' && this.takeoverTimer === null) {
            this.scheduleTakeover();
        }
    };

    private scheduleTakeover(): void {
        const sinceLastConnect = this.lastConnectAt === null ? null : Date.now() - this.lastConnectAt;
        const delay = takeoverDelayMs(sinceLastConnect);
        this.takeoverTimer = setTimeout(() => {
            this.takeoverTimer = null;
            if (this.visibility.hidden) this.setStatus('replaced', null);
            else this.connect();
        }, delay);
        this.setStatus('replaced', Date.now() + delay);
    }

    private cancelTakeover(): void {
        if (this.takeoverTimer === null) return;
        clearTimeout(this.takeoverTimer);
        this.takeoverTimer = null;
        this.setStatus('replaced', null);
    }

    // Browsers expose no useful WebSocket error details; close drives the reconnect path.
    private onError = (): void => {};

    private detach(socket: SocketLike): void {
        socket.removeEventListener('open', this.onOpen);
        socket.removeEventListener('message', this.onMessage);
        socket.removeEventListener('close', this.onClose);
        socket.removeEventListener('error', this.onError);
    }
}

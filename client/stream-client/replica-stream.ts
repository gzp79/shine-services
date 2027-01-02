import { ChangeEmitter } from './change-emitter';
import { StableHasher, parseHash } from './stable-hash';
import type { StreamReplica, StreamStatus } from './stream-session';

// How many applied versions keep their state hash, to check the checkpoints of the server against. A checkpoint
// can lag the log by the server's pending limit (512 by default), so the history must be longer than that.
const HASH_HISTORY = 1024;

// Who sent a command and where it stands in the log; what `apply` receives next to the command.
export type CommandHeader = {
    readonly version: number;
    readonly commandId: string;
    readonly userId: string;
    readonly entropy: number;
};

// A state rebuilt by replaying an ordered command log: the TypeScript side of a Rust `ReplayState`. The
// replay must give the same state, and `hashState` the same hash, as the Rust implementation, otherwise the
// checkpoints of the server never match and the stream keeps resyncing.
export type ReplayState<State, Command> = {
    initial(): State;
    // Returns the state after the command; must not change `state`. Deterministic, and never throws: a command
    // the state does not accept (an unknown target, a command of another user) returns `state` unchanged.
    apply(state: State, header: CommandHeader, command: Command): State;
    // Writes the state the way the Rust `StableHash` of it does.
    hashState(state: State, hasher: StableHasher): void;
    // Decodes the postcard bytes of a snapshot; throws when they are not a state.
    decodeState(bytes: Uint8Array): State;
    // The canonical postcard bytes of a command.
    encodeCommand(command: Command): Uint8Array;
    // Throws when the bytes are not a command.
    decodeCommand(bytes: Uint8Array): Command;
};

// What the replica needs from its session: subscribing again and sending a command. `StreamSession` fits.
export type ReplicaTransport = {
    subscribe(): Promise<void>;
    sendCommand(commandId: string, command: string): boolean;
};

export type ReplicaStreamOptions = {
    // The user of this client; the author of its pending commands.
    userId: string;
    transport: ReplicaTransport;
    // The id of a new command; `crypto.randomUUID` by default.
    newCommandId?: () => string;
    // A checkpoint contradicted the state; the replica is desynced and the session subscribes again. For a resync indication.
    onDiverged?: (version: number) => void;
};

export type SubmitResult =
    | { readonly ok: true; readonly commandId: string }
    // `notLive`: no state from the server to build on. `notSent`: the connection cannot send it now.
    | { readonly ok: false; readonly reason: 'notLive' | 'notSent' };

export type PendingCommand<Command> = { readonly commandId: string; readonly command: Command };

type WireCommand = { version: number; commandId: string; userId: string; entropy: number; command: string };
type WireSnapshot = { version: number; stateHash: string; data: string };

// The state of a stream as one client sees it: the state of the server's log that was confirmed, plus the
// commands of this client that the log does not hold yet. `state` shows both. The client side of the Rust
// `ClientStream`; it does no I/O of its own, the session moves the frames.
//
//   const session = new StreamSession(hub, {
//       streamId: 'chat:global',
//       createReplica: (userId, session) => new ReplicaStream(chatReplay, { userId, transport: session })
//   });
//
// Unlike the Rust client it keeps no chain hash: the wire carries none, so it could not be compared.
export class ReplicaStream<State, Command> implements StreamReplica {
    private readonly changes = new ChangeEmitter();
    private readonly commandListeners = new Set<(header: CommandHeader, command: Command) => void>();
    private readonly newCommandId: () => string;
    private confirmedState: State;
    private confirmedVersion = 0;
    private pendingCommands: PendingCommand<Command>[] = [];
    // `[version, state hash]` of the latest applied versions.
    private hashes: [number, bigint][] = [];
    private currentStatus: StreamStatus = 'waiting';
    private denied = false;
    private currentRevision = 0;
    private dropped = 0;
    private cachedView: { revision: number; state: State } | null = null;

    constructor(
        private readonly spec: ReplayState<State, Command>,
        private readonly options: ReplicaStreamOptions
    ) {
        this.confirmedState = spec.initial();
        this.newCommandId = options.newCommandId ?? (() => crypto.randomUUID());
    }

    status(): StreamStatus {
        return this.currentStatus;
    }

    // The confirmed state with the pending commands applied on top. The same object until `revision` changes.
    get state(): State {
        if (this.cachedView?.revision === this.currentRevision) return this.cachedView.state;
        let state = this.confirmedState;
        this.pendingCommands.forEach(({ commandId, command }, offset) => {
            const header = {
                version: this.confirmedVersion + 1 + offset,
                commandId,
                userId: this.options.userId,
                entropy: 0
            };
            state = this.spec.apply(state, header, command);
        });
        this.cachedView = { revision: this.currentRevision, state };
        return state;
    }

    // The state the server confirmed.
    get confirmed(): State {
        return this.confirmedState;
    }

    // The version of the confirmed state.
    get version(): number {
        return this.confirmedVersion;
    }

    // The commands of this client that the server has not confirmed, oldest first.
    get pending(): readonly PendingCommand<Command>[] {
        return this.pendingCommands;
    }

    // Changes whenever what `state` shows changes. Status changes do not count: the session reports those.
    get revision(): number {
        return this.currentRevision;
    }

    // How many pending commands the syncs dropped since the start: a sync that does not list a command leaves
    // it unconfirmed and gone, it is not sent again.
    get droppedCount(): number {
        return this.dropped;
    }

    // Called after `revision` changed; returns the function that removes the listener.
    onChange(listener: () => void): () => void {
        return this.changes.on(listener);
    }

    // Called for each decoded command accepted from a live streamCommands frame, never for sync history.
    onCommands(listener: (header: CommandHeader, command: Command) => void): () => void {
        this.commandListeners.add(listener);
        return () => this.commandListeners.delete(listener);
    }

    // Takes a command of this client: it shows in `state` at once and is pending until the log holds it.
    submit(command: Command): SubmitResult {
        if (this.currentStatus !== 'live') return { ok: false, reason: 'notLive' };
        const commandId = this.newCommandId();
        if (!this.options.transport.sendCommand(commandId, toBase64(this.spec.encodeCommand(command)))) {
            return { ok: false, reason: 'notSent' };
        }
        this.pendingCommands.push({ commandId, command });
        this.changed();
        this.changes.emit();
        return { ok: true, commandId };
    }

    // The connection was accepted, the session subscribes: wait for the sync, the state stays shown.
    connected(): void {
        this.currentStatus = 'waiting';
        this.denied = false;
    }

    // About to subscribe again after the stream was unavailable.
    resync(): void {
        this.currentStatus = 'waiting';
        this.denied = false;
    }

    // False when subscribing again cannot help: the server refused the stream as unauthorized.
    retryable(): boolean {
        return !this.denied;
    }

    // Reacts to a frame of the server. Frames that are not understood are ignored.
    handle(frame: unknown): void {
        const before = this.currentRevision;
        this.dispatch(frame);
        if (this.currentRevision !== before) this.changes.emit();
    }

    private dispatch(frame: unknown): void {
        if (!isRecord(frame)) return;
        switch (frame.type) {
            case 'streamSync': {
                const commands = wireCommands(frame.commands);
                const snapshot = frame.snapshot == null ? null : wireSnapshot(frame.snapshot);
                if (commands && snapshot !== undefined) this.onSync(snapshot, commands);
                break;
            }
            case 'streamCommands': {
                const commands = wireCommands(frame.commands);
                if (commands) this.applyCommands(commands);
                break;
            }
            case 'streamCheckpoint':
                if (typeof frame.version === 'number') this.onCheckpoint(frame.version, parseHash(frame.stateHash));
                break;
            case 'streamReset':
                this.currentStatus = 'waiting';
                break;
            case 'streamDesynced':
                this.currentStatus = 'desynced';
                break;
            case 'streamSubscribeFailed':
                this.currentStatus = 'desynced';
                this.denied = frame.reason === 'unauthorized';
                break;
            case 'streamNack':
                if (typeof frame.commandId === 'string' && typeof frame.reason === 'string') {
                    this.onNack(frame.commandId, frame.reason);
                }
                break;
        }
    }

    private changed(): void {
        this.currentRevision = (this.currentRevision + 1) >>> 0;
    }

    // The server's state cannot be followed: ask for a new one.
    private resubscribe(): void {
        this.currentStatus = 'waiting';
        void this.options.transport.subscribe();
    }

    private onSync(snapshot: WireSnapshot | null, commands: WireCommand[]): void {
        let state = this.spec.initial();
        let version = 0;
        if (snapshot) {
            const restored = this.restore(snapshot);
            if (!restored) {
                this.currentStatus = 'desynced';
                return;
            }
            ({ state, version } = restored);
        }
        const hashes: [number, bigint][] = [[version, this.hashOf(state)]];
        for (const wire of commands) {
            const applied = this.applyWire(state, version, hashes, wire);
            if (!applied) {
                this.currentStatus = 'desynced';
                return;
            }
            ({ state, version } = applied);
        }

        this.confirmedState = state;
        this.confirmedVersion = version;
        this.hashes = hashes;
        const listed = new Set(commands.map((wire) => wire.commandId));
        const stillPending = this.pendingCommands.filter((pending) => !listed.has(pending.commandId));
        // The client cannot tell which of its pending commands the server took before the snapshot, so none is
        // sent again: what the sync shows is the truth, and the rest is lost.
        this.dropped += stillPending.length;
        this.pendingCommands = [];
        this.currentStatus = 'live';
        this.denied = false;
        this.changed();
    }

    private applyCommands(commands: WireCommand[]): void {
        if (this.currentStatus !== 'live') return;
        let changed = false;
        const appliedCommands: { wire: WireCommand; command: Command; accepted: boolean }[] = [];
        for (const wire of commands) {
            if (wire.version <= this.confirmedVersion) continue;
            const applied = this.applyWire(this.confirmedState, this.confirmedVersion, this.hashes, wire);
            if (!applied) {
                this.resubscribe();
                return;
            }
            const previousState = this.confirmedState;
            this.confirmedState = applied.state;
            this.confirmedVersion = applied.version;
            this.pendingCommands = this.pendingCommands.filter((pending) => pending.commandId !== wire.commandId);
            if (applied.command !== undefined) {
                appliedCommands.push({ wire, command: applied.command, accepted: applied.state !== previousState });
            }
            changed = true;
        }
        if (changed) this.changed();
        for (const { wire, command, accepted } of appliedCommands) {
            if (!accepted) continue;
            const header = {
                version: wire.version,
                commandId: wire.commandId,
                userId: wire.userId,
                entropy: wire.entropy
            };
            for (const listener of [...this.commandListeners]) listener(header, command);
        }
    }

    private onCheckpoint(version: number, theirs: bigint | null): void {
        if (this.currentStatus !== 'live' || theirs === null) return;
        const ours = this.hashes.find(([known]) => known === version)?.[1];
        if (ours !== undefined && ours !== theirs) {
            console.warn(`Stream state differs from the server at version ${version}, resyncing`);
            this.changed();
            this.currentStatus = 'desynced';
            this.options.onDiverged?.(version);
        }
    }

    private onNack(commandId: string, reason: string): void {
        const before = this.pendingCommands.length;
        this.pendingCommands = this.pendingCommands.filter((pending) => pending.commandId !== commandId);
        if (this.pendingCommands.length !== before) this.changed();
        // The server lost the subscription: the next sync brings the state back. One request is enough, the
        // nacks of the other pending commands arrive while the client already waits for it.
        if (reason === 'notSubscribed' && this.currentStatus !== 'waiting') this.resubscribe();
    }

    // The state a snapshot describes, if the snapshot is sound and its state matches its hash.
    private restore(snapshot: WireSnapshot): { state: State; version: number } | null {
        try {
            const state = this.spec.decodeState(fromBase64(snapshot.data));
            const expected = parseHash(snapshot.stateHash);
            if (expected === null || this.hashOf(state) !== expected) return null;
            return { state, version: snapshot.version };
        } catch {
            return null;
        }
    }

    // Applies a command of the log; null if it cannot be applied. Records the hash of the new version.
    private applyWire(
        state: State,
        version: number,
        hashes: [number, bigint][],
        wire: WireCommand
    ): { state: State; version: number; command?: Command } | null {
        if (wire.version !== version + 1) return wire.version <= version ? { state, version } : null;
        let command: Command;
        try {
            const bytes = fromBase64(wire.command);
            command = this.spec.decodeCommand(bytes);
            // Only the canonical encoding counts: the bytes the server stores and hashes are the ones written back.
            if (!sameBytes(this.spec.encodeCommand(command), bytes)) return null;
        } catch {
            return null;
        }
        const next = this.spec.apply(
            state,
            { version: wire.version, commandId: wire.commandId, userId: wire.userId, entropy: wire.entropy },
            command
        );
        hashes.push([wire.version, this.hashOf(next)]);
        if (hashes.length > HASH_HISTORY) hashes.shift();
        return { state: next, version: wire.version, command };
    }

    private hashOf(state: State): bigint {
        const hasher = new StableHasher();
        this.spec.hashState(state, hasher);
        return hasher.finish();
    }
}

function isRecord(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null;
}

function wireCommands(value: unknown): WireCommand[] | null {
    if (!Array.isArray(value)) return null;
    const commands: WireCommand[] = [];
    for (const item of value as unknown[]) {
        if (
            !isRecord(item) ||
            typeof item.version !== 'number' ||
            !Number.isInteger(item.version) ||
            typeof item.commandId !== 'string' ||
            typeof item.userId !== 'string' ||
            typeof item.command !== 'string'
        ) {
            return null;
        }
        const entropy = item.entropy === undefined ? 0 : item.entropy;
        if (typeof entropy !== 'number' || !Number.isInteger(entropy) || entropy < 0 || entropy > 0xffff_ffff)
            return null;
        commands.push({
            version: item.version,
            commandId: item.commandId,
            userId: item.userId,
            entropy,
            command: item.command
        });
    }
    return commands;
}

// `undefined` when the value is not a snapshot.
function wireSnapshot(value: unknown): WireSnapshot | undefined {
    if (
        !isRecord(value) ||
        typeof value.version !== 'number' ||
        !Number.isInteger(value.version) ||
        typeof value.stateHash !== 'string' ||
        typeof value.data !== 'string'
    ) {
        return undefined;
    }
    return { version: value.version, stateHash: value.stateHash, data: value.data };
}

function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
    return a.length === b.length && a.every((byte, i) => byte === b[i]);
}

function toBase64(bytes: Uint8Array): string {
    let binary = '';
    for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
    return btoa(binary);
}

function fromBase64(text: string): Uint8Array {
    const binary = atob(text);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
    return bytes;
}

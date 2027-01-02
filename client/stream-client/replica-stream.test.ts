import { beforeEach, describe, expect, it, vi } from 'vitest';
import { type CommandHeader, type ReplayState, ReplicaStream, type ReplicaTransport } from './replica-stream';
import { StableHasher } from './stable-hash';

// A tiny replayed state: a list of lines, each command adds one for its author.
type Lines = { readonly lines: readonly string[] };

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder('utf-8', { fatal: true });

const spec: ReplayState<Lines, string> = {
    initial: () => ({ lines: [] }),
    apply: (state, header: CommandHeader, command) => {
        if (command === 'noop' || command === 'reject') return state;
        if (command.startsWith('add:')) return { lines: [...state.lines, `${header.userId}:${command.slice(4)}`] };
        const replace = /^replace:(\d+):(.*)$/.exec(command);
        if (replace) {
            const lines = [...state.lines];
            lines[Number(replace[1])] = `${header.userId}:${replace[2]}`;
            return { lines };
        }
        const remove = /^remove:(\d+)$/.exec(command);
        if (remove) return { lines: state.lines.filter((_, index) => index !== Number(remove[1])) };
        return { lines: [...state.lines, `${header.userId}:${command}`] };
    },
    hashState: (state, hasher) => {
        hasher.writeU64(state.lines.length);
        for (const line of state.lines) hasher.writeStr(line);
    },
    decodeState: (bytes) => JSON.parse(textDecoder.decode(bytes)) as Lines,
    encodeCommand: (command) => textEncoder.encode(command),
    decodeCommand: (bytes) => textDecoder.decode(bytes)
};

const ME = 'user-me';
const OTHER = 'user-other';

function b64(bytes: Uint8Array): string {
    return btoa(String.fromCharCode(...bytes));
}

function hex(hash: bigint): string {
    return hash.toString(16).padStart(16, '0');
}

function hashOf(state: Lines): bigint {
    const hasher = new StableHasher();
    spec.hashState(state, hasher);
    return hasher.finish();
}

type Entry = { version: number; commandId: string; userId: string; command: string };

// The server side: a real replay of the log that makes genuine frames.
class Server {
    state: Lines = spec.initial();
    entries: Entry[] = [];

    append(commandId: string, userId: string, command: string): void {
        const version = this.entries.length + 1;
        this.state = spec.apply(this.state, { version, commandId, userId, entropy: 0 }, command);
        this.entries.push({ version, commandId, userId, command: b64(spec.encodeCommand(command)) });
    }

    snapshot(): unknown {
        return {
            version: this.entries.length,
            chainHash: '0000000000000000',
            stateHash: hex(hashOf(this.state)),
            data: b64(textEncoder.encode(JSON.stringify(this.state)))
        };
    }

    sync(snapshot: unknown = null, from = 0): unknown {
        return { type: 'streamSync', streamId: 's', snapshot, commands: this.entries.slice(from) };
    }

    commands(from: number): unknown {
        return { type: 'streamCommands', streamId: 's', commands: this.entries.slice(from) };
    }

    checkpoint(version = this.entries.length): unknown {
        const state = this.entries
            .slice(0, version)
            .reduce(
                (lines, entry) =>
                    spec.apply(
                        lines,
                        { ...entry, entropy: 0 },
                        spec.decodeCommand(Uint8Array.from(atob(entry.command), (c) => c.charCodeAt(0)))
                    ),
                spec.initial()
            );
        return { type: 'streamCheckpoint', streamId: 's', version, stateHash: hex(hashOf(state)) };
    }
}

describe('ReplicaStream', () => {
    let transport: {
        subscribe: ReturnType<typeof vi.fn>;
        sendCommand: ReturnType<typeof vi.fn>;
    };
    let diverged: number[];
    let ids: number;

    function replica(): ReplicaStream<Lines, string> {
        return new ReplicaStream(spec, {
            userId: ME,
            transport: transport as unknown as ReplicaTransport,
            onDiverged: (version) => diverged.push(version),
            newCommandId: () => `cmd-${++ids}`
        });
    }

    function live(server: Server): ReplicaStream<Lines, string> {
        const stream = replica();
        stream.handle(server.sync());
        return stream;
    }

    beforeEach(() => {
        ids = 0;
        diverged = [];
        transport = {
            subscribe: vi.fn(() => Promise.resolve()),
            sendCommand: vi.fn(() => true)
        };
    });

    it('waits until the first sync, then follows the server', () => {
        const server = new Server();
        server.append('a', OTHER, 'hello');
        const stream = replica();
        expect(stream.status()).toBe('waiting');
        expect(stream.state.lines).toEqual([]);

        stream.handle(server.sync());
        expect(stream.status()).toBe('live');
        expect(stream.state.lines).toEqual([`${OTHER}:hello`]);
        expect(stream.version).toBe(1);

        server.append('b', OTHER, 'again');
        stream.handle(server.commands(1));
        expect(stream.state.lines).toEqual([`${OTHER}:hello`, `${OTHER}:again`]);
        expect(stream.version).toBe(2);
    });

    it('rebuilds the state from a snapshot and the tail after it', () => {
        const server = new Server();
        server.append('a', OTHER, 'one');
        server.append('b', OTHER, 'two');
        const snapshot = server.snapshot();
        server.append('c', OTHER, 'three');

        const stream = replica();
        stream.handle(server.sync(snapshot, 2));
        expect(stream.status()).toBe('live');
        expect(stream.state.lines).toEqual([`${OTHER}:one`, `${OTHER}:two`, `${OTHER}:three`]);
        expect(stream.version).toBe(3);
    });

    it('stays desynced when a snapshot does not match its hash', () => {
        const server = new Server();
        server.append('a', OTHER, 'one');
        const snapshot = { ...(server.snapshot() as object), stateHash: hex(1n) };

        const stream = replica();
        stream.handle(server.sync(snapshot));
        expect(stream.status()).toBe('desynced');
        expect(stream.version).toBe(0);
    });

    it('stays desynced when a command of a sync cannot be decoded or is not canonical', () => {
        const server = new Server();
        server.append('a', OTHER, 'one');
        server.entries[0].command = btoa('\xff\xfe');

        const stream = replica();
        stream.handle(server.sync());
        expect(stream.status()).toBe('desynced');
    });

    it('moves the revision with every sync and every confirmed command, not with a status change', () => {
        const server = new Server();
        const stream = live(server);
        const first = stream.revision;
        stream.handle({ type: 'streamReset', streamId: 's' });
        expect(stream.revision).toBe(first);

        stream.handle(server.sync());
        expect(stream.revision).not.toBe(first);
    });

    it('emits each accepted live command with its header and decoded command', () => {
        const server = new Server();
        const stream = live(server);
        const received: { header: CommandHeader; command: string }[] = [];
        const unsubscribe = stream.onCommands((header, command) => received.push({ header, command }));

        server.append('add-id', OTHER, 'add:first');
        server.append('replace-id', ME, 'replace:0:updated');
        server.append('remove-id', OTHER, 'remove:0');
        stream.handle(server.commands(0));

        expect(received).toEqual([
            { header: { version: 1, commandId: 'add-id', userId: OTHER }, command: 'add:first' },
            { header: { version: 2, commandId: 'replace-id', userId: ME }, command: 'replace:0:updated' },
            { header: { version: 3, commandId: 'remove-id', userId: OTHER }, command: 'remove:0' }
        ]);
        unsubscribe();
        server.append('last-id', OTHER, 'add:last');
        stream.handle(server.commands(3));
        expect(received).toHaveLength(3);
    });

    it('does not emit commands included in sync history', () => {
        const server = new Server();
        server.append('historic-id', OTHER, 'add:historic');
        const stream = replica();
        const received = vi.fn();
        stream.onCommands(received);

        stream.handle(server.sync());

        expect(received).not.toHaveBeenCalled();
    });

    it('does not emit malformed, rejected, or gapped live commands', () => {
        const server = new Server();
        const stream = live(server);
        const received = vi.fn();
        stream.onCommands(received);

        server.append('bad-id', OTHER, 'reject');
        stream.handle(server.commands(0));
        expect(received).not.toHaveBeenCalled();

        stream.handle({
            type: 'streamCommands',
            streamId: 's',
            commands: [{ version: 3, commandId: 'gap-id', userId: OTHER, command: b64(textEncoder.encode('add:gap')) }]
        });
        expect(received).not.toHaveBeenCalled();
        expect(transport.subscribe).toHaveBeenCalledOnce();

        const fresh = live(new Server());
        const freshReceived = vi.fn();
        fresh.onCommands(freshReceived);
        fresh.handle({
            type: 'streamCommands',
            streamId: 's',
            commands: [{ version: 1, commandId: 'bad-base64', userId: OTHER, command: '***' }]
        });
        expect(freshReceived).not.toHaveBeenCalled();
    });

    it('shows a submitted command at once and keeps it pending until the log holds it', () => {
        const server = new Server();
        const stream = live(server);
        const changed = vi.fn();
        stream.onChange(changed);

        const result = stream.submit('mine');
        expect(result).toEqual({ ok: true, commandId: 'cmd-1' });
        expect(transport.sendCommand).toHaveBeenCalledWith('cmd-1', b64(textEncoder.encode('mine')));
        expect(stream.state.lines).toEqual([`${ME}:mine`]);
        expect(stream.confirmed.lines).toEqual([]);
        expect(stream.pending).toEqual([{ commandId: 'cmd-1', command: 'mine' }]);
        expect(changed).toHaveBeenCalledTimes(1);

        server.append('cmd-1', ME, 'mine');
        stream.handle(server.commands(0));
        expect(stream.pending).toEqual([]);
        expect(stream.state.lines).toEqual([`${ME}:mine`]);
        expect(stream.confirmed.lines).toEqual([`${ME}:mine`]);
        expect(changed).toHaveBeenCalledTimes(2);
    });

    it('gives the same state object until something changes', () => {
        const stream = live(new Server());
        stream.submit('mine');
        expect(stream.state).toBe(stream.state);
    });

    it('puts a foreign command before the pending ones', () => {
        const server = new Server();
        const stream = live(server);
        stream.submit('mine');
        server.append('x', OTHER, 'theirs');
        stream.handle(server.commands(0));
        expect(stream.state.lines).toEqual([`${OTHER}:theirs`, `${ME}:mine`]);
    });

    it('refuses a command while it is not live, or when the connection cannot send it', () => {
        const stream = replica();
        expect(stream.submit('early')).toEqual({ ok: false, reason: 'notLive' });

        stream.handle(new Server().sync());
        transport.sendCommand.mockReturnValueOnce(false);
        expect(stream.submit('lost')).toEqual({ ok: false, reason: 'notSent' });
        expect(stream.pending).toEqual([]);
        expect(stream.state.lines).toEqual([]);
    });

    it('drops the pending command of a nack, and ignores a nack of an unknown one', () => {
        const stream = live(new Server());
        stream.submit('mine');
        const revision = stream.revision;

        stream.handle({ type: 'streamNack', streamId: 's', commandId: 'unknown', reason: 'invalid' });
        expect(stream.pending).toHaveLength(1);
        expect(stream.revision).toBe(revision);

        stream.handle({ type: 'streamNack', streamId: 's', commandId: 'cmd-1', reason: 'invalid' });
        expect(stream.pending).toEqual([]);
        expect(stream.state.lines).toEqual([]);
        expect(transport.subscribe).not.toHaveBeenCalled();
    });

    it('subscribes once for the nacks of a lost subscription, not once for each command', () => {
        const stream = live(new Server());
        stream.submit('one');
        stream.submit('two');

        stream.handle({ type: 'streamNack', streamId: 's', commandId: 'cmd-1', reason: 'notSubscribed' });
        stream.handle({ type: 'streamNack', streamId: 's', commandId: 'cmd-2', reason: 'notSubscribed' });
        expect(transport.subscribe).toHaveBeenCalledOnce();
        expect(stream.status()).toBe('waiting');
    });

    it('drops the pending commands a sync does not list and counts them', () => {
        const server = new Server();
        const stream = live(server);
        stream.submit('kept');
        stream.submit('lost');

        server.append('cmd-1', ME, 'kept');
        stream.handle(server.sync());
        expect(stream.pending).toEqual([]);
        expect(stream.droppedCount).toBe(1);
        expect(stream.state.lines).toEqual([`${ME}:kept`]);
    });

    it('waits for the next sync after a reset and keeps showing the state', () => {
        const server = new Server();
        server.append('a', OTHER, 'one');
        const stream = live(server);

        stream.handle({ type: 'streamReset', streamId: 's' });
        expect(stream.status()).toBe('waiting');
        expect(stream.state.lines).toEqual([`${OTHER}:one`]);
        expect(stream.submit('x')).toEqual({ ok: false, reason: 'notLive' });
    });

    it('is desynced after the server gave up on the stream or refused the subscribe', () => {
        for (const type of ['streamDesynced', 'streamSubscribeFailed']) {
            const stream = live(new Server());
            stream.handle({ type, streamId: 's', reason: 'x' });
            expect(stream.status()).toBe('desynced');
            expect(stream.submit('x')).toEqual({ ok: false, reason: 'notLive' });
        }
    });

    it('is not retryable after an unauthorized subscribe, until it resyncs', () => {
        const stream = live(new Server());
        stream.handle({ type: 'streamSubscribeFailed', streamId: 's', reason: 'rateLimited' });
        expect(stream.retryable()).toBe(true);

        stream.handle({ type: 'streamSubscribeFailed', streamId: 's', reason: 'unauthorized' });
        expect(stream.retryable()).toBe(false);

        stream.resync();
        expect(stream.retryable()).toBe(true);
    });

    it('subscribes again when commands skip a version', () => {
        const server = new Server();
        server.append('a', OTHER, 'one');
        server.append('b', OTHER, 'two');
        const stream = live(new Server());

        stream.handle(server.commands(1));
        expect(transport.subscribe).toHaveBeenCalledOnce();
        expect(stream.status()).toBe('waiting');
    });

    it('ignores commands it already has, and commands while it waits', () => {
        const server = new Server();
        server.append('a', OTHER, 'one');
        const stream = live(server);
        stream.handle(server.commands(0));
        expect(stream.state.lines).toEqual([`${OTHER}:one`]);

        stream.handle({ type: 'streamReset', streamId: 's' });
        server.append('b', OTHER, 'two');
        stream.handle(server.commands(1));
        expect(stream.version).toBe(1);
        expect(transport.subscribe).not.toHaveBeenCalled();
    });

    it('reports the divergence and is desynced when the state hash of a checkpoint differs from its own', () => {
        const server = new Server();
        server.append('a', OTHER, 'one');
        const stream = live(server);

        stream.handle(server.checkpoint());
        expect(diverged).toEqual([]);
        stream.handle({ type: 'streamCheckpoint', streamId: 's', version: 1, stateHash: hex(7n) });
        expect(diverged).toEqual([1]);
        expect(transport.subscribe).not.toHaveBeenCalled();
        expect(stream.status()).toBe('desynced');
    });

    it('does not judge a checkpoint of a version it never had, or a malformed one', () => {
        const stream = live(new Server());
        stream.handle({ type: 'streamCheckpoint', streamId: 's', version: 99, stateHash: hex(7n) });
        stream.handle({ type: 'streamCheckpoint', streamId: 's', version: 0, stateHash: 'nonsense' });
        expect(transport.subscribe).not.toHaveBeenCalled();
        expect(diverged).toEqual([]);
        expect(stream.status()).toBe('live');
    });

    it('ignores frames it does not understand', () => {
        const stream = live(new Server());
        for (const frame of [null, 42, 'text', {}, { type: 'other' }, { type: 'streamSync', commands: 'no' }]) {
            stream.handle(frame);
        }
        expect(stream.status()).toBe('live');
    });

    it('waits for the sync again after the connection was accepted or a resync was asked for', () => {
        const stream = live(new Server());
        stream.connected();
        expect(stream.status()).toBe('waiting');

        stream.handle(new Server().sync());
        stream.resync();
        expect(stream.status()).toBe('waiting');
    });

    it('keeps the hash of a replayed state equal to the one of the server for every version', () => {
        const server = new Server();
        const stream = live(server);
        for (let i = 1; i <= 300; i++) {
            server.append(`c${i}`, OTHER, `line ${i}`);
            stream.handle(server.commands(i - 1));
            if (i % 50 === 0) stream.handle(server.checkpoint());
        }
        expect(stream.version).toBe(300);
        expect(stream.status()).toBe('live');
        expect(transport.subscribe).not.toHaveBeenCalled();
    });
});

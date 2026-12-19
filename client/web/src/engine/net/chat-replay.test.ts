import {
    CHAT_WINDOW,
    ChatCommand,
    type ChatState,
    chatReplay,
    fromBase64,
    toBase64,
    uuidFromBytes
} from '#game-bindings';
import { describe, expect, it } from 'vitest';
import golden from '../../../../../crates/shine-game/tests/replica/fixtures/chat-golden.json';

// The log, the hashes, the snapshot and the command bytes of `chat-golden.json` are checked by the Rust tests
// `golden_replay_hashes` and `golden_command_bytes` (`crates/shine-game/tests/replica/chat.rs`) as well: change one
// side and the other has to follow.

const uuid = (n: number): string => `00000000-0000-0000-0000-${n.toString(16).padStart(12, '0')}`;
const ME = uuid(100);
const OTHER = uuid(200);
const THIRD = uuid(300);

type Entry = { commandId: string; userId: string; command: ChatCommand };
type GoldenCommand = { kind: string; id?: string; text?: string };

const toCommand = ({ kind, id = '', text = '' }: GoldenCommand): ChatCommand =>
    kind === 'add' ? ChatCommand.add(text) : kind === 'remove' ? ChatCommand.remove(id) : ChatCommand.replace(id, text);

const LOG: Entry[] = golden.log.map(({ commandId, userId, command }) => ({
    commandId,
    userId,
    command: toCommand(command)
}));
const STATE_HASHES = golden.log.map(({ stateHash }) => BigInt(stateHash));
const FINAL_SNAPSHOT = golden.finalSnapshot;

// 64-bit FNV-1a as the Rust `StableHasher` writes it, a plain BigInt version of the one in the stream client.
class TestHasher {
    private hash = 0xcbf29ce484222325n;

    finish(): bigint {
        return this.hash;
    }

    write(bytes: ArrayLike<number>): void {
        for (let i = 0; i < bytes.length; i++) {
            this.hash = ((this.hash ^ BigInt(bytes[i])) * 0x100000001b3n) & 0xffffffffffffffffn;
        }
    }

    writeBool(value: boolean): void {
        this.write([value ? 1 : 0]);
    }

    writeU64(value: number | bigint): void {
        let rest = BigInt(value);
        const bytes: number[] = [];
        for (let i = 0; i < 8; i++, rest >>= 8n) bytes.push(Number(rest & 0xffn));
        this.write(bytes);
    }

    writeStr(value: string): void {
        const bytes = new TextEncoder().encode(value);
        this.writeU64(bytes.length);
        this.write(bytes);
    }

    writeUuid(value: ArrayLike<number>): void {
        this.write(value);
    }
}

const stateHash = (state: ChatState): bigint => {
    const hasher = new TestHasher();
    chatReplay.hashState(state, hasher);
    return hasher.finish();
};

const run = (log: Entry[], from: ChatState = chatReplay.initial()): ChatState =>
    log.reduce(
        (state, { commandId, userId, command }) => chatReplay.apply(state, { commandId, userId }, command),
        from
    );

describe('chat commands on the wire', () => {
    const bytesOf = (command: ChatCommand): number[] => Array.from(fromBase64(ChatCommand.encode(command)));

    // KNOWN BUG of the generated `postcard-bindings` (the `postcard-bindgen` crate): its JavaScript writes a string
    // as one byte per UTF-16 unit and reads it back with `String.fromCharCode`, but Rust writes UTF-8. Text with a
    // character above U+007F is therefore corrupted in both directions (and a chat replica sees a command that is
    // not canonical). `it.fails` turns green again, and so reports it, when the generator is fixed: then change
    // these to `it`.
    const KNOWN_BUGS = new Set(['addUtf8']);

    for (const { name, command, bytes } of golden.commandBytes) {
        const check = KNOWN_BUGS.has(name) ? it.fails : it;
        check(`writes ${name} as the Rust implementation does`, () => {
            expect(bytesOf(toCommand(command))).toEqual(bytes);
        });
        check(`reads the bytes of ${name} that the Rust implementation wrote`, () => {
            expect(chatReplay.decodeCommand(Uint8Array.from(bytes))).toEqual(toCommand(command));
        });
    }

    it('refuses an unknown variant and an id that is not a uuid', () => {
        expect(() => ChatCommand.parse(toBase64(Uint8Array.of(9)))).toThrow();
        expect(() => ChatCommand.remove('not-a-uuid')).toThrow('invalid uuid');
    });

    it.fails('refuses a command that ends before its text does', () => {
        expect(() => ChatCommand.parse(toBase64(Uint8Array.of(0, 5, 0x68)))).toThrow();
    });
});

describe('chatReplay', () => {
    it('replays the log to the state hashes of the Rust implementation', () => {
        let state = chatReplay.initial();
        LOG.forEach((entry, index) => {
            state = run([entry], state);
            expect(stateHash(state), `version ${index + 1}`).toBe(STATE_HASHES[index]);
        });
    });

    it('reads the snapshot the Rust implementation wrote', () => {
        const state = chatReplay.decodeState(fromBase64(FINAL_SNAPSHOT));
        expect(state).toEqual(run(LOG));
        expect(stateHash(state)).toBe(STATE_HASHES[4]);
    });

    it('keeps the last messages of the window', () => {
        const entries = Array.from({ length: CHAT_WINDOW + 5 }, (_, i) => ({
            commandId: uuid(i + 1),
            userId: ME,
            command: ChatCommand.add(`m${i + 1}`)
        }));
        const state = run(entries);
        expect(state.messages).toHaveLength(CHAT_WINDOW);
        expect(state.messages[0].text).toBe('m6');
    });

    it('hashes an empty room as the length only', () => {
        const hasher = new TestHasher();
        hasher.writeU64(0);
        expect(stateHash(chatReplay.initial())).toBe(hasher.finish());
    });

    it('round-trips the command codec', () => {
        const command = ChatCommand.replace(uuid(1), 'hello');
        expect(chatReplay.decodeCommand(chatReplay.encodeCommand(command))).toEqual(command);
    });

    it('refuses bytes that are not a command or not a state', () => {
        expect(() => chatReplay.decodeCommand(Uint8Array.of(9))).toThrow();
        expect(() => chatReplay.decodeState(Uint8Array.of(5))).toThrow();
    });
});

describe('chatReplay rules', () => {
    const twoMessages = (): ChatState =>
        run([
            { commandId: uuid(1), userId: ME, command: ChatCommand.add('mine') },
            { commandId: uuid(2), userId: OTHER, command: ChatCommand.add('theirs') }
        ]);

    it('adds a message written by the sender, with the id of the command', () => {
        const state = twoMessages();
        expect(state.messages.map(({ text, edited }) => [text, edited])).toEqual([
            ['mine', false],
            ['theirs', false]
        ]);
        expect(uuidFromBytes(state.messages[1].id)).toBe(uuid(2));
        expect(uuidFromBytes(state.messages[1].userId)).toBe(OTHER);
    });

    it('replaces the text of an own message and marks it edited, leaving the others', () => {
        const state = run(
            [{ commandId: uuid(3), userId: ME, command: ChatCommand.replace(uuid(1), 'fixed') }],
            twoMessages()
        );
        expect(state.messages.map(({ text, edited }) => [text, edited])).toEqual([
            ['fixed', true],
            ['theirs', false]
        ]);
    });

    it('removes an own message', () => {
        const state = run([{ commandId: uuid(3), userId: OTHER, command: ChatCommand.remove(uuid(2)) }], twoMessages());
        expect(state.messages.map(({ text }) => text)).toEqual(['mine']);
    });

    it('ignores a replace or a remove of the message of another user', () => {
        const before = twoMessages();
        for (const command of [ChatCommand.replace(uuid(1), 'hacked'), ChatCommand.remove(uuid(1))]) {
            expect(run([{ commandId: uuid(9), userId: THIRD, command }], before)).toBe(before);
        }
    });

    it('ignores a replace or a remove of a message that does not exist', () => {
        const before = twoMessages();
        for (const command of [ChatCommand.replace(uuid(77), 'x'), ChatCommand.remove(uuid(77))]) {
            expect(run([{ commandId: uuid(9), userId: ME, command }], before)).toBe(before);
        }
    });

    it('never changes the state it was given', () => {
        const before = twoMessages();
        const snapshot = JSON.stringify(before);
        run(
            [
                { commandId: uuid(3), userId: ME, command: ChatCommand.replace(uuid(1), 'fixed') },
                { commandId: uuid(4), userId: OTHER, command: ChatCommand.remove(uuid(2)) },
                { commandId: uuid(5), userId: ME, command: ChatCommand.add('more') }
            ],
            before
        );
        expect(JSON.stringify(before)).toBe(snapshot);
    });

    it('hashes the text, the edited flag, the author and the order', () => {
        const base = stateHash(twoMessages());
        const edited = run(
            [{ commandId: uuid(3), userId: ME, command: ChatCommand.replace(uuid(1), 'mine') }],
            twoMessages()
        );
        expect(stateHash(edited)).not.toBe(base);

        const reordered = run([
            { commandId: uuid(2), userId: OTHER, command: ChatCommand.add('theirs') },
            { commandId: uuid(1), userId: ME, command: ChatCommand.add('mine') }
        ]);
        expect(stateHash(reordered)).not.toBe(base);

        const otherAuthor = run([
            { commandId: uuid(1), userId: THIRD, command: ChatCommand.add('mine') },
            { commandId: uuid(2), userId: OTHER, command: ChatCommand.add('theirs') }
        ]);
        expect(stateHash(otherAuthor)).not.toBe(base);
    });
});

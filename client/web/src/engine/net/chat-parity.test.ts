import { ChatCommand, ChatState, chatReplay, toBase64, uuidFromBytes } from '#game-bindings';
import { StableHasher } from '#stream-client';
import init, { ChatReplay } from '#wasm';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { beforeAll, describe, expect, it } from 'vitest';

// The chat rules exist twice: in Rust (`shine-game::replica::chat`, compiled to wasm here) and in TypeScript
// (`chatReplay` of `client/game-bindings`). The same random logs are replayed by both and every step has to agree:
// what is accepted, the state hash and the bytes of the state. Anything that breaks the contract between the two
// fails here, whichever side changed. A failure prints the seed: `SEED=<n> pnpm test chat-parity` replays it.

beforeAll(async () => {
    const wasmPath = fileURLToPath(new URL('../../../pkg/shine_game_bg.wasm', import.meta.url));
    await init(new WebAssembly.Module(readFileSync(wasmPath)));
});

const uuid = (n: number): string => `00000000-0000-0000-0000-${n.toString(16).padStart(12, '0')}`;

// mulberry32: small and deterministic.
function rng(seed: number): () => number {
    let a = seed >>> 0;
    return () => {
        a = (a + 0x6d2b79f5) >>> 0;
        let t = a;
        t = Math.imul(t ^ (t >>> 15), t | 1);
        t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
}

const MAX_BYTES = 2000;

type Texts = { valid: string[]; invalid: string[] };

// The limit is in UTF-8 bytes, not in characters: the multi-byte texts sit right on both sides of it.
const ASCII: Texts = {
    valid: ['hi', 'hello world', 'a', ' padded ', 'x'.repeat(MAX_BYTES)],
    invalid: ['', ' ', '\n\t ', 'x'.repeat(MAX_BYTES + 1)]
};
const UNICODE: Texts = {
    valid: ['é', 'héllo wörld', '日本語', '😀 party', 'ß'.repeat(MAX_BYTES / 2)],
    invalid: ['ß'.repeat(MAX_BYTES / 2 + 1), '😀'.repeat(MAX_BYTES / 4 + 1)]
};

type Step = { commandId: string; userId: string; command: ChatCommand; valid: boolean };

function randomLog(seed: number, length: number, texts: Texts): Step[] {
    const random = rng(seed);
    const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)];
    const users = [uuid(1001), uuid(1002), uuid(1003)];
    const known: string[] = [];
    const log: Step[] = [];
    for (let i = 0; i < length; i++) {
        const commandId = uuid(i + 1);
        const userId = pick(users);
        const valid = random() < 0.85;
        const text = pick(valid ? texts.valid : texts.invalid);
        // Mostly the id of a known message (own or foreign), sometimes one that does not exist.
        const target = known.length > 0 && random() > 0.15 ? pick(known) : uuid(900000 + i);
        const kind = random();
        let command: ChatCommand;
        if (kind < 0.6) {
            command = ChatCommand.add(text);
            if (valid) known.push(commandId);
        } else if (kind < 0.8) {
            command = ChatCommand.remove(target);
        } else {
            command = ChatCommand.replace(target, text);
        }
        // `remove` carries no text: it is always well formed.
        log.push({ commandId, userId, command, valid: valid || command.tag === 'remove' });
    }
    return log;
}

function hashOf(state: ChatState): string {
    const hasher = new StableHasher();
    chatReplay.hashState(state, hasher);
    return hasher.finish().toString();
}

function replayBoth(seed: number, log: Step[]): void {
    const rust = new ChatReplay();
    let ts = chatReplay.initial();
    log.forEach(({ commandId, userId, command, valid }, index) => {
        const where = `seed ${seed}, step ${index + 1}, ${command.tag}`;
        const bytes = chatReplay.encodeCommand(command);

        let refusal = '';
        try {
            rust.apply(commandId, userId, bytes);
        } catch (error) {
            refusal = error instanceof Error ? error.message : String(error);
        }
        const accepted = refusal === '';
        expect(accepted, `rust acceptance, ${where}: ${refusal}`).toBe(valid);
        if (!accepted) return;

        ts = chatReplay.apply(ts, { commandId, userId }, chatReplay.decodeCommand(bytes));
        expect(hashOf(ts), `state hash, ${where}`).toBe(rust.state_hash());
        expect(ChatState.encode(ts) === toBase64(rust.snapshot()), `state bytes, ${where}`).toBe(true);
    });
    // The state decoded from the Rust bytes is the state of the TS replay.
    const decoded = chatReplay.decodeState(rust.snapshot());
    expect(decoded.messages.map((m) => [uuidFromBytes(m.id), m.text, m.edited])).toEqual(
        ts.messages.map((m) => [uuidFromBytes(m.id), m.text, m.edited])
    );
}

const SEEDS = process.env.SEED ? [Number(process.env.SEED)] : Array.from({ length: 40 }, (_, i) => i + 1);

describe('the chat rules of Rust (wasm) and TypeScript', { timeout: 60_000 }, () => {
    it.each(SEEDS)('agree on a random log (seed %i)', (seed) => {
        replayBoth(seed, randomLog(seed, 300, ASCII));
    });

    // Known bug: the generated TS serializer writes the length of a string in UTF-16 units, not in UTF-8 bytes
    // (`é` is encoded with length 1), so Rust cannot decode what TS sends for any non-ASCII text. `it.fails` turns
    // red when it is fixed: then make this a plain `it` and fold UNICODE into the random logs above.
    it.fails('agree on non-ASCII text (known bug of the TS string serializer)', () => {
        replayBoth(1, randomLog(1, 300, UNICODE));
    });

    it('agree on the window: more messages than the room keeps', () => {
        const log: Step[] = Array.from({ length: 450 }, (_, i) => ({
            commandId: uuid(i + 1),
            userId: uuid(1001),
            command: ChatCommand.add(`m${i}`),
            valid: true
        }));
        replayBoth(0, log);
    });

    it('both refuse bytes that are not the canonical encoding of a command', () => {
        const rust = new ChatReplay();
        const good = chatReplay.encodeCommand(ChatCommand.add('hi'));
        const trailing = Uint8Array.from([...good, 0]);
        expect(() => rust.apply(uuid(1), uuid(1001), trailing)).toThrow();
        expect(() => rust.apply(uuid(1), uuid(1001), Uint8Array.from([9]))).toThrow();
        expect(() => rust.apply(uuid(1), uuid(1001), new Uint8Array())).toThrow();
        // Nothing of the refused commands reached the log.
        expect(rust.version()).toBe(0);
    });
});

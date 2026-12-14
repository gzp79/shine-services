import { ChatCommand, type ChatState, chatReplay } from '#game-bindings';
import { type ReplayState, ReplicaStream, type ReplicaTransport } from '#stream-client';
import { describe, expect, it, vi } from 'vitest';
import golden from '../../../../../crates/shine-game/tests/replica/fixtures/chat-golden.json';

// The chat rules and their Rust parity are tested in `chat-replay.test.ts`; this follows the room of
// the shared vectors (`chat-golden.json`, also checked by the Rust tests) with the replica engine of the stream
// client. The TS encoder and decoder agree with each other on its non-ASCII text, which is why this passes although
// they disagree with Rust about it (a known bug, see `chat-replay.test.ts`).
type GoldenCommand = { kind: string; id?: string; text?: string };

const toCommand = ({ kind, id = '', text = '' }: GoldenCommand): ChatCommand =>
    kind === 'add' ? ChatCommand.add(text) : kind === 'remove' ? ChatCommand.remove(id) : ChatCommand.replace(id, text);

const LOG = golden.log.map(({ commandId, userId, command }) => ({ commandId, userId, command: toCommand(command) }));
const STATE_HASHES = golden.log.map(({ stateHash }) => BigInt(stateHash));
const ME = golden.log[0].userId;

describe('a chat room followed by a replica stream', () => {
    const stream = (): {
        stream: ReplicaStream<ChatState, ChatCommand>;
        transport: {
            subscribe: ReturnType<typeof vi.fn>;
            sendCommand: ReturnType<typeof vi.fn>;
        };
    } => {
        const transport = {
            subscribe: vi.fn(() => Promise.resolve()),
            sendCommand: vi.fn(() => true)
        };
        return {
            stream: new ReplicaStream(chatReplay, { userId: ME, transport: transport as ReplicaTransport }),
            transport
        };
    };

    const sync = (): unknown => ({
        type: 'streamSync',
        streamId: 'chat:global',
        snapshot: null,
        commands: LOG.map(({ commandId, userId, command }, index) => ({
            version: index + 1,
            commandId,
            userId,
            command: ChatCommand.encode(command)
        }))
    });

    it('is a replay state of the stream client', () => {
        const spec: ReplayState<ChatState, ChatCommand> = chatReplay;
        expect(spec.initial().messages).toEqual([]);
    });

    it('replays a sync to the messages of the room', () => {
        const { stream: chat } = stream();
        chat.handle(sync());
        expect(chat.status()).toBe('live');
        expect(chat.state.messages.map(({ text, edited }) => [text, edited])).toEqual([['hi', true]]);
    });

    it('shows its own message at once and sends the command', () => {
        const { stream: chat, transport } = stream();
        chat.handle(sync());
        const result = chat.submit(ChatCommand.add('more'));
        expect(result.ok).toBe(true);
        expect(transport.sendCommand).toHaveBeenCalledOnce();
        expect(chat.state.messages.map(({ text }) => text)).toEqual(['hi', 'more']);
        expect(chat.pending).toHaveLength(1);
    });

    it('accepts the checkpoints of the Rust implementation for every version', () => {
        const { stream: chat, transport } = stream();
        chat.handle(sync());
        STATE_HASHES.forEach((hash, index) => {
            chat.handle({
                type: 'streamCheckpoint',
                streamId: 'chat:global',
                version: index + 1,
                stateHash: hash.toString(16).padStart(16, '0')
            });
        });
        expect(transport.subscribe).not.toHaveBeenCalled();
        expect(chat.status()).toBe('live');
    });

    it('is desynced when a checkpoint hash differs from the replayed state', () => {
        const { stream: chat, transport } = stream();
        chat.handle(sync());
        chat.handle({ type: 'streamCheckpoint', streamId: 'chat:global', version: 5, stateHash: '0'.repeat(16) });
        expect(transport.subscribe).not.toHaveBeenCalled();
        expect(chat.status()).toBe('desynced');
    });
});

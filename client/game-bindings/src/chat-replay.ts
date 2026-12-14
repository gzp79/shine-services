import type { ChatCommand, ChatMessage, ChatState } from '../generated/postcard-bindings';
import { deserialize, serialize } from '../generated/postcard-bindings';
import { CHAT_WINDOW } from '../generated/snapshots';
import { uuidToBytes } from './codec';

// What the replay needs from the hasher of `client/stream-client` (`StableHasher`); declared here so that this
// folder needs nothing from it.
type Hasher = {
    writeBool(value: boolean): void;
    writeU64(value: number | bigint): void;
    writeStr(value: string): void;
    writeUuid(value: ArrayLike<number>): void;
};

type Header = { readonly commandId: string; readonly userId: string };

const sameId = (a: ArrayLike<number>, b: ArrayLike<number>): boolean =>
    a.length === b.length && Array.from(a).every((byte, i) => byte === b[i]);

function findOwn(messages: readonly ChatMessage[], id: ArrayLike<number>, userId: ArrayLike<number>): number {
    // An unknown id and a message of another user are both ignored by the callers.
    return messages.findIndex((message) => sameId(message.id, id) && sameId(message.userId, userId));
}

// The chat room replayed in TypeScript: `ChatState::apply` and its `StableHash` of `shine-game::replica`
// (`chat.rs`). Pass it to `ReplicaStream`. The hashes of `client/web/src/engine/net/chat-replay.test.ts` come
// from the Rust test `golden_replay_hashes`: change one side and the other has to follow.
export const chatReplay = {
    initial: (): ChatState => ({ messages: [] }),

    apply(state: ChatState, header: Header, command: ChatCommand): ChatState {
        switch (command.tag) {
            case 'add': {
                const message: ChatMessage = {
                    id: uuidToBytes(header.commandId),
                    userId: uuidToBytes(header.userId),
                    text: command.value.text,
                    edited: false
                };
                return { messages: [...state.messages, message].slice(-CHAT_WINDOW) };
            }
            case 'remove': {
                const index = findOwn(state.messages, command.value.id, uuidToBytes(header.userId));
                return index < 0 ? state : { messages: state.messages.filter((_, i) => i !== index) };
            }
            case 'replace': {
                const index = findOwn(state.messages, command.value.id, uuidToBytes(header.userId));
                if (index < 0) return state;
                const messages = state.messages.map((message, i) =>
                    i === index ? { ...message, text: command.value.text, edited: true } : message
                );
                return { messages };
            }
        }
    },

    hashState(state: ChatState, hasher: Hasher): void {
        hasher.writeU64(state.messages.length);
        for (const message of state.messages) {
            hasher.writeUuid(message.id);
            hasher.writeUuid(message.userId);
            hasher.writeStr(message.text);
            hasher.writeBool(message.edited);
        }
    },

    decodeState: (bytes: Uint8Array): ChatState => deserialize('ChatState', bytes).value,
    encodeCommand: (command: ChatCommand): Uint8Array => serialize('ChatCommand', command),
    decodeCommand: (bytes: Uint8Array): ChatCommand => deserialize('ChatCommand', bytes).value
};

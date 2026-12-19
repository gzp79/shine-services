# Stream client

The client side of the builder's command streams (chat, pixel map, ...): subscribing to a stream, following the
connection, reconnecting, and keeping a stream usable. Plain TypeScript with no DOM framework, three.js or wasm, so the
game bundle and a web host can both use it. Nothing is shared at runtime: each consumer compiles its own copy (see
[Using it from another repo](#using-it-from-another-repo)).

Wire protocol and server behavior: `docs/services/builder/command-stream.md` and `docs/services/builder/hub.md`.

## Who does what

| Role                | You are                                                                         | You provide                          | You get                                                           |
| ------------------- | ------------------------------------------------------------------------------- | ------------------------------------ | ----------------------------------------------------------------- |
| **Host**            | the page or app that owns the connection (the website, the standalone dev page) | the URL, reactivity (optional)       | `StreamConnection`: socket, reconnect, takeover, `status`         |
| **Stream consumer** | a scene or panel that shows one stream (chat, pixel map)                        | the stream's own state (the replica) | `StreamSession` for connection state, resubscribe and edit gating |

A consumer only knows the `StreamHub` interface, so it works with any host. A host only creates a `StreamConnection`.

`StreamHub.reconnect()` (also `StreamSession.reconnect()`) drops the connection and connects again through the normal backoff, so every stream syncs afresh.

## Consumer: use one stream

Take a `StreamHub` (the host hands it to you), and wrap your stream's state in a `StreamReplica`:

```ts
import { type StreamHub, type StreamReplica, StreamSession } from '#stream-client';

class ChatReplica implements StreamReplica {
    status() {
        return 'waiting' as const;
    } // 'waiting' | 'live' | 'desynced'
    handle(frame: unknown) {
        /* apply the server frame to your state */
    }
    connected() {
        /* the connection was accepted; a new sync is coming */
    }
    resync() {
        /* about to subscribe again after the stream was unavailable */
    }
}

const session = new StreamSession(hub, {
    streamId: 'chat:global',
    createReplica: (userId, session) => new ChatReplica(userId, session),
    onWarning: (reason) => console.warn(reason),
    onDisconnected: (info) => {} // optional
});

await session.subscribe(); // call once; it resolves when the request is sent
session.sendCommand(commandId, base64Command); // false if it cannot go out now
session.end(); // leave the stream
```

What the session does for you:

- Tracks the connection (`session.status.connection`: `connecting`, `syncing`, `live`, `reconnecting`, `replaced`, `closed`).
- Subscribes again on every reconnect, and after 5 s while your replica reports `desynced` (`retryDelayMs`). A replica that
  detects a divergence (checkpoint mismatch) becomes `desynced`, so only its own stream resyncs.
- Reconnects when the replica is still `waiting` `waitLiveTimeoutMs` (10 s) after subscribing: a lost subscribe or reply
  leaves no trace, so the connection is renewed rather than asked again.
- Tells whether the stream can be edited now: `session.canEdit` (connected, live and the replica is `live`). Check it
  before applying a local edit.
- Gives a user-facing text: `session.statusText` (or `streamStatusText(connection, stream, retryInMs)`).
- A final close (replaced by another tab, session ended) ends the stream; `connection` becomes `replaced` or `closed`.

What you implement: `status()` and `handle(frame)` (and optionally `connected()`, `resync()`). The frames of a stream
are `streamSync`, `streamCommands`, `streamCheckpoint`, `streamReset`, `streamDesynced`, `streamNack` and
`streamSubscribeFailed`; encode and decode commands with the game bindings (`client/game-bindings`).

The session is not reactive itself: it has `status` (a snapshot) and `onChange`, see [Reactive UIs](#reactive-uis).

## Replay a stream: `ReplicaStream`

For a stream whose state is a replayed command log (chat, pixel map), `ReplicaStream` is the ready-made `StreamReplica`:
it applies `streamSync`, `streamCommands`, `streamCheckpoint`, `streamNack` and the rest like the Rust `ClientStream`
(`crates/shine-game/src/replica`), keeps your own commands pending until the log holds them, and subscribes again when
a checkpoint hash differs from its own. You give it the rules of the state, a `ReplayState`:

```ts
import { type ReplayState, ReplicaStream, StreamSession } from '#stream-client';

const chatReplay: ReplayState<ChatState, ChatCommand> = {
    initial: () => ({ messages: [] }),
    apply: (state, header, command) => /* the new state; unknown or foreign targets return `state` */,
    hashState: (state, hasher) => /* the Rust `StableHash` of the state, byte for byte */,
    decodeState: (bytes) => /* postcard bytes of a snapshot */,
    encodeCommand: (command) => /* canonical postcard bytes */,
    decodeCommand: (bytes) => /* throws when they are not a command */
};

let chat: ReplicaStream<ChatState, ChatCommand>;
const session = new StreamSession(hub, {
    streamId: 'chat:global',
    createReplica: (userId, session) => (chat = new ReplicaStream(chatReplay, { userId, transport: session }))
});

chat.state; // the confirmed messages with your pending ones on top; the same object until it changes
chat.submit(command); // { ok: true, commandId } | { ok: false, reason: 'notLive' | 'notSent' }
chat.onChange(() => {}); // after `revision` changed (a UI reads `state` again)
```

- Any state and command works: the engine never looks inside them, it only needs the `ReplayState` above. The
  commands travel as opaque postcard bytes.
- `hashState` must match the Rust hash exactly, or every checkpoint of the server looks like a divergence and the stream
  keeps resyncing. Pin it with numbers taken from a Rust test (see `chatReplay` in `client/game-bindings` and the Rust
  test `golden_replay_hashes`).
- The client keeps no chain hash: the wire carries none, so it could not be compared.
- A sync drops the pending commands it does not list (`droppedCount`); they are not sent again.

## Host: connect

The host creates one `StreamConnection` and gives it to the consumers as their `StreamHub`:

```ts
import { StreamConnection } from '#stream-client';

const hub = new StreamConnection('wss://builder.example/connect');
hub.connect();
// ... hub.dispose() when the host goes away; it ends every subscription.
```

It owns everything around the socket:

- Reconnects with a backoff (1 s doubling up to 15 s; 1008 and 1013 wait the longest) and counts a connection as
  healthy only once the server accepted it.
- Does not reconnect while the page is in the background; it does when the page comes back.
- A connection replaced by another tab (4001) is taken back when the user returns to the page: after the page stayed
  visible for 500 ms (so flicking through tabs sends nothing) and at least 5 s after the last connect attempt (to stay
  below the server's connect rate limit). Streams subscribe again
  by themselves. The tab that was replaced goes quiet in turn, so two tabs never fight.
- An ended session (4002) is final: `status.state` is `closed`.

Options (both optional, for tests and other environments; plain objects, no types to import):

- `createSocket(url)`: returns anything shaped like a `WebSocket`; `new WebSocket(url)` by default.
- `visibility`: `{ hidden: boolean; subscribe(listener): () => void }`. By default the page's `visibilitychange` and
  window `focus`.

The frame routing, the close-code meaning and the timing rules are internal to the connection: a host cannot use them
without it.

## Reactive UIs

Nothing here depends on a UI framework. Instead the hub and the session hold an immutable snapshot that is replaced when
something changes, and call `onChange` listeners afterwards. Times are absolute (`retryAt`, epoch ms), so a UI counts
down with its own clock.

| Object                           | Snapshot                                             | Notified when                                          |
| -------------------------------- | ---------------------------------------------------- | ------------------------------------------------------ |
| `StreamConnection` (`StreamHub`) | `status`: `{ state, retryAt }`; plus `isConnected`   | the state or `retryAt` changes                         |
| `StreamSession`                  | `status`: `{ connection, stream, canEdit, retryAt }` | the connection, stream, edit gate or `retryAt` changes |

Svelte 5 (`createSubscriber` re-runs whatever read the getter when `onChange` fires; not built or run in this repo):

```ts
import { type SessionStatus, type StreamSession } from '#stream-client';
import { createSubscriber } from 'svelte/reactivity';

export class ReactiveSession {
    #subscribe: () => void;

    constructor(private readonly session: StreamSession) {
        // Runs while something reads the getters; the 1 s tick re-evaluates the countdown.
        this.#subscribe = createSubscriber((update) => {
            const off = session.onChange(update);
            const tick = setInterval(update, 1000);
            return () => {
                off();
                clearInterval(tick);
            };
        });
    }

    get status(): SessionStatus {
        this.#subscribe();
        return this.session.status;
    }

    // Seconds until the next connect attempt (a reconnect or a takeover); null when none is waiting.
    get retryInSeconds(): number | null {
        const { retryAt } = this.status;
        return retryAt === null ? null : Math.max(0, Math.ceil((retryAt - Date.now()) / 1000));
    }
}
```

The same works for the hub (`hub.status`, `hub.isConnected`).

## Reference

The whole public API is `index.ts`; everything else in this folder is internal.

| Export                                                                                                                                        | Use                                                                   |
| --------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------- |
| `StreamConnection`                                                                                                                            | host: the whole connection                                            |
| `StreamSession`, `StreamSessionOptions`, `SessionStatus`                                                                                      | consumer: one stream with state, retry and a snapshot                 |
| `StreamReplica`, `StreamStatus`                                                                                                               | consumer: what you implement to follow a stream                       |
| `ReplicaStream`, `ReplayState`, `StableHasher`, `CommandHeader`, `PendingCommand`, `ReplicaStreamOptions`, `ReplicaTransport`, `SubmitResult` | consumer: a ready-made `StreamReplica` for a replayed command log     |
| `streamStatusText`                                                                                                                            | the text behind `session.statusText`, for a UI with its own countdown |
| `StreamHub`, `HubStatus`, `StreamSubscription`, `StreamListener`                                                                              | the contract between host and consumer                                |
| `ConnectionState`, `DisconnectInfo`                                                                                                           | what a disconnect means (`reconnecting`, `replaced`, `closed`)        |

Close codes: `4001` replaced by a newer connection (taken back when the user returns), `4002` session invalid (final); `1008` and `1013` the server
refused or dropped the connection for load (reconnect after the longest delay); anything else is a network loss.

Tests: `*.test.ts` in this folder, next to the code, so they can reach the internals. `pnpm test` in `client/web` runs them
(`vite.config.ts` includes this folder and points `vitest` at its own `node_modules`).

## Using it from another repo

Keep a committed copy; do not depend on this repo at runtime or build time.

- **The game bundle** (`client/web`) imports it through the `#stream-client` alias (`tsconfig.json`, `vite.config.ts`).
  It only uses the contract and `StreamSession`; the host provides the hub, so the router and reconnect code are not
  in the bundle.
- **The web host** (`shine-web-v2`) runs `pnpm sync:shared`, which regenerates the game bindings here and copies this
  folder (without tests). `pnpm sync:shared:check` fails when the copy is stale.

Rules for changing this folder: relative, extensionless imports only; no DOM framework, three.js, wasm or Node types
(browser globals such as `WebSocket` and `setTimeout` are fine); it must type-check under the strictest config of its
consumers. Because there can be two copies at runtime, never use `instanceof` on a class of this folder across
consumers; compare structurally instead (the session does this for the final-close error).

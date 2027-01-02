# Stream Client

_How a client follows the builder's command streams (chat, pixel map), which parts exist twice (Rust and TypeScript), and how the copies are kept in agreement._

## Problem

The builder keeps shared state (chat room, pixel map) as a command log that every client replays. The game bundle (`client/web`, the experiments) and the website (`shine-web-v2`) both need the connection, reconnect and replay logic, but the website never loads the `shine_game` wasm. So the logic exists in plain TypeScript, shared by copy, and the Rust implementation remains the reference the TypeScript copies must match byte for byte.

## Architecture

The host owns one connection; each consumer follows one stream through it. Stream states are replayed either by the Rust `ClientStream` (inside wasm) or by the TypeScript `ReplicaStream`.

```mermaid
flowchart LR
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef violet fill:#a855f722,stroke:#a855f7
    classDef teal fill:#14b8a622,stroke:#14b8a6

    Server["builder stream hub"]:::violet
    Conn["StreamConnection<br/>(host)"]:::blue
    PixSess["StreamSession<br/>pixel map"]:::blue
    ChatSess["StreamSession<br/>chat"]:::blue
    Wasm["wasm PixelMapStream<br/>= Rust ClientStream"]:::green
    TsRep["ReplicaStream + chatReplay<br/>(TypeScript)"]:::green
    Bind["game-bindings<br/>postcard codecs"]:::teal

    Server <--> Conn
    Conn --> PixSess --> Wasm
    Conn --> ChatSess --> TsRep
    TsRep --> Bind
```

Host and consumers meet only at the `StreamHub` interface, so the same consumer works under the website's connection and under the standalone dev page. API usage (host, consumer, reactive wrappers) is documented in `client/stream-client/README.md`; this doc covers the layout and the sync rules.

### What exists twice

```mermaid
flowchart TD
    classDef violet fill:#a855f722,stroke:#a855f7
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef orange fill:#fb923c22,stroke:#fb923c

    Rust["Rust: replica/chat.rs<br/>ChatState rules + StableHash"]:::violet
    Ts["TS: game-bindings/src/chat-replay.ts<br/>chatReplay"]:::green
    Fix["tests/replica/fixtures/chat-golden.json"]:::orange
    RT["Rust test<br/>golden_replay_hashes<br/>golden_command_bytes"]
    TT["chat-replay.test.ts<br/>chat-stream.test.ts"]
    Par["chat-parity.test.ts<br/>random logs, Rust wasm vs TS"]

    Fix --> RT
    Fix --> TT
    Rust --- RT
    Ts --- TT
    Rust --> Par
    Ts --> Par
```

| Duplicated piece                                                                                                                                                                    | Rust                                        | TypeScript                                          | Kept in sync by                                                                                                                                                        |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------- | --------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Chat rules: `apply`, state hash, snapshot and command bytes                                                                                                                         | `replica/chat.rs`                           | `game-bindings/src/chat-replay.ts`                  | the golden fixture (both sides), plus `chat-parity.test.ts` replaying random logs through the wasm `ChatReplay` and `chatReplay`                                       |
| Replica engine: sync, commands, checkpoints, nacks, pending, resubscribe; `apply_message` tells the host what to do: `ApplyResult::Resubscribe` (send the subscribe frame again) or `Diverged` after a checkpoint mismatch (the stream is `Desynced` and the usual retry resubscribes it; `onDiverged` in TS) | `replica/client_stream.rs` (`ClientStream`) | `stream-client/replica-stream.ts` (`ReplicaStream`) | nothing automatic: each side has its own test list covering the same cases (`tests/replica/client_stream.rs`, `replica-stream.test.ts`). Change one, change the other. |
| Stable hash (FNV-1a over fields)                                                                                                                                                    | `replica/stable_hash.rs`                    | `stream-client/stable-hash.ts`                      | `stable-hash.test.ts` and the golden hashes                                                                                                                            |
| Postcard commands and snapshots                                                                                                                                                     | serde + `postcard`                          | generated `game-bindings/generated/`                | generated from the Rust types by `shine-game-tools ts-bindings` (`pnpm gen:game-bindings`)                                                                             |

The pixel map is not duplicated: the experiment uses the Rust `ClientStream` through the wasm `PixelMapStream`. Chat is in TypeScript because the website renders it without wasm.

Delivered command headers include numeric `entropy` (`u32` in Rust, `number` in TypeScript).
Both clients default a missing field to zero and pass it to replay without using it in the
existing game rules. Pending local commands have zero entropy until the server assigns a seed.

## Key rules

| Concern            | Rule                                                                                                                                                                                                                    |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Source of truth    | Rust (`shine-game::replica`) defines state rules, hashes and wire bytes; the TypeScript copy follows.                                                                                                                   |
| Chat rule change   | Update `chat.rs`, `chat-replay.ts` and `chat-golden.json` together; regenerate the fixture values from Rust and let both test sets pass.                                                                                |
| Bindings           | Never edit `game-bindings/generated/`; regenerate it. A new stream state or command needs the Rust type, the generated bindings, and (if the website follows it) a TS `ReplayState`.                                    |
| Hash mismatch      | A TS `hashState` that differs from Rust makes every server checkpoint look like a divergence, so the stream resyncs forever. The golden and parity tests exist to catch this.                                           |
| Engine change      | A behavior change in `ClientStream` or `ReplicaStream` needs the matching change and test on the other side.                                                                                                            |
| Shared folders     | `client/stream-client` and `client/game-bindings` are plain TS: relative extensionless imports, no DOM framework, three.js, wasm or Node types, and no `instanceof` across consumers (there can be two runtime copies). |
| Bug in shared code | Fix it here with a test here; a consumer's copy is never patched.                                                                                                                                                       |

## How the code is shared

| Consumer                                   | How it gets the code                                                                                                                                                                                                                 |
| ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Game bundle and experiments (`client/web`) | imports `#stream-client` and `#game-bindings` as aliases to the source folders (`tsconfig.json`, `vite.config.ts`); the host provides the `StreamHub`, so the router and reconnect code stay out of the bundle                       |
| Website (`shine-web-v2`)                   | `pnpm sync:shared` copies the two folders into the site (without tests) and regenerates the bindings; `pnpm sync:shared:check` fails on a stale copy. The site builds a `StreamConnection` and hands it to the bundle as `streamHub` |
| Standalone dev page                        | `client/web/src/standalone/` has its own dev `WebSocketStreamHub`; nothing outside `standalone/` imports it                                                                                                                          |

Experiments therefore contain only scene logic; connection, reconnect, takeover and replay live in the shared folders and are never reimplemented per experiment or per host.

## Testing

All the TypeScript tests run with `pnpm test` in `client/web` (vitest includes `client/stream-client` and `client/game-bindings`); the parity test needs the built wasm (`pnpm build:wasm`). The Rust tests are `crates/shine-game/tests/replica/`.

<details data-agent="test">
<summary>Which test guards which duplication</summary>

| #   | Case                                                                                                                       | Kind                           |
| --- | -------------------------------------------------------------------------------------------------------------------------- | ------------------------------ |
| 1   | golden log: hashes, final snapshot, command bytes (`golden_replay_hashes`, `golden_command_bytes` / `chat-replay.test.ts`) | fixture, both sides            |
| 2   | random logs, 40 seeds, Rust wasm vs `chatReplay`: acceptance, state hash, snapshot bytes (`chat-parity.test.ts`)           | parity                         |
| 3   | chat room followed by `ReplicaStream` using the golden log (`chat-stream.test.ts`)                                         | engine with real rules         |
| 4   | `ReplicaStream` frame handling (`replica-stream.test.ts`) vs `ClientStream` (`tests/replica/client_stream.rs`)             | mirrored lists, no cross-check |

A parity failure prints its seed; `SEED=<n> pnpm test chat-parity` replays it.

</details>

<details data-agent="implementation">
<summary>Known bug: non-ASCII text in the generated TS bindings</summary>

The generated `postcard-bindings` writes a string as its UTF-16 length with one byte per UTF-16 unit and reads it with `String.fromCharCode`; Rust writes the UTF-8 byte length and UTF-8. Chat text with a character above U+007F is therefore corrupted in both directions, and a replica sees a non-canonical command. The tests pin this with `it.fails` (`chat-replay.test.ts`, `chat-parity.test.ts`); they turn red when the generator is fixed, and should then become plain `it` with the Unicode texts folded into the random logs. The fix belongs in the generation step (`crates/shine-game/tools/src/commands/ts_bindings/mod.rs`), never in the generated file. Until then, treat accented chat text as unsupported and write no tests that depend on it.

</details>

<details data-agent="implementation">
<summary>Server-side limits the clients rely on</summary>

`HASH_HISTORY` (1024 in `client_stream.rs` and `replica-stream.ts`) must stay above the server's `relay_max_pending` (default 512), or delayed checkpoints for evicted versions are ignored. The wire protocol and server behavior are in [command-stream.md](../services/builder/command-stream.md) and [hub.md](../services/builder/hub.md).

</details>

## File map

| File                                                        | Role                                                                                          |
| ----------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| `client/stream-client/stream-connection.ts`                 | Host: reconnecting socket, backoff by close code, takeover, status snapshot.                  |
| `client/stream-client/stream-session.ts`                    | Consumer: one stream's subscribe, retry of a desynced stream, reconnect when no sync arrives, edit gate, status.                                   |
| `client/stream-client/replica-stream.ts`                    | TypeScript replica engine (counterpart of the Rust `ClientStream`).                           |
| `client/stream-client/stable-hash.ts`                       | TypeScript `StableHasher`.                                                                    |
| `client/stream-client/stream-hub.ts`                        | The `StreamHub` contract between host and consumer.                                           |
| `client/stream-client/README.md`                            | API guide: host, consumer, reactive UIs, using the folder from another repo.                  |
| `client/game-bindings/src/chat-replay.ts`                   | TypeScript chat rules (`chatReplay`).                                                         |
| `client/game-bindings/generated/`                           | Generated postcard serializers and state limits.                                              |
| `crates/shine-game/src/replica/`                            | Rust replay core: `chat.rs`, `pixel_map.rs`, `client_stream.rs`, `stable_hash.rs`, `wire.rs`. |
| `crates/shine-game/src/wasm/replica/`                       | wasm adapters: `PixelMapStream` for the experiment, `ChatReplay` for the parity test.         |
| `crates/shine-game/tools/src/commands/ts_bindings/`         | Generator of `game-bindings/generated/`.                                                      |
| `crates/shine-game/tests/replica/fixtures/chat-golden.json` | Shared chat vectors read by both the Rust and TypeScript tests.                               |
| `client/web/src/engine/net/chat-parity.test.ts`             | Random-log parity between wasm and TypeScript chat rules.                                     |

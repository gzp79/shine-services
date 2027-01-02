# Command Streams

*How a stream orders replayable commands: a registry that admits them, and one worker per loaded stream that delivers them optimistically and corrects them against a Postgres-backed canonical history.*

## Problem

Collaborative state such as chat or a shared pixel map needs one ordered command history, cheap writes, fast subscriber feedback and bounded catch-up for late joiners. Several builder instances may serve the same stream, so none is the authority. Redis takes short-lived command proposals and wakes workers, Postgres owns the canonical order and the snapshots, and every loaded worker serves an optimistic in-memory tail that it corrects when durable history disagrees. Clients reach a stream over their [hub](hub.md) connection, see [Client access](#client-access).

A **snapshot** is replayed state at a version. A **chain hash** covers the ordered command envelopes and lets workers and clients detect incompatible history.

## Architecture

The **registry** is an instance's front door: it admits commands into a stream's Redis inbox and finds or starts the stream's worker. Each loaded stream has one `StreamWorker` with two Tokio tasks. The relay never does Postgres work and the persistence task never owns subscribers. Their request channel holds one entry, so at most one durable operation is in flight while the relay keeps serving subscribers and accepting commands.

```mermaid
flowchart LR
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef teal fill:#14b8a622,stroke:#14b8a6
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef violet fill:#a855f722,stroke:#a855f7
    classDef pink fill:#ec489922,stroke:#ec4899

    Registry["Stream registry<br/>kinds, access, open streams, push"]:::blue
    Gate["Inbox back-pressure"]:::teal
    Inbox[("Redis inbox<br/>proposals, wakes")]:::violet
    Log[("Postgres<br/>log and snapshots")]:::violet
    Subs["Subscribers<br/>via StreamEgress"]:::pink

    subgraph Worker["Loaded StreamWorker"]
        Relay["Relay task<br/>poll, version, deliver"]:::green
        Queue["Request channel<br/>capacity one"]:::teal
        Durable["Persistence task<br/>append, replay, snapshot"]:::green
    end

    Registry -- "push" --> Gate --> Inbox
    Inbox -. "wake" .-> Registry -. "wake, subscribe" .-> Relay
    Inbox -- "page (wake or tick)" --> Relay
    Relay -- "sync, commands, checkpoint" --> Subs
    Relay -- "optimistic tail" --> Queue --> Durable
    Durable <--> Log
    Durable -. "result" .-> Relay
    Durable -- "trim, persisted wake" --> Inbox
```

## Stream registry

The `StreamRegistry` is built with the supported replay kinds (`stream_kinds.rs`) and knows nothing of their state types. Each kind is registered with its `StreamConfig`, which includes the [access](#stream-access) that says which of its streams may be opened. Per open stream the registry holds an inbox back-pressure handle and the stream's worker.

| Call | Made by | Effect |
|---|---|---|
| `open` | Hub, on a subscribe | Checks that the kind is registered and that its access lets the user open the stream (`Unauthorized` otherwise), then marks the stream open for the connection, which may push from then on. |
| `subscribe` | Stream dispatcher, on the `Subscribed` event | Joins the stream's worker, starting one if there is none or it has ended. Ignored if the stream is no longer open for the connection. |
| `push` | Hub, on a command | The write path, below. |
| `close`, `disconnect` | Hub | Removes the open stream (all of them on disconnect) and unsubscribes from the worker. |
| `close_stream` | Hub, on `StreamFailed` | Removes the stream from every connection that has it open, drops its state and returns those connections. |
| `wake` | Inbox listener | Wakes the worker named by an inbox wake; a listener that reconnected may have missed wakes and wakes every worker. |
| `purge` | Stream dispatcher, every 60 s | Forgets streams that nobody has open and whose worker has ended. |
| `shutdown` | Stream dispatcher, on the hub's shutdown | Has every worker persist what is waiting and end, for up to the shutdown timeout. |

The write path ends at one Redis inbox push. A command is its postcard bytes and the registry never encodes it again.

```mermaid
sequenceDiagram
    participant H as Hub
    participant R as Registry
    participant X as Redis inbox
    participant W as Stream worker

    H->>R: push(connection, user, stream, command)
    alt invalid, not open, inbox stayed full, or push failed
        R-->>H: refusal
    else accepted
        R->>R: wait for the inbox back-pressure
        R->>X: append proposal and publish a wake
        X-->>R: wake, from the inbox listener
        R->>W: wake
    end
```

The checks run in this order, each with its refusal reason:

1. The command is the canonical encoding of a well-formed command of the stream's kind, meaning decoding and encoding again gives the same bytes: `invalid`. So the bytes a client sends are the bytes that are stored and hashed. It needs no registry state, so it runs before the state lock is taken.
2. The stream is open for the connection: `notSubscribed`.
3. The inbox back-pressure admits it: `busy`, see [Back-pressure](#back-pressure).
4. The inbox push succeeds: `failed`. The command may or may not have been queued.

## Stream access

Each registered kind has a `StreamAccess`, an async trait that decides which of its streams may be opened, with the implementations `AnyStreamAccess` and `AllowListStreamAccess`. The `access` setting of the kind's `StreamConfig` (`streams.<kind>.access`) selects one. `open` asks it before anything is created for the stream, so a refused stream gets no inbox poller, worker or log row.

| `mode` | Effect |
|---|---|
| `allowList` | Only the listed ids (without the kind prefix) may be opened. An empty list, which is the default, opens nothing. |
| `any` | Every id of the kind may be opened. For tests and local runs. |

```json
"streams": { "chat": { "access": { "mode": "allowList", "ids": ["global"] } } }
```

Allow-list ids are validated when the config loads. The production configuration explicitly allow-lists `chat:global` and `pixel-map:pixel-demo`; other stages can supply their own ids. A refusal is `CommandStreamError::Unauthorized`, which the client sees as `streamSubscribeFailed` with reason `unauthorized`.

## Client access

A stream is named by a `StreamId` whose prefix selects the registered replay kind (`chat`, `pixel-map`). Clients use it over a WebSocket that is also a [hub](hub.md) connection: the hub supplies the authenticated user id and the connection id, neither of which ever comes from a frame, and carries the worker's messages back to the socket. Everything else on this page is independent of the transport.

### Subscribe

`streamSubscribe` carries only `streamId`. The hub **opens** the stream for the connection: the registry checks that the kind is registered and that its [access](#stream-access) lets the user open the stream, and from then on the connection may push. The subscription itself travels as an event through the hub loop, which keeps it ordered with the connection's lifecycle: a subscribe for a connection that is gone, or a stream closed since, is ignored. Unsubscribe and disconnect reach the registry directly.

```mermaid
sequenceDiagram
    participant C as Client
    participant H as Hub
    participant D as Stream dispatcher
    participant R as Registry
    participant W as Stream worker

    C->>H: streamSubscribe(streamId)
    H->>R: open(connection, user, streamId)
    alt unauthorized, unknown kind, or hub stopped
        H-->>C: streamSubscribeFailed
    else accepted
        H->>D: Subscribed event
        D->>R: subscribe(connection, streamId)
        R->>W: start the worker if absent, then subscribe
        W-->>C: streamSync at the start of its next pass
    end
```

### Submit

The hub passes a command to the registry's write path ([Stream registry](#stream-registry)). There is no success acknowledgement: once versioned, the command is returned to the sender in either `streamCommands` or a `streamSync`, depending on whether that subscriber needs a full sync. A refusal answers with `streamNack`; the connection stays open, also after `busy`. A socket that sends too much is not nacked but closed, after one `warning` frame at most. How much a socket may send is in [Hub Load Protection](hub-load-protection.md).

### Client protocol

Frames are JSON text with a camel-case `type`; the `StreamId` carries the kind prefix.

| Direction | Message | Fields and behavior |
|---|---|---|
| to server | `streamSubscribe` | `streamId`; authorizes and synchronizes the stream. |
| to server | `streamUnsubscribe` | `streamId`; removes this connection's subscription. |
| to server | `streamCommand` | `streamId`, `commandId`, `command` (base64, see [Command encoding](#command-encoding)); needs an open stream. |
| to client | `streamSync` | `streamId`, optional snapshot, the commands after it; replaces the client's state. |
| to client | `streamCommands` | `streamId`, contiguous optimistic or canonical commands. |
| to client | `streamCheckpoint` | `streamId`, `version`, `stateHash`; sent after the commands it covers, to compare with the client's own state hash at that version. |
| to client | `streamDesynced` | `streamId`; the worker cannot serve the stream now, subscribe again. |
| to client | `streamNack` | `streamId`, `commandId`, reason `notSubscribed`, `failed` or `busy`. |
| to client | `streamSubscribeFailed` | `streamId`, reason `unauthorized` or `failed`. |
| to client | `streamReset` | Client parser type only; the server never emits it. Current worker resynchronization uses `streamSync`. |

A frame that carries an invalid stream id is ignored without an answer. A command that is invalid (it does not decode, is not valid for the kind, or is over `MAX_COMMAND_BYTES`) is ignored the same way, and counted as `invalid` in `ws_messages_received`. A valid request that is refused for another reason gets the matching `streamNack`. A socket message over twice `MAX_COMMAND_BYTES` ends the socket.

### Refusals

What the server answers when it does not accept a request. The connection stays open after every answer.

| Answer | Reason | Meaning | Client |
|---|---|---|---|
| `streamNack` | `notSubscribed` | The stream is not open on this connection. | Resubscribe; the command is dropped. |
| `streamNack` | `busy` | The stream's inbox stayed full; not queued. | The command is dropped, no retry. |
| `streamNack` | `failed` | Queueing failed (Redis); it may or may not be queued. | The command is dropped. |
| `streamSubscribeFailed` | `unauthorized` | The stream id is not allowed for the user. | Do not retry. |
| `streamSubscribeFailed` | `failed` | The subscribe could not be served. | The stream is desynced; retry later. |

Not answered with a nack:

| Case | Result |
|---|---|
| Invalid stream id, undecodable or malformed command, over `MAX_COMMAND_BYTES` | Ignored, counted as `invalid`; many invalid frames close the socket (`invalid_frames`). |
| Too many frames or subscribes | Close frame (`rate_limited`, `subscribe_rate_limited`), after at most one `warning` frame. See [Hub Load Protection](hub-load-protection.md). |

### Command encoding

A command is its **postcard** encoding: the same bytes on the client, in the Redis inbox and in Postgres. JSON frames carry them as base64. The server accepts only the canonical encoding of a well-formed command of the stream's kind and ignores anything else, so the bytes a client sends are the bytes that are stored and hashed.

Clients build and read commands and snapshots with the generated TypeScript bindings in `client/game-bindings` (`pnpm gen:game-bindings` writes them).

Each delivered command also carries numeric `entropy`, a server-generated `u32` seed assigned by
the relay alongside its version. Postgres stores its bits in an `INTEGER` column with default `0`.
Replay receives the seed in `CommandHeader`; existing game rules do not use it. The chain hash
includes nonzero entropy, while zero preserves legacy hashes.

## Relay loop

The relay task is one loop over four inputs. Everything it owns (optimistic tail, confirmed tail, inbox position, subscriber cursors) is touched only here, so there are no locks. Inputs are served in this order (`biased`), so a result is settled before the next pass looks at the state.

| Input | Handling |
|---|---|
| Subscribe, unsubscribe, stop | Subscribe marks the subscriber as needing a sync and wakes the loop. Unsubscribe removes it. Stop drains and ends the worker. |
| Persistence result | Bookkeeping only, see [Persistence](#persistence), then a wake. |
| Wake, or poll tick | A **pass**: the only place that talks to subscribers and the only place that starts a persistence. The tick (`inbox.recovery_poll_interval`) recovers a lost wake. |
| Grace timer | Ends the worker after `worker_unload_grace` without a subscriber. |

```mermaid
sequenceDiagram
    participant W as Wake or tick
    participant A as Relay task
    participant X as Redis inbox
    participant C as Subscribers
    participant P as Persistence task

    W->>A: wake
    A->>X: poll a page, at most min(inbox.poll_limit, room)
    X-->>A: entries and has-more
    A->>A: version the entries, append to the optimistic tail
    A->>C: deliver syncs, new commands, then the pending checkpoint
    opt no request in flight and the tail is not empty
        A->>P: persist(baseline, optimistic tail)
    end
    opt the page was full and the tail has room
        A->>A: wake itself for the next page
    end
```

The relay keeps one cursor per subscriber: the version it has been sent through, or none when it needs a sync (new, resubscribed, or told versions that no longer hold). Delivery sends a sync to the ones without a cursor and the commands after the cursor to the others; a subscriber that cannot be sent to is dropped. A sync is the latest snapshot plus every command the relay holds after it, optimistic ones included. A sender learns its command was versioned when it appears in a `streamCommands` batch or `streamSync`; there is no separate success acknowledgement. Wakes are coalesced, so a burst becomes bounded batches.

## Persistence

Postgres decides which proposed continuation is canonical. The persistence task keeps a private replica and compares every request with its canonical version and chain hash. Settling a result sends nothing: the relay wakes itself, and the next pass delivers and submits. A `Current` result (the head still matches) changes nothing.

The command-log append checks both `chain_hash` and `command_hash` for every retained overlapping version in SQL, including batches ending behind the head. A hash mismatch or an inbox position already stored at another version returns `LogDiverged` without storing any of the batch or advancing the head. Pruned commands cannot be verified and are never reinserted. Head arbitration and the guarded insert share one transaction.

```mermaid
sequenceDiagram
    participant P as Persistence task
    participant A as Relay task
    participant C as Subscribers

    alt Advanced
        P-->>A: canonical prefix, optional snapshot and checkpoint
        A->>A: accept_canonical, confirm the prefix and re-version the rest
        opt remaining commands moved to other versions
            A->>A: clear the cursor of every subscriber
        end
    else Reloaded
        P-->>A: snapshot, tail, stored inbox position
        A->>A: accept_reload, replace the state and rewind the inbox position
        A->>A: clear every cursor and drop the pending checkpoint
    else Failed
        P-->>A: error
        A-->>C: reports the stream failed through the egress, the worker ends
    end
    A->>A: wake itself
    Note over A,C: the next pass syncs the cleared subscribers, sends the others their commands, then the checkpoint, and submits what piled up
```

## Worker lifecycle

```mermaid
stateDiagram-v2
    [*] --> Loading: first subscribe
    Loading --> Serving: reconciliation succeeded
    Loading --> Ended: reconciliation failed
    Serving --> Draining: stop, or no subscriber for the grace period
    Serving --> Ended: persistence failed
    Draining --> Ended: nothing is waiting
    Ended --> [*]
```

- **Loading:** the relay starts empty and immediately asks the persistence task to reconcile with Postgres. Subscriber bookkeeping (subscribe, unsubscribe, stop) continues while this is in flight, but delivery and inbox polling wait until it resolves. Reconciliation may return `Reloaded` or `Current`; either success transitions to Serving. A `Failed` result ends the worker immediately.
- **Serving:** the relay is live and processes subscribers and inbox concurrently. Work is submitted for persistence only when `in_flight` is idle (no outstanding request). A `Failed` persistence result ends the worker.
- **Draining:** a final inbox pass, then the tail is persisted until nothing is waiting, then the request channel closes. Proposals that arrive later stay in Redis for the next worker. A returning subscriber cancels the grace countdown before it ends.
- **Inbox read retried:** a read that fails because Redis is out of reach (`CommandStreamError::ServiceUnavailable`: no pooled connection, a refused, dropped or timed out connection, a server that is still loading) is tried again inside the pass, at most `inbox.max_retries` (default 8, `0` turns it off) times, with jittered waits doubling from `inbox.retry_min_delay` (100 ms) to `inbox.retry_max_delay` (1 s), about three to five seconds in all by default. Any other error is not retried. The read changes nothing until it succeeds, so repeating it is safe. The subscribers stay and are not told anything. The worker does nothing else meanwhile: subscribes and persistence answers wait for the pass. When the retries are spent, the failure ends the worker as below.
- **Log calls retried:** the persistence retries a call to Postgres the same way when it fails because the database is out of reach (`CommandStreamError::ServiceUnavailable`: pool timeout, refused or dropped connection): the head read, the load of the history and the append, at most `log.max_retries` (default 8, `0` turns it off) times, with jittered waits doubling from `log.retry_min_delay` (100 ms) to `log.retry_max_delay` (1 s). Repeating is safe: reads change nothing, and an append that got through the first time is found covered by the log. Meanwhile the relay keeps serving the subscribers optimistically until `relay_max_pending` is reached, then the pushes get `Busy`. Snapshot storing, pruning and the inbox trim are best effort and are not retried. `Contention`, `Corrupt` and the other errors are not retried.
- **Ended by failure:** the worker reports the stream failed through `StreamEgress::notify_failed`, which the hub handles as `ControlCommand::StreamFailed` in its loop: the registry closes the stream for every connection that has it open (including ones whose subscribe has not arrived yet), a `StreamEvent::Unsubscribed` is published for each, and then each gets `streamDesynced` and subscribes again. Closing before telling keeps a resubscribe from being closed by the failure. Commands that were not made durable stay in the Redis inbox for whoever serves the stream next.

A worker reconciles with Postgres at startup. After that a peer's advance is found by the next persistence, whose baseline no longer matches; a quiet worker is not checked periodically.

### Shutdown

A worker ends only after its persistence has made everything the relay took from the inbox durable. The hub's shutdown waits for that, so the process ends after the workers, or after `stream_shutdown_timeout` (default 10 s) when they are too slow.

```mermaid
sequenceDiagram
    participant H as Hub command loop
    participant D as Stream dispatcher
    participant R as Registry
    participant A as Relay task
    participant P as Persistence task

    H->>D: Shutdown event
    D->>R: shutdown(timeout)
    R->>A: Stop message
    Note over A: Stop is handled before any other event
    A->>A: close the message channel, no new subscribe
    A->>A: last inbox pass, no subscriber is served
    loop until nothing is waiting
        A->>P: persist(batch)
        P-->>A: result
    end
    A->>A: queued subscribers get streamDesynced, subscribers released
    A--)P: relay task ends, request channel closes
    P->>P: queued requests done, task ends
    R->>R: wait_finished: message channel closed, both tasks joined
    R-->>D: all workers ended, or the timeout passed
    D-->>H: dispatcher task ends
    H->>H: shutdown complete
```

- **Idle unload** takes the same path from the drain on, without the registry and the dispatcher.
- **Closing order:** message channel, then request channel; every request is answered before the persistence task ends.
- **Early end of the drain:** a persistence that is gone, failed or reloaded ends the drain. A reload means the state is out of sync and is dropped by design. A worker that ended by failure skips the drain. Commands not made durable stay in the Redis inbox for the next worker, as does a proposal that arrives after the last inbox pass.
- **Timeout:** the registry only stops waiting. The tasks are not aborted and run on until the runtime ends.

## Back-pressure

The two limits stack on either side of the Redis inbox, so a slow persistence ends up refusing client pushes.

**Write side.** Each open stream polls its inbox length every `inbox.backpressure_poll_period`. Pushes wait once it reaches `inbox.backpressure_high` and resume when it drains to `inbox.backpressure_low`. After `inbox.backpressure_timeout` the push fails `busy`: the sender gets `streamNack` and keeps its connection; the socket budget limits how fast it can send more frames. The client removes the nacked command from its pending set and does not automatically retry it. An unreadable length does not block pushes; pushes fail on their own if Redis is down.

**Read side.** `relay_max_pending` caps the optimistic tail. At the cap a pass does not read the inbox, and each read asks for at most the room that is left.

```mermaid
flowchart LR
    classDef orange fill:#fb923c22,stroke:#fb923c
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef red fill:#ef444422,stroke:#ef4444

    Slow["Persistence is slow"]:::orange --> Full["Optimistic tail full<br/>relay_max_pending"]:::orange
    Full --> Hold["Inbox not read,<br/>proposals stay in Redis"]:::orange
    Hold --> High["Inbox at the high watermark,<br/>pushes wait"]:::orange
    High --> Busy["Still full after the timeout:<br/>nack busy, connection stays"]:::red
    Done["A result confirms a prefix"]:::green -. "frees room, wake, reads resume" .-> Hold
```

## Snapshots and checkpoints

The persistence replica applies canonical commands in order. For a batch that crosses a multiple of `log.snapshot_every` it snapshots at the last such version in the batch (earlier ones would be obsolete at once) and stores it. The newest `log.keep_snapshots` stay, older ones are pruned together with the commands before the oldest kept. A stored snapshot yields a **checkpoint** (version and state hash): the relay sends it after the commands, once, so subscribers can compare their own state hash at that version. Only the latest unsent checkpoint is kept.

A snapshot that disagrees with the one in the log reloads the stream. Any other store failure skips the snapshot and its checkpoint without touching the durable commands.

After advancing, the persistence trims the Redis inbox through the latest stored position and publishes a persisted notification. Inbox positions, not client command ids, keep durable proposals from being ingested twice.

## Metrics

`stream_metrics()` exposes the OpenTelemetry instruments of the streams (meter `shine-builder-stream`, prefix `stream_`); without a configured meter provider they are no-ops. Every instrument carries the stream `kind` (`chat`, `pixel-map`) and, where listed, one more label with a small fixed set of values. Stream, user and command ids appear only in traces. The hub, websocket and control-command metrics are in [hub.md](hub.md#metrics).

| Metric | Labels | Measures |
|---|---|---|
| `stream_commands_pushed` | outcome: `queued`, `invalid`, `not_subscribed`, `busy`, `failed` | Every command a client sends: the hub counts the answer of the write path, the socket counts the ones refused as `invalid` (undecodable or over `MAX_COMMAND_BYTES`) before it. Tells apart what the websocket metric reports as `refused` or `invalid`. |
| `stream_push_throttle_wait` | outcome: `ok`, `timeout` | Time a push waited for the inbox to drain. Only pushes that had to wait are recorded, so the count is the number of throttled pushes. |
| `stream_inbox_depth` | | Inbox length, sampled by the back-pressure check. |
| `stream_commands_ingested` | | Commands taken from the inbox and versioned. |
| `stream_commands_dropped` | reason: `malformed`, `already_stored` | Inbox entries a pass did not take. |
| `stream_ingest_duration` | | One pass over the inbox that found entries, polling included. |
| `stream_ingest_batch_size` | | Entries a pass took. |
| `stream_inbox_age` | | Age of the oldest entry of a pass when it was taken: the delay between push and ingest. |
| `stream_persist_duration` | result: `advanced`, `reloaded`, `failed` | A persistence pass that had work. |
| `stream_commands_persisted` | | Commands made durable. |
| `stream_persist_delay` | | Age of the oldest command of a persisted batch when it became durable: the push-to-log latency. |
| `stream_reloads` | | Reloads of the history from the log; each is a divergence from it. |
| `stream_snapshots` | outcome: `stored`, `diverged`, `skipped` | Snapshots the persistence tried to store. |
| `stream_workers` | | Running workers. |
| `stream_worker_stops` | reason: `stopped`, `idle`, `gave_up` | Workers that ended. |
| `stream_subscribers` | | Connections subscribed to a worker. |

- **Idle work is not measured.** Polls that find nothing, and persistence passes that find the head current or have no batch, are left out so they do not dilute the histograms.
- **Ages are approximate.** `stream_inbox_age` and `stream_persist_delay` compare the timestamp in the Redis inbox id with this instance's clock (`InboxId::metric_age`), so a clock difference between the two shifts them. Use them for trends, not for exact latency.
- **Reading them together.** Rising `stream_inbox_depth` and `stream_push_throttle_wait`, with `stream_persist_duration` growing, show the slow-persistence chain of [Back-pressure](#back-pressure); `busy` in `stream_commands_pushed` is where it reaches clients.
- **Traces.** A persistence pass that stores commands is traced as a `persist stream` span, idle passes are not.

## Key rules

| Concern | Rule |
|---|---|
| Canonical order | Postgres decides durable versions; Redis order only proposes a continuation. |
| Entropy | The relay uses the OS cryptographic RNG; the persisted seed is canonical, and zero is omitted from chain hashing. |
| Client latency | Subscribers see optimistically versioned commands before Postgres confirms them. |
| Correction | A version that canonical history invalidates clears the subscriber cursors; the next pass sends a canonical `streamSync`. |
| Open streams | Only a connection that opened the stream can push; unsubscribing, closing or disconnecting removes it. |
| Concurrency | One relay task and one persistence task per loaded stream; one persistence request in flight. |
| Batching | A pass reads at most `inbox.poll_limit` entries; a full page wakes the relay for the next one. |
| Back-pressure | Write side: pushes wait above `inbox.backpressure_high`, then fail `busy`. Read side: `relay_max_pending` stops inbox reads. |
| Duplicates | Stored inbox positions suppress durable proposals; client command ids are correlation values, not uniqueness constraints. |
| Drift | Persistence reloads on a baseline, replay or canonical disagreement. |
| Failure | A failed pass or persistence ends the worker and reports the stream failed; the hub closes it for all its connections and sends them `streamDesynced`. An inbox read that fails because Redis is out of reach is tried again first (`ServiceUnavailable` only), see worker lifecycle. |
| Redis loss | Unsequenced proposals may be lost; canonical Postgres history stays valid. |
| Isolation | A slow or failing stream does not block another stream's tasks. |
| Slow subscriber | `StreamEgress::send` never waits; when it cannot queue, the relay forgets the subscriber. |
| Identity | The user id and connection id come from the authenticated connection, never from a frame. |
| Authorization | The access of the stream's kind decides which streams may be opened, checked by `open` before anything is created; the default opens none, see [Stream access](#stream-access). |
| Busy inbox | A push into an inbox that stays full is nacked `busy`; the connection stays open and the client removes that command from its pending set without automatic retry. |
| Socket limit | A socket message over twice `MAX_COMMAND_BYTES` ends the socket; the command limits are the registry's. |
| Shutdown | On the hub's shutdown the dispatcher has the registry persist what is waiting, for up to `stream_shutdown_timeout`; see [Shutdown](#shutdown). |

## File map

| File | Role |
|---|---|
| `crates/shine-game/src/replica/` | Shared replay state, envelopes, chain hashes, snapshots and checkpoints. |
| `crates/shine-game/src/replica/client_stream.rs` | Client replica cursors, pending commands, resync and checkpoint verification. |
| `services/builder/src/repositories/command_inbox/` | Redis proposal queue, monotonic inbox cursor, trimming, wake notifications. |
| `services/builder/src/repositories/command_log/` | Postgres canonical commands, snapshots, append arbitration, pruning. |
| `services/builder/sql_migrations/V2__command_entropy.sql` | Stored command entropy and its zero default. |
| `services/builder/src/services/command_stream/stream_registry.rs` | Collects the kinds and makes their entries in `build`, kind validation, the access check, open streams per connection, the write path with back-pressure, wake routing, workers by stream, purge and shutdown. |
| `services/builder/src/services/command_stream/stream_kinds.rs` | Standard registry wiring: Chat and PixelMap kinds with their per-kind configuration. |
| `services/builder/src/services/command_stream/stream_access.rs` | The `StreamAccess` trait and its `any` and allow-list implementations. |
| `services/builder/src/services/command_stream/stream_worker.rs` | Two-task lifecycle, channels, scheduling, persistence results, failure handling, drain and unload. |
| `services/builder/src/services/command_stream/stream_relay.rs` | Fast side: ingest, optimistic versions, subscriber cursors, delivery, sync, checkpoint. |
| `services/builder/src/services/command_stream/stream_persistence.rs` | Durable side: canonical replica, append, reconcile, reload, snapshot, cleanup. |
| `services/builder/src/services/command_stream/stream_log_service.rs` | Durable repository operations used by the persistence. |
| `services/builder/src/services/command_stream/stream_metrics.rs` | OpenTelemetry instruments of the streams. |
| `services/builder/src/services/command_stream/stream_config.rs` | The settings of a kind: `inbox` (poll, recovery, retries, back-pressure), `log` (retries, paging, snapshots), the relay and worker limits, and the `access` config (`any`, `allowList`) with its validation. |
| `services/builder/src/services/command_stream/stream_egress.rs` | Transport-independent worker-to-connection delivery interface: `send` and `notify_failed`. |
| `services/builder/src/services/hub/hub_service.rs` | Stream side of the hub: subscribe (open, then event), unsubscribe, command submission, `StreamFailed` handling; `StreamEgress` implementation. |
| `services/builder/src/services/hub/tasks/stream_dispatcher.rs` | Applies ordered subscribe events to the registry, purges ended workers, shuts the registry down. |
| `services/builder/config/mock.json`, `services/builder/server_config.prod.json` | The access of the streams per stage. |
| `services/builder/src/models/messages/stream.rs` | Internal stream messages, events and failures. |
| `services/builder/src/routes/ws/connect.rs`, `services/builder/src/routes/ws/message.rs` | Stream requests of the socket, wire shapes, conversion from `StreamMessage`. |
| `client/web/src/engine/net/stream-hub.ts` | Scene-facing transport contract: subscriptions and listener callbacks. |
| `client/web/src/standalone/websocket-stream-hub.ts` | Development implementation: one reconnecting socket that waits for `connected`, resubscribes its streams and routes frames by `streamId`. |
| `client/game-bindings/` | Generated postcard serializers and helpers to build and parse commands and snapshots. |
| `crates/shine-core/src/tokio/backpressure.rs` | Watermark soft limit polled from an async count. |
| `crates/shine-core/src/tokio/grace_timer.rs` | Countdown that survives a cancelled wait, used for the unload grace. |

<details data-agent="implementation">
<summary>Why optimistic delivery stays safe across competing workers</summary>

The relay's version is provisional until the persistence returns the canonical continuation. The persistence checks both the submitted baseline and the overlapping command prefix. Agreement promotes the prefix, disagreement reloads Postgres. The relay never hides a changed version: it marks the subscribers for a canonical sync before any further incremental delivery.

</details>

<details data-agent="implementation">
<summary>Why the persistence has its own task and a capacity-one channel</summary>

Append, catch-up, snapshot and pruning must not stall subscriptions or optimistic fan-out, so they run in their own task. Capacity one keeps the invariant that one batch per stream is durable-in-flight. Further optimistic commands accumulate in the relay and go out in the first pass after the result settles.

</details>

<details data-agent="implementation">
<summary>Why open and subscribe are two steps</summary>

`open` runs on the connection's own task, so the connection can push at once and an unknown kind fails the subscribe immediately. `subscribe` comes later as an event through the hub loop, ordered with the connection's lifecycle. If the connection was released in between, the hub closes the stream again; if the stream was closed, the registry ignores the late subscribe and starts no worker.

</details>

<details data-agent="implementation">
<summary>Command types are a permanent wire and log format</summary>

Postcard is not self-describing and the log is replayed forever.

- Enum variants are identified by their index. Add new variants at the end; never remove, reorder or insert one.
- Do not change the fields of a variant. A different shape is a new variant (`AddV2`); the old one stays decodable and applicable.
- To retire a variant, make `is_well_formed` refuse it so no new one is accepted, and keep its `apply` for commands already in the log.
- `StableHash` tags follow the variant index and never change.
- Serde attributes that need a self-describing format (`tag`, `untagged`, `flatten`, `skip_serializing_if`) are not usable on commands.
- The TypeScript bindings come from twin types in `crates/shine-game/tools`; change a command type there too and regenerate. CI fails on a stale `client/game-bindings`.

</details>

<details data-agent="security">
<summary>What the access guards and what it does not</summary>

- The check is in `open`, the only way to create stream state, so no path reaches a worker, a poller or a log row without it. `push` needs the stream open for the connection, so refusing the open refuses the writes too.
- It decides by stream id. `allows` is async and takes the user id so a per-user rule (membership, ownership) can be added without changing a caller; no rule uses the user today.
- Every user who may open a stream may read and write it. Flooding is limited only by the back-pressure.
- `any` is valid in every stage. Only the config layers keep it out of production: it is set in the mock layer, which production does not load.

</details>

<details data-agent="test">
<summary>Where the stream side is covered</summary>

`services/builder/src/services/hub/tests/streams.rs` covers subscribe events (ordered with the connection's lifecycle, ignored for a connection that is gone), delivery to a connection by id, a subscribe outside the allow-list answered `Unauthorized`, a repeated subscribe that syncs again and a repeated command id that gets a version each. `stream_fault.rs` breaks the Postgres and the Redis behind the streams with toxiproxy (a subscribe that fails and works again, one that resumes after a short outage, a command refused as `failed` while the stream carries on after), with pools that give up within a second. `routes/ws/connect_test.rs` covers the socket: frames that are not valid requests and commands the kind does not accept are ignored without an answer. `tests/api-tests/builder/streams.ts` covers the contract of the real service (one happy path in order, checkpoints and snapshots) and the socket size limit; late subscribers, replaced connections and faults are covered in Rust only.

</details>

<details data-agent="test">
<summary>Where the registry, worker and persistence are covered</summary>

`stream_access_test.rs` covers the allow-list match by kind and id. `stream_config_test.rs` covers the deny-all default of a missing setting, the short setting names and the validation of ids, watermarks and retry delays. `stream_registry_test.rs` covers kind validation, a kind registered twice or with an invalid access failing the registration, the access refusal (nothing is created for a refused stream), open-stream bookkeeping, write refusal, write-side back-pressure (a push into an inbox that stays full fails `busy` and is not queued), wake routing, worker reuse, purge and shutdown. `stream_worker_test.rs` covers sync and ordered exactly-once delivery, backlog draining, late subscribers, the recovery poll, forgotten subscribers, the grace period, shutdown drain, a log contradicting the worker, load failure and inbox read failure. `stream_relay_test.rs` covers re-versioning, cursors, the canonical prefix, reloads and checkpoint delivery. `stream_persistence_test.rs` and `stream_log_service_test.rs` cover loading, append and replay, concurrent instances converging, reconcile and the stored inbox marker.

</details>

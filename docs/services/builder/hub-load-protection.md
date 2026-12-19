# Hub Load Protection

*Per-instance limits that constrain connection attempts and client frames before they can overwhelm hub and stream processing.*

## Problem

A logged-in client can reconnect in a tight loop, flood a socket with frames, or spam subscriptions that request a full sync. Without limits, socket producers can outrun hub and stream processing. Admission and per-socket budgets bound local client traffic; they are per instance and use no shared rate-limit state.

## Architecture

A connection attempt passes host and origin checks and admission before the hub registers it; its permit remains held while the socket is served. A refused admission still completes the upgrade, but only to send a close frame (see Refused connects). After connecting, each data frame draws from the socket's budget. Control-plane commands reach the hub loop through one FIFO queue, preserving lifecycle order; stream commands instead go directly to the stream registry. The queue has no limit of its own, and local socket traffic is constrained by connection and frame limits. Remote registry notifications are an additional producer, so queue growth during a stalled loop is not bounded by the local connection cap alone.

```mermaid
flowchart TD
    classDef indigo fill:#6366f122,stroke:#6366f1
    classDef teal fill:#14b8a622,stroke:#14b8a6
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef orange fill:#fb923c22,stroke:#fb923c
    classDef red fill:#ef444422,stroke:#ef4444

    C["WebSocket client"]:::indigo
    H["Host and origin check<br/>connect handler"]:::teal
    R["Connect rate<br/>HubService::admit, KeyedRateLimiter per user_id"]:::teal
    A["Connection cap<br/>HubService::admit, max_connections places"]:::teal
    K["Connected socket<br/>ConnectUser + replies"]:::green
    F["SocketBudget<br/>per socket"]:::teal
    S["HubService::send_stream_command<br/>stream registry write path"]:::blue
    B{"inbox back-pressure<br/>waits above backpressure_high,<br/>up to backpressure_timeout"}
    I["Redis inbox"]:::green
    Q["Command queue<br/>FIFO"]:::green
    IN["Hub internal commands<br/>disconnect, drop"]:::orange
    RR["Remote registry notifications"]:::orange
    L["Command loop"]:::blue
    X["Refused<br/>HTTP 403, close frame, busy nack"]:::red
    WN["Warning frame<br/>rateLimit, socket stays"]:::orange

    C -- "GET /api/connect" --> H
    H -- "allowed" --> R
    R -- "token granted" --> A
    A -- "place acquired;<br/>permit held through socket" --> K
    H -- "403" --> X
    R -- "over rate: close 1008<br/>connect_rate_limited" --> X
    A -- "full: close 1013<br/>full" --> X
    K -- "on_upgrade, receive frames" --> F
    K -- "connect" --> Q
    F -- "Verdict::Allow<br/>subscribe, unsubscribe" --> Q
    F -- "Verdict::Allow<br/>stream command" --> S
    S -- "StreamRegistry::push" --> B
    B -- "queued" --> I
    B -- "timeout: Err(Busy), nack busy, connection stays" --> X
    F -- "Verdict::Warn<br/>handled like Allow, once" --> WN
    F -- "Verdict::Close, close frame only<br/>1008 rate_limited, subscribe_rate_limited<br/>or invalid_frames" --> X
    IN -- "HubGateway::send_control" --> Q
    Q -- "process()" --> L
    RR -- "HubRegistryChanged" --> Q
```

`Verdict::Allow` is one verdict for every granted frame; what happens next depends on the frame. `Verdict::Warn` is `Allow` plus one advisory warning frame to the client. `Verdict::Close` ends the socket with a close frame and nothing else: no nack, and the frame is not handled. A stream command does not use the queue: it goes straight to the stream registry's write path ([Command Streams](command-stream.md)). A ping, when enabled, goes to the hub's topic delivery and is not drawn.

### Refused connects

A browser hides everything of a handshake that fails with an HTTP error: no status, no body, only a generic failure and a close with code 1006 (which a server must not send). So the connect rate and the cap refuse with a WebSocket close frame instead. Host, origin and authentication stay plain HTTP refusals before the upgrade.

| Refusal | Close code | Reason | Client |
|---|---|---|---|
| Connect rate of the user | 1008 | `connect_rate_limited` | Wait the longest backoff. |
| No place left (`max_connections`) | 1013 (try again later) | `full` | Wait the longest backoff. |

The refused socket is served by a separate small handler (`refuse_socket`): it sends the close frame, waits for the peer's close for at most `send_drain`, and ends. It registers no hub connection, has no budget or timers, and holds no permit, so a refused attempt costs the upgrade handshake and one short task. The reason carries no wait time: the limits guard against clients that misbehave, which would not heed it, and a well-behaved client never meets them. The same 1008 is used for the flood drops, told apart by the reason (`rate_limited`, `subscribe_rate_limited`).

## Key rules

| Concern | Rule |
|---|---|
| Scope | Admission and socket buckets are in-memory and per instance. There is no shared per-user rate budget: while cross-instance replacement converges, the same user may temporarily hold a socket on more than one instance, each with its own frame budget. |
| Frame budget | One `TokenBucket` per socket, owned by its receive task (no lock). Each received text or binary data frame draws from exactly one bucket: a parsed subscribe uses the subscribe bucket, everything else (including invalid text, unsubscribe, app ping and binary data) uses the frame bucket. WebSocket Ping/Pong/Close control frames are not charged. A granted binary frame is ignored. |
| Warning | When a frame leaves the frame bucket at `1 - warn_at` of its capacity or less (default: 80 % used), the socket sends one `{"type":"warning","reason":"rateLimit"}` (`HubEvent::RateLimitWarning`, to this client only). The frame is still handled. The next warning needs the bucket to refill to half. It is advisory and best effort: a client that sends faster than the warning reaches it is closed without having heard it. A client may slow down on it. |
| Over the budget | Nothing is nacked for the rate. A frame that finds the frame bucket empty ends the socket with close 1008, reason `rate_limited` (`RateLimited`); one that finds the subscribe bucket empty with 1008 `subscribe_rate_limited` (`SubscribeRateLimited`). The frame is not handled, and the replies still queued are not sent: the close beats queued data. The client reconnects and resubscribes, its unconfirmed commands go out again. A burst is closed at once, no violation count is involved. |
| Invalid frames | Text that is not a request, binary data and unknown request types draw a frame token, get no answer, and each adds a violation; each valid request forgives one. At `violation_limit` the socket is closed with 1008, reason `invalid_frames` (`InvalidFrames`). A client that now and then sends a bad frame is not closed, a stream of them is. |
| Subscribe coalescing | The subscribe bucket is the coalescing rule: repeated subscribes to a stream (each a full `Sync`) are bounded by its refill rate. |
| Busy inbox | The inbox back-pressure is kept as it is (`inbox.backpressure_high`, `backpressure_low`, `backpressure_poll_period`, `backpressure_timeout`): pushes wait above the high mark and fail `busy` after the timeout. A `busy` push is the only refusal that is nacked (`streamNack` reason `busy`); the connection stays open and there is no `Busy` disconnect reason. The client removes that command from its pending set rather than retrying it; the socket budget still bounds further frames. |
| Connect rate | `KeyedRateLimiter<Uuid>` keyed by `user_id`. Every authenticated attempt that passes host and origin checks draws a token, including attempts the cap then refuses. It outlives the socket, so reconnecting does not reset the budget. Over budget is refused with close 1008, reason `connect_rate_limited`. |
| Connection cap | `HubService` owns an `Admission<Uuid>` with `max_connections` places. `admit(user_id)` checks rate, then acquires a place. The permit is held through socket handling; a full cap is refused with close 1013, reason `full`. |
| Client backoff | The WebSocket client backs off after a refused connect: it waits the longest backoff after a 1008 (a connect over the rate, a flood or invalid frames) or a 1013. Other closes use its normal backoff. A `warning` frame is handed to the stream listeners, the pixel map halves its send rate on it. A command `busy` nack removes that pending command and does not automatically retry it. Client rules are in [Hub](hub.md#client-contract). |
| Command queue | One unbounded FIFO preserves order for a connection's queued lifecycle commands; it does not carry stream commands. Local socket producers are constrained by the connection cap and per-socket budgets, with at most one disconnect queued per connection. Remote registry notifications are not covered by those local limits, so the queue has no fixed size bound; during an inline registry wait, it grows with the arrival rate and wait duration. |
| Stalled loop | While the loop waits for a registry call, queue delay grows. Redis command and pool timeouts bound their respective waits, but remote registry notifications can continue to enqueue work. Watch `hub_control_command_queue_delay` alongside Redis pool wait and registry call duration. |
| Registry calls | The hub adds no timeout of its own to registry calls. The Redis connection string's `timeout` and `pool_timeout` are milliseconds. Without `timeout`, redis-rs defaults are 1 s to connect and 500 ms per response; `pool_timeout` defaults to 30 s of checkout wait (including connection establishment). For builder, `pool_timeout=5000` in `mock.json` means 5 s. Registry failures are counted in `hub_registry_errors` by operation; if `ConnectUser` errors after writing, it checks whether Redis holds the new id and proceeds if the write landed. |
| Ping | The application `ping` message draws a frame token. WebSocket Ping/Pong/Close control frames are not charged. |
| Close codes | `RateLimited`, `SubscribeRateLimited` and `InvalidFrames` 1008, a refused connect 1008 or 1013 (below), the rest in [Hub](hub.md#ending-a-connection). |
| Metrics | Connect rejections include host/origin, rate/capacity and hub-stopped outcomes in `hub_connects_rejected`; drops use `hub_connections_dropped` by reason; a frame that ends the socket for the budget is counted in `ws_messages_received` with outcome `rate_limited`. |

### Limits

All values are configuration; the defaults below are the starting point. `burst` is the size of the bucket (the most a client can send at once) and `perSecond` the refill rate, which is also the steady rate a client can keep up; in any `T` seconds at most `burst + perSecond × T` get through. A `burst` below `perSecond` is a plain per-second limit. The frame and subscribe limits are per socket (`WsConfig.limits`); the connect rate and the connection cap are hub settings (`HubConfig`).

| Setting | Default | Meaning |
|---|---|---|
| `frames` | burst 60, 30 / s | Frame bucket of a socket. |
| `subscribes` | burst 10, 2 / s | Subscribe bucket of a socket, for the expensive request. |
| `warn_at` | 0.8 | Share of the frame bucket used before the one warning (0.5 to 0.99). |
| `violation_limit` | 20 | Invalid frames, net of the valid ones, before the drop. |
| `connect_rate` | burst 5, 1 per 10 s | Connects per user. |
| `max_connections` | 10 000 | Admission permits per instance, acquired before upgrade and held through socket close. |

## Reusable pieces

Three types in `shine-infra::sync`, next to `ExponentialBackoff`; none knows about the hub.

| Type | Contract |
|---|---|
| `TokenBucket` | `new(capacity, refill_per_second)`; `try_acquire(&mut self) -> bool`, one token per call, lazily refilled from a monotonic clock; `try_acquire_at(now)` and `is_full_at(now)` and `get_fill_at(now)` (the filled share, 0 to 1) take the time as a parameter so tests need no sleeps. |
| `Admission<K>` | `new(rate, places)`; `admit(key) -> Result<AdmissionPermit, AdmissionError>`. A key has to be within its rate (a `KeyedRateLimiter`) and there has to be a place left (a semaphore); every attempt costs a token, a refused one too. The permit holds the place until it is dropped. `AdmissionError` is `RateLimited { retry_after }` or `Full`, with `as_str` for metric labels and, in `shine-infra::web::responses`, a `Problem` conversion (429 with `retryAfter` seconds, or 503) for HTTP callers; the builder's WebSocket connect refuses with a close frame instead. |
| `KeyedRateLimiter<K>` | Cloneable handle over a mutex-guarded map of buckets with one shared configuration. `check(key) -> bool` draws a token from the key's bucket, creating it full. A check triggers a sweep at most once per 60 s; full buckets are then removed. Cleanup is lazy and traffic-triggered, so idle keys can remain until a later check. |

Another key shape is another `K` (`(Uuid, Group)`); another rule is another limiter instance with its own configuration. `SocketBudget` is builder-local (`socket_budget.rs`): two `TokenBucket`s, the warning latch and the invalid-frame counter behind a `check(budget_kind) -> Verdict` of `Allow`, `Warn` or `Close(reason)`, one instance per socket.

## File map

| File | Role |
|---|---|
| `crates/shine-infra/src/sync/token_bucket.rs` | `TokenBucket`. |
| `crates/shine-infra/src/sync/keyed_rate_limiter.rs` | `KeyedRateLimiter<K>`. |
| `crates/shine-infra/src/sync/admission.rs` | `Admission<K>`, `AdmissionPermit`, `AdmissionError`; rate check occurs before capacity acquisition. |
| `crates/shine-infra/src/web/responses/admission.rs` | The `Problem` of an `AdmissionError`, for HTTP callers. |
| `crates/shine-infra/src/sync/mod.rs` | Exports the types. |
| `services/builder/src/routes/ws/socket_budget.rs` | `SocketBudget` and `Verdict`. |
| `services/builder/src/routes/ws/ws_config.rs` | `SocketLimits`, defaults and `WsConfig.limits`, next to `SocketTimeouts`. |
| `services/builder/src/routes/ws/connect.rs` | Host/origin validation; `admit` and the refusal (`refuse_socket`); permit lifetime; `SocketBudget` in the receive loop; the warning and the close for the budget; close codes. |
| `services/builder/src/routes/ws/message.rs` | Request budget classification, command wire-size validation and the `warning` wire frame. |
| `services/builder/src/models/messages/stream.rs` | `CommandFailure` and `SubscribeFailure` have no rate-limit reason: a rate limit is a close, not a refusal. |
| `services/builder/src/models/messages/hub.rs` | `DisconnectReason::RateLimited`, `SubscribeRateLimited`, `InvalidFrames`; `HubEvent::RateLimitWarning`; no `Busy`. |
| `services/builder/src/services/hub/hub_service.rs` | `HubService::admit` over an `Admission<Uuid>`; direct stream write path; remote registry listener; `HubConfig` fields. |
| `services/builder/src/services/command_stream/stream_registry.rs` | Direct stream push, back-pressure wait and `busy` refusal; does not use the hub control queue. |
| `services/builder/src/services/command_stream/stream_config.rs` | Inbox watermark, polling and timeout configuration. |
| `client/web/src/standalone/websocket-stream-hub.ts` | Reads the close code; waits the longest backoff after a 1008 or 1013; forwards `warning` frames to the stream listeners. |

<details data-agent="implementation">
<summary>Why parse before charging, and why the queue has no limit</summary>

The frame is parsed before it is charged, because the cost depends on its kind (a subscribe draws from its own bucket) and a valid request forgives an invalid one. The parse cost per frame is bounded by the 32 KB message limit, and an empty bucket closes a flood at once.

The queue is one unbounded FIFO because a socket's `ConnectUser` must be processed before its `DisconnectUser`, and a separate queue limit would turn a spike into refusals for honest clients. Local socket producers are constrained by rate limits and the connection cap, but remote registry notifications are not. The queue has no fixed size bound; during a loop stall, watch `hub_control_command_queue_delay` and registry-call duration.

</details>

<details data-agent="security">
<summary>What this does not cover</summary>

Limits are per user: an attacker with many accounts has one budget per account, and `max_connections` is the local backstop. There is no per-IP limit (it needs trusted proxy headers), no budget shared between instances, and no per-user quota inside the stream inbox. The loop still awaits registry calls inline; Redis command and pool timeouts bound individual waits, but remote registry notifications can continue to queue during a stall.

</details>

<details data-agent="test">
<summary>Coverage map</summary>

| # | Case | Kind |
|---|---|---|
| 1 | `TokenBucket`: burst, refill over time, capacity clamp, `is_full_at` | unit, injected time |
| 2 | `KeyedRateLimiter`: keys independent, idle keys swept, clone shares state | unit |
| 3 | `SocketBudget`: grant, one warning at `warn_at` and re-armed at half, `Close` on an empty bucket, invalid frames close at the limit and a valid one forgives one | unit |
| 4 | A client is warned once before its budget is used up, the frame is still handled | socket test |
| 5 | A command over the budget closes the socket with a close frame 1008 `rate_limited` and no nack; a subscribe flood closes with `subscribe_rate_limited`; invalid frames close with `invalid_frames`; honest traffic beside it is untouched | socket test |
| 6 | `Admission`: the budget of a key outlives its permits, a refusal for the places still costs a token, the places are limited and a dropped permit frees its place; `AdmissionError` is a 429 with `retryAfter` or a 503 (HTTP callers) | unit |
| 7 | A quick connect then close leaves nothing registered | hub test |
| 8 | `busy` nack leaves the connection registered (replaces the tests that expect the busy drop) | hub stream test |
| 9 | A refused connect: 1008 with `connect_rate_limited`, 1013 with `full`; the refused socket ends on the peer's close, when the peer is gone, and after `send_drain` for a silent peer | socket test |
| 10 | The client waits the longest backoff after a 1008 or 1013, its normal backoff after other closes; a `warning` frame reaches the listeners, not as a stream frame | client unit test |

</details>

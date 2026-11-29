# Session Lifecycle & Access Control

*Only identity may create, refresh, update, or destroy a session; every other caller may only read and validate it.*

## Problem

Identity and builder both need to know whether a user's session is valid, with very different needs. Identity creates, updates, refreshes, and deletes sessions on login, profile or role changes, the client's refresh call, and logout. Every service, including identity's own request middleware, only needs to look a session up and check that it is alive. The session store is split into two Redis credentials, one that can write and one that can only read, so a bug or compromise in any service cannot forge, extend, or delete another user's session. Redis holds the whole session snapshot (user data and metadata), so a request needs no call to identity or Postgres to be authenticated.

## Architecture

Login, refresh, and request handling take separate paths to the session store, each through its own credential.

```mermaid
flowchart TD
    classDef indigo fill:#6366f122,stroke:#6366f1
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef green fill:#22c55e22,stroke:#22c55e

    subgraph Client
        direction LR
        Login["<b>Login</b><br/>username / password, OAuth2, OIDC (out of scope here)"]:::indigo
        Refresh["<b>Refresh</b><br/>keeps an active session alive"]:::indigo
        Req["<b>Authenticated request</b><br/>session cookie: user id + key"]:::indigo
    end

    subgraph Services
        direction LR
        Identity["<b>identity</b><br/>credentials to session, refresh<br/>(login internals out of scope)"]:::blue
        Shine["<b>shared session reader</b><br/>cookie to session check<br/>every service, including identity itself"]:::blue
    end

    Store[("<b>Session store</b> (Redis)<br/>one hash per user, three fields per session<br/>expiry changes only through identity")]:::green

    Login -- "credentials" --> Identity
    Refresh -- "cookie" --> Identity
    Req -- "cookie" --> Shine
    Identity -- "create / update / refresh / delete<br/>(connects as identity)" --> Store
    Shine -- "read only: lookup and validate<br/>(connects as shine)" --> Store
```

Login creates the session: identity turns a validated credential into a stored session and hands the client a cookie carrying the user id and the raw session key; the store only ever sees a hash of the key. Every later request goes the other way: the client presents the cookie, and whichever service handles it (including identity's own middleware) looks the session up and checks it, without ever changing it. Reads never extend a session. The lifetime is extended only by the refresh endpoint of identity, which the client calls on a timer while the user is active. Identity opens two connections to the session store, one as `identity` for its session repository and one as `shine` for the shared reader; builder reaches sessions only through the `shine` connection. The split is enforced by the Redis ACL, not by application code: the connection string alone determines what a caller can do.

The refresh endpoint, `POST /api/auth/user/session/refresh`, authenticates like any other request. It then reconciles the session with Postgres and extends it in one step:

```mermaid
sequenceDiagram
    participant C as Client
    participant I as identity
    participant R as Redis
    participant P as Postgres

    C->>I: POST refresh (session cookie)
    I->>R: lookup, read only (as shine)
    R-->>I: session, or nothing when expired
    alt session is missing or expired
        I-->>C: 401 session expired
    else session is alive
        I->>P: read identity, roles, link state
        alt identity is gone
            I->>R: delete all sessions of the user (as identity)
            I-->>C: 401 session expired
        else identity exists
            I->>R: refresh script: user data and expiry (as identity)
            R-->>I: stored metadata and new expiry
            I-->>C: 200 current user info
        end
    end
```

The response is the body of `GET /api/auth/user/info` in its fast mode, built from the session just written, so the client gets the current user details with the new lifetime. Its `sessionLength` and `remainingSessionTime` are durations in seconds: the client schedules its next refresh from them and never compares timestamps with its own clock. The session cookie has no expiry of its own, so a refresh sets no cookie. When Postgres cannot be reached the refresh fails with 503 and the session is left as it is; the client retries within its margin.

## Key rules

| Rule | Details |
|---|---|
| Only `identity` writes | Create, update of the user data, refresh, and delete are reachable only through the `identity` credential. `shine` can run the lookup script and nothing else; Redis checks every command a script calls against the caller's ACL, so it cannot write through a script either. |
| Reads never change a session | The shared reader does not extend, prune, or rewrite anything. Only refresh and create set an expiry; updating the user data keeps the expiry. |
| Lifetime | A session lives `service.sessionTtl` seconds from its creation or its last refresh, but never longer than the maximum age. There is no other keep-alive, so an inactive session ends. |
| Maximum age | A session ends `identity.auth.authSession.ttlSessionMax` seconds after its creation, however often it is refreshed. The cap is stored with the session and the expiry is clamped to it, on create and on every refresh, so a capped session simply expires: every reader sees it as gone, and the client gets the same 401 as for a deleted session. A session stored without its cap cannot be proven within bounds, so refresh refuses it like an expired one. |
| Refresh reconciles with Postgres | A refresh rewrites the user data of its own session from Postgres, so roles and flags are at most one refresh interval old. An identity that no longer exists loses all its sessions and gets 401, so a deleted user's session cannot be kept alive. The other sessions of the user refresh themselves. |
| The store owns the clock | Every expiry is an epoch-millisecond timestamp taken from the Redis clock and compared only with it, so no service's clock decides whether a session is alive. The time left that the user info endpoint reports is that expiry minus the clock of the identity process, and `createdAt` is stamped by identity, so those are off by the offset between the two clocks. The session list returns the raw expiry timestamp. |
| Every store operation is atomic | Each operation is one Lua script or one Redis command: the conflict check of create, the liveness check of update and refresh, and the read of a whole session all happen in a single step. An update or refresh cannot resurrect a session that was deleted or expired a moment earlier, and a reader never sees a half-written session. |
| Operations across stores are not atomic | The roles and link state read from Postgres and the session written to Redis are separate steps, so a session can be created with data older than a concurrent change; the role and profile events, and the next refresh, rewrite the snapshot afterwards. |
| Expired is absent | A session past its expiry is treated as missing by every operation. Create may reuse its key, list drops it, and the user's hash itself expires with its newest session. |
| Store contents never reveal a usable session key | The client holds the raw key; the store holds only `SHA-256(raw key)`, as part of the field names. Reading the store with either credential yields no value that can be replayed as a cookie. See the security note below. |
| No key prefix | The ACL grants `session:*`, so the session `key_prefix` stays empty. |

## Config values

| Config key | Consumer | Credential |
|---|---|---|
| `identity.db.redisCns` | Identity's own session repository (create, update, refresh, delete) | `identity` |
| `service.sessionRedisCns` | Shared session reader, used by identity and builder | `shine` |
| `service.sessionTtl` | Lifetime of a session after creation or refresh, in seconds | none |
| `identity.auth.authSession.ttlSessionMax` | Maximum age of a session since its creation, in seconds | none |

`service.sessionRedisCns` is a top-level `service` key, so it applies to every service that loads `ServiceConfig`; one `shine` credential covers all of them. `identity.db.redisCns` is identity-specific; builder never writes session data. The Redis users and their rules are defined in `services/docker/redis/users.acl`; see [Service Configuration](../configuration.md#redis-acl-users-prod-flyio--upstash) for how they are applied locally, in CI, and on Fly.

## File map

| File | Role |
|---|---|
| `crates/shine-infra/src/session/session_store.rs` | `SessionStore`: the read-only lookup that runs as `shine`. |
| `crates/shine-infra/src/session/current_user.rs` | `CheckedCurrentUser` extractor: signed cookie, client fingerprint, then the lookup. |
| `crates/shine-infra/src/session/session_key.rs` | `SessionKey`: the raw key and its stored hash. |
| `crates/shine-infra/src/web/service_config.rs` | Declares `session_redis_cns`, the `shine` connection string shared by every service. |
| `services/identity/src/repositories/session/redis/redis_sessions.rs` | The session scripts that write: create, update, refresh, delete, list; runs as `identity`. |
| `services/identity/src/services/session_service.rs` | Session service over the repository. |
| `services/identity/src/handlers/user_session_handler.rs` | Builds sessions from Postgres state and runs the refresh: read Postgres, drop the sessions of a deleted identity, rewrite and extend the session. |
| `services/identity/src/routes/auth/api/sessions.rs` | Session list and the refresh endpoint. |
| `services/identity/src/repositories/db.rs` | Declares `redis_cns`, the `identity` connection string. |
| `services/builder/src/services/hub/tasks/session_checker.rs` | Periodic check of every open WebSocket through the shared reader. |
| `services/docker/redis/users.acl` | The Redis users and their key and command rules. |
| `services/config/common.mock.json` | `service.sessionRedisCns` and `service.sessionTtl` for test and local runs. |
| `services/identity/config/mock.json` | `identity.db.redisCns` for test and local runs. |

<details data-agent="implementation">
<summary>Session key layout</summary>

One hash per user, with three fields per session, where `<h>` is the SHA-256 hex of the raw session key:

```text
session:{<shard>}:<user_id>
  <h>:info        immutable metadata: createdAt, fingerprint, agent, country, region, city
  <h>:user        user snapshot: name, isEmailConfirmed, isLinked, roles
  <h>:expires_at      expiry, epoch milliseconds
  <h>:max_expires_at  hard end of the session, epoch milliseconds; the expiry is never set past it
```

`<user_id>` is the UUID without dashes. `<shard>` is the first byte of the user id modulo 64, two hex digits; Redis Cluster hashes only the part in braces, so all sessions of one user, and all users of a shard, share a slot. The shard count is part of the format. `info` and `user` are separate fields so an update replaces only `user` without decoding the roles.

</details>

<details data-agent="security">
<summary>What read access to the store reveals</summary>

The raw session key is 16 random bytes generated by `SessionKey::new_random` when a session is created. It goes to the client in the signed session cookie and is never stored: the store only sees `SHA-256(raw key)`, which with 128 bits of entropy cannot practically be inverted into a value that would authenticate. Compare the cookie-signing key, which would let an attacker forge a cookie; the store holds no equivalent secret.

A reader with either credential does see the snapshot: name, confirmation and link flags, roles, the client fingerprint, user agent, and coarse location. There is no email address. The fingerprint and location are what every service needs to validate a session, so they are readable by design, and the ACL keeps the store itself out of reach.

</details>

<details data-agent="test">
<summary>Coverage</summary>

| # | Case | Kind |
|---|---|---|
| 1 | Create, find, update, remove, remove all, and a key conflict that keeps the first session (`session_service_test.rs`) | Rust, real Redis, as `identity` |
| 2 | The reader sees what identity writes, including an empty role list, an update, and a removal (`session_service_test.rs`) | Rust, `identity` writes, `shine` reads |
| 3 | A lookup leaves the stored expiry untouched; `shine` is refused writes and foreign keys (`crates/shine-infra/tests/session_store.rs`) | Rust, as `shine` |
| 4 | The hub check drops only connections whose session is invalid (`services/builder/src/services/hub/tests/lifecycle.rs`) | Rust, builder |
| 5 | Refresh extends a live session and rewrites its user data; an expired session is refused and not resurrected (`session_service_test.rs`) | Rust, real Redis, as `identity` |
| 6 | A session never outlives the maximum age: creation and refresh clamp the expiry to it (`session_service_test.rs`) | Rust, real Redis, as `identity` |
| 7 | Refresh restarts the lifetime and returns the user info; it rewrites a stale snapshot from Postgres; it refuses and removes the session of a deleted identity; 401 without a session and for a logged out one (`tests/api-tests/identity/session_refresh.ts`, where minted sessions stand in for a deleted identity and a stale snapshot) | Playwright |
| 8 | Login, logout, and session list through the HTTP API | Playwright |

</details>

# Session

*Only identity may create, refresh, update, or destroy a session; every other caller may only read and validate it.*

## Problem

Identity and builder both need to know whether a user's session is valid, with very different needs. Identity writes sessions on login, on the client's refresh call, on profile or role changes, and on logout. Every service, including identity's own request middleware, only looks a session up and checks that it is alive. The store is split into two Redis credentials, one that can write and one that can only read, so a bug or compromise in any service cannot forge, extend, or delete another user's session. Redis holds the whole session snapshot, so authenticating a request needs no call to identity or Postgres.

## Architecture

Identity creates, refreshes, updates, and deletes sessions; every service, identity's own routes included, only looks them up. Identity reaches the store through its repository as the `identity` Redis user, everyone else through the shared reader as the `shine` user.

```mermaid
flowchart TB
    classDef indigo fill:#6366f122,stroke:#6366f1
    classDef teal fill:#14b8a622,stroke:#14b8a6
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef orange fill:#fb923c22,stroke:#fb923c
    classDef violet fill:#a855f722,stroke:#a855f7

    C["<b>Client</b><br/>signed session cookie: user id + key"]:::indigo

    subgraph Identity["identity: the only writer"]
        direction TB
        IR["Routes<br/>login, logout, delete user,<br/>session list, refresh"]:::blue
        IH["Handlers<br/>session, logout, delete user"]:::blue
        EV["Event subscriber<br/>user, role, link changes"]:::orange
        SS["SessionService"]:::blue
        RS["RedisSessionDb<br/>create, find, list, update, refresh, delete<br/>one Lua script or command each"]:::blue
    end

    PG[("<b>Postgres</b><br/>identity, roles, links")]:::violet
    R[("<b>Redis session store</b><br/>one hash per user<br/>per session: info, user snapshot,<br/>expiry, hard cap")]:::green

    subgraph Shared["shine-infra: every service"]
        direction TB
        CU["CheckedCurrentUser<br/>cookie signature, fingerprint"]:::teal
        SR["SessionStore<br/>read only lookup script"]:::teal
    end

    subgraph Builder["builder"]
        direction TB
        WS["Routes and WebSocket upgrade"]:::teal
        SC["Hub session checker<br/>every open socket, periodically"]:::teal
    end

    C -- "login, logout, refresh, delete" --> IR
    C -- "any request" --> WS
    IR --> IH --> SS --> RS
    IH -- "identity, roles, links" --> PG
    EV -- "update all, remove all" --> SS
    EV -- "identity, roles, links" --> PG
    RS -- "write<br/>as identity" --> R
    IR -- "authenticated routes" --> CU
    WS --> CU
    CU --> SR
    SC --> SR
    SR -- "read only<br/>as shine" --> R
```

| Data | Stored in | Written by | Read by |
|---|---|---|---|
| Identity, roles, links | Postgres | identity | identity: login, refresh, events |
| Session metadata, user snapshot, expiry, cap | Redis, one hash per user | identity, as `identity` | every service through `SessionStore`, as `shine`; identity's repository for refresh, list, and find |
| Raw session key | The client cookie only | identity, at creation | the cookie extractor; the store holds only its SHA-256 |

The Redis ACL enforces the split, not application code: the connection string alone decides what a caller can do.

## Session lifecycle

A session is alive until its expiry. Only refresh moves the expiry, and never past the cap fixed at creation.

```mermaid
stateDiagram-v2
    [*] --> Alive: create (login)
    Alive --> Alive: refresh, expiry = min(now + ttl, cap)
    Alive --> Alive: update of the user data, expiry unchanged
    Alive --> Expired: expiry reached (ttl elapsed, or the cap)
    Alive --> Removed: logout, a new login, identity deleted
    Alive --> Removed: revoked to make room, the user has too many sessions
    Expired --> Removed: pruned, or the whole hash expires
    Removed --> [*]

    note right of Expired
        every operation treats it as missing,
        reads fail and refresh fails
    end note
```

## Flows

### Create (login)

```mermaid
sequenceDiagram
    participant C as Client
    participant I as identity
    participant P as Postgres
    participant R as Redis

    C->>I: credential (login)
    I->>P: read roles and link state
    I->>I: random 128 bit key, only its hash is stored
    I->>R: create script (as identity)
    alt an entry with this key hash exists
        R-->>I: nothing
        I-->>C: 409 session key conflict
    else free
        R->>R: the user is at the limit: remove the sessions that expire first
        R-->>I: expiry = min(now + ttl, now + max age)
        I-->>C: signed cookie sid: user id, key, fingerprint
    end
```

The session cookie has no expiry of its own. The lifetime is the Redis expiry only.

A user holds at most `MAX_SESSIONS_PER_USER` sessions (20, a constant in `SessionService`, passed to the create script as an argument). When a login finds the user at the limit, the create script silently removes the sessions with the smallest expiry, which are the least recently refreshed, and then stores the new one. The owners of the removed sessions are not told: their next request or refresh fails with 401, as for an expired session. The script runs atomically, so the limit holds under concurrent logins.

### Request check

Every service runs the same check, and builder's hub runs it for each open WebSocket on every tick.

```mermaid
flowchart TD
    classDef red fill:#ef444422,stroke:#ef4444
    classDef green fill:#22c55e22,stroke:#22c55e

    Req["request with the sid cookie"] --> Sig{"signature valid?"}
    Sig -- no --> E1["401 unauthenticated"]:::red
    Sig -- yes --> Fp{"fingerprint matches the client?"}
    Fp -- no --> E2["401 session compromised"]:::red
    Fp -- yes --> Look{"lookup as shine: entry complete and not expired?"}
    Look -- no --> E3["401 session expired"]:::red
    Look -- yes --> Ok["current user from the stored snapshot"]:::green
```

### Refresh

`POST /api/auth/user/session/refresh` authenticates like any request, then reconciles the session with Postgres and extends it in one step.

```mermaid
sequenceDiagram
    participant C as Client
    participant I as identity
    participant R as Redis
    participant P as Postgres

    C->>I: POST refresh (session cookie)
    I->>R: lookup, read only (as shine)
    alt session is missing or expired
        I-->>C: 401 session expired
    else session is alive
        I->>P: read identity, roles, link state
        alt Postgres unreachable
            I-->>C: 503, the session is untouched
        else identity is gone
            I->>R: delete all sessions of the user (as identity)
            I-->>C: 401 session expired
        else identity exists
            I->>R: refresh script: user data and expiry (as identity)
            alt entry expired meanwhile, or stored without its cap
                R-->>I: nothing
                I-->>C: 401 session expired
            else refreshed
                R-->>I: stored metadata and new expiry
                I-->>C: 200 current user info
            end
        end
    end
```

The body is the fast mode of `GET /api/auth/user/info`, built from the session just written, with `sessionLength` and `remainingSessionTime` in seconds. The client schedules its next refresh from them and never compares timestamps with its own clock. The session cookie is unchanged.

### Expiry

```mermaid
flowchart LR
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef green fill:#22c55e22,stroke:#22c55e

    Create["create"]:::blue --> CapSet["cap = now + max age"]:::green
    Create --> ExpC["expiry = min(now + ttl, cap)"]:::green
    Refresh["refresh"]:::blue --> ExpR["expiry = min(now + ttl, cap)<br/>the cap stays as stored"]:::green
    Update["update of the user data"]:::blue --> ExpU["expiry unchanged"]:::green
    Read["any read"]:::blue --> ExpN["nothing changes"]:::green
```

### A session over time

The same session in four outcomes, with a 35 minute lifetime and a refresh every 30 minutes. The cap is shortened to one hour for the picture.

```mermaid
gantt
    dateFormat HH:mm
    axisFormat %H:%M
    section Active client
    Alive, each refresh moves the expiry 35 min on  :active, a1, 00:00, 95m
    Refresh                                         :milestone, 00:30, 0m
    Refresh                                         :milestone, 01:00, 0m
    section Idle client
    Alive until the expiry                          :active, b1, 00:00, 35m
    Expired, every read and refresh fails with 401  :crit, b2, 00:35, 30m
    section Cap reached
    Alive, refreshed once                           :active, c1, 00:00, 60m
    Cap reached, the next refresh gets 401          :crit, c2, 01:00, 30m
    section Identity deleted
    Alive                                           :active, d1, 00:00, 50m
    All sessions removed                            :milestone, 00:50, 0m
    Gone, reads and refresh fail with 401           :crit, d2, 00:50, 30m
```

Expiry is always the earlier of the lifetime and the cap; the other three outcomes end in the same 401.

### Removal and pruning

```mermaid
flowchart LR
    classDef orange fill:#fb923c22,stroke:#fb923c
    classDef blue fill:#0ea5e922,stroke:#0ea5e9

    subgraph Removal["removal, by identity"]
        direction LR
        Logout["logout, or a login while a session cookie is present"]:::blue --> One["this session is deleted"]:::orange
        LogoutAll["logout from all sites"]:::blue --> All["all sessions of the user are deleted"]:::orange
        Gone["identity deleted: account deletion, guest purge, user events, a refresh"]:::blue --> All
        TooMany["create while the user holds the maximum number of sessions"]:::blue --> Evict["the sessions that expire first are deleted, silently"]:::orange
    end

    subgraph Pruning["expired entries"]
        direction LR
        Own["refresh or update finds its own entry expired"]:::blue --> OwnDel["that entry is deleted"]:::orange
        List["create, session list, or a role, profile, or link event"]:::blue --> ListDel["all expired entries of the user are deleted"]:::orange
        Ttl["create and refresh raise the TTL of the user's hash"]:::blue --> TtlDel["the whole hash goes with the newest session"]:::orange
    end
```

### User data changes

A change in Postgres reaches the open sessions through an in-process event, best effort. Refresh is the backstop for any update the event misses.

```mermaid
flowchart LR
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef orange fill:#fb923c22,stroke:#fb923c
    classDef green fill:#22c55e22,stroke:#22c55e

    Edit["name or email update, role change, link or unlink"]:::blue --> Ev["event, in process"]:::blue
    Ev --> Upd["user data of every session of the user is rewritten from Postgres<br/>expiry unchanged, expired entries pruned"]:::green
    Del["identity deleted"]:::blue --> EvD["event, in process"]:::blue
    EvD --> Rm["all sessions of the user are deleted"]:::orange
    Miss["event failed or raced a login"]:::orange -. "stale until" .-> Rf["the next refresh of that session rewrites it, or it expires"]:::green
```

An event never extends a session: only refresh moves the expiry.

## Key rules

| Rule | Details |
|---|---|
| Only `identity` writes | `shine` can run the lookup script and nothing else. Redis checks every command a script calls against the caller's ACL, so it cannot write through a script either. |
| Reads never change a session | The shared reader, and identity's own lookups, neither extend nor prune. |
| Lifetime and cap | A session lives `service.sessionTtl` from its creation or last refresh, never beyond `identity.auth.authSession.ttlSessionMax` from its creation. A capped session just expires: every reader sees it gone, with the same 401 as a deleted session. |
| Refresh reconciles with Postgres | It rewrites the user data of its own session, so roles and flags are at most one refresh interval old, and a deleted identity cannot keep a session alive. The other sessions of the user refresh themselves. |
| A session without its cap is refused | Refresh cannot prove it is within bounds, so it treats it as expired. |
| The store owns the clock | The creation time and the expiry timestamps come from the Redis clock, as epoch milliseconds, and the expiries are compared only with it. The time left reported by the user info endpoint uses the identity clock, so it is off by the offset between the two. The session list returns the raw expiry. |
| A user holds a bounded number of sessions | At most `MAX_SESSIONS_PER_USER` (20). Creating a session over the limit silently removes the sessions that expire first, which are the least recently refreshed; their owners are logged out without notice. The create script does it atomically, so the limit is never exceeded. |
| Every store operation is atomic | One Lua script or one Redis command each, so an update or refresh cannot resurrect a session that was deleted or expired a moment earlier, and a reader never sees a half-written one. |
| Across stores it is not atomic | Roles read from Postgres and the session written to Redis are separate steps, so a session can briefly hold older data; role and profile events and the next refresh rewrite it. |
| A key hash is never reused | Create refuses any existing entry, expired or not. |
| Store contents never reveal a usable session key | The store holds only `SHA-256(raw key)`; see the security note below. |
| No key prefix | The ACL grants `session:*`, so the session `key_prefix` stays empty. |

## Config values

| Config key | Consumer | Credential |
|---|---|---|
| `identity.db.redisCns` | Identity's session repository | `identity` |
| `service.sessionRedisCns` | Shared session reader, used by identity and builder | `shine` |
| `service.sessionTtl` | Lifetime after creation or refresh, in seconds | none |
| `identity.auth.authSession.ttlSessionMax` | Maximum age since creation, in seconds (default 7 days) | none |

`service.sessionRedisCns` sits under `service`, so one `shine` credential covers every service. The Redis users and their rules are defined in `services/docker/redis/users.acl`; see [Service Configuration](../configuration.md#redis-acl-users-prod-flyio--upstash) for how they are applied locally, in CI, and on Fly.

## File map

| File | Role |
|---|---|
| `crates/shine-infra/src/session/session_store.rs` | `SessionStore`: the read-only lookup that runs as `shine`. |
| `crates/shine-infra/src/session/current_user.rs` | `CheckedCurrentUser` extractor: signed cookie, client fingerprint, then the lookup. |
| `crates/shine-infra/src/session/session_key.rs` | `SessionKey`: the raw key and its stored hash. |
| `crates/shine-infra/src/web/service_config.rs` | Declares `session_redis_cns` and `session_ttl`. |
| `services/identity/src/repositories/session/redis/redis_sessions.rs` | The session scripts that write: create, update, refresh, delete, list; runs as `identity`. |
| `services/identity/src/repositories/session/redis/redis_session_db.rs` | The repository handle: the connection, the lifetime, and the maximum age. |
| `services/identity/src/services/session_service.rs` | Session service over the repository. |
| `services/identity/src/handlers/user_session_handler.rs` | Builds sessions from Postgres state and runs the refresh. |
| `services/identity/src/routes/auth/api/sessions.rs` | Session list and the refresh endpoint. |
| `services/identity/src/routes/auth/auth_session.rs` | The session cookie, and revoking the session of a cookie. |
| `services/identity/src/app_config.rs` | Declares `ttl_session_max`. |
| `services/identity/src/repositories/db.rs` | Declares `redis_cns`, the `identity` connection string. |
| `services/builder/src/services/hub/tasks/session_checker.rs` | Periodic check of every open WebSocket through the shared reader. |
| `services/docker/redis/users.acl` | The Redis users and their key and command rules. |
| `services/config/common.mock.json` | `service.sessionRedisCns` and `service.sessionTtl` for test and local runs. |
| `services/identity/config/mock.json` | `identity.db.redisCns` and `ttlSessionMax` for test and local runs. |

<details data-agent="implementation">
<summary>Session key layout</summary>

One hash per user, with five fields per session, where `<h>` is the SHA-256 hex of the raw session key:

```text
session:{<shard>}:<user_id>
  <h>:info            immutable metadata: fingerprint, agent, country, region, city
  <h>:user            user snapshot: name, isEmailConfirmed, isLinked, roles
  <h>:expires_at      expiry, epoch milliseconds
  <h>:max_expires_at  hard end of the session, epoch milliseconds; the expiry is never set past it
  <h>:created_at      creation time, epoch milliseconds, from the Redis clock
```

`<user_id>` is the UUID without dashes. `<shard>` is the first byte of the user id modulo 64, two hex digits; Redis Cluster hashes only the part in braces, so all sessions of one user, and all users of a shard, share a slot. The shard count is part of the format. `info` and `user` are separate fields so an update replaces only `user` without decoding the roles. A session without `created_at` is not valid: every reader treats it as missing and the identity scripts remove it.

</details>

<details data-agent="implementation">
<summary>What each operation does to an entry</summary>

| Operation | Runs as | Effect | Removes expired entries |
|---|---|---|---|
| create | `identity` | Refuses an existing entry; writes the five fields; expiry and cap as in the expiry chart; raises the hash TTL | all of the user's expired entries, after the conflict check; then the entries that expire first while the user is at the session limit |
| find | `identity` | Reads one entry; nothing if expired | no |
| list | `identity` | Reads every entry of the user | all of the user's expired or incomplete entries |
| update of the user data | `identity` | Replaces `user`; expiry unchanged; returns the stored metadata | its own entry, if expired |
| refresh | `identity` | Needs the cap; replaces `user`; expiry = min(now + ttl, cap); raises the hash TTL | its own entry, if expired or without a cap |
| delete, delete all | `identity` | Removes the five fields of one entry, or the whole hash | not applicable |
| lookup | `shine` | Reads one entry; nothing if expired | no, it never writes |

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
| 1 | Create, find, update, remove, remove all; a key conflict, for a live or an expired entry, keeps the first (`session_service_test.rs`) | Rust, real Redis, as `identity` |
| 2 | The reader sees what identity writes, including an empty role list, an update, and a removal (`session_service_test.rs`) | Rust, `identity` writes, `shine` reads |
| 3 | A lookup leaves the stored expiry untouched; `shine` is refused writes and foreign keys, also inside a script (`crates/shine-infra/tests/session_store.rs`) | Rust, as `shine` |
| 4 | The hub check drops only connections whose session is invalid (`services/builder/src/services/hub/tests/lifecycle.rs`) | Rust, builder |
| 5 | Refresh extends a live session and rewrites its user data; an update keeps the expiry; refresh fails for an expired or removed session, removing the expired entry, and for a session without its cap (`session_service_test.rs`) | Rust, real Redis, as `identity` |
| 6 | A session never outlives the maximum age: creation and refresh clamp the expiry to it; a create removes the user's expired entries and keeps the live ones (`session_service_test.rs`) | Rust, real Redis, as `identity` |
| 7 | Refresh restarts the lifetime and returns the user info; it rewrites a stale snapshot from Postgres; it refuses and removes the session of a deleted identity; 401 without a session and for a logged out one (`tests/api-tests/identity/session_refresh.ts`, where minted sessions stand in for a deleted identity and a stale snapshot) | Playwright |
| 8 | Login, logout, and session list through the HTTP API | Playwright |

</details>

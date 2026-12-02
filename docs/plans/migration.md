# Client migration

Non-SDP notes. Not kept in sync with the code.

Changes of the services the clients (`client/web`, the Svelte app) have to follow. The service side is done unless
marked otherwise. No client code references these endpoints yet (`client/web/src` has no session refresh, token or
delete call).

## 1. Refresh the session from the client

**What changed.** A session no longer lives on use. Reads (every authenticated request, the builder session check) do
not extend it. Only `POST /api/auth/user/session/refresh` does, by `service.sessionTtl` (2100 s), and never past
`ttlSessionMax` (7 days) from the creation of the session. A client that never refreshes is logged out after
`sessionTtl`, an open builder WebSocket included. Design: [Session](../services/identity/session.md).

**Client work**
- [ ] Call the refresh endpoint on a timer while the user is active. The planned interval is 30 minutes, which fits
  `sessionTtl`; derive it from the `remainingSessionTime` of the answer rather than hard coding it.
- [ ] Use the answer, it is the current user info with the user data (roles, flags) taken from the database. Refresh
  is also how a role change reaches the client.
- [ ] `401` on refresh means the session is gone (expired, deleted identity, past the maximum age): drop the local
  user state and go to the login. Do not retry.
- [ ] `503` is transient: retry with backoff, the session is still valid until its expiry.
- [ ] Do not refresh in the background for an idle user, an idle session is meant to expire.

## 2. Delete user: CSRF token and the API change

**What changed.** `GET /auth/delete` is gone. The deletion is a form `POST`, protected by a session-bound token
(audit finding I3, fixed).

| | Before | Now |
|---|---|---|
| Request | `GET /auth/delete?confirmation=...&redirectUrl=...&errorUrl=...` | `POST /auth/delete`, `application/x-www-form-urlencoded` |
| Fields | query | form: `csrfToken` (required), `confirmation`, `redirectUrl`, `errorUrl` |
| Response | HTML page with a meta refresh | the same page; the client follows it as before |

**Token endpoint:** `GET /api/auth/user/csrf?purpose=delete-user`, credentialed (`sid` cookie), answer
`{ "token": "...", "ttl": 1800 }` with `Cache-Control: no-store`.
- `ttl` is a time to live in seconds, not a timestamp, so the client clock does not matter. Config `ttlCsrfToken`,
  default 1800 s. Request a new token when it elapses; do not cache it across sessions (it is bound to the session,
  a new login needs a new token).
- The only purpose today is `delete-user`; an unknown purpose is a `400`, no session a `401`.
- The origin of the client must be an allowed CORS origin of identity (credentialed, exact origin list): otherwise
  the browser does not hand the token to the page.

**Client work**
- [ ] Fetch the token when the delete dialog opens (not at page load), keep it in memory only.
- [ ] Submit a real HTML form `POST` to `auth/delete` (a top-level navigation, so the page and the cookie updates of
  the answer are processed by the browser) with the token in the hidden field `csrfToken`.
- [ ] Omit `redirectUrl` / `errorUrl` / `confirmation` when empty. An empty `redirectUrl=` does not parse as a URL
  and ends on the generic input error page.
- [ ] Handle the error pages (`errorType` in the error URL): `auth-invalid-csrf` (`403`, token missing, expired,
  of another session; fetch a new token and let the user retry), `auth-not-confirmed` (`409`),
  `auth-login-required`, `auth-input-error` (a field is missing or malformed).
- [ ] Anything else that links to `GET /auth/delete` has to change; the route answers `405`.

**Not migrated yet:** `GET /auth/logout` (`terminateAll`) and the guest / email login initiation are still GET, see
the checklist in [identity-security-audit.md](identity-security-audit.md). The same token mechanism (a new purpose)
is meant for them.

**Deployment.** `auth.csrfSalt` (at least 16 characters) has to be in the secrets of every stage before the new
identity build starts; the mock config has one.

## 3. Email login: `pendingUrl`

**What changed.** `GET /auth/email/login` takes a third, **required** URL, `pendingUrl`: where the user is sent once
the email is on its way, to wait for the login link. Until now the page redirected to `errorUrl` with
`errorType=auth-email-login` and a `202` problem, a success reported through the error path. That legacy answer is
gone, the `auth-email-login` error type does not exist any more.

| URL | Meaning |
|---|---|
| `redirectUrl` | where the user lands after the login is completed with the link of the email (embedded in the mail) |
| `errorUrl` | something went wrong, `errorType` tells what |
| `pendingUrl` (new, required) | the email is sent, proceed to the "check your inbox" page |

- The answer is a plain redirect page: no problem JSON, no `errorType`, no cookies set.
- `pendingUrl` goes through the same allow-list as the other URLs. A missing, malformed or not allowed value is
  rejected before any email is sent, with the `auth-input-error` page on the `errorUrl`.

**Client work**
- [ ] Send `pendingUrl` with every email login request, it is a required field now.
- [ ] Remove the handling of `errorType=auth-email-login`; the pending page is its own route.
- [ ] Keep handling `errorUrl` for real failures (invalid email, captcha, `auth-input-error`, ...).

## 4. Stream lifecycle: non-retryable subscribe failures

Context: the builder audit items C1, C2, C5, C8 and the "Desynced is a permanent error" policy in
[builder-security-audit.md](builder-security-audit.md). Today the web client retries every failure the same way:
`streamDesynced` and any `streamSubscribeFailed` become `Desynced` and the pixel-map experiment resubscribes after a
fixed 5 s, forever.

**Wanted.** The client tells apart what may heal from what never will, and stops asking when the request itself is
wrong (an unknown stream, no access).

| Signal from the server | Meaning | Client |
|---|---|---|
| `streamSubscribeFailed` `unauthorized` | the user may not open this stream | **terminal**, status `Rejected`, no retry; ends only on a user action or a new login |
| `streamSubscribeFailed` `rateLimited` | too many subscribes | retry after a short, jittered wait |
| `streamSubscribeFailed` `failed` | the server could not start the stream | retry with growing, jittered delay, a bounded number of tries, then terminal |
| `streamDesynced` | the worker gave up (retries exhausted, `Corrupt`, `Diverged`) | same long policy as `failed`; a `streamSync` resets the counter |
| close `4001` (replaced by a newer connection) | another tab or device took the connection | **do not reconnect**, show `replaced` (two tabs would replace each other forever) |
| close `4002` (session invalid) | the session is gone | **do not reconnect**, sign in again |
| close `4000`, `1001`, `1008` | transient or rate limited | reconnect with backoff |

**Server work**
- [ ] A subscribe for an invalid or unknown stream id gets no reply today (O6), so the client cannot tell it from a
  lost frame. Answer with a `streamSubscribeFailed` and a reason that is permanent (a new reason next to `failed`,
  `unauthorized`, `rateLimited`), and document the reasons in the protocol.

**Client work**
- [ ] Add the terminal `Rejected` status next to `Waiting`, `Live` and `Desynced` in `ClientStream`
  (`crates/shine-game/src/replica/client_stream.rs`), so the logic is testable in Rust and the TypeScript side only
  runs the timer.
- [ ] Map the failure reasons as in the table; jitter every retry, so the clients of an instance do not return at
  the same moment after a server side give up (C8).
- [ ] Read the close code in the hub (`websocket-stream-hub.ts` `onClose` takes no `CloseEvent` today); surface
  `replaced` and `sessionInvalid` to the UI instead of reconnecting (C5).
- [ ] Reset the stream to `Waiting` on reconnect and re-send the subscribe with backoff while a stream is `waiting`
  or `syncing` (C1, C5); reset the backoff after the first sync, not on every open (C2).
- [ ] Open question: the delays, the cap and the number of tries before the terminal state, and what ends it (a
  hub reconnect or a user action).

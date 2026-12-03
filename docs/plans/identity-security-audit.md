# Identity service: security and robustness audit

Non-SDP investigation notes. Not kept in sync with the code.

Fresh audit of `services/identity`: HTTP routes, auth handlers, services, PostgreSQL/Redis repositories, SQL migrations, the identity-specific OAuth2/OIDC/CAPTCHA/SMTP integrations, and directly used local `shine-infra` session-cookie extraction, permission, event-bus, web and DB-pool code. No Git commands were used. No repository documentation was used other than `docs/plans/builder-security-audit.md`, read only to match this report's format. No network, live system, install, build, clippy, or test was run.

**Status:** `NEEDS ATTENTION`. Five confirmed findings: two Medium and three Low. This is not a statement that the service is secure; see [Limitations](#limitations).

**Line numbers** are pointers into the current code tree and may drift.

## Summary

| ID | Sev | Area | Finding |
|----|-----|------|---------|
| I1 | Medium | session / deletion | A deleted identity can remain authenticated, for at most one session lifetime, through a Redis session after failed cleanup or a delete-vs-login race |
| I2 | Low | authorization / concurrency | Revoked roles can remain effective, until the next refresh or the session end, in a stale Redis session snapshot after event failure or role-change-vs-login race |
| I4 | Medium | resource use / persistence | Expired token rows accumulate without bound and an authenticated endpoint returns the full list |
| I5 | Low | resource use / authentication | Supplying an Authorization header to role APIs triggers a costly bcrypt check before permissions are decided |
| I6 | Low | configuration / cookies | The startup check that the auth host shares the cookie domain is a plain suffix match, and the cookie domain is the last two labels of the home host |

**Session model** (see [Session](../services/identity/session.md)): sessions are written only by atomic scripts and only refresh extends them (by `service.sessionTtl`, 2100 s, never past `ttlSessionMax` from creation). Refresh reconciles roles and flags with PostgreSQL and removes the sessions of a deleted identity. I1 and I2 are what remains: a stale or deleted-identity session authenticates until its expiry or next refresh (at most `sessionTtl`), and event failures are only logged. Closing the window needs an invalidation barrier (a per-user version or tombstone checked by the create script and the reader).

---

## Authentication, authorization and session state

### I1. Deleted identities can remain authenticated through cached Redis sessions (Medium)

**Where:** `services/identity/src/services/user_service.rs:96-101`; `services/identity/src/main.rs:31-42`; `services/identity/src/handlers/delete_user_handler.rs:86-98`; `crates/shine-infra/src/session/current_user.rs`; `crates/shine-infra/src/session/session_store.rs`.

Account deletion deletes the PostgreSQL identity and then publishes an in-process `UserEvent::Deleted`. The subscriber removes the user's sessions; its errors are only logged. The deletion handler also calls `remove_all`, whose error is likewise only logged while deletion still returns success. Redis sessions are not part of the PostgreSQL cascade.

There is also an ordering race with a healthy Redis: login reads identity/role information before storing its session (`CredentialHandler::establish` → `UserSessionHandler::create_user_session`). Deletion can commit and its handler can remove all existing sessions after those reads but before the in-flight login writes its session, so the login establishes credentials for the already-deleted identity.

`CheckedCurrentUser` validates the cookie against Redis only and does not confirm the identity in PostgreSQL. A surviving session authenticates until its expiry or its next refresh (which finds the identity missing, removes all its sessions and answers 401): at most `sessionTtl`.

**Impact:** A deleted account can authenticate with cached permissions, potentially including `SuperAdmin`, in identity and any service trusting the shared session store, for up to `sessionTtl`.

**Fix:** The invalidation barrier above, durable cleanup/retry, and no "deletion complete" report while authorization-bearing sessions may remain valid.

### I2. Revoked roles can remain effective in cached session snapshots (Low)

**Where:** `services/identity/src/services/role_service.rs:41-46`; `services/identity/src/main.rs:31-42`; `services/identity/src/handlers/user_session_handler.rs`; `services/identity/src/repositories/session/redis/redis_sessions.rs`; `crates/shine-infra/src/session/current_user.rs`.

Role removal updates PostgreSQL and publishes `UserEvent::RoleChange`; the subscriber refreshes the user's sessions and its errors are only logged. All route permission checks use the roles of the Redis snapshot. A login racing the role change can read the old roles, and the refresh scan can finish before that login writes its session, which then keeps the old roles with no version check to fail closed.

**Impact:** A removed `SuperAdmin` or other privileged role can stay effective until the next refresh (30 minutes by the client schedule) or the session expiry, at most `sessionTtl`.

**Fix:** The invalidation barrier: couple role and session versions so a newly created session cannot carry a version older than the role change, and fail closed on a stale snapshot.

---

## Other state-changing page GETs

A route-by-route method review found no other GET page that performs an irreversible identity deletion. There are, however, other GETs with side effects worth tracking. The account deletion itself is a form `POST` with a session-bound CSRF token (`GET /api/auth/user/csrf`, purpose and ttl bound), the mechanism to reuse for the routes below:

| Route | Reachable side effect | Assessment |
|---|---|---|
| `GET /auth/logout` (`services/identity/src/routes/auth/pages/logout.rs:26-61`; `services/identity/src/handlers/logout_handler.rs:45-92`) | Removes the current Redis session and access token. With `terminateAll=true`, removes all sessions and non-API tokens. | Similar unsafe-method/logout-CSRF concern. Recommend requiring POST; protect `terminateAll` with CSRF validation and explicit intent. Its impact is forced logout / availability rather than account deletion. PostgreSQL token revocation followed by Redis session revocation is an acceptable cross-store order; if Redis cleanup fails, preserve the current session/cookies so the user can retry. |
| `GET /auth/guest/login` (`services/identity/src/routes/auth/pages/guest_login.rs:25-78`) | Creates a guest identity, access token, and session after CAPTCHA validation. | Side-effecting login/registration navigation. Keep the CAPTCHA gate and consider POST if the client flow permits; this audit did not confirm a bypass of CAPTCHA. |
| `GET /auth/email/login` (`services/identity/src/routes/auth/pages/email_login.rs:32-94`) | Can create an identity, create a login token, and send email after CAPTCHA validation. | Side-effecting login initiation. POST is semantically cleaner and avoids surprise state changes from navigation; no CAPTCHA bypass was confirmed in this pass. |
| `GET /auth/{provider}/login` for OAuth2/OIDC (`oauth2_login.rs`, `oidc_login.rs`) | After CAPTCHA, may revoke existing browser session/access token and write an external-login cookie before redirecting to the provider. | Browser-navigation flow by design. Assess session-revocation/forced-login behavior with the client; do not blindly change provider callbacks, which are GET return routes protected by state/PKCE (and OIDC nonce). |
| `GET /auth/{provider}/link` and provider `/auth` callbacks | Link initiation writes signed transient flow state; callback completes the link after state/PKCE validation. | Linking is a persistent mutation only at the callback, whose state is bound to the signed external-login cookie. No additional confirmed CSRF defect found in this targeted pass. |

**Remember for the follow-up:**
- [ ] Convert logout to POST; require a CSRF token (new `CsrfPurpose`) and explicit intent for `terminateAll`.
- [ ] For `terminateAll`, revoke PostgreSQL long-lived/non-API tokens first, then Redis sessions. If Redis cleanup fails, do not revoke the current session or clear its cookies; return failure so the still-authenticated user can retry. Cross-store atomicity is not required for this sequence.
- [ ] Decide whether guest/email login initiation should use POST; keep CAPTCHA validation in either method.
- [ ] Retain GET for OAuth/OIDC provider callbacks unless the protocol/client integration is deliberately redesigned.

## Persistence and resource use

### I4. Expired token rows accumulate without bound and listing is unpaginated (Medium)

**Where:** `services/identity/src/repositories/identity/pg/pg_tokens.rs:109-117,134-139`; token creation `services/identity/src/routes/auth/api/tokens.rs:116-158`; token listing `services/identity/src/routes/auth/api/tokens.rs:253-266`.

An authenticated user can repeatedly create `Persistent` or `SingleAccess` tokens. Each creation inserts a new PostgreSQL row with an expiry, but `ListByUser` fetches every row for the user and neither filters expired rows nor imposes a limit. The scoped repository and route paths contain no expiry purge; token deletion is otherwise explicit, single-use consumption, replacement of unique email tokens, or identity cascade. Listing materializes and serializes the complete set.

**Impact:** Repeated token creation can cause ongoing PostgreSQL row/index growth and make token listing consume increasingly large database, memory and response resources. A single user's list operation can eventually become expensive even after all their tokens have expired.

**Guards checked:** Per-token TTL has configured upper limits, but there is no token-count cap, expiry cleanup, pagination or bounded result. Token listing has no limit in SQL or service code.

**Fix:** Purge expired rows, enforce a per-user active-token cap, and paginate/bound listing.

### I5. Role API header verification permits authenticated CPU amplification (Low)

**Where:** `services/identity/src/routes/identity/api/user_roles.rs:70-93,121-143,182-205`.

The add/get/delete role routes accept an optional Bearer header and, when the master-key hash is configured, call `bcrypt::verify` before returning either success or a missing-permission response. Any authenticated user can send a syntactically valid but incorrect Bearer token and force that expensive password-hash verification on each request, even though their cookie session lacks the role permission. The route code has no rate limit or bounded concurrent verification. Common middleware has CORS/security headers and in-flight telemetry, not a per-user request throttle.

**Impact:** A low-privilege authenticated client can consume disproportionate CPU on the identity service by repeatedly invoking these routes with an Authorization header. Severity is Low because it requires an authenticated account and the actual impact depends on deployment-level request controls that were outside this audit's scope.

**Guards checked:** A valid current-user session is required; bcrypt errors fail closed; incorrect credentials do not grant role permissions. These checks do not avoid the hash computation or bound its frequency.

**Fix:** Apply request throttling/concurrency limits before bcrypt verification, or use a dedicated API-key authentication path that rate-limits verification attempts.

---

## Configuration

### I6. The cookie domain check is a loose suffix match (Low)

**Where:** `services/identity/src/routes/auth/auth_session_meta.rs`, `AuthSessionMeta::from_config` (the `ends_with` check and the cookie domain derivation). The code is older than the session refactor, it was `AuthSession` before.

The session cookie is set for the "common domain" of the application: the last two labels of the host of `homeUrl`. At startup the service checks that the host of `authBaseUrl` belongs to it with `auth_domain.ends_with(&domain)`. That is a plain string suffix, not a label boundary: with the common domain `example.com` the host `auth.notexample.com` passes. The two-label rule is also wrong for multi-label public suffixes (`co.uk`: the cookie domain would be `co.uk`, which browsers reject).

**Impact:** Only a misconfiguration is let through, and both values are operator-controlled and read once at startup. A mismatching `Domain` cookie attribute is rejected by the browser, so the practical effect is cookies that never stick, not an authentication bypass. It matters if the check is ever relied on as a control, for example with a configuration that is built from less trusted input.

**Guards checked:** Both inputs come from the service configuration, no request data reaches the check. The cookies are `Secure`, `HttpOnly` and signed whatever the domain is.

**Fix:** Compare on a label boundary after lowercasing both sides (`auth_domain == domain || auth_domain.ends_with(&format!(".{domain}"))`). Derive the registrable domain with the Public Suffix List, or take the cookie domain from the configuration explicitly, if multi-label suffixes have to be supported.

---

## Limitations

- Findings involving Redis cleanup/refresh describe code-level failure and race behavior; deployment-level retry, request limits, or external invalidation not represented in the reviewed source may change exposure.
- The token-growth issue requires continued authenticated token creation; no service-side quota or expiry janitor was found in the scoped code.
- The bcrypt amplification issue's operational impact depends on request throttling outside the identity source reviewed here; no such source-level throttle was found.
- This was a manual static audit, not a scanner or runtime verification. A lack of findings in other areas is not evidence those areas are defect-free.

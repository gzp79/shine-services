# User flagging and service-to-service reporting

Status: plan (high level, not kept in sync with code).

## Goal

Services that see abusive behavior (rate-limit violations, malformed packets) report it to identity. Identity records
a per-user flag and decides at login time whether the user is allowed in. A banned user is redirected to a banned page.
Reporting services only report; identity owns the decision and the consequences.

## Parts

1. Service-to-service (s2s) channel: builder -> identity, internal only.
2. User flag storage in identity.
3. Ban policy evaluated at login (and session refresh).
4. Banned page.

## 1. s2s channel

- Internal routes live under an `/internal/` prefix on identity.
- Callers send a shared secret in a header (e.g. `X-Internal-Key`); identity compares it in constant time and rejects
  anything else. The key is never logged above `trace`.
- The secret is injected into both services through compose/env (docker secret or env file kept out of git), not
  generated per process: builder and identity are separate processes and both must know it. Rotation = redeploy.
- The key is required in local dev as well (default dev value), since there is no nginx/docker network there.
- Network isolation is the primary control, the key is the second layer:
  - builder calls identity directly over the docker network, not through public nginx;
  - identity's port is `expose`d, not published;
  - nginx has no route for `/internal/*` (404/403) and strips the key header from public requests;
  - nginx never injects the key; the caller holds it.
- Reports are fire-and-forget from builder (bounded queue, batched per burst), so a slow or down identity never blocks
  the hot path. Losing a report is acceptable; no retry/durability.
- The reported user id must come from a validated session, never from client input.

## 2. User flag storage

One row per user in a `user_flags` table; one counter column per reason (new reason = new column, for simplicity).

| Column | Meaning |
|---|---|
| `user_id` | primary key, FK to the identity |
| `rate_limit_count` | accumulated rate-limit violations |
| `malformed_count` | accumulated malformed-packet violations |
| `last_flagged_at` | time of the latest report |
| `updated_at` | bookkeeping |

- The report endpoint upserts: increments the counter of the reported reason by the reported count and sets
  `last_flagged_at`.
- Reporters send aggregated counts (one report per burst), not one per rejection, to avoid write amplification.
- Optional later: a `forgiven_at` / reset for admin unban.

## 3. Ban policy at login

- A policy service (one unit, called from the authentication handler) reads the user's row and returns
  `Allowed` or `Banned { until }`.
- It scores the counters with per-reason weights and maps the score to a duration (hours, a day, ...); `until` is
  derived from `last_flagged_at` + duration, so a ban expires lazily with no background job.
- Thresholds and weights are config, tunable without a migration.
- Enforced on every login method (email, OAuth2, OIDC) and on session refresh, through a single
  `validate_not_banned()?` gate returning the redirect response.
- When a report pushes a user over the threshold, identity also revokes the user's sessions, so builder reacts only
  through its normal "session no longer valid" flow.

## 4. Banned page

Static page showing the ban expiry. Shown only for an identified user (post credential check), not for pre-auth
attempts, so it does not reveal that an account exists.

## Open questions

- Counter decay: counters only grow. Options: reset when the last flag is older than a window, or decay on write.
  Needs a decision before the policy is defined.
- Long-lived websockets on builder: revoking the session only helps if builder re-validates it. Check how often it
  does today; otherwise accept the delay or add periodic re-validation.
- Identity has no rate limiting yet; limiting identity's own endpoints is a separate prerequisite.
- Pre-auth abuse (keyed by IP or target email) is out of scope here: flagging by email would let an attacker ban a
  victim. Use plain throttling for it.
- Admin tooling to unban/inspect flags.

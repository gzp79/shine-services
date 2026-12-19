# Shine Services

Rust workspace with identity/builder services. Stack: Axum, PostgreSQL, Redis, Tokio.

## Local Development
Running services and tests: invoke the `/local-development` skill first.
- **Windows**: use PowerShell for env vars with `--` (bash unsupported)

## Architecture

**Clean Architecture Layers**: Routes → Handlers → Services → Repositories

| Layer | Responsibilities | Does NOT |
|-------|------------------|----------|
| **Routes** | HTTP extraction, validation, response formatting | Business logic, DB access |
| **Handlers** | Orchestrate services and other handlers into app workflows, cross-cutting concerns | Direct DB/HTTP concerns |
| **Services** | Business logic, one unit per domain concept | HTTP concerns, orchestration |
| **Repositories** | Data access (database and cache stores) | Business logic, validation |

**Key Concepts:**
- **Handler Composition**: Handlers encapsulate complex cross-service workflows (e.g. a login handler coordinates token validation, session management and credential issuing) and compose other handlers
- **Dependency Injection**: AppState provides centralized access to services and handler factories, enabling testability and loose coupling
- **Service Granularity**: Each service has a single responsibility to maximize reuse and minimize coupling

## Critical Patterns

### Separation of Concerns
**Goal**: Keep each layer focused on its responsibility
- Routes extract/validate HTTP, Handlers orchestrate, Services implement logic, Repositories access data
- **Why**: Testability, reusability, clarity about where to make changes
- **Example**: Route validates the request, Handler calls multiple Services, Services don't know about HTTP

### Multi-Method Auth Strategy
**Goal**: Support different auth contexts flexibly (query params, headers, cookies, sessions)
- **Why**: Different clients (browsers, APIs, mobile) need different auth mechanisms
- **Example**: one authentication handler offers a method per auth context (query token, header, cookie, session refresh), routes choose the appropriate one per endpoint
- **Pattern**: When adding endpoints, consider which auth method fits the client's capabilities

### Validation with Early Returns
**Goal**: Fail fast and show meaningful errors without nested logic
- **Why**: Security checks shouldn't be bypassed; users need clear error messages
- **Pattern**: Validation gates return `Result<(), R>` or `Result<T, R>` where `R` is the response to show; the caller propagates it with `?`
- **Usage**: `let query = req.validate_query(query)?;` and, for a fallible call, a small extension trait on `Result` that converts the error into the response (`risky_call().await.or_page(&req)?`)
- **Apply to**: Any flow with multiple preconditions (pages, API endpoints)

### Email as Universal Login Credential
**Goal**: Users can log in with email regardless of signup method (email, OAuth2, OIDC)
- **Why**: Better UX - users shouldn't need to remember "did I sign up with Google or email?"
- **Implementation**: External logins must validate and store emails
- **Pattern**: `.filter(|e| e.validate_email()).map(|e| (e.as_str(), false))`
- **Critical**: Validation prevents invalid emails, storage enables future email login

### Log & Trace Levels
**Goal**: Each level has one audience, so prod logs stay actionable and sensitive data stays out of them.

| Level | Use for | Enabled |
|---|---|---|
| `trace` | Very detailed output; the only level that may log potentially sensitive data (tokens, emails, queries) | Never in prod |
| `debug` | Verbose detail for common local runs | Local |
| `info` | Context to find root causes in prod | Prod |
| `warn` | Things that may need attention in prod | Prod |
| `error` | Something unexpected that should be fixed (usually a bug) | Prod |

- Sensitive data: `trace` only.
- Spans follow the same levels; per-tick logs/spans: `debug` or below.
- Use `tracing::*!`, not `log::*!`; convert `log::` calls when touching them. Keep: `log::` self-test lines (`telemetry_service.rs`, `web_app.rs`), `LogTracer`, and `crates/shine-game` (must stay wasm-logger compatible).

## Agent Conventions

### Rust crate docs
Look up crate API, features, and versions on docs.rs (`https://docs.rs/<crate>/latest/<crate>/`) rather than guessing.

### Skills
Project skills live in `.claude/skills/`; `sdp` comes from the `shine-skills` plugin (shine ai-tools). Invoke before working in a domain.

| Skill | When |
|---|---|
| `client-web-architecture` | any file under `client/web/src/`, `client/stream-client` or `client/game-bindings` |
| `service-architecture` | adding/reviewing routes, handlers, services, or repositories |
| `mesh-topology` | world/chunk/hex geometry |
| `shine-skills:sdp` | **larger features or architectural changes**, or when explicitly asked to write/sync/update a design doc — keeps the design doc and code in agreement; detects which side is ahead (write doc / write code from doc / sync doc from code). Skip for small additions, helpers, or narrow changes to existing code; not required before writing code |
| `local-development` | run services locally |
| `rust-test-writing` | adding or modifying a `*_test.rs`, `tests/` dir, `src/testing/`, a testing crate or a test-only helper in `services/` or `crates/`; clippy with and without the test cfg; also `crates/shine-game/tests/replica/` (cross-validated with TS, see `docs/client/stream-client.md`) |
| `api-test-writing` | writing or modifying tests under `tests/api-tests/` or `tests/mock-tests/`, or deciding whether a test belongs in Playwright (contract: happy path + HTTP-layer gates) or Rust (behavior: edge cases, faults, timing) |

### Design docs
Markdown files under `docs/<domain>/`. Domain subfolders:

| Domain | Path |
|---|---|
| web game client | `docs/client/web/` |
| identity service | `docs/services/identity/` |
| core game | `docs/core/game/` |
| cross-cutting | `docs/shared/` |

Docs are human-readable Markdown (GitHub-rendered, Mermaid diagrams) + agentic extensions: `<details data-agent="implementation|test|security|…">` blocks (collapsed by default) carry implementation notes, test plans, and other detail targeted at agents. Format conventions: the `shine-skills:sdp` plugin skill (`references/conventions.md`).

SDP design docs live under `docs/<domain>/`. `docs/plans/` holds non-SDP docs for future investigations (not kept in sync with code). Everything else agent-produced is scratch — see below.

### Scratch & temp files
`temp/` (gitignored) is the scratch area for AI agents. Put anything not meant for git here, so the user can track what's going on without it polluting the working tree or getting auto-committed:
- Plans and non-SDP designs (freeform markdown, drafts) — a design becomes a committed doc only when written as an SDP doc under `docs/`
- Background task / subagent output, logs, review notes, todo scratch, and other transient artifacts

Default any such file to `temp/`. Do not write scratch into `docs/`, source dirs, or the repo root.

## Type-Level Flow Control
**Goal**: Use Rust's type system to encode "continue vs error" and "success vs failure" in function signatures
- **Why**: Compiler enforces error handling; impossible to forget checks; intent is clear from signature
- **Patterns**:
  - `Result<(), R>`: Validation gates - `Ok` means "precondition passed, continue", `Err(response)` means "show error, stop"
  - `Result<T, R>`: Extraction with fallback - `Ok(value)` means "got data, continue", `Err(response)` means "show error, stop"
  - `&self` vs consuming `self`: Read-only vs state transition - consuming prevents reuse after state change
- **Benefit**: Validation chains are readable and safe: `req.validate_x()?;`

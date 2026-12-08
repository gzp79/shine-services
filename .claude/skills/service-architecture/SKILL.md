---
name: service-architecture
description: >
  Architecture guide for Rust services (identity, builder) in shine-services.
  Use when adding or modifying routes, handlers, services, or repositories —
  or reviewing any code under services/. Covers layer responsibilities,
  handler struct patterns, AppState wiring, and trait/concrete-type rules.
---

# Service Architecture

Clean architecture: Routes → Handlers → Services → Repositories/Integration, with `settings` as a shared normalized configuration module.

The examples use an imaginary order service (`OrderHandler`, `ProductService`, `OrderDb`, ...) to stay independent of
any one service of the workspace; replace the names with the ones of the service you work on.

## Layer responsibilities

| Layer | Responsibility |
|---|---|
| **Models** | The shared vocabulary of the service: domain data, error enums, events. May define their own wire or storage format |
| **Routes** | HTTP extraction, validation, response formatting, the request/response shapes of a single endpoint |
| **Handlers** | Borrow services/handlers and orchestrate app workflows |
| **Services** | Owning, flat application logic units, one per domain concept (`ProductService`, `StockService`, ...) |
| **Repositories** | **DB-oriented persistence only** (`PgOrderDb`, `RedisCacheDb`, ...) |
| **Integration** | Third-party adapters/clients (mailer, captcha, payment provider, ...) |
| **Settings** | Normalized/validated runtime configuration (`<Service>Settings`) |

## What is a model

A model is a type that more than one layer shares, or that crosses a service boundary. It owns its representation, so
it may derive `Serialize`/`Deserialize`/`ToSchema` and implement `From<_> for Problem`, and the routes use it as it is.
That representation is a **contract**: a wire format for the clients, or a storage format (for example the session
snapshot in Redis that another service reads). Once it exists, change it only compatibly.

- **Models depend only downward.** A model never needs `AppState`, the config, an HTTP extractor, cookie settings or a
  service. Serde, `ToSchema` and `Problem` are fine; reaching up into the application is not. This is why transport
  state such as a cookie jar with its settings is not a model.
- **Error enums are models**, with their `Problem` mapping. An aggregate error (one that wraps the errors of several
  layers) is a model only if all the errors it wraps are models too.
- **Single-endpoint shapes are not models.** Query and form parameters, request bodies and responses used by one route
  stay in that route's file; they are that endpoint's wire contract and may contain models.
- Rule of thumb: used by a service, a handler or a repository, or wrapped by such a shared type → model. Used by routes
  only → not a model: a type of the route's own file, or a service when it is logic (for example the mapping of roles
  to permissions is a service, not a model).

## Config naming convention

- `*Config`: raw loaded config (serde/env/file input shape)
- `*Settings`: selected/validated/compiled runtime values (for example compiled `Regex`, parsed `Url`, derived lists)

## Handler struct: borrow services, generic over DB types

Handlers are generic over the database type(s) they need. Each service field is a
shared borrow `&'a Service<DB>`.

```rust
pub struct OrderHandler<'a, ODB>
where
    ODB: OrderDb,
{
    product_service: &'a ProductService<ODB>,
    stock_service: &'a StockService<ODB>,
}

impl<'a, ODB> OrderHandler<'a, ODB>
where
    ODB: OrderDb,
{
    pub fn new(product_service: &'a ProductService<ODB>, stock_service: &'a StockService<ODB>) -> Self {
        OrderHandler { product_service, stock_service }
    }
}
```

When a handler composes another handler, include it as a field of the same lifetime:

```rust
pub struct CheckoutHandler<'a, ODB, CDB>
where
    ODB: OrderDb,
    CDB: CacheDb,
{
    order_handler: OrderHandler<'a, ODB>,
    cart_handler: CartHandler<'a, ODB, CDB>,
    product_service: &'a ProductService<ODB>,
    // ...
}
```

**Never store `&'a AppState` as a field.** Replace with the specific service borrows
the handler actually uses.

## AppState factory methods: always concrete types

Each handler gets a factory method on `AppState` colocated in the handler's own file
(in an `impl AppState` block at the bottom). Return types must name concrete DB types —
never `impl OrderDb` or `impl CacheDb`.

```rust
// CORRECT
impl AppState {
    pub fn order_handler(&self) -> OrderHandler<'_, PgOrderDb> {
        OrderHandler::new(self.product_service(), self.stock_service())
    }

    pub fn cart_handler(&self) -> CartHandler<'_, PgOrderDb, RedisCacheDb> {
        CartHandler::new(
            self.product_service(),
            self.stock_service(),
            self.price_service(),
            self.cache_service(),
        )
    }
}

// WRONG — impl Trait in return position creates an opaque type that won't
// unify with concrete types when the handler is composed with other services
impl AppState {
    pub fn order_handler(&self) -> OrderHandler<'_, impl OrderDb> { ... }
}
```

**Why:** When a handler is composed inside another handler that also takes
`&ProductService<PgOrderDb>`, the compiler must unify `ODB`. An opaque `impl OrderDb`
from one factory won't unify with `PgOrderDb`, causing type errors. Concrete types
make this work.

## AppState accessors: concrete and explicit

```rust
pub fn product_service(&self) -> &ProductService<PgOrderDb> { &self.0.product_service }
pub fn stock_service(&self) -> &StockService<PgOrderDb> { &self.0.stock_service }
pub fn cache_service(&self) -> &CacheService<RedisCacheDb> { &self.0.cache_service }
pub fn settings(&self) -> &OrderSettings { &self.0.settings }
pub fn payment_client(&self) -> &PaymentClient { &self.0.payment_client }
```

`impl Trait` is acceptable only for accessors that construct a value on the fly (not a
reference to a stored field), e.g. `MailerService::new(...)`.

## File locations

| Thing | Location |
|---|---|
| Handler struct + `impl AppState` factory | `services/<service>/src/handlers/<name>_handler.rs` |
| Handler export | `handlers/mod.rs` |
| Service | `services/<service>/src/services/<name>_service.rs` |
| Settings | `services/<service>/src/settings/mod.rs` |
| Integration adapters | `services/<service>/src/integration/**` |
| Repository trait (DB only) | `services/<service>/src/repositories/<name>_db.rs` |
| Route | `services/<service>/src/routes/<name>.rs` |

## Call sites

Routes construct handlers via the factory:

```rust
// CORRECT
let result = state.order_handler()
    .place_order(&state, ...)
    .await;

// WRONG
let result = OrderHandler::new(&state)
    .place_order(&state, ...)
    .await;
```

## Repositories are cheap cloneable handles

Repository types (`PgOrderDb`, `RedisCacheDb`, …) must be **cheap to clone**, and
their repository trait (`OrderDb`, `CacheDb`) must have `Clone` as a supertrait:

```rust
pub trait OrderDb: Clone + Send + Sync {
    fn create_context(&self) -> impl Future<Output = Result<impl OrderDbContext<'_>, OrderError>> + Send;
}
```

Implement the concrete type as a thin `Arc<Inner>` wrapper (pool + prepared statements +
config live in `Inner`) so cloning is a refcount bump:

```rust
struct Inner { client: PGConnectionPool, /* prepared statements, config */ }

#[derive(Clone)]
pub struct PgOrderDb(Arc<Inner>);
```

**Why:** Services own their DB (`ProductService<DB>` takes `DB` by value), and several
services share the *same* store. Construct the repository **once** in `AppState::new`,
then `.clone()` it into each service:

```rust
let order_db = PgOrderDb::new(postgres_pool, &config_db.options).await?;
let product_service = ProductService::new(order_db.clone(), ...);
let stock_service   = StockService::new(order_db.clone());
let price_service   = PriceService::new(order_db.clone(), ...);
let report_service  = ReportService::new(order_db, ...);
```

Constructing a fresh repository per service re-runs one-time setup (e.g. registering
the same prepared statements under new ids in the pool-wide statement builder), wasting
resources and duplicating work on every pooled connection. One construction + cheap
clones avoids that.

## Type-level flow control

Use the signature to say "continue vs stop", with `R` the response a flow shows when it stops (an error page, an error
response, ...):

| Type | Meaning |
|---|---|
| `Result<(), R>` | Validation gate — `Ok` = continue, `Err(response)` = show error and stop |
| `Result<T, R>` | Extraction — `Ok(value)` = continue, `Err(response)` = show error and stop |
| Consuming `self` | State transition — prevents reuse after state change |

Usage: `let query = req.validate_query(query)?;`. A route and the handlers it calls return the same `Result<R, R>`, so
the whole chain propagates with `?`. To turn the error of a fallible call into the response, use a small extension trait
on `Result` (`risky_call().await.or_page(&req)?`) instead of a `match` with an early `return`.

Dependencies point down only: routes → handlers → services → repositories, and nothing below `routes` imports from
`routes`. Types that both routes and handlers use therefore live in `handlers/` (the response type, its renderer, the
`Result` extension traits) or in `models/` (the error enums, which already carry their `From<_> for Problem` mapping,
and the per-request session state with its cookie wire format and the results of the authentication flows). A model
never reads the configuration: whatever it needs from it comes in as plain values (for example the cookie scopes), and
the code that reads the configuration lives in the routes. Only the per-request helper that works on HTTP extractor types (the validation gates over
the query, form and headers) stays in `routes/`; it reaches the shared types through a small trait in `handlers/`.

## Imports

- One `use crate::{...}` block per file, not a `use crate::a::b;` followed by `use crate::{...}`. An import under
  `#[cfg(test)]` is the exception, it is its own statement.
- Imports that share a prefix are merged into one use tree (`axum_extra::{headers::{...}, typed_header::{...}}`), not
  written as two statements. This holds inside the `crate` block as well
  (`repositories::identity::{pg::{A, B}, C}`, not two `repositories::identity::...` entries).
- No `use super::...` outside test files: non-test code uses the absolute `crate::` path. Exception: in a `mod.rs` and
  in `main.rs` (the module root) `use self::{...}` of the child modules is fine and preferred.

## Span fields

- **Request-wide field** (e.g. user id, login method, client fingerprint) set from code that doesn't own the request span: record on `RequestSpan::from_extensions(&parts.extensions)` (`shine_infra::telemetry`), not `Span::current()`. Declare the field as `Empty` in `make_span_from_request`, otherwise the record is silently dropped.
- **Operation field**: declare it on the operation's own `#[instrument]` span and record with `Span::current()`.

## Summary of rules

| Rule | Reason |
|---|---|
| Handlers borrow services, not `AppState` | Decouples handler from full state; makes dependencies explicit |
| Handlers may compose other handlers | Keeps higher-level workflows reusable while preserving borrowed dependencies |
| Services are owning and flat | Keeps reusable app logic cohesive; avoids hidden orchestration chains |
| Repositories are DB-only | Prevents persistence abstractions from becoming generic "infra" buckets |
| Repositories are cheap cloneable handles (`Arc<Inner>`, `Clone` supertrait); construct once and clone into services | Lets multiple owning services share one store; avoids re-running one-time setup like prepared-statement registration |
| Integrations hold third-party adapters | Keeps external API concerns separate from DB repositories |
| Settings module stores normalized runtime config | Separates raw config loading from runtime-safe values |
| Generic over the repository trait bounds (`ODB`, `CDB`, ...) | Keeps handlers testable and DB-agnostic in their own logic |
| Factory on `AppState` returns concrete types | Prevents opaque-type unification errors when composing handlers |
| Factory colocated in handler file | Easy to find; keeps construction logic next to the struct |
| `impl <Repository trait>` banned in `impl AppState` factory returns | See concrete types row above |
| Gates and handlers return `Result<_, R>` and propagate with `?` | One flow-control shape, no hand-written early returns |
| Shared types are models and depend only downward; single-endpoint request/response shapes stay in the route | Keeps one owner for each wire/storage contract and no upward imports |

## Ref docs

| Doc | Load when |
|---|---|
| `docs/services/identity/email-normalization.html` | working on email validation, normalisation, or login credential logic (identity) |
| `docs/shared/db-migrations.md` | adding or reviewing database migrations, running a service's migrations anywhere (startup, a test fixture): the history table is `__migration__<service>` |

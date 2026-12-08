# Database Migrations

*Versioned SQL schema evolution via Refinery — applied automatically at service startup.*

## Problem

Each service owns a PostgreSQL schema that must stay in sync with the code deployed alongside it. Migrations are versioned, append-only SQL files that are compiled into the service binary at build time and applied once against the live database at startup. This ensures any running binary has already applied every schema change it depends on, with no manual intervention.

## Architecture

Migrations are embedded at build time and run by the pool constructor at startup; a failure aborts startup.

```mermaid
flowchart TD
    classDef indigo fill:#6366f122,stroke:#6366f1
    classDef teal fill:#14b8a622,stroke:#14b8a6
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef red fill:#ef444422,stroke:#ef4444

    subgraph Build["Build time"]
        direction LR
        SQL["<b>sql_migrations/V<i>N</i>__*.sql</b><br/>versioned SQL files in service source tree"]:::indigo
        Embed["<b>embed_migrations!</b><br/>Refinery macro — compiles SQL into the binary"]:::teal
        SQL --> Embed
    end

    subgraph Startup["Startup"]
        direction LR
        State["<b>AppState::new</b><br/>constructs the pool"]:::blue
        Pool["<b>DBPool::new</b><br/>creates PG + Redis pools, then calls migrate()"]:::blue
        State --> Pool
    end

    Runner["<b>Refinery runner</b><br/>queries the history table of the service<br/>(<i>__migration__&lt;service&gt;</i>),<br/>applies any unapplied versions in order,<br/>records each applied migration"]:::green
    Ok["pool returned, service runs"]:::green
    Fail["PGDBError::SqlMigration<br/>→ service startup failure<br/>(no partial start)"]:::red

    Build -- "service starts" --> Startup
    Pool -- "runner().run_async(client)" --> Runner
    Runner -- "all succeed" --> Ok
    Runner -- "any migration fails" --> Fail
```

If any migration fails, `DBPool::new` returns `PGDBError::SqlMigration`, which propagates to a service startup failure. There is no partial-start: either all migrations succeed or the service refuses to run.

## Key rules

| Rule | Detail |
|---|---|
| Naming | `V<N>__<description>.sql` — double underscore, sequential integer, kebab-or-snake description |
| Sequential, no gaps | Refinery requires a contiguous version sequence. Skipping a number or reusing one is an error. |
| Append-only | Never edit or delete an applied migration file. Change the schema by adding a new version. |
| Idempotent runs | Refinery checks the history table of the service, `__migration__<service>`, before each file; already-applied versions are skipped. |
| A history table per service | Every service numbers its migrations from V1, so each keeps its history in a table of its own, `__migration__<service>` (`__migration__identity`, `__migration__builder`). Services can share a database, the Rust tests of the services share `database-test`, and their histories never collide. Nothing else is needed in a test: no schema, no separate database, no custom runner. See [Where the history lives](#where-the-history-lives). |
| Startup gate | Migration runs inside `DBPool::new` — the pool is not returned until all migrations pass. |
| Concurrent runs are serialized | Refinery does not lock. `PgConnection::migrate` takes a Postgres advisory lock on the history table of the service for the run, so instances of a service starting at the same time (or tests on parallel threads) wait for each other and the later ones find everything applied. |
| No DDL in app code | All schema changes go in migration files. Application code assumes the schema is already up to date. |

## Adding a migration

1. **Pick the next version.** Find the highest `V<N>` in the service's `sql_migrations/` directory and add 1.
2. **Create the file.** Add `V<N+1>__<description>.sql` to `sql_migrations/` with your DDL/DML.
3. **Rebuild.** `cargo build` — `embed_migrations!` picks up the new file at compile time.
4. **Run the service.** On next startup the runner applies the new version and records it in `__migration__<service>`.

No code changes are needed beyond the new SQL file — the `embed_migrations!` macro in `db.rs` scans the directory at compile time and the runner iterates all embedded versions at startup.

## Where the history lives

Every service calls `PgConnection::migrate("<service>", embedded::migrations::runner())`, always through its own `migrate_postgres` in `repositories/db.rs`. The name is the service name and nothing else:

| Service | Name | History table |
|---|---|---|
| identity | `identity` | `__migration__identity` |
| builder | `builder` | `__migration__builder` |

A new service picks its own name and does the same. Two things follow, and both are on purpose:

- **Services may share a database.** Refinery stores one history per table, and the services all start at V1, so a shared history table would see the V1 of one service as a divergent version of the other. The service name in the table name is what prevents it. The Rust tests rely on it: they all use `database-test` (`SHINE_TEST_PG_CNS`).
- **A test fixture runs the real `migrate_postgres` of its service**, for example `TestIdentityDb::from_env()` in `services/identity/src/testing`, as builder's `TestLog` does. It does not create a schema or another database, it does not pick its own history table and it does not build a refinery runner. If a fixture seems to need any of those, the history table name or the service name passed to `migrate` is wrong.

## File map

| File | Role |
|---|---|
| `services/identity/src/repositories/db.rs` | Embeds migrations and runs them inside `DBPool::new`. |
| `services/identity/sql_migrations/` | Identity service SQL migration files (`V1`–`V6`). |
| `services/builder/sql_migrations/` | Builder service SQL migration files (`V1`). |
| `crates/shine-infra/src/db/db_error.rs` | `PGDBError::SqlMigration` variant wrapping `refinery::Error`. |
| `crates/Cargo.toml` | Workspace dependency: `refinery = { version = "0.9", features = ["tokio-postgres"] }`. |

<details data-agent="implementation">
<summary>Why migrations are embedded in the binary, not loaded from disk at runtime</summary>

`embed_migrations!` compiles the SQL files into the binary via Rust's `include_str!` under the hood. This means the deployed binary is self-contained: no `sql_migrations/` directory needs to exist on the server at runtime, and there is no risk of a version mismatch between the binary and migration files on disk. The tradeoff is that adding a migration requires a rebuild and redeploy — there is no hotfix path that applies SQL without shipping a new binary.

</details>

<details data-agent="implementation">
<summary>PgConnection::migrate — the only place that runs the migrations</summary>

`crates/shine-infra/src/db/postgres/pg_connection.rs` is the only place that runs a refinery runner (clippy forbids calling it elsewhere). `PgConnection::migrate(name, runner)` lifts the session's `statement_timeout` for the run, stores its tracking data in `__migration__{name}`, holds a session advisory lock (`pg_advisory_lock(<class>, hashtext(<history table>))`) for the run and logs what was applied. The lock belongs to the connection and is always released before the connection returns to the pool; it needs a direct (or session-pooled) connection, a transaction-pooling proxy in front of Postgres would break it.

A database created before the history tables had the service name still has refinery's default table, `refinery_schema_history`. Rename it once for the one service the database belongs to, before the first start of the new version, or the service tries to apply V1 again and fails on the existing tables. This is a deployment step, not something the code detects: in a shared database the default table could belong to any service, so adopting it automatically would be wrong.

```sql
ALTER TABLE refinery_schema_history RENAME TO __migration__identity;  -- builder: __migration__builder
```

</details>

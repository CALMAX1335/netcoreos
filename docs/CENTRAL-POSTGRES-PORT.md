# Central to PostgreSQL — port plan

Status: **staged, not wired.** `netcore-central` 1.0.0 still opens SQLite. This
document is the working plan for the port, with the measured surface it has to
cover. Do not describe Central as Postgres-backed until the phases below land
and the gate in each phase passes.

## What already landed

`netcore_api::auth::AuthStore` no longer hands out `&Db`. It asks for two rows:

```rust
fn session_by_token_hash(&self, hash: &str) -> Result<Option<SessionRecord>, ApiError>;
fn user_by_id(&self, id: &str) -> Result<Option<UserRecord>, ApiError>;
```

`authenticate()` and the `AuthUser` extractor contain no SQL. The agent
implements the trait against SQLite; Central implements it against SQLite
today and can implement it against Postgres without changing the extractor.
`SessionRecord.revoked` and `UserRecord.active` are booleans, so each backend
owns its integer/boolean conversion. The unused `tenant()` method is gone.

## Measured surface

| Item | Count |
| --- | --- |
| Central source (`main`, `state`, four route modules) | 2,901 lines |
| Statement calls (`query_row`, `prepare`, `execute`, `query_map`) | 90 |
| Typed row reads (`Row::get`) | 205 |
| Tables in the SQLite schema | 16 |
| Explicit transactions | 4 (`billing` x2, `licensing` x1, `platform` settings x1) |

Dialect deltas, from the actual queries:

| SQLite today | Postgres |
| --- | --- |
| `?1` … `?n` placeholders | `$1` … `$n` |
| `QueryReturnedNoRows` handled by hand | `query_opt` / `Option<Row>` |
| `active`, `revoked` stored as `INTEGER 0/1` | `BOOLEAN` |
| Timestamps stored as RFC3339 `TEXT` | `TIMESTAMPTZ` |
| `features_json` / plan features as `TEXT` | `JSONB` |
| invoice `issue_date`, `due_date` as `TEXT` | `DATE` |
| `COUNT(*)` read as `i64` | `i64` (same) |
| `ON CONFLICT(key) DO UPDATE` (settings) | same syntax |
| `LIMIT ?n OFFSET ?n` | `LIMIT $n OFFSET $n` |
| no `INSERT … RETURNING`, no `COLLATE`, no `datetime()` | no change needed |

## The RLS constraint that shapes the design

The Postgres schema forces row-level security on `users`, `sessions`,
`businesses`, and every business-scoped table. A connection with no
`netcore.business_id` sees **zero** rows. That means:

1. Login cannot query `users` as `netcore_app` before the tenant is known.
2. A platform session (`business_id IS NULL`) is invisible to `netcore_app`
   even when scoped.

Two pools, with a narrow seam between them:

- **`netcore_platform`** (`BYPASSRLS`): schema migration, owner seeding,
  platform-staff requests, and the authentication lookup by token hash /
  username. The auth queries are fixed SQL in one module — no request input is
  interpolated into them.
- **`netcore_app`** (RLS): every business-scoped request. The handler opens a
  transaction, runs `SET LOCAL netcore.business_id = $1` with the value from
  the authenticated session (`state.scope()`), and does all its work inside
  that transaction. Client-supplied tenant ids never reach the GUC.

Recommended hardening before production: replace the platform-role auth lookup
with a `SECURITY DEFINER` function such as
`netcore_authenticate(token_hash text)` that returns only
`(session_id, user_id, expires_at, revoked, username, role, active)`. That
removes `BYPASSRLS` from the login path. It is a schema change and gets its own
migration and RLS test.

## Client choice

Recommended: the synchronous `postgres` crate behind `tokio::task::spawn_blocking`.
The existing query code is blocking Rust; keeping it blocking means no borrowed
row lifetimes across `.await`, and the rewrite stays mechanical. A `CentralDb`
wrapper exposes `run(|client| -> Result<T, postgres::Error>)` and serialises
per-connection use.

Constraint: this path uses `NoTls`. Acceptable for a loopback socket, a Unix
socket, or a private network with TLS terminated by the platform. TLS to the
database requires `postgres-rustls` or a native TLS connector and a separate
verification run; do not claim encrypted database transport before that.

Alternative rejected for v1: a SQL-rewriting shim that emulates rusqlite on
Postgres. The type deltas above (booleans, timestamps, JSONB, DATE) leak through
the shim and make failures appear at row-decode time instead of compile time.

## Phases and gates

Each phase ends green on the gate before the next starts.

1. **Config and connection.** `NETCORE_CENTRAL_DATABASE_URL` set → Postgres;
   unset → SQLite (dev and smoke). Unreachable URL fails startup, never falls
   back silently. `/healthz` reports the backend, not the DSN.
   Gate: unit test for config parsing; live connect against the local
   PostgreSQL 18.1 throwaway cluster; SQLite path unchanged.
2. **Authentication.** Login, logout, `me`, password change, user list/create/
   patch. Auth lookup through the platform pool; session write and user rows
   under the right scope. Gate: `smoke-central.ps1` login/user/cross-tenant
   sections against Postgres, plus a revoked-session and deactivated-user test.
3. **Platform routes.** Businesses, plans, licences, routers, support, settings,
   audit, dashboard. Licence signing stays in memory; only storage changes.
   Gate: full Central HTTP smoke against Postgres, including
   `business detail ok licence=professional subscriptions=1`, settings
   round-trip, ticket body, audit entries.
4. **Billing.** Invoices, manual payments, idempotency, overpayment refusal.
   The payment path keeps one transaction per confirmation; the idempotency
   unique key is per tenant. Gate: replay returns the original receipt, second
   credit is impossible, overpayment is 409, `mpesa_stk`/`paywave` remain 422.
5. **Browser suite.** `npm run e2e:central` against a Postgres-backed Central;
   licence download still verifies offline in `scripts/smoke-e2e.ps1`.
   Gate: both Playwright suites green, zero console errors.
6. **CI and packaging.** The `console` job gets a `postgres:18` service and a
   `NETCORE_CENTRAL_DATABASE_URL`; the RLS job keeps its own database. Local
   Windows runs use a throwaway cluster like `scripts/test-postgres-rls.ps1`.
   Gate: first green CI run recorded in `DEVELOPMENT-STATUS.md`.
7. **Decide the SQLite path.** Recommendation: once 2–5 are green, drop SQLite
   from `netcore-central` and make Postgres the only Central backend. The
   agent keeps SQLite. Keeping two SQL dialects forever doubles every fix for
   no product gain; local development runs the same throwaway cluster the
   tests use. This is a repository decision, not a runtime mode.

## Non-negotiables

- The GUC comes from the authenticated session, never from a request field.
- Business requests run as `netcore_app`; platform requests as
  `netcore_platform`. A route does not choose its own role from client input.
- A failed connection fails the request. No silent fallback to SQLite when a
  DSN is configured.
- Payments and licence issue remain transactional. A half-applied payment is
  worse than a refused one.
- No claim of Postgres support in `README`, `INSTALL`, or `DEVELOPMENT-STATUS`
  until phase 5 is green.

## Test harness to add

`scripts/smoke-central-pg.ps1`: initialises a throwaway PostgreSQL cluster (the
same binaries already used by `test-postgres-rls.ps1`), applies
`0001_init.postgres.sql`, creates `netcore_app` and `netcore_platform`, starts
`netcore-central` with `NETCORE_CENTRAL_DATABASE_URL`, and runs the existing
`smoke-central.ps1` assertions against it. Ports and data directories are
temporary and removed on exit; the owner password and token secret are
generated per run.
